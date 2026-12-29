use crate::document::Edit;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ClientMessage {
    Open {
        request_id: u64,
        path: String,
    },
    Edit {
        request_id: u64,
        document_id: u64,
        base_version: u64,
        edit: Edit,
    },
    Save {
        request_id: u64,
        document_id: u64,
        base_version: u64,
    },
}

impl ClientMessage {
    pub fn request_id(&self) -> u64 {
        match self {
            Self::Open { request_id, .. }
            | Self::Edit { request_id, .. }
            | Self::Save { request_id, .. } => *request_id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum ServerMessage {
    Opened {
        request_id: u64,
        document_id: u64,
        version: u64,
        content: String,
    },
    Changed {
        request_id: u64,
        document_id: u64,
        version: u64,
        edit: Edit,
    },
    Saved {
        request_id: u64,
        document_id: u64,
        version: u64,
    },
    Error {
        request_id: u64,
        message: String,
    },
}

pub async fn write_message<W, T>(writer: &mut W, message: &T) -> io::Result<()>
where
    W: AsyncWrite + Unpin,
    T: Serialize + ?Sized,
{
    let mut encoded = serde_json::to_vec(message)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    encoded.push(b'\n');
    writer.write_all(&encoded).await?;
    writer.flush().await
}

pub async fn read_message<R, T>(reader: &mut R) -> io::Result<Option<T>>
where
    R: AsyncBufRead + Unpin,
    T: DeserializeOwned,
{
    let mut line = String::new();
    loop {
        line.clear();
        let bytes_read = reader.read_line(&mut line).await?;
        if bytes_read == 0 {
            return Ok(None);
        }
        if line.trim().is_empty() {
            continue;
        }
        let message = serde_json::from_str(line.trim_end())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        return Ok(Some(message));
    }
}

#[cfg(test)]
mod tests {
    use super::{read_message, write_message, ClientMessage, ServerMessage};
    use crate::document::Edit;
    use tokio::io::{BufReader, BufWriter};

    #[tokio::test]
    async fn json_lines_round_trip() {
        let (left, right) = tokio::io::duplex(1024);
        let (left_read, left_write) = tokio::io::split(left);
        let (right_read, right_write) = tokio::io::split(right);
        let mut reader = BufReader::new(right_read);
        let mut writer = BufWriter::new(left_write);
        let message = ClientMessage::Edit {
            request_id: 7,
            document_id: 3,
            base_version: 2,
            edit: Edit::Insert {
                offset: 1,
                text: "ż".to_owned(),
            },
        };
        write_message(&mut writer, &message).await.unwrap();
        let decoded: ClientMessage = read_message(&mut reader).await.unwrap().unwrap();
        assert_eq!(decoded, message);

        let server_message = ServerMessage::Saved {
            request_id: 7,
            document_id: 3,
            version: 3,
        };
        let mut left_reader = BufReader::new(left_read);
        let mut right_writer = BufWriter::new(right_write);
        write_message(&mut right_writer, &server_message)
            .await
            .unwrap();
        let decoded: ServerMessage = read_message(&mut left_reader).await.unwrap().unwrap();
        assert_eq!(decoded, server_message);
    }
}
