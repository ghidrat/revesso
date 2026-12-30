//! Answers what an editor asks while the user types and points, with what a server knows.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use futures::channel::oneshot;
use gpui_kit::component::input::{
    CompletionProvider, DefinitionProvider, EditorState, HoverProvider, Rope, RopeExt,
    SignatureHelpProvider, highlight_characters,
};
use gpui_kit::*;
use language::{Encoding, Typed, is_word};
use lsp_types::{
    CompletionContext, CompletionItem, CompletionResponse, CompletionTextEdit,
    CompletionTriggerKind, GotoDefinitionResponse, Hover, LocationLink, Position, Range,
    SignatureHelp, SignatureHelpContext, TextEdit,
};

use crate::languages::{Jump, Languages, LanguagesEvent, from_server, to_server};

/// What the editor of one file asks with.
#[derive(Clone)]
pub struct Assist {
    languages: WeakEntity<Languages>,
    path: PathBuf,
    editor: WeakEntity<EditorState>,
    menu: Rc<RefCell<Menu>>,
}

/// Where the user is typing.
#[derive(Clone)]
struct Place {
    text: Rope,
    offset: usize,
    typed: Typed,
}

impl Place {
    fn new(text: &Rope, offset: usize, encoding: Encoding) -> Self {
        let row = text.offset_to_point(offset).row;
        let before = text.slice(text.line_start_offset(row)..offset).to_string();
        Self {
            text: text.clone(),
            offset,
            typed: Typed { before, encoding },
        }
    }

    fn word(&self) -> &str {
        &self.typed.before[self.typed.word_start()..]
    }

    /// Whether what was suggested at `other` is still about the word being typed. The edits of
    /// a suggestion count from the whole text, so nothing else may have changed.
    fn continues(&self, other: &Self) -> bool {
        let start = |place: &Self| place.offset - place.word().len();
        let (here, there) = (start(self), start(other));
        let left = |place: &Self| place.text.len() - place.offset;
        here == there
            && left(self) == left(other)
            && self.text.slice(..here) == other.text.slice(..there)
            && self.text.slice(self.offset..) == other.text.slice(other.offset..)
    }
}

/// Suggestions a server gave, and where it was asked.
#[derive(Clone)]
struct Suggested {
    at: Place,
    items: Arc<Vec<CompletionItem>>,
    /// The server left some out and wants to be asked again as the word grows.
    incomplete: bool,
}

struct Menu {
    suggested: Option<Suggested>,
    /// Where the question on its way was asked.
    asked: Option<Place>,
    _answer: Task<()>,
    /// Where the user is now, and how many times that changed.
    now: Option<Place>,
    turn: usize,
    /// The editor, with nothing to show yet. It hangs up when the user turns away.
    waiting: Option<oneshot::Sender<Vec<CompletionItem>>>,
}

impl Default for Menu {
    fn default() -> Self {
        Self {
            suggested: None,
            asked: None,
            _answer: Task::ready(()),
            now: None,
            turn: 0,
            waiting: None,
        }
    }
}

impl Assist {
    pub fn new(
        languages: WeakEntity<Languages>,
        path: PathBuf,
        editor: WeakEntity<EditorState>,
    ) -> Self {
        Self {
            languages,
            path,
            editor,
            menu: Rc::default(),
        }
    }

    /// Makes `editor` ask here.
    pub fn install(self, editor: &mut EditorState, cx: &mut Context<EditorState>) {
        let this = Rc::new(self);
        let lsp = editor.lsp_mut();
        lsp.completion_provider = Some(this.clone());
        lsp.hover_provider = Some(this.clone());
        lsp.definition_provider = Some(this.clone());
        lsp.signature_help_provider = Some(this.clone());
        lsp.completion_menu.max_width = px(440.);
        lsp.set_completion_highlighter(Rc::new(|query, item| {
            // The word may have started at the dot before it.
            highlight_characters(query.trim_start_matches(|char| !is_word(char)), item)
        }));
        lsp.show_document = Some(Rc::new(move |target, _, cx| {
            this.jump(&target.uri, target.selection, cx);
            true
        }));
        cx.notify();
    }

