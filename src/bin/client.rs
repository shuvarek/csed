use csed::document::{line_byte_range, line_byte_ranges, Edit};
use csed::protocol::{read_message, write_message, ClientMessage, ServerMessage};
use std::error::Error;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, BufReader, BufWriter};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[derive(Default)]
struct ClientState {
    next_request_id: u64,
    document_id: Option<u64>,
    version: u64,
    content: String,
    pending: Option<PendingRequest>,
}

struct PendingRequest {
    request_id: u64,
    kind: PendingKind,
}

#[derive(Clone, Copy)]
enum PendingKind {
    Open,
    Edit,
    Save,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let addr = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:7878".to_owned());
    let stream = TcpStream::connect(&addr).await?;
    let (read_half, write_half) = stream.into_split();
    let (outgoing_tx, mut outgoing_rx) = mpsc::unbounded_channel::<ClientMessage>();
    let (incoming_tx, mut incoming_rx) = mpsc::unbounded_channel::<ServerMessage>();

    let writer = tokio::spawn(async move {
        let mut writer = BufWriter::new(write_half);
        while let Some(message) = outgoing_rx.recv().await {
            if let Err(error) = write_message(&mut writer, &message).await {
                eprintln!("network write error: {error}");
                break;
            }
        }
    });
    let reader = tokio::spawn(async move {
        let mut reader = BufReader::new(read_half);
        loop {
            match read_message::<_, ServerMessage>(&mut reader).await {
                Ok(Some(message)) => {
                    if incoming_tx.send(message).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    eprintln!("network read error: {error}");
                    break;
                }
            }
        }
    });

    let mut state = ClientState::default();
    let mut stdin = BufReader::new(tokio::io::stdin()).lines();
    println!("connected to {addr}");
    print_help();

