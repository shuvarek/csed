use ropey::Rope;
use serde::{Deserialize, Serialize};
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
        }
        self.version += 1;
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
                text: "b".to_owned(),
            })
            .unwrap();
        assert_eq!(document.text(), "abc");
        assert_eq!(document.version(), 1);

        document.apply(&Edit::Delete { start: 1, end: 2 }).unwrap();
        assert_eq!(document.text(), "ac");
        assert_eq!(document.version(), 2);
    }

    #[test]
    fn edits_unicode_at_byte_offsets() {
        let mut document = Document::new(PathBuf::from("test.txt"), "AżB");
        document
            .apply(&Edit::Insert {
                offset: 3,
                text: "X".to_owned(),
            })
            .unwrap();
        assert_eq!(document.text(), "AżXB");

        document.apply(&Edit::Delete { start: 1, end: 3 }).unwrap();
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
                text: "X".to_owned(),
            })
            .unwrap();
        assert_eq!(document.text(), "AXB");
        assert_eq!(document.version(), 1);

        let error = document
            .apply(&Edit::Replace {
                start: 2,
                end: 1,
                text: "Y".to_owned(),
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
                text: "X".to_owned(),
            })
            .unwrap_err();
        assert!(error.contains("UTF-8"));
        assert_eq!(document.text(), "AżB");
    }
}