    fn jump(&self, uri: &lsp_types::Uri, selection: Option<Range>, cx: &mut App) {
        let Some(path) = language::to_path(uri) else {
            return;
        };
        let _ = self.languages.update(cx, |languages, cx| {
            if !language::is_near(&path, languages.folder()) {
                return;
            }
            cx.emit(LanguagesEvent::Jump(Jump {
                position: selection.unwrap_or_default().start,
                encoding: languages.encoding(&self.path),
                path,
            }));
        });
    }

    /// Asks for suggestions at `place`, and shows them wherever in the word the user is by then.
    /// Returns whether an answer will come.
    fn ask(&self, place: Place, context: CompletionContext, cx: &mut App) -> bool {
        let position = to_server(&place.text, place.offset, place.typed.encoding);
        let reply = self.languages.update(cx, |languages, _| {
            let session = languages.synced(&self.path, &place.text)?;
            session.suggestions(&self.path, position, context)
        });
        let Ok(Some(reply)) = reply else {
            return false;
        };
        let this = self.clone();
        let at = place.clone();
        let answer = cx.spawn(async move |cx| {
            let answer = cx.background_spawn(reply).await;
            let Some((suggested, now, turn)) = this.keep(at, answer) else {
                return;
            };
            // The rest of the word came while the server was thinking about its beginning.
            let grew = suggested.incomplete && now.offset != suggested.at.offset;
            let items = this.fitting(suggested, now.clone(), cx).await;
            if this.present(items, &now, turn, grew, cx) && grew {
                let context = CompletionContext {
                    trigger_kind: CompletionTriggerKind::TRIGGER_FOR_INCOMPLETE_COMPLETIONS,
                    trigger_character: None,
                };
                // The last step, because the new question takes the place of this one.
                cx.update(|cx| this.ask(now, context, cx));
            }
        });
        let mut menu = self.menu.borrow_mut();
        menu.asked = Some(place);
        menu._answer = answer;
        true
    }

    /// Remembers an answer, and returns it when it is about the word the user is in.
    fn keep(
        &self,
        at: Place,
        answer: Result<Option<CompletionResponse>, language::Error>,
    ) -> Option<(Suggested, Place, usize)> {
        let mut menu = self.menu.borrow_mut();
        menu.asked = None;
        let now = menu.now.clone().filter(|now| now.continues(&at));
        let (Ok(answer), Some(now)) = (answer, now) else {
            menu.waiting = None;
            return None;
        };
        let (items, incomplete) = match answer {
            Some(CompletionResponse::Array(items)) => (items, false),
            Some(CompletionResponse::List(list)) => (list.items, list.is_incomplete),
            None => (Vec::new(), false),
        };
        // Nothing after a space says nothing about the word that follows it.
        let incomplete = incomplete || (items.is_empty() && at.word().is_empty());
        let suggested = Suggested {
            at,
            items: Arc::new(items),
            incomplete,
        };
        menu.suggested = Some(suggested.clone());
        Some((suggested, now, menu.turn))
    }

    /// Shows `items` unless the user went on or turned away, which is what it returns. With
    /// `more` to come, showing nothing can wait.
    fn present(
        &self,
        items: Vec<CompletionItem>,
        now: &Place,
        turn: usize,
        more: bool,
        cx: &mut AsyncApp,
    ) -> bool {
        let mut menu = self.menu.borrow_mut();
        if menu.turn != turn {
            return false;
        }
        let nothing = more && items.is_empty();
        if let Some(waiting) = menu.waiting.take_if(|waiting| !waiting.is_canceled()) {
            if nothing {
                menu.waiting = Some(waiting);
                return true;
            }
            return waiting.send(items).is_ok();
        }
        drop(menu);
        // An older list is on screen, unless Escape closed it.
        let here = self.editor.update(cx, |editor, cx| {
            let here = editor.completion_menu_state().open
                && editor.cursor() == now.offset
                && *editor.text() == now.text;
            if here && !nothing {
                let start = now.offset - now.word().len();
                editor.present_completion_items(start, now.word(), items, cx);
            }
            here
        });
        here.unwrap_or_default()
    }

