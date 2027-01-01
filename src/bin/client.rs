use csed::document::{line_byte_range, line_byte_ranges, Edit};
use csed::protocol::{read_message, write_message, ClientMessage, ServerMessage};
use std::error::Error;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, BufReader, BufWriter};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cursor {
    line: usize,
    column: usize,
}

impl Default for Cursor {
    fn default() -> Self {
        Self { line: 1, column: 1 }
    }
}

impl Cursor {
    fn at_last_line(content: &str) -> Self {
        Self {
            line: line_byte_ranges(content).len().max(1),
            column: 1,
        }
    }
}

#[derive(Default)]
struct ClientState {
    next_request_id: u64,
    document_id: Option<u64>,
    version: u64,
    content: String,
    cursor: Cursor,
    pending: Option<PendingRequest>,
}

struct PendingRequest {
    request_id: u64,
    kind: PendingKind,
    cursor: Option<Cursor>,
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
    Current,
    One(usize),
    Range(usize, usize),
    All,
}

fn parse_line_selector(input: &str) -> Result<LineSelector, String> {
    if input.is_empty() || input == "." {
        return Ok(LineSelector::Current);
    }
    if input == "%" {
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

fn clamp_cursor(content: &str, cursor: &mut Cursor) {
    let ranges = line_byte_ranges(content);
    if ranges.is_empty() {
        *cursor = Cursor::default();
        return;
    }
    cursor.line = cursor.line.clamp(1, ranges.len());
    let (start, end) = ranges[cursor.line - 1];
    let line = display_line(&content[start..end]);
    let max_column = line.chars().count() + 1;
    cursor.column = cursor.column.clamp(1, max_column);
}

fn print_lines(content: &str, selector: LineSelector, current_line: usize) -> Result<(), String> {
    let ranges = line_byte_ranges(content);
    if ranges.is_empty() && matches!(selector, LineSelector::All) {
        return Ok(());
    }
    let (start, end) = match selector {
        LineSelector::Current => (current_line, current_line),
        LineSelector::One(line) => (line, line),
        LineSelector::Range(start, end) => (start, end),
        LineSelector::All => (1, ranges.len()),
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

fn deletion_range(
    content: &str,
    selector: LineSelector,
    current_line: usize,
) -> Result<(usize, usize), String> {
    let (start, end) = match selector {
        LineSelector::Current => (current_line, current_line),
        LineSelector::One(line) => (line, line),
        LineSelector::Range(start, end) => (start, end),
        LineSelector::All => return Ok((0, content.len())),
    };
    line_byte_range(content, start, end)
}

fn line_ending(content: &str) -> &'static str {
    if content.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    }
}

fn insertion_edit(content: &str, offset: usize, text: &str) -> Result<Edit, String> {
    if offset > content.len() || !content.is_char_boundary(offset) {
        return Err(format!("invalid byte offset {offset}"));
    }
    let mut insertion = String::new();
    if offset > 0 && !content[..offset].ends_with('\n') {
        insertion.push_str(line_ending(content));
    }
    insertion.push_str(text);
    if offset < content.len() && !insertion.ends_with('\n') {
        insertion.push_str(line_ending(content));
    }
    Ok(Edit::Insert {
        offset,
        text: insertion,
    })
}

fn parse_line_number(input: &str, current_line: usize) -> Result<usize, String> {
    match parse_line_selector(input)? {
        LineSelector::Current => Ok(current_line),
        LineSelector::One(line) => Ok(line),
        _ => Err(format!("expected a single line: {input}")),
    }
}

fn looks_like_address(input: &str) -> bool {
    input == "."
        || input == "%"
        || input
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_digit())
}

fn parse_line_text(rest: &str) -> Result<(&str, &str), String> {
    if rest.is_empty() {
        return Err("expected a line and text".to_owned());
    }
    if let Some((selector, text)) = rest.split_once(' ') {
        if looks_like_address(selector) {
            let text = text.trim_start();
            if text.is_empty() {
                return Err("expected a line and text".to_owned());
            }
            return Ok((selector.trim(), text));
        }
    } else if looks_like_address(rest) {
        return Err("expected a line and text".to_owned());
    }
    Ok((".", rest))
}

fn append_line_edit(content: &str, line: usize, text: &str) -> Result<Edit, String> {
    if line == 0 || (content.is_empty() && line == 1) {
        return insertion_edit(content, 0, text);
    }
    let (_, end) = line_byte_range(content, line, line)?;
    insertion_edit(content, end, text)
}

fn insert_line_edit(content: &str, line: usize, text: &str) -> Result<Edit, String> {
    if content.is_empty() && line == 1 {
        return insertion_edit(content, 0, text);
    }
    let (start, _) = line_byte_range(content, line, line)?;
    insertion_edit(content, start, text)
}

fn change_line_edit(
    content: &str,
    selector: LineSelector,
    text: &str,
    current_line: usize,
) -> Result<Edit, String> {
    let (start, end) = match selector {
        LineSelector::Current => line_byte_range(content, current_line, current_line)?,
        LineSelector::One(line) => line_byte_range(content, line, line)?,
        LineSelector::Range(start, end) => line_byte_range(content, start, end)?,
        LineSelector::All => (0, content.len()),
    };
    let mut replacement = text.to_owned();
    if (end < content.len() || content[start..end].ends_with('\n')) && !replacement.ends_with('\n')
    {
        replacement.push_str(line_ending(content));
    }
    Ok(Edit::Replace {
        start,
        end,
        text: replacement,
    })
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
        "q" => false,
        "h" => {
            print_help();
            true
        }
        "e" => {
            if rest.is_empty() {
                println!("usage: e <path>");
                return true;
            }
            if !state.can_send() {
                return true;
            }
            let request_id = state.next_request();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Open,
                cursor: None,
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
            let selector = if rest.is_empty() {
                LineSelector::All
            } else {
                match parse_line_selector(rest) {
                    Ok(selector) => selector,
                    Err(error) => {
                        println!("{error}");
                        println!("usage: p [line|start,end|.|%]");
                        return true;
                    }
                }
            };
            if let Err(error) = print_lines(&state.content, selector, state.cursor.line) {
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
                    println!("usage: d [line|start,end|.|%]");
                    return true;
                }
            };
            let (start, end) = match deletion_range(&state.content, selector, state.cursor.line) {
                Ok(range) => range,
                Err(error) => {
                    println!("{error}");
                    return true;
                }
            };
            send_edit(outgoing, state, Edit::Delete { start, end }, None);
            true
        }
        "a" => {
            if !state.has_document() || !state.can_send() {
                return true;
            }
            let (selector, text) = match parse_line_text(rest) {
                Ok(parts) => parts,
                Err(error) => {
                    println!("{error}");
                    println!("usage: a [line|0|.] <text>");
                    return true;
                }
            };
            let line = match parse_line_number(selector, state.cursor.line) {
                Ok(line) => line,
                Err(error) => {
                    println!("{error}");
                    println!("usage: a [line|0|.] <text>");
                    return true;
                }
            };
            let edit = match append_line_edit(&state.content, line, text) {
                Ok(edit) => edit,
                Err(error) => {
                    println!("{error}");
                    return true;
                }
            };
            let cursor = Cursor {
                line: if line == 0 || state.content.is_empty() {
                    1
                } else {
                    line + 1
                },
                column: 1,
            };
            send_edit(outgoing, state, edit, Some(cursor));
            true
        }
        "i" => {
            if !state.has_document() || !state.can_send() {
                return true;
            }
            let (selector, text) = match parse_line_text(rest) {
                Ok(parts) => parts,
                Err(error) => {
                    println!("{error}");
                    println!("usage: i [line|.] <text>");
                    return true;
                }
            };
            let line = match parse_line_number(selector, state.cursor.line) {
                Ok(line) => line,
                Err(error) => {
                    println!("{error}");
                    println!("usage: i [line|.] <text>");
                    return true;
                }
            };
            let edit = match insert_line_edit(&state.content, line, text) {
                Ok(edit) => edit,
                Err(error) => {
                    println!("{error}");
                    return true;
                }
            };
            let cursor = Cursor { line, column: 1 };
            send_edit(outgoing, state, edit, Some(cursor));
            true
        }
        "c" => {
            if !state.has_document() || !state.can_send() {
                return true;
            }
            let (selector, text) = match parse_line_text(rest) {
                Ok(parts) => parts,
                Err(error) => {
                    println!("{error}");
                    println!("usage: c [address] <text>");
                    return true;
                }
            };
            let selector = match parse_line_selector(selector) {
                Ok(selector) => selector,
                Err(error) => {
                    println!("{error}");
                    println!("usage: c [address] <text>");
                    return true;
                }
            };
            let edit = match change_line_edit(&state.content, selector, text, state.cursor.line) {
                Ok(edit) => edit,
                Err(error) => {
                    println!("{error}");
                    return true;
                }
            };
            send_edit(outgoing, state, edit, None);
            true
        }
        "w" => {
            if !state.can_send() || !state.has_document() {
                return true;
            }
            let request_id = state.next_request();
            let base_version = state.version;
            let document_id = state.document_id.unwrap();
            state.pending = Some(PendingRequest {
                request_id,
                kind: PendingKind::Save,
                cursor: None,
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
                self.cursor = Cursor::at_last_line(&self.content);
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
                let cursor = self.pending.as_ref().and_then(|pending| pending.cursor);
                match apply_to_string(&mut self.content, &edit) {
                    Ok(()) => {
                        self.version = version;
                        if let Some(cursor) = cursor {
                            self.cursor = cursor;
                        }
                        clamp_cursor(&self.content, &mut self.cursor);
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

fn send_edit(
    outgoing: &mpsc::UnboundedSender<ClientMessage>,
    state: &mut ClientState,
    edit: Edit,
    cursor: Option<Cursor>,
) {
    let request_id = state.next_request();
    let base_version = state.version;
    let document_id = state.document_id.unwrap();
    state.pending = Some(PendingRequest {
        request_id,
        kind: PendingKind::Edit,
        cursor,
    });
    send(
        outgoing,
        ClientMessage::Edit {
            request_id,
            document_id,
            base_version,
            edit,
        },
        state,
    );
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
    println!("commands:");
    println!("  e <path>                 open document");
    println!("  a [line|0|.] <text>      append after a line (0 = start, . = current)");
    println!("  i [line|.] <text>        insert before a line (. = current)");
    println!("  c [address] <text>       replace lines (omitted address = current)");
    println!("  d [address]              delete lines (omitted address = current)");
    println!("  p [address]              print all lines, or the given address");
    println!("  w                        save document");
    println!("  q                        quit");
    println!("  h                        show help");
    println!("addresses: . = current line, N = line N, N,M = inclusive range, % = whole document");
    println!("cursor starts on the last line at column 1; a/i move to the inserted line");
    println!("use '.' before text starting with a digit");
}

#[cfg(test)]
mod tests {
    use super::{
        append_line_edit, change_line_edit, clamp_cursor, deletion_range, display_line,
        handle_input, insert_line_edit, parse_line_number, parse_line_selector, parse_line_text,
        ClientState, Cursor, LineSelector,
    };
    use csed::document::Edit;
    use csed::protocol::{ClientMessage, ServerMessage};
    use tokio::sync::mpsc;

    fn take_edit(state: &mut ClientState, command: &str) -> (u64, Edit) {
        let (outgoing, mut incoming) = mpsc::unbounded_channel();
        assert!(handle_input(command, state, &outgoing));
        let message = incoming.try_recv().expect("expected an edit message");
        let request_id = message.request_id();
        match message {
            ClientMessage::Edit { edit, .. } => (request_id, edit),
            _ => panic!("expected an edit message"),
        }
    }

    #[test]
    fn parses_line_selectors() {
        assert_eq!(parse_line_selector("").unwrap(), LineSelector::Current);
        assert_eq!(parse_line_selector(".").unwrap(), LineSelector::Current);
        assert_eq!(parse_line_selector("%").unwrap(), LineSelector::All);
        assert_eq!(parse_line_selector("3").unwrap(), LineSelector::One(3));
        assert_eq!(
            parse_line_selector("2,4").unwrap(),
            LineSelector::Range(2, 4)
        );
        assert!(parse_line_selector("1,2,3").is_err());
        assert!(parse_line_selector("x").is_err());
    }

    #[test]
    fn parses_optional_addresses_without_eating_text() {
        assert_eq!(
            parse_line_text(". hello world").unwrap(),
            (".", "hello world")
        );
        assert_eq!(
            parse_line_text("4,6 new text").unwrap(),
            ("4,6", "new text")
        );
        assert_eq!(
            parse_line_text("hello world").unwrap(),
            (".", "hello world")
        );
        assert_eq!(parse_line_text(". 123").unwrap(), (".", "123"));
        assert!(parse_line_text("123").is_err());
    }

    #[test]
    fn current_line_and_whole_document_selectors_are_supported() {
        let content = "one\ntwo\nthree\n";
        assert_eq!(
            deletion_range(content, LineSelector::Current, 2).unwrap(),
            (4, 8)
        );
        assert_eq!(
            deletion_range(content, LineSelector::All, 2).unwrap(),
            (0, content.len())
        );
        assert_eq!(parse_line_number(".", 2).unwrap(), 2);
        assert_eq!(parse_line_number("4", 2).unwrap(), 4);
        assert!(parse_line_number("%", 2).is_err());
    }

    #[test]
    fn cursor_is_reset_and_clamped_to_document() {
        let mut cursor = Cursor {
            line: 8,
            column: 20,
        };
        clamp_cursor("one\ntwo\n", &mut cursor);
        assert_eq!(cursor, Cursor { line: 2, column: 4 });
        clamp_cursor("", &mut cursor);
        assert_eq!(cursor, Cursor::default());
    }

    #[test]
    fn cursor_moves_to_last_line_and_inserted_lines() {
        let mut state = ClientState::default();
        let (outgoing, mut incoming) = mpsc::unbounded_channel();
        assert!(handle_input("e document.txt", &mut state, &outgoing));
        let request_id = incoming.try_recv().unwrap().request_id();
        state.handle_server_message(ServerMessage::Opened {
            request_id,
            document_id: 1,
            version: 0,
            content: "one\ntwo\nthree\n".to_owned(),
        });
        assert_eq!(state.cursor, Cursor { line: 3, column: 1 });

        let (request_id, edit) = take_edit(&mut state, "a new");
        assert_eq!(state.cursor.line, 3);
        state.handle_server_message(ServerMessage::Changed {
            request_id,
            document_id: 1,
            version: 1,
            edit,
        });
        assert_eq!(state.cursor, Cursor { line: 4, column: 1 });
        assert_eq!(state.content, "one\ntwo\nthree\nnew");

        let (request_id, edit) = take_edit(&mut state, "i 2 inserted");
        assert_eq!(state.cursor.line, 4);
        state.handle_server_message(ServerMessage::Changed {
            request_id,
            document_id: 1,
            version: 2,
            edit,
        });
        assert_eq!(state.cursor, Cursor { line: 2, column: 1 });
        assert_eq!(state.content, "one\ninserted\ntwo\nthree\nnew");
    }

    #[test]
    fn strips_line_endings_for_display() {
        assert_eq!(display_line("abc\n"), "abc");
        assert_eq!(display_line("abc\r\n"), "abc");
        assert_eq!(display_line("abc"), "abc");
    }

    #[test]
    fn builds_line_insertions_and_replacements() {
        let content = "one\ntwo\n";
        assert_eq!(
            append_line_edit(content, 1, "new").unwrap(),
            Edit::Insert {
                offset: 4,
                text: "new\n".to_owned(),
            }
        );
        assert_eq!(
            insert_line_edit(content, 2, "new").unwrap(),
            Edit::Insert {
                offset: 4,
                text: "new\n".to_owned(),
            }
        );
        assert_eq!(
            change_line_edit(content, LineSelector::Range(1, 2), "new", 1).unwrap(),
            Edit::Replace {
                start: 0,
                end: 8,
                text: "new\n".to_owned(),
            }
        );
    }

    #[test]
    fn line_edits_handle_unterminated_and_empty_documents() {
        let content = "one\ntwo";
        assert_eq!(
            append_line_edit(content, 2, "three").unwrap(),
            Edit::Insert {
                offset: 7,
                text: "\nthree".to_owned(),
            }
        );
        assert_eq!(
            change_line_edit(content, LineSelector::One(2), "new", 1).unwrap(),
            Edit::Replace {
                start: 4,
                end: 7,
                text: "new".to_owned(),
            }
        );
        assert_eq!(
            append_line_edit("", 0, "first").unwrap(),
            Edit::Insert {
                offset: 0,
                text: "first".to_owned(),
            }
        );
        assert_eq!(
            insert_line_edit("", 1, "first").unwrap(),
            Edit::Insert {
                offset: 0,
                text: "first".to_owned(),
            }
        );
    }

    #[test]
    fn line_edits_preserve_crlf() {
        assert_eq!(
            append_line_edit("one\r\ntwo\r\n", 1, "new").unwrap(),
            Edit::Insert {
                offset: 5,
                text: "new\r\n".to_owned(),
            }
        );
    }
}
