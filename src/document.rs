use ropey::Rope;
use serde::{Deserialize, Serialize};
use std::ops::Range;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "data", rename_all = "snake_case")]
pub enum Edit {
    Insert {
        offset: usize,
        text: String,
    },
    Delete {
        start: usize,
        end: usize,
    },
    Replace {
        start: usize,
        end: usize,
        text: String,
    },
    /// Insert at a zero-based line position: 0 is before the first line,
    /// and len_lines is the end of the document.
    InsertLine {
        at: usize,
        text: String,
    },
    DeleteLine {
        line: usize,
    },
    ReplaceLine {
        line: usize,
        text: String,
    },
}

#[derive(Debug)]
pub struct Document {
    path: PathBuf,
    rope: Rope,
    version: u64,
}

impl Document {
    pub fn new(path: PathBuf, text: &str) -> Self {
        Self {
            path,
            rope: Rope::from_str(text),
            version: 0,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn apply(&mut self, edit: &Edit) -> Result<(), String> {
        match edit {
            Edit::Insert { offset, text } => {
                let char_offset = byte_to_char(&self.rope, *offset)?;
                self.rope.insert(char_offset, text);
            }
            Edit::Delete { start, end } => {
                if start > end {
                    return Err(format!("invalid deletion range: {start}..{end}"));
                }
                let char_start = byte_to_char(&self.rope, *start)?;
                let char_end = byte_to_char(&self.rope, *end)?;
                self.rope.remove(char_start..char_end);
            }
            Edit::Replace { start, end, text } => {
                if start > end {
                    return Err(format!("invalid replacement range: {start}..{end}"));
                }
                let char_start = byte_to_char(&self.rope, *start)?;
                let char_end = byte_to_char(&self.rope, *end)?;
                self.rope.remove(char_start..char_end);
                self.rope.insert(char_start, text);
            }
            Edit::InsertLine { at, text } => self.insert_line(*at, text)?,
            Edit::DeleteLine { line } => self.delete_line(*line)?,
            Edit::ReplaceLine { line, text } => self.replace_line(*line, text)?,
        }
        self.version += 1;
        Ok(())
    }

    // Do not count Ropey's trailing empty line as another logical line.
    fn line_count(&self) -> usize {
        let chars = self.rope.len_chars();
        if chars == 0 {
            return 0;
        }
        let lines = self.rope.len_lines();
        if self.rope.char(chars - 1) == '\n' {
            lines - 1
        } else {
            lines
        }
    }

    fn line_char_range(&self, line: usize) -> Result<Range<usize>, String> {
        let count = self.line_count();
        if line >= count {
            return Err(format!(
                "line {line} out of range (document has {count} lines)"
            ));
        }
        let start = self.rope.line_to_char(line);
        let end = if line + 1 < self.rope.len_lines() {
            self.rope.line_to_char(line + 1)
        } else {
            self.rope.len_chars()
        };
        Ok(start..end)
    }

    fn validate_line_text(text: &str) -> Result<(), String> {
        if text.contains('\n') || text.contains('\r') {
            return Err("line text must not contain newline characters".to_owned());
        }
        Ok(())
    }

    fn line_ending_for_insert(&self, at: usize) -> &'static str {
        let count = self.line_count();
        let candidate = if at < count {
            at
        } else {
            count.saturating_sub(1)
        };

        if candidate < self.rope.len_lines() {
            let line = self.rope.line(candidate).to_string();
            if line.ends_with("\r\n") {
                return "\r\n";
            }
            if line.ends_with('\n') {
                return "\n";
            }
        }

        for index in 0..self.rope.len_lines() {
            let line = self.rope.line(index).to_string();
            if line.ends_with("\r\n") {
                return "\r\n";
            }
            if line.ends_with('\n') {
                return "\n";
            }
        }

        "\n"
    }

    fn insert_line(&mut self, at: usize, text: &str) -> Result<(), String> {
        Self::validate_line_text(text)?;
        let count = self.line_count();
        if at > count {
            return Err(format!(
                "line insertion position {at} out of range (0..={count})"
            ));
        }

        let char_offset = if at < count {
            self.rope.line_to_char(at)
        } else {
            self.rope.len_chars()
        };
        let ending = self.line_ending_for_insert(at);
        let char_count = self.rope.len_chars();
        let ends_with_newline = char_count > 0 && self.rope.char(char_count - 1) == '\n';

        let inserted = if at < count {
            format!("{text}{ending}")
        } else if char_count == 0 {
            if text.is_empty() {
                ending.to_owned()
            } else {
                text.to_owned()
            }
        } else if ends_with_newline {
            format!("{text}{ending}")
        } else if text.is_empty() {
            format!("{ending}{ending}")
        } else {
            format!("{ending}{text}")
        };

        self.rope.insert(char_offset, &inserted);
        Ok(())
    }

    fn delete_line(&mut self, line: usize) -> Result<(), String> {
        let range = self.line_char_range(line)?;
        let line_count = self.line_count();
        let char_count = self.rope.len_chars();

        // If the final line has no terminator, remove its preceding separator
        // too. This preserves the document's lack of a final newline.
        let mut start = range.start;
        if line + 1 == line_count
            && range.end == char_count
            && char_count > 0
            && self.rope.char(char_count - 1) != '\n'
            && line > 0
        {
            start -= 1; // preceding LF
            if start > 0 && self.rope.char(start - 1) == '\r' {
                start -= 1; // preceding CR in CRLF
            }
        }

        self.rope.remove(start..range.end);
        Ok(())
    }

    fn replace_line(&mut self, line: usize, text: &str) -> Result<(), String> {
        Self::validate_line_text(text)?;
        let range = self.line_char_range(line)?;
        let old_line = self.rope.slice(range.clone()).to_string();
        let ending = if old_line.ends_with("\r\n") {
            "\r\n"
        } else if old_line.ends_with('\n') {
            "\n"
        } else {
            ""
        };
        let replacement = format!("{text}{ending}");
        self.rope.remove(range.clone());
        self.rope.insert(range.start, &replacement);
        Ok(())
    }
}

fn byte_to_char(rope: &Rope, offset: usize) -> Result<usize, String> {
    let char_offset = rope
        .try_byte_to_char(offset)
        .map_err(|error| format!("invalid UTF-8 offset {offset}: {error}"))?;
    if rope.char_to_byte(char_offset) != offset {
        return Err(format!("offset {offset} splits a UTF-8 character"));
    }
    Ok(char_offset)
}

pub fn line_byte_ranges(text: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.len();
        ranges.push((start, end));
        start = end;
    }
    ranges
}

