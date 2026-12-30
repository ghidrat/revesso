//! Places in a text, as the protocol counts them.

use lsp_types::{Position, Range, TextDocumentContentChangeEvent};

/// What a column counts. The protocol's default is UTF-16 code units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
}

impl Encoding {
    fn width(self, text: &str) -> u32 {
        let width = match self {
            Self::Utf8 => text.len(),
            Self::Utf16 => text.encode_utf16().count(),
        };
        width as u32
    }

    /// The position right after `text`.
    fn end(self, text: &str) -> Position {
        let line = text.bytes().filter(|byte| *byte == b'\n').count();
        let start = text.rfind('\n').map_or(0, |ix| ix + 1);
        Position::new(line as u32, self.width(&text[start..]))
    }
}

/// The text the way servers count its lines. They also end a line at a lone carriage return,
/// which the editor does not, so it goes as a space: the same width, and no line of its own.
pub fn for_server(text: String) -> String {
    if !text.contains('\r') {
        return text;
    }
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(char) = chars.next() {
        let lone = char == '\r' && chars.peek() != Some(&'\n');
        plain.push(if lone { ' ' } else { char });
    }
    plain
}

/// The one edit that turns `old` into `new`. `None` when they are equal.
pub fn change(old: &str, new: &str, encoding: Encoding) -> Option<TextDocumentContentChangeEvent> {
    if old == new {
        return None;
    }
    let same = |(a, b): &(u8, u8)| a == b;
    let mut start = old.bytes().zip(new.bytes()).take_while(same).count();
    // Neither inside a character nor between the halves of a line break.
    while !old.is_char_boundary(start)
        || !new.is_char_boundary(start)
        || (start > 0 && old.as_bytes()[start - 1] == b'\r')
    {
        start -= 1;
    }
    let longest = old.len().min(new.len()) - start;
    let tail = old.bytes().rev().zip(new.bytes().rev()).take(longest);
    let mut end = tail.take_while(same).count();
    while !old.is_char_boundary(old.len() - end)
        || !new.is_char_boundary(new.len() - end)
        || (end > 0 && old.as_bytes()[old.len() - end] == b'\n')
    {
        end -= 1;
    }
    let from = encoding.end(&old[..start]);
    let removed = encoding.end(&old[start..old.len() - end]);
    let to = match removed.line {
        0 => Position::new(from.line, from.character + removed.character),
        lines => Position::new(from.line + lines, removed.character),
    };
    Some(TextDocumentContentChangeEvent {
        range: Some(Range::new(from, to)),
        range_length: None,
        text: new[start..new.len() - end].into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies a change the way a server would.
    fn apply(old: &str, change: &TextDocumentContentChangeEvent, encoding: Encoding) -> String {
        let offset = |position: Position| {
            let line: usize = old
                .split_inclusive('\n')
                .take(position.line as usize)
                .map(str::len)
                .sum();
            let mut width = 0;
            for (ix, char) in old[line..].char_indices() {
                if width == position.character {
                    return line + ix;
                }
                width += encoding.width(char.encode_utf8(&mut [0; 4]));
            }
            assert_eq!(width, position.character, "a column inside a character");
            old.len()
        };
        let range = change.range.unwrap();
        let (start, end) = (offset(range.start), offset(range.end));
        format!("{}{}{}", &old[..start], change.text, &old[end..])
    }

    #[test]
    fn a_change_turns_one_text_into_the_other() {
        let texts = [
            "",
            "a",
            "aaa",
            "aaaa",
            "linha\noutra\n",
            "linha\r\noutra\r\n",
            "linha\nmais\noutra\n",
            "é 🎉 fim",
            "ê 🎊 fim",
            "é 🎉🎉 fim\n\n",
            "\n",
            "\r\n",
            "\n\n",
        ];
        for encoding in [Encoding::Utf8, Encoding::Utf16] {
            for old in texts {
                for new in texts {
                    let Some(change) = change(old, new, encoding) else {
                        assert_eq!(old, new);
                        continue;
                    };
                    assert_eq!(apply(old, &change, encoding), new, "{old:?} {new:?}");
                }
            }
        }
    }

    #[test]
    fn a_change_is_only_as_big_as_the_edit() {
        let old = "const a = 1;\nconst 🎉 = 2;\nfim\n";
        let new = "const a = 1;\nconst 🎉 = 25;\nfim\n";
        let change = change(old, new, Encoding::Utf16).unwrap();
        assert_eq!(change.text, "5");
        let at = Position::new(1, 12);
        assert_eq!(change.range, Some(Range::new(at, at)));
    }

    #[test]
    fn a_lone_carriage_return_is_no_line_for_the_server() {
        assert_eq!(for_server("a\rb\r\nc\r".into()), "a b\r\nc ");
    }
}
