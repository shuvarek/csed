use crate::document::{Document, Edit};
use crate::protocol::{read_message, write_message, ClientMessage, ServerMessage};
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

type SharedDocument = Arc<Mutex<Document>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct FileIdentity {
    device: u64,
    inode: u64,
}

impl From<&std::fs::Metadata> for FileIdentity {
    fn from(metadata: &std::fs::Metadata) -> Self {
        Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        }
    }
}

#[derive(Default)]
struct ServerState {
    next_document_id: u64,
    documents: HashMap<u64, SharedDocument>,
    documents_by_identity: HashMap<FileIdentity, u64>,
}

type SharedState = Arc<Mutex<ServerState>>;

pub struct Server {
    listener: TcpListener,
    state: SharedState,
    active_connection: Arc<AtomicBool>,
}

impl Server {
    pub async fn bind(addr: SocketAddr) -> io::Result<(Self, SocketAddr)> {
        if !addr.ip().is_loopback() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the prototype server only binds to loopback addresses",
            ));
        }
        let listener = TcpListener::bind(addr).await?;
        let local_addr = listener.local_addr()?;
        Ok((
            Self {
                listener,
                state: Arc::new(Mutex::new(ServerState::default())),
                active_connection: Arc::new(AtomicBool::new(false)),
            },
            local_addr,
        ))
    }

    pub async fn run(self) -> io::Result<()> {
        loop {
            let (stream, _) = self.listener.accept().await?;
            if self.active_connection.swap(true, Ordering::SeqCst) {
                eprintln!("rejecting additional client connection");
                drop(stream);
                continue;
            }
            let state = Arc::clone(&self.state);
            let active_connection = Arc::clone(&self.active_connection);
            tokio::spawn(async move {
                let _guard = ConnectionGuard(active_connection);
                if let Err(error) = handle_connection(stream, state).await {
                    eprintln!("connection error: {error}");
                }
            });
        }
    }
}

struct ConnectionGuard(Arc<AtomicBool>);

impl Drop for ConnectionGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

async fn handle_connection(stream: TcpStream, state: SharedState) -> io::Result<()> {
    let (read_half, write_half) = stream.into_split();
    let mut reader = tokio::io::BufReader::new(read_half);
    let mut writer = tokio::io::BufWriter::new(write_half);

    while let Some(message) = read_message::<_, ClientMessage>(&mut reader).await? {
        let response = handle_message(message, &state).await;
        write_message(&mut writer, &response).await?;
    }
    Ok(())
}

async fn handle_message(message: ClientMessage, state: &SharedState) -> ServerMessage {
    match message {
        ClientMessage::Open { request_id, path } => open_document(request_id, path, state).await,
        ClientMessage::Edit {
            request_id,
            document_id,
            base_version,
            edit,
        } => edit_document(request_id, document_id, base_version, edit, state).await,
        ClientMessage::Save {
            request_id,
            document_id,
            base_version,
        } => save_document(request_id, document_id, base_version, state).await,
    }
}

async fn open_document(request_id: u64, path: String, state: &SharedState) -> ServerMessage {
    let path = PathBuf::from(path);
    let mut file = match tokio::fs::File::open(&path).await {
        Ok(file) => file,
        Err(error) => {
            return ServerMessage::Error {
                request_id,
                message: format!("cannot open {}: {error}", path.display()),
            };
        }
    };

    let metadata = match file.metadata().await {
        Ok(metadata) => metadata,
        Err(error) => {
            return ServerMessage::Error {
                request_id,
                message: format!("cannot read metadata for {}: {error}", path.display()),
            };
        }
    };
    let identity = FileIdentity::from(&metadata);

    // Check the identity index before reading the file. An already-open
    // document may contain unsaved changes, so its in-memory state wins.
    let existing = {
        let state = state.lock().await;
        state
            .documents_by_identity
            .get(&identity)
            .and_then(|document_id| {
                state
                    .documents
                    .get(document_id)
                    .map(|document| (*document_id, Arc::clone(document)))
            })
    };

    if let Some((document_id, document)) = existing {
        let document = document.lock().await;
        return ServerMessage::Opened {
            request_id,
            document_id,
            version: document.version(),
            content: document.text(),
        };
    }

    let mut content = String::new();
    if let Err(error) = file.read_to_string(&mut content).await {
        return ServerMessage::Error {
            request_id,
            message: format!("cannot read {} as UTF-8 text: {error}", path.display()),
        };
    }

    let document = Arc::new(Mutex::new(Document::new(path, &content)));

    // Recheck while holding the state lock. This prevents two simultaneous
    // Open requests for the same inode from registering duplicate documents.
    let mut state = state.lock().await;
    if let Some(document_id) = state.documents_by_identity.get(&identity).copied() {
        if let Some(existing_document) = state.documents.get(&document_id).cloned() {
            drop(state);
            let existing_document = existing_document.lock().await;
            return ServerMessage::Opened {
                request_id,
                document_id,
                version: existing_document.version(),
                content: existing_document.text(),
            };
        }
    }

    state.next_document_id += 1;
    let document_id = state.next_document_id;
    state.documents.insert(document_id, document);
    state.documents_by_identity.insert(identity, document_id);

    ServerMessage::Opened {
        request_id,
        document_id,
        version: 0,
        content,
    }
}