    loop {
        tokio::select! {
            line = stdin.next_line() => {
                match line {
                    Ok(Some(line)) => {
                        if !handle_input(&line, &mut state, &outgoing_tx) {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(error) => {
                        eprintln!("input error: {error}");
                        break;
                    }
                }
            }
            message = incoming_rx.recv() => {
                match message {
                    Some(message) => state.handle_server_message(message),
                    None => {
                        eprintln!("server disconnected");
                        break;
                    }
                }
            }
        }
    }

    drop(outgoing_tx);
    writer.abort();
    reader.abort();
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineSelector {
    All,
    One(usize),
    Range(usize, usize),
}

fn parse_line_selector(input: &str) -> Result<LineSelector, String> {
    if input.is_empty() {
        return Ok(LineSelector::All);
    }
    if let Some((start, end)) = input.split_once(',') {
        if end.contains(',') {
            return Err(format!("invalid line selector: {input}"));
        }
        let start = start
            .parse::<usize>()
            .map_err(|_| format!("invalid line selector: {input}"))?;
        let end = end
            .parse::<usize>()
            .map_err(|_| format!("invalid line selector: {input}"))?;
        return Ok(LineSelector::Range(start, end));
    }
    let line = input
        .parse::<usize>()
        .map_err(|_| format!("invalid line selector: {input}"))?;
    Ok(LineSelector::One(line))
}

fn display_line(line: &str) -> &str {
    if let Some(line) = line.strip_suffix('\n') {
        line.strip_suffix('\r').unwrap_or(line)
    } else {
        line
    }
}

fn print_lines(content: &str, selector: LineSelector) -> Result<(), String> {
    let ranges = line_byte_ranges(content);
    let (start, end) = match selector {
        LineSelector::All => (1, ranges.len()),
        LineSelector::One(line) => (line, line),
        LineSelector::Range(start, end) => (start, end),
    };
    if start == 0 || end < start || end > ranges.len() {
        return Err(format!("invalid line range {start},{end}"));
    }
    for (index, (line_start, line_end)) in ranges
        .iter()
        .enumerate()
        .skip(start - 1)
        .take(end - start + 1)
    {
        let line = &content[*line_start..*line_end];
        println!("{}: {}", index + 1, display_line(line));
    }
    Ok(())
}

fn deletion_range(content: &str, selector: LineSelector) -> Result<(usize, usize), String> {
    let (start, end) = match selector {
        LineSelector::One(line) => (line, line),
        LineSelector::Range(start, end) => (start, end),
        LineSelector::All => return Err("usage: d <line|start,end>".to_owned()),
    };
    line_byte_range(content, start, end)
}

fn handle_input(
    line: &str,
    state: &mut ClientState,
    outgoing: &mpsc::UnboundedSender<ClientMessage>,
) -> bool {
    let line = line.trim();
    if line.is_empty() {
        return true;
    }
    let (command, rest) = line
        .split_once(' ')
        .map_or((line, ""), |(command, rest)| (command, rest.trim()));
    match command {
        "quit" => false,
        "help" => {
            print_help();
            true
        }
        "content" => {
            if state.document_id.is_some() {
                println!("---\n{}\n---", state.content);
            } else {
                println!("no document open");
            }
            true
        }
        "open" => {
            if rest.is_empty() {
                println!("usage: open <path>");
                return true;
            }
            if !state.can_send() {
                return true;
            }
            let request_id = state.next_request();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Open,
            });
            send(
                outgoing,
                ClientMessage::Open {
                    request_id,
                    path: rest.to_owned(),
                },
                state,
            );
            true
        }
        "p" => {
            if !state.has_document() {
                return true;
            }
            let selector = match parse_line_selector(rest) {
                Ok(selector) => selector,
                Err(error) => {
                    println!("{error}");
                    println!("usage: p [line|start,end]");
                    return true;
                }
            };
            if let Err(error) = print_lines(&state.content, selector) {
                println!("{error}");
            }
            true
        }
        "d" => {
            if !state.has_document() || !state.can_send() {
                return true;
            }
            let selector = match parse_line_selector(rest) {
                Ok(selector) => selector,
                Err(error) => {
                    println!("{error}");
                    println!("usage: d <line|start,end>");
                    return true;
                }
            };
            let (start, end) = match deletion_range(&state.content, selector) {
                Ok(range) => range,
                Err(error) => {
                    println!("{error}");
                    return true;
                }
            };
            let request_id = state.next_request();
            let base_version = state.version;
            let document_id = state.document_id.unwrap();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Edit,
            });
            send(
                outgoing,
                ClientMessage::Edit {
                    request_id,
                    document_id,
                    base_version,
                    edit: Edit::Delete { start, end },
                },
                state,
            );
            true
        }
        "insert" => {
            let Some((offset, text)) = rest.split_once(' ') else {
                println!("usage: insert <byte-offset> <text>");
                return true;
            };
            let Ok(offset) = offset.parse::<usize>() else {
                println!("invalid byte offset: {offset}");
                return true;
            };
            if !state.can_send() || !state.has_document() {
                return true;
            }
            let request_id = state.next_request();
            let base_version = state.version;
            let document_id = state.document_id.unwrap();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Edit,
            });
            send(
                outgoing,
                ClientMessage::Edit {
                    request_id,
                    document_id,
                    base_version,
                    edit: Edit::Insert {
                        offset,
                        text: text.to_owned(),
                    },
                },
                state,
            );
            true
        }
        "delete" => {
            let mut parts = rest.split_whitespace();
            let (Some(start), Some(end), None) = (parts.next(), parts.next(), parts.next()) else {
                println!("usage: delete <start-byte-offset> <end-byte-offset>");
                return true;
            };
            let (Ok(start), Ok(end)) = (start.parse::<usize>(), end.parse::<usize>()) else {
                println!("delete offsets must be integers");
                return true;
            };
            if !state.can_send() || !state.has_document() {
                return true;
            }
            let request_id = state.next_request();
            let base_version = state.version;
            let document_id = state.document_id.unwrap();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Edit,
            });
            send(
                outgoing,
                ClientMessage::Edit {
                    request_id,
                    document_id,
                    base_version,
                    edit: Edit::Delete { start, end },
                },
                state,
            );
            true
        }
        "save" => {
            if !state.can_send() || !state.has_document() {
                return true;
            }
            let request_id = state.next_request();
            let base_version = state.version;
            let document_id = state.document_id.unwrap();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Save,
            });
            send(
                outgoing,
                ClientMessage::Save {
                    request_id,
                    document_id,
                    base_version,
                },
                state,
            );
            true
        }
        _ => {
            println!("unknown command: {command}");
            print_help();
            true
        }
    }
}

