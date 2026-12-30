//! Which suggestions fit what was typed, and in which order.

use lsp_types::{CompletionItem, CompletionTextEdit};

use crate::text::Encoding;

/// More than anyone scrolls through.
const MOST: usize = 100;

/// The line of the caret, up to the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Typed {
    pub before: String,
    pub encoding: Encoding,
}

impl Typed {
    /// Where the word being typed starts.
    pub fn word_start(&self) -> usize {
        let word = self.before.chars().rev().take_while(|char| is_word(*char));
        self.before.len() - word.map(char::len_utf8).sum::<usize>()
    }

    /// Where `name` starts if it was typed up to the caret. It may hold more than one word, as
    /// `aria-label` and `#private` do.
    fn name_start(&self, name: &str) -> usize {
        let word = self.word_start();
        let before = &self.before[..word];
        let mut parts = name
            .char_indices()
            .rev()
            .filter(|(_, char)| !is_word(*char));
        let part = parts.find_map(|(ix, char)| {
            let part = &name[..ix + char.len_utf8()];
            before.ends_with(part).then_some(part.len())
        });
        word - part.unwrap_or_default()
    }

    /// Whether `self` only goes on, or back, in the word where `other` was typed.
    pub fn continues(&self, other: &Self) -> bool {
        let start = self.word_start();
        start == other.word_start() && self.before[..start] == other.before[..start]
    }

    /// Where the text that `item` replaces starts.
    pub fn start(&self, item: &CompletionItem) -> usize {
        let range = match &item.text_edit {
            Some(CompletionTextEdit::Edit(edit)) => edit.range,
            Some(CompletionTextEdit::InsertAndReplace(edit)) => edit.insert,
            None => return self.name_start(inserted(item)),
        };
        let column = range.start.character;
        let mut width = 0;
        for (ix, char) in self.before.char_indices() {
            if width >= column {
                return ix;
            }
            width += match self.encoding {
                Encoding::Utf8 => char.len_utf8(),
                Encoding::Utf16 => char.len_utf16(),
            } as u32;
        }
        self.before.len()
    }
}

/// Whether `char` can be part of a name.
pub fn is_word(char: char) -> bool {
    char.is_alphanumeric() || char == '_' || char == '$'
}

/// The text `item` puts in the file.
pub fn inserted(item: &CompletionItem) -> &str {
    match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => &edit.new_text,
        Some(CompletionTextEdit::InsertAndReplace(edit)) => &edit.new_text,
        None => item.insert_text.as_ref().unwrap_or(&item.label),
    }
}

/// The best of `items` for what was typed, best first.
pub fn rank(items: &[CompletionItem], typed: &Typed) -> Vec<CompletionItem> {
    let mut fitting: Vec<_> = items
        .iter()
        .filter_map(|item| {
            let query = &typed.before[typed.start(item)..];
            let name = item.filter_text.as_ref().unwrap_or(&item.label);
            let fit = fit(query, name)?;
            let order = item.sort_text.as_ref().unwrap_or(&item.label);
            Some((fit, order, &item.label, item))
        })
        .collect();
    fitting.sort_by(|a, b| (a.0, a.1, a.2).cmp(&(b.0, b.1, b.2)));
    if let [(.., item)] = fitting[..]
        && inserted(item) == &typed.before[typed.start(item)..]
        && !brings_import(item)
    {
        // It is written already, and a menu would only take the next Enter.
        return Vec::new();
    }
    let best = fitting.into_iter().take(MOST);
    best.map(|(.., item)| item.clone()).collect()
}

/// Whether choosing `item` also adds an import, now or once the server is asked about it.
fn brings_import(item: &CompletionItem) -> bool {
    let details = item.label_details.as_ref();
    item.additional_text_edits.is_some()
        || details.is_some_and(|details| details.description.is_some())
}

/// How well `name` answers `query`; less is better. `None` when a letter is missing.
fn fit(query: &str, name: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(0);
    }
    let lower = |text: &str| {
        text.chars()
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let (small_query, small_name) = (lower(query), lower(name));
    if small_name.starts_with(&small_query) {
        return Some(1);
    }
    // What starts elsewhere has to start with the first letter typed at least at a word.
    if follows_words(&small_query, name) {
        return Some(2);
    }
    small_name.contains(&small_query).then_some(3)
}