async fn edit_document(
    request_id: u64,
    document_id: u64,
    base_version: u64,
    edit: Edit,
    state: &SharedState,
) -> ServerMessage {
    let Some(document) = get_document(state, document_id).await else {
        return ServerMessage::Error {
            request_id,
            message: format!("unknown document: {document_id}"),
        };
    };
    let mut document = document.lock().await;
    if document.version() != base_version {
        return ServerMessage::Error {
            request_id,
            message: format!(
                "stale version: expected {}, got {}",
                document.version(),
                base_version
            ),
        };
    }
    if let Err(error) = document.apply(&edit) {
        return ServerMessage::Error {
            request_id,
            message: error,
        };
    }
    ServerMessage::Changed {
        request_id,
        document_id,
        version: document.version(),
        edit,
    }
}

async fn save_document(
    request_id: u64,
    document_id: u64,
    base_version: u64,
    state: &SharedState,
) -> ServerMessage {
    let Some(document) = get_document(state, document_id).await else {
        return ServerMessage::Error {
            request_id,
            message: format!("unknown document: {document_id}"),
        };
    };
    let document = document.lock().await;
    if document.version() != base_version {
        return ServerMessage::Error {
            request_id,
            message: format!(
                "stale version: expected {}, got {}",
                document.version(),
                base_version
            ),
        };
    }
    let path = document.path().to_path_buf();
    let content = document.text();
    if let Err(error) = tokio::fs::write(&path, content).await {
        return ServerMessage::Error {
            request_id,
            message: format!("cannot save {}: {error}", path.display()),
        };
    }
    ServerMessage::Saved {
        request_id,
        document_id,
        version: document.version(),
    }
}

async fn get_document(state: &SharedState, document_id: u64) -> Option<SharedDocument> {
    state.lock().await.documents.get(&document_id).cloned()
}

#[cfg(test)]
mod tests {
    use super::{edit_document, open_document, ServerState};
    use crate::document::Edit;
    use crate::protocol::ServerMessage;
    use std::sync::Arc;
    use tempfile::tempdir;
    use tokio::sync::Mutex;

    type TestState = Arc<Mutex<ServerState>>;

    fn test_state() -> TestState {
        Arc::new(Mutex::new(ServerState::default()))
    }

    fn opened_fields(response: ServerMessage) -> (u64, u64, String) {
        match response {
            ServerMessage::Opened {
                document_id,
                version,
                content,
                ..
            } => (document_id, version, content),
            other => panic!("expected Opened, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn opening_same_file_reuses_document_and_in_memory_content() {
        let directory = tempdir().unwrap();
        let path = directory.path().join("document.txt");
        tokio::fs::write(&path, "first line").await.unwrap();
        let state = test_state();

        let first = open_document(1, path.to_string_lossy().into_owned(), &state).await;
        let (document_id, version, content) = opened_fields(first);
        assert_eq!(version, 0);
        assert_eq!(content, "first line");

        let changed = edit_document(
            2,
            document_id,
            0,
            Edit::InsertLine {
                at: 1,
                text: "second line".to_owned(),
            },
            &state,
        )
        .await;
        assert!(matches!(changed, ServerMessage::Changed { version: 1, .. }));

        let second = open_document(3, path.to_string_lossy().into_owned(), &state).await;
        let (second_id, second_version, second_content) = opened_fields(second);
        assert_eq!(second_id, document_id);
        assert_eq!(second_version, 1);
        assert_eq!(second_content, "first line\nsecond line");
    }

    #[tokio::test]
    async fn opening_hard_link_reuses_document_id() {
        let directory = tempdir().unwrap();
        let original = directory.path().join("original.txt");
        let alias = directory.path().join("alias.txt");
        tokio::fs::write(&original, "shared inode").await.unwrap();
        tokio::fs::hard_link(&original, &alias).await.unwrap();
        let state = test_state();

        let first = open_document(1, original.to_string_lossy().into_owned(), &state).await;
        let (first_id, _, _) = opened_fields(first);
        let second = open_document(2, alias.to_string_lossy().into_owned(), &state).await;
        let (second_id, _, _) = opened_fields(second);

        assert_eq!(first_id, second_id);
    }
}