pub fn line_byte_range(text: &str, start: usize, end: usize) -> Result<(usize, usize), String> {
    if start == 0 || end < start {
        return Err(format!("invalid line range {start},{end}"));
    }
    let ranges = line_byte_ranges(text);
    let Some((range_start, _)) = ranges.get(start - 1) else {
        return Err(format!("line {start} out of range"));
    };
    let Some((_, range_end)) = ranges.get(end - 1) else {
        return Err(format!("line {end} out of range"));
    };
    Ok((*range_start, *range_end))
}

#[cfg(test)]
mod tests {
    use super::{line_byte_range, line_byte_ranges, Document, Edit};
    use std::path::PathBuf;

    #[test]
    fn inserts_and_deletes_text() {
        let mut document = Document::new(PathBuf::from("test.txt"), "ac");
        document
            .apply(&Edit::Insert {
                offset: 1,
                text: "b".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "abc");
        assert_eq!(document.version(), 1);
        document
            .apply(&Edit::Delete { start: 1, end: 2 })
            .unwrap();
        assert_eq!(document.text(), "ac");
        assert_eq!(document.version(), 2);
    }

    #[test]
    fn edits_unicode_at_byte_offsets() {
        let mut document = Document::new(PathBuf::from("test.txt"), "AżB");
        document
            .apply(&Edit::Insert {
                offset: 3,
                text: "X".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "AżXB");
        document
            .apply(&Edit::Delete { start: 1, end: 3 })
            .unwrap();
        assert_eq!(document.text(), "AXB");
    }

    #[test]
    fn line_ranges_include_unicode_and_line_endings() {
        let text = "Aż\nB\nC";
        assert_eq!(line_byte_ranges(text), vec![(0, 4), (4, 6), (6, 7)]);
        assert_eq!(line_byte_range(text, 2, 3).unwrap(), (4, 7));
    }

    #[test]
    fn line_range_rejects_invalid_bounds() {
        let text = "a\nb\n";
        assert!(line_byte_range(text, 0, 1).is_err());
        assert!(line_byte_range(text, 2, 1).is_err());
        assert!(line_byte_range(text, 1, 3).is_err());
        assert_eq!(line_byte_range(text, 1, 2).unwrap(), (0, 4));
    }

    #[test]
    fn empty_text_has_no_lines() {
        assert!(line_byte_ranges("").is_empty());
        assert!(line_byte_range("", 1, 1).is_err());
    }

    #[test]
    fn replaces_text_at_byte_offsets() {
        let mut document = Document::new(PathBuf::from("test.txt"), "AżB");
        document
            .apply(&Edit::Replace {
                start: 1,
                end: 3,
                text: "X".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "AXB");
        assert_eq!(document.version(), 1);
        let error = document
            .apply(&Edit::Replace {
                start: 2,
                end: 1,
                text: "Y".into(),
            })
            .unwrap_err();
        assert!(error.contains("replacement range"));
        assert_eq!(document.text(), "AXB");
        assert_eq!(document.version(), 1);
    }

    #[test]
    fn rejects_split_unicode_characters() {
        let mut document = Document::new(PathBuf::from("test.txt"), "AżB");
        let error = document
            .apply(&Edit::Delete { start: 1, end: 2 })
            .unwrap_err();
        assert!(error.contains("UTF-8"));
        assert_eq!(document.text(), "AżB");
        assert_eq!(document.version(), 0);
        let error = document
            .apply(&Edit::Insert {
                offset: 2,
                text: "X".into(),
            })
            .unwrap_err();
        assert!(error.contains("UTF-8"));
        assert_eq!(document.text(), "AżB");
    }

    #[test]
    fn inserts_lines_at_beginning_middle_and_end_without_forcing_final_newline() {
        let mut document = Document::new(PathBuf::from("test.txt"), "one\ntwo");
        document
            .apply(&Edit::InsertLine {
                at: 0,
                text: "zero".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "zero\none\ntwo");
        document
            .apply(&Edit::InsertLine {
                at: 1,
                text: "between".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "zero\nbetween\none\ntwo");
        document
            .apply(&Edit::InsertLine {
                at: 4,
                text: "last".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "zero\nbetween\none\ntwo\nlast");
        assert_eq!(document.version(), 3);
    }

    #[test]
    fn inserts_empty_lines_in_empty_and_unterminated_documents() {
        let mut empty = Document::new(PathBuf::from("test.txt"), "");
        empty
            .apply(&Edit::InsertLine {
                at: 0,
                text: "".into(),
            })
            .unwrap();
        assert_eq!(empty.text(), "\n");
        assert_eq!(empty.line_count(), 1);

        let mut document = Document::new(PathBuf::from("test.txt"), "one\ntwo");
        document
            .apply(&Edit::InsertLine {
                at: 2,
                text: "".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "one\ntwo\n\n");
        assert_eq!(document.line_count(), 3);
    }

    #[test]
    fn replaces_and_deletes_lines() {
        let mut document =
            Document::new(PathBuf::from("test.txt"), "one\ntwo\nthree\n");
        document
            .apply(&Edit::ReplaceLine {
                line: 1,
                text: "TWO".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "one\nTWO\nthree\n");
        document
            .apply(&Edit::DeleteLine { line: 0 })
            .unwrap();
        assert_eq!(document.text(), "TWO\nthree\n");
        document
            .apply(&Edit::DeleteLine { line: 1 })
            .unwrap();
        assert_eq!(document.text(), "TWO\n");
        document
            .apply(&Edit::DeleteLine { line: 0 })
            .unwrap();
        assert_eq!(document.text(), "");
    }

    #[test]
    fn deleting_unterminated_final_line_preserves_no_final_newline() {
        let mut document = Document::new(PathBuf::from("test.txt"), "one\ntwo");
        document
            .apply(&Edit::DeleteLine { line: 1 })
            .unwrap();
        assert_eq!(document.text(), "one");

        let mut crlf = Document::new(PathBuf::from("test.txt"), "one\r\ntwo");
        crlf.apply(&Edit::DeleteLine { line: 1 }).unwrap();
        assert_eq!(crlf.text(), "one");
    }

    #[test]
    fn line_edits_work_with_unicode_and_crlf() {
        let mut document = Document::new(
            PathBuf::from("test.txt"),
            "pierwsza\r\nżółta\r\nostatnia",
        );
        document
            .apply(&Edit::ReplaceLine {
                line: 1,
                text: "zielona".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "pierwsza\r\nzielona\r\nostatnia");
        document
            .apply(&Edit::InsertLine {
                at: 2,
                text: "nowa".into(),
            })
            .unwrap();
        assert_eq!(
            document.text(),
            "pierwsza\r\nzielona\r\nnowa\r\nostatnia"
        );
    }

    #[test]
    fn inserts_and_deletes_lines_in_empty_document() {
        let mut document = Document::new(PathBuf::from("test.txt"), "");
        document
            .apply(&Edit::InsertLine {
                at: 0,
                text: "first".into(),
            })
            .unwrap();
        assert_eq!(document.text(), "first");
        document
            .apply(&Edit::DeleteLine { line: 0 })
            .unwrap();
        assert_eq!(document.text(), "");
    }

    #[test]
    fn rejects_invalid_line_edits_without_changing_document() {
        let mut document = Document::new(PathBuf::from("test.txt"), "one\ntwo");
        let error = document
            .apply(&Edit::InsertLine {
                at: 3,
                text: "three".into(),
            })
            .unwrap_err();
        assert!(error.contains("insertion position"));
        assert_eq!(document.text(), "one\ntwo");
        assert_eq!(document.version(), 0);
        let error = document
            .apply(&Edit::DeleteLine { line: 2 })
            .unwrap_err();
        assert!(error.contains("out of range"));
        assert_eq!(document.text(), "one\ntwo");
        assert_eq!(document.version(), 0);
        let error = document
            .apply(&Edit::ReplaceLine {
                line: 0,
                text: "bad\nline".into(),
            })
            .unwrap_err();
        assert!(error.contains("newline"));
        assert_eq!(document.text(), "one\ntwo");
        assert_eq!(document.version(), 0);
    }
}