impl ClientState {
    fn next_request(&mut self) -> u64 {
        self.next_request_id += 1;
        self.next_request_id
    }

    fn can_send(&self) -> bool {
        if self.pending.is_some() {
            println!("wait for the current request to finish");
            false
        } else {
            true
        }
    }

    fn has_document(&self) -> bool {
        if self.document_id.is_none() {
            println!("open a document first");
            false
        } else {
            true
        }
    }

    fn handle_server_message(&mut self, message: ServerMessage) {
        match message {
            ServerMessage::Opened {
                request_id,
                document_id,
                version,
                content,
            } => {
                if !self.is_pending(request_id, PendingKind::Open) {
                    return;
                }
                self.document_id = Some(document_id);
                self.version = version;
                self.content = content;
                self.pending = None;
                println!("opened document {document_id} at version {version}");
            }
            ServerMessage::Changed {
                request_id,
                document_id,
                version,
                edit,
            } => {
                if !self.is_pending(request_id, PendingKind::Edit) {
                    return;
                }
                if self.document_id != Some(document_id) {
                    self.pending = None;
                    println!("received change for an unknown document");
                    return;
                }
                match apply_to_string(&mut self.content, &edit) {
                    Ok(()) => {
                        self.version = version;
                        self.pending = None;
                        println!("changed to version {version}");
                    }
                    Err(error) => {
                        self.pending = None;
                        eprintln!("cannot apply server change: {error}");
                    }
                }
            }
            ServerMessage::Saved {
                request_id,
                document_id,
                version,
            } => {
                if !self.is_pending(request_id, PendingKind::Save) {
                    return;
                }
                self.pending = None;
                println!("saved document {document_id} at version {version}");
            }
            ServerMessage::Error {
                request_id,
                message,
            } => {
                if self
                    .pending
                    .as_ref()
                    .is_some_and(|pending| pending.request_id == request_id)
                {
                    self.pending = None;
                }
                eprintln!("server error: {message}");
            }
        }
    }

    fn is_pending(&self, request_id: u64, kind: PendingKind) -> bool {
        self.pending.as_ref().is_some_and(|pending| {
            pending.request_id == request_id
                && std::mem::discriminant(&pending.kind) == std::mem::discriminant(&kind)
        })
    }
}

fn apply_to_string(content: &mut String, edit: &Edit) -> Result<(), String> {
    let mut document = csed::document::Document::new(PathBuf::new(), content);
    document.apply(edit)?;
    *content = document.text();
    Ok(())
}

fn send(
    outgoing: &mpsc::UnboundedSender<ClientMessage>,
    message: ClientMessage,
    state: &mut ClientState,
) {
    if outgoing.send(message).is_err() {
        state.pending = None;
        eprintln!("network writer is unavailable");
    }
}

fn print_help() {
    println!("commands: open <path> | insert <byte-offset> <text> | delete <start> <end>");
    println!("          p [line|start,end] | d <line|start,end> | save | content | quit");
}

#[cfg(test)]
mod tests {
    use super::{display_line, parse_line_selector, LineSelector};

    #[test]
    fn parses_line_selectors() {
        assert_eq!(parse_line_selector("").unwrap(), LineSelector::All);
        assert_eq!(parse_line_selector("3").unwrap(), LineSelector::One(3));
        assert_eq!(
            parse_line_selector("2,4").unwrap(),
            LineSelector::Range(2, 4)
        );
        assert!(parse_line_selector("1,2,3").is_err());
        assert!(parse_line_selector("x").is_err());
    }

    #[test]
    fn strips_line_endings_for_display() {
        assert_eq!(display_line("abc\n"), "abc");
        assert_eq!(display_line("abc\r\n"), "abc");
        assert_eq!(display_line("abc"), "abc");
    }
}