/// Whether `query` spells the starts of words of `name`, as `gsp` does for `getServerProps`.
fn follows_words(query: &str, name: &str) -> bool {
    let chars: Vec<char> = name.chars().collect();
    let starts = |ix: usize| {
        let char = chars[ix];
        let before = ix.checked_sub(1).map(|ix| chars[ix]);
        is_word(char)
            && char != '_'
            && before.is_none_or(|before| {
                !before.is_alphanumeric()
                    || (char.is_uppercase() && !before.is_uppercase())
                    || (char.is_numeric() && !before.is_numeric())
            })
    };
    // From each word on, either the next letter of the same word or the start of a later one.
    fn walk(
        query: &[char],
        chars: &[char],
        from: usize,
        in_word: bool,
        starts: &dyn Fn(usize) -> bool,
    ) -> bool {
        let Some((first, rest)) = query.split_first() else {
            return true;
        };
        let same = |ix: usize| chars[ix].to_lowercase().eq(first.to_lowercase());
        (in_word && from < chars.len() && same(from) && walk(rest, chars, from + 1, true, starts))
            || (from..chars.len())
                .any(|ix| starts(ix) && same(ix) && walk(rest, chars, ix + 1, true, starts))
    }
    let query: Vec<char> = query.chars().collect();
    // A long query spells a name in too many ways to try them all.
    query.len() <= 12 && walk(&query, &chars, 0, false, &starts)
}

#[cfg(test)]
mod tests {
    use lsp_types::{Position, Range, TextEdit};

    use super::*;

    fn typed(before: &str) -> Typed {
        Typed {
            before: before.into(),
            encoding: Encoding::Utf16,
        }
    }

    fn item(label: &str, sort: &str) -> CompletionItem {
        CompletionItem {
            label: label.into(),
            sort_text: Some(sort.into()),
            ..Default::default()
        }
    }

    fn labels(items: &[CompletionItem], before: &str) -> Vec<String> {
        let ranked = rank(items, &typed(before));
        ranked.into_iter().map(|item| item.label).collect()
    }

    #[test]
    fn puts_the_closest_names_first() {
        let items = [
            item("getServerProps", "1"),
            item("target", "1"),
            item("get", "2"),
            item("GET_ALL", "1"),
            item("gatos", "1"),
            item("forget", "1"),
        ];
        assert_eq!(
            labels(&items, "x.get"),
            ["getServerProps", "get", "GET_ALL", "forget", "target"]
        );
        assert_eq!(labels(&items, "x.gsp"), ["getServerProps"]);
        assert_eq!(labels(&items, "x.ga"), ["gatos", "GET_ALL"]);
        assert_eq!(labels(&items, "x.xyz"), Vec::<String>::new());
        assert_eq!(labels(&items, "x.").len(), 6);
    }

    #[test]
    fn the_order_of_the_server_breaks_ties() {
        let items = [
            item("consoleB", "15"),
            item("consoleA", "16"),
            item("consoleC", "11"),
        ];
        assert_eq!(labels(&items, "con"), ["consoleC", "consoleB", "consoleA"]);
    }

    #[test]
    fn a_finished_word_shows_no_menu() {
        let items = [item("total", "1"), item("totalGeral", "1")];
        assert_eq!(labels(&items, "total"), ["total", "totalGeral"]);
        assert_eq!(labels(&items[..1], "total"), Vec::<String>::new());
        let mut import = item("total", "1");
        import.additional_text_edits = Some(Vec::new());
        assert_eq!(labels(&[import], "total"), ["total"]);
    }

    #[test]
    fn matches_what_an_item_replaces_and_not_just_the_word() {
        // `?.nome` replaces the dot too, and its columns come after a wide character.
        let mut optional = item("nome", "1");
        optional.filter_text = Some(".nome".into());
        let range = Range::new(Position::new(3, 4), Position::new(3, 7));
        let edit = TextEdit::new(range, "?.nome".into());
        optional.text_edit = Some(CompletionTextEdit::Edit(edit));
        let typed = typed("🎉ab.no");
        assert_eq!(typed.start(&optional), "🎉ab".len());
        assert_eq!(rank(&[optional], &typed).len(), 1);
        assert_eq!(typed.word_start(), "🎉ab.".len());
    }

    #[test]
    fn knows_when_typing_goes_on_in_the_same_word() {
        assert!(typed("a.con").continues(&typed("a.co")));
        assert!(typed("a.").continues(&typed("a.co")));
        assert!(!typed("b.con").continues(&typed("a.co")));
        assert!(!typed("a.co.n").continues(&typed("a.co")));
    }

    #[test]
    fn a_name_of_many_words_is_not_written_twice() {
        let start = |before: &str, name: &str| {
            let typed = Typed {
                before: before.into(),
                encoding: Encoding::Utf16,
            };
            let item = CompletionItem {
                label: name.into(),
                ..Default::default()
            };
            typed.start(&item)
        };
        assert_eq!(start("<div aria-lab", "aria-label"), "<div ".len());
        assert_eq!(start("this.#fo", "#fome"), "this.".len());
        assert_eq!(start("a - lab", "aria-label"), "a - ".len());
    }
}