    /// The suggestions for the word at `now`, ready for the editor.
    async fn fitting(
        &self,
        suggested: Suggested,
        now: Place,
        cx: &mut AsyncApp,
    ) -> Vec<CompletionItem> {
        let (at, items) = (suggested.at, suggested.items);
        let place = now.clone();
        let (shown, ready) = cx
            .background_spawn(async move {
                let shown = language::rank(
                    &items,
                    &Typed {
                        before: place.typed.before.clone(),
                        encoding: at.typed.encoding,
                    },
                );
                let ready = shown.iter().enumerate();
                let ready: Vec<_> = ready
                    .map(|(ix, item)| prepare(item, ix, &at, &place))
                    .collect();
                (shown, ready)
            })
            .await;
        let _ = self
            .languages
            .update(cx, |languages, _| languages.show(&self.path, shown));
        ready
    }
}

/// `item`, asked for `at`, in the places of the text `now` and the way the editor counts them.
fn prepare(item: &CompletionItem, ix: usize, at: &Place, now: &Place) -> CompletionItem {
    let encoding = at.typed.encoding;
    // Only the word of the caret grew or shrank since.
    let since = |offset: usize| match offset < at.offset {
        true => offset,
        false => offset - at.offset + now.offset,
    };
    let position = |offset: usize| now.text.offset_to_position(offset);
    let start = now.offset - now.typed.before.len() + at.typed.start(item);
    let end = match &item.text_edit {
        Some(CompletionTextEdit::Edit(edit)) => {
            since(from_server(&at.text, edit.range.end, encoding)).max(now.offset)
        }
        _ => now.offset,
    };
    let edit = TextEdit::new(
        Range::new(position(start.min(now.offset)), position(end)),
        language::inserted(item).into(),
    );
    let extra = match &item.additional_text_edits {
        Some(edits) => edits
            .iter()
            .map(|edit| {
                let place = |place| position(since(from_server(&at.text, place, encoding)));
                let range = Range::new(place(edit.range.start), place(edit.range.end));
                TextEdit::new(range, edit.new_text.clone())
            })
            .collect(),
        // See `Languages::show`.
        None => vec![TextEdit::default(); ix + 1],
    };
    let details = item.label_details.clone().unwrap_or_default();
    CompletionItem {
        label: item.label.clone(),
        // Where it comes from tells more than its type when two have the same name.
        detail: details
            .description
            .or_else(|| item.detail.clone())
            .or(details.detail),
        documentation: item.documentation.clone(),
        deprecated: item.deprecated,
        insert_text_format: item.insert_text_format,
        insert_text_mode: item.insert_text_mode,
        text_edit: Some(CompletionTextEdit::Edit(edit)),
        additional_text_edits: Some(extra),
        ..Default::default()
    }
}

