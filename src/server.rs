use crate::document::Document;
use crate::protocol::{read_message, write_message, ClientMessage, ServerMessage};
use std::collections::HashMap;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;

type SharedDocument = Arc<Mutex<Document>>;

#[derive(Default)]
struct ServerState {
    next_document_id: u64,
    documents: HashMap<u64, SharedDocument>,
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
    let content = match tokio::fs::read_to_string(&path).await {
        Ok(content) => content,
        Err(error) => {
            return ServerMessage::Error {
                request_id,
                message: format!("cannot open {}: {error}", path.display()),
            }
        }
    };

    let document = Document::new(path, &content);
    let version = document.version();
    let document = Arc::new(Mutex::new(document));
    let mut state = state.lock().await;
    state.next_document_id += 1;
    let document_id = state.next_document_id;
    state.documents.insert(document_id, document);
    ServerMessage::Opened {
        request_id,
        document_id,
        version,
        content,
    }
}

async fn edit_document(
    request_id: u64,
    document_id: u64,
    base_version: u64,
    edit: crate::document::Edit,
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
