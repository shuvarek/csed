use csed::document::Edit;
use csed::protocol::{read_message, write_message, ClientMessage, ServerMessage};
use csed::server::Server;
use std::net::SocketAddr;
use tokio::io::{AsyncBufReadExt, BufReader, BufWriter};
use tokio::net::TcpStream;

#[tokio::test]
async fn opens_edits_saves_and_rejects_stale_versions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("document.txt");
    tokio::fs::write(&path, "AżB").await.unwrap();

    let (server, addr) = Server::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let server_task = tokio::spawn(server.run());
    let stream = TcpStream::connect(addr).await.unwrap();
    let (read_half, write_half) = stream.into_split();
    let mut reader = BufReader::new(read_half);
    let mut writer = BufWriter::new(write_half);

    write_message(
        &mut writer,
        &ClientMessage::Open {
            request_id: 1,
            path: path.to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();
    let opened = read_message::<_, ServerMessage>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    let ServerMessage::Opened {
        request_id,
        document_id,
        version,
        content,
    } = opened
    else {
        panic!("expected Opened response");
    };
    assert_eq!(request_id, 1);
    assert_eq!(version, 0);
    assert_eq!(content, "AżB");

    write_message(
        &mut writer,
        &ClientMessage::Edit {
            request_id: 2,
            document_id,
            base_version: version,
            edit: Edit::Insert {
                offset: 3,
                text: "X".to_owned(),
            },
        },
    )
    .await
    .unwrap();
    let changed = read_message::<_, ServerMessage>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    let ServerMessage::Changed {
        request_id,
        document_id: changed_document_id,
        version: changed_version,
        edit,
    } = changed
    else {
        panic!("expected Changed response");
    };
    assert_eq!(request_id, 2);
    assert_eq!(changed_document_id, document_id);
    assert_eq!(changed_version, 1);
    assert_eq!(
        edit,
        Edit::Insert {
            offset: 3,
            text: "X".to_owned()
        }
    );

    write_message(
        &mut writer,
        &ClientMessage::Save {
            request_id: 3,
            document_id,
            base_version: changed_version,
        },
    )
    .await
    .unwrap();
    let saved = read_message::<_, ServerMessage>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        saved,
        ServerMessage::Saved {
            request_id: 3,
            document_id: id,
            version: 1,
        } if id == document_id
    ));
    assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), "AżXB");

    write_message(
        &mut writer,
        &ClientMessage::Edit {
            request_id: 4,
            document_id,
            base_version: 0,
            edit: Edit::Delete { start: 0, end: 1 },
        },
    )
    .await
    .unwrap();
    let stale = read_message::<_, ServerMessage>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(stale, ServerMessage::Error { request_id: 4, .. }));

    server_task.abort();
}

#[tokio::test]
async fn rejects_second_active_connection() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("document.txt");
    tokio::fs::write(&path, "text").await.unwrap();

    let (server, addr) = Server::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
    let server_task = tokio::spawn(server.run());
    let first = TcpStream::connect(addr).await.unwrap();
    let (read_half, write_half) = first.into_split();
    let mut reader = BufReader::new(read_half);
    let mut writer = BufWriter::new(write_half);
    write_message(
        &mut writer,
        &ClientMessage::Open {
            request_id: 1,
            path: path.to_string_lossy().into_owned(),
        },
    )
    .await
    .unwrap();
    let opened = read_message::<_, ServerMessage>(&mut reader)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(opened, ServerMessage::Opened { .. }));

    let second = TcpStream::connect(addr).await.unwrap();
    let mut second_reader = BufReader::new(second);
    let mut line = String::new();
    let bytes_read = second_reader.read_line(&mut line).await.unwrap();
    assert_eq!(bytes_read, 0);

    server_task.abort();
}

#[tokio::test]
async fn refuses_non_loopback_bind_address() {
    let addr: SocketAddr = "0.0.0.0:0".parse().unwrap();
    let error = match Server::bind(addr).await {
        Ok(_) => panic!("non-loopback bind address was accepted"),
        Err(error) => error,
    };
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
}