impl CompletionProvider for Assist {
    fn completions(
        &self,
        text: &Rope,
        offset: usize,
        trigger: CompletionContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<CompletionResponse>> {
        let nothing = || Task::ready(Ok(CompletionResponse::Array(Vec::new())));
        let by_hand = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        let state = self.languages.read_with(cx, |languages, _| {
            let session = languages.ready(&self.path)?;
            let place = Place::new(text, offset, session.encoding());
            let after = place.word().is_empty() && session.suggests_after(&place.typed.before);
            Some((place, after))
        });
        let Ok(Some((place, after_trigger))) = state else {
            return nothing();
        };
        let mut menu = self.menu.borrow_mut();
        menu.now = Some(place.clone());
        menu.turn += 1;
        menu.waiting = None;
        let number = place.word().starts_with(|char: char| char.is_ascii_digit());
        if number || (place.word().is_empty() && !after_trigger && !by_hand) {
            menu.asked = None;
            menu.suggested = None;
            menu._answer = Task::ready(());
            return nothing();
        }
        let known = menu
            .suggested
            .take_if(|suggested| !by_hand && place.continues(&suggested.at));
        menu.suggested = known.clone();
        let waits = (menu.asked.as_ref()).is_some_and(|asked| place.continues(asked));
        let (sender, receiver) = oneshot::channel();
        menu.waiting = Some(sender);
        drop(menu);
        let mut comes = waits;
        let incomplete = known.as_ref().is_some_and(|known| known.incomplete);
        if incomplete || (known.is_none() && !waits) {
            let kind = match (after_trigger, incomplete) {
                (true, _) => CompletionTriggerKind::TRIGGER_CHARACTER,
                (_, true) => CompletionTriggerKind::TRIGGER_FOR_INCOMPLETE_COMPLETIONS,
                _ => CompletionTriggerKind::INVOKED,
            };
            let last = place.typed.before.chars().last();
            let context = CompletionContext {
                trigger_kind: kind,
                trigger_character: last.filter(|_| after_trigger).map(String::from),
            };
            comes = self.ask(place.clone(), context, cx);
        }
        let this = self.clone();
        cx.spawn(async move |cx| {
            // What is known already shows at once, so the menu does not blink with every key.
            if let Some(known) = known {
                let items = this.fitting(known, place, cx).await;
                if !items.is_empty() || !comes {
                    return Ok(CompletionResponse::Array(items));
                }
            }
            let items = match comes {
                true => receiver.await.unwrap_or_default(),
                false => Vec::new(),
            };
            Ok(CompletionResponse::Array(items))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, cx: &mut App) -> bool {
        let mut chars = new_text.chars();
        match (chars.next(), chars.next()) {
            // Going back in a word keeps its suggestions.
            (None, _) => self.menu.borrow().suggested.is_some(),
            (Some(char), None) if is_word(char) => true,
            _ => (self.languages)
                .read_with(cx, |languages, _| {
                    let session = languages.ready(&self.path);
                    session.is_some_and(|session| session.suggests_after(new_text))
                })
                .unwrap_or(false),
        }
    }
}

impl HoverProvider for Assist {
    fn hover(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<Hover>>> {
        let reply = self.languages.update(cx, |languages, _| {
            // The editor waits before it asks, and the user may have typed meanwhile.
            if !languages.is_current(&self.path, text) {
                return None;
            }
            let session = languages.synced(&self.path, text)?;
            let encoding = session.encoding();
            let position = to_server(text, offset, encoding);
            Some((session.hover(&self.path, position)?, encoding))
        });
        let Ok(Some((reply, encoding))) = reply else {
            return Task::ready(Ok(None));
        };
        let text = text.clone();
        cx.background_spawn(async move {
            Ok(reply.await?.map(|mut hover| {
                hover.range = hover.range.map(|range| to_editor(&text, range, encoding));
                hover
            }))
        })
    }
}

impl DefinitionProvider for Assist {
    fn definitions(
        &self,
        text: &Rope,
        offset: usize,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Vec<LocationLink>>> {
        let reply = self.languages.update(cx, |languages, _| {
            let session = languages.synced(&self.path, text)?;
            let encoding = session.encoding();
            let position = to_server(text, offset, encoding);
            Some((session.definition(&self.path, position)?, encoding))
        });
        let Ok(Some((reply, encoding))) = reply else {
            return Task::ready(Ok(Vec::new()));
        };
        let text = text.clone();
        cx.background_spawn(async move {
            let mut links = match reply.await? {
                None => Vec::new(),
                Some(GotoDefinitionResponse::Link(links)) => links,
                Some(GotoDefinitionResponse::Scalar(location)) => vec![link(location)],
                Some(GotoDefinitionResponse::Array(locations)) => {
                    locations.into_iter().map(link).collect()
                }
            };
            // Only this end is in the text at hand. The other waits for its own.
            for link in &mut links {
                let origin = link.origin_selection_range;
                link.origin_selection_range = origin.map(|range| to_editor(&text, range, encoding));
            }
            Ok(links)
        })
    }
}

impl SignatureHelpProvider for Assist {
    fn signature_help(
        &self,
        text: &Rope,
        offset: usize,
        context: SignatureHelpContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Task<Result<Option<SignatureHelp>>> {
        let reply = self.languages.update(cx, |languages, _| {
            let session = languages.synced(&self.path, text)?;
            let position = to_server(text, offset, session.encoding());
            session.signature(&self.path, position, context)
        });
        let Ok(Some(reply)) = reply else {
            return Task::ready(Ok(None));
        };
        cx.background_spawn(async move { Ok(reply.await?) })
    }

    fn is_signature_help_trigger(&self, _: usize, new_text: &str, cx: &mut App) -> bool {
        self.languages
            .read_with(cx, |languages, _| {
                let session = languages.ready(&self.path);
                session.is_some_and(|session| session.signs_after(new_text))
            })
            .unwrap_or(false)
    }
}

fn link(location: lsp_types::Location) -> LocationLink {
    LocationLink {
        origin_selection_range: None,
        target_uri: location.uri,
        target_range: location.range,
        target_selection_range: location.range,
    }
}

fn to_editor(text: &Rope, range: Range, encoding: Encoding) -> Range {
    let place = |place: Position| text.offset_to_position(from_server(text, place, encoding));
    Range::new(place(range.start), place(range.end))
}

#[cfg(test)]
mod tests {
    use gpui_kit::component::input::Rope;
    use language::Encoding;
    use lsp_types::{CompletionItem, CompletionTextEdit, Position, Range, TextEdit};

    use super::{Place, prepare};

    fn place(text: &str, offset: usize) -> Place {
        Place::new(&Rope::from(text), offset, Encoding::Utf16)
    }

    #[test]
    fn an_old_suggestion_replaces_the_word_as_it_is_now() {
        // Asked after `co`, chosen after `con`, with an accent and an emoji before it.
        let at = place("import x\né🎉 co fim", "import x\né🎉 co".len());
        let now = place("import x\né🎉 con fim", "import x\né🎉 con".len());
        assert!(now.continues(&at));
        let range = Range::new(Position::new(1, 4), Position::new(1, 6));
        let import = Range::new(Position::new(0, 8), Position::new(0, 8));
        let item = CompletionItem {
            label: "console".into(),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                range,
                "console".into(),
            ))),
            additional_text_edits: Some(vec![TextEdit::new(import, "y".into())]),
            ..Default::default()
        };
        let ready = prepare(&item, 3, &at, &now);
        // The editor counts characters, so the emoji is one column and not two.
        let expected = Range::new(Position::new(1, 3), Position::new(1, 6));
        let edit = TextEdit::new(expected, "console".into());
        assert_eq!(ready.text_edit, Some(CompletionTextEdit::Edit(edit)));
        assert_eq!(ready.additional_text_edits.unwrap()[0].range, import);
    }

    #[test]
    fn a_suggestion_without_a_range_replaces_the_word() {
        let at = place("a.no", 4);
        let item = CompletionItem {
            label: "nome".into(),
            ..Default::default()
        };
        let ready = prepare(&item, 1, &at, &at);
        let range = Range::new(Position::new(0, 2), Position::new(0, 4));
        let edit = TextEdit::new(range, "nome".into());
        assert_eq!(ready.text_edit, Some(CompletionTextEdit::Edit(edit)));
        // Its place in the list, for when the import has to be asked for.
        assert_eq!(ready.additional_text_edits.unwrap().len(), 2);
    }

    #[test]
    fn another_line_is_another_word() {
        let (a, b) = (place("co\nco", 2), place("co\nco", 5));
        assert!(!a.continues(&b));
        // The same word after an import grew above it, or something changed below.
        let word = place("import a\nco", 11);
        assert!(!place("import b\nco", 11).continues(&word));
        assert!(!place("import a\nco)", 11).continues(&word));
        assert!(place("import a\ncons", 13).continues(&word));
    }
}
