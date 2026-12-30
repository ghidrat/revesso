mod colors;
mod keys;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use alacritty_terminal::Term;
use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point as GridPoint, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Osc52, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::CursorShape;
use colors::Defaults;
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui_kit::component::ActiveTheme;
use gpui_kit::*;
use programs::Invocation;

actions!(terminal, [Copy, Paste]);

const CONTEXT: &str = "Terminal";
const PADDING: Pixels = px(8.);

/// The full path keeps a `powershell` planted in a project folder from running.
fn powershell() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let system = Path::new(&windows).join("System32");
    system.join("WindowsPowerShell\\v1.0\\powershell.exe")
}

pub fn bind_keys(cx: &mut App) {
    let context = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("ctrl-shift-c", Copy, context),
        KeyBinding::new("ctrl-shift-v", Paste, context),
        KeyBinding::new("ctrl-v", Paste, context),
        // These belong to the program in the terminal, not to the IDE.
        KeyBinding::new("tab", NoAction {}, context),
        KeyBinding::new("shift-tab", NoAction {}, context),
        KeyBinding::new("ctrl-w", NoAction {}, context),
        KeyBinding::new("ctrl-s", NoAction {}, context),
        KeyBinding::new("ctrl-o", NoAction {}, context),
        KeyBinding::new("alt-left", NoAction {}, context),
    ]);
}

/// The shell or program ended.
pub struct Exited {
    pub success: bool,
}

/// The user pressed Enter.
pub struct Entered;

#[derive(Clone)]
struct Listener(UnboundedSender<Event>);

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        let _ = self.0.unbounded_send(event);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    columns: usize,
    lines: usize,
    cell: gpui_kit::Size<Pixels>,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

impl From<Size> for WindowSize {
    fn from(size: Size) -> Self {
        WindowSize {
            num_lines: size.lines as u16,
            num_cols: size.columns as u16,
            cell_width: f32::from(size.cell.width) as u16,
            cell_height: f32::from(size.cell.height) as u16,
        }
    }
}

/// A running shell that no view shows yet.
pub struct Shell {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: EventLoopSender,
    events: UnboundedReceiver<Event>,
    size: Size,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Listener>>>,
    pty: EventLoopSender,
    size: Size,
    /// Where the grid was last painted.
    origin: Point<Pixels>,
    selecting: bool,
    /// Scrolling smaller than one line, kept for the next event.
    scroll: Pixels,
    focus: FocusHandle,
    _events: Task<()>,
}

impl EventEmitter<Exited> for Terminal {}
impl EventEmitter<Entered> for Terminal {}

impl Focusable for Terminal {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.pty.send(Msg::Shutdown);
    }
}

impl Terminal {
    /// Runs `command`, or the user's shell without one.
    pub fn spawn(folder: Option<PathBuf>, command: Option<Invocation>) -> std::io::Result<Shell> {
        // The first paint sets the real size.
        let size = Size {
            columns: 80,
            lines: 24,
            cell: size(px(8.), px(16.)),
        };
        let (sender, events) = unbounded();
        let listener = Listener(sender);
        let config = Config {
            // Programs must not write to or read the clipboard on their own.
            osc52: Osc52::Disabled,
            ..Default::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, listener.clone())));
        let direct = command.is_some();
        let shell = match command {
            Some(command) if cfg!(windows) => Some(tty::Shell::new(
                format!("\"{}\"", command.program.display()),
                command.args,
            )),
            Some(command) => Some(tty::Shell::new(
                command.program.to_string_lossy().into_owned(),
                command.args,
            )),
            // Windows consoles start in a legacy code page, where the prompt shows "ã" as "a".
            None => cfg!(windows).then(|| {
                let utf8 = "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false";
                tty::Shell::new(
                    format!("\"{}\"", powershell().display()),
                    vec!["-NoExit".into(), "-Command".into(), format!("\"{utf8}\"")],
                )
            }),
        };
        let options = tty::Options {
            shell,
            working_directory: folder.or_else(std::env::home_dir),
            #[cfg(windows)]
            escape_args: direct,
            env: HashMap::from([
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
            ]),
            ..Default::default()
        };
        let pty = tty::new(&options, size.into(), 0)?;
        let event_loop = EventLoop::new(term.clone(), listener, pty, false, false)?;
        let pty = event_loop.channel();
        event_loop.spawn();
        Ok(Shell {
            term,
            pty,
            events,
            size,
        })
    }

    pub fn new(shell: Shell, cx: &mut Context<Self>) -> Self {
        let mut events = shell.events;
        let _events = cx.spawn(async move |this, cx| {
            while let Some(first) = events.next().await {
                // Heavy output queues many events; one repaint covers them all.
                let mut batch = vec![first];
                while let Ok(event) = events.try_recv() {
                    batch.push(event);
                }
                let updated = this.update(cx, |this, cx| {
                    for event in batch {
                        this.on_event(event, cx);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
        });
        Self {
            term: shell.term,
            pty: shell.pty,
            size: shell.size,
            origin: Point::default(),
            selecting: false,
            scroll: px(0.),
            focus: cx.focus_handle(),
            _events,
        }
    }

    fn on_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::PtyWrite(text) => self.write(text.into_bytes()),
            Event::ColorRequest(index, format) => {
                let color = colors::query(index, self.term.lock().colors(), defaults(cx));
                self.write(format(color).into_bytes());
            }
            Event::TextAreaSizeRequest(format) => {
                self.write(format(self.size.into()).into_bytes());
            }
            Event::ChildExit(status) => cx.emit(Exited {
                success: status.success(),
            }),
            Event::Exit => cx.emit(Exited { success: false }),
            _ => {}
        }
    }

    fn write(&self, bytes: Vec<u8>) {
        // The program hangs on an empty write.
        if !bytes.is_empty() {
            let _ = self.pty.send(Msg::Input(bytes.into()));
        }
    }

    /// Leaves `text` at the prompt, for the user to run.
    pub fn suggest(&mut self, text: &str, cx: &mut Context<Self>) {
        let mode = *self.term.lock().mode();
        self.input(keys::paste(text, mode), cx);
    }

    /// Sends what the user typed, and shows the prompt it goes to.
    fn input(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let mut term = self.term.lock();
        term.scroll_display(Scroll::Bottom);
        term.selection = None;
        drop(term);
        self.write(bytes);
        cx.notify();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        // Ctrl+C copies while text is selected and interrupts otherwise.
        if key.modifiers.control && key.key == "c" && self.copy(cx) {
            self.term.lock().selection = None;
            cx.notify();
            return cx.stop_propagation();
        }
        let mode = *self.term.lock().mode();
        if let Some(bytes) = keys::encode(key, mode) {
            if key.key == "enter" {
                cx.emit(Entered);
            }
            self.input(bytes, cx);
            cx.stop_propagation();
        }
    }

    fn copy(&self, cx: &mut Context<Self>) -> bool {
        let text = self.term.lock().selection_to_string();
        match text {
            Some(text) if !text.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            _ => false,
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let mode = *self.term.lock().mode();
            self.input(keys::paste(&text, mode), cx);
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.scroll += event.delta.pixel_delta(self.size.cell.height).y;
        let lines = (self.scroll / self.size.cell.height) as i32;
        if lines == 0 {
            return;
        }
        self.scroll -= self.size.cell.height * lines as f32;
        let mode = *self.term.lock().mode();
        if mode.contains(TermMode::ALT_SCREEN) {
            // Full-screen programs have no history here; move inside them instead.
            let key = if lines > 0 { b"\x1b[A" } else { b"\x1b[B" };
            self.write(key.repeat(lines.unsigned_abs() as usize));
        } else {
            self.term.lock().scroll_display(Scroll::Delta(lines));
            cx.notify();
        }
    }

    /// The grid cell under a window position, and which half of it.
    fn cell_at(&self, position: Point<Pixels>) -> (GridPoint, Side) {
        let x = ((position.x - self.origin.x) / self.size.cell.width).max(0.);
        let y = ((position.y - self.origin.y) / self.size.cell.height).max(0.);
        let column = (x as usize).min(self.size.columns - 1);
        let line = (y as usize).min(self.size.lines - 1);
        let side = if x.fract() < 0.5 && (x as usize) < self.size.columns {
            Side::Left
        } else {
            Side::Right
        };
        let offset = self.term.lock().grid().display_offset();
        (
            GridPoint::new(Line(line as i32 - offset as i32), Column(column)),
            side,
        )
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus.focus(window, cx);
        let (point, side) = self.cell_at(event.position);
        let kind = match event.click_count {
            1 => SelectionType::Simple,
            2 => SelectionType::Semantic,
            _ => SelectionType::Lines,
        };
        self.term.lock().selection = Some(Selection::new(kind, point, side));
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = false;
            return;
        }
        let (point, side) = self.cell_at(event.position);
        if let Some(selection) = &mut self.term.lock().selection {
            selection.update(point, side);
        }
        cx.notify();
    }

    fn resize(&mut self, bounds: Bounds<Pixels>, cell: gpui_kit::Size<Pixels>) {
        self.origin = bounds.origin;
        let size = Size {
            columns: ((bounds.size.width / cell.width) as usize).max(2),
            lines: ((bounds.size.height / cell.height) as usize).max(1),
            cell,
        };
        if size != self.size {
            self.size = size;
            let _ = self.pty.send(Msg::Resize(size.into()));
            self.term.lock().resize(size);
        }
    }

    /// Reads the visible grid into text runs, so the lock is not held while painting.
    fn frame(&self, font: &Font, cx: &App) -> Frame {
        let defaults = defaults(cx);
        let highlight = cx.theme().selection;
        let term = self.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let mut frame = Frame::default();

        for cell in content.display_iter {
            let flags = cell.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let line = (cell.point.line.0 + offset) as usize;
            let column = cell.point.column.0;
            let wide = flags.contains(Flags::WIDE_CHAR);

            let mut foreground = colors::resolve(cell.fg, content.colors, defaults);
            let mut background = colors::resolve(cell.bg, content.colors, defaults);
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut foreground, &mut background);
            }
            if flags.contains(Flags::DIM) {
                foreground = foreground.opacity(0.7);
            }
            let columns = column..column + 1 + wide as usize;
            if background != defaults.background {
                frame.fill(line, columns.clone(), background);
            }
            if content
                .selection
                .is_some_and(|selection| selection.contains(cell.point))
            {
                frame.fill(line, columns, highlight);
            }

            let blank =
                cell.c == ' ' && !flags.intersects(Flags::ALL_UNDERLINES | Flags::STRIKEOUT);
            if blank || cell.c == '\t' || flags.contains(Flags::HIDDEN) {
                continue;
            }
            let mut text = String::from(cell.c);
            text.extend(cell.zerowidth().into_iter().flatten());
            let mut font = font.clone();
            if flags.contains(Flags::BOLD) {
                font.weight = FontWeight::BOLD;
            }
            if flags.contains(Flags::ITALIC) {
                font.style = FontStyle::Italic;
            }
            let run = TextRun {
                len: text.len(),
                font,
                color: foreground,
                background_color: None,
                underline: flags
                    .intersects(Flags::ALL_UNDERLINES)
                    .then(|| UnderlineStyle {
                        thickness: px(1.),
                        color: None,
                        wavy: flags.contains(Flags::UNDERCURL),
                    }),
                strikethrough: flags
                    .contains(Flags::STRIKEOUT)
                    .then(|| StrikethroughStyle {
                        thickness: px(1.),
                        color: None,
                    }),
            };
            // Glyph widths are forced per character, which only holds for single-width ones.
            let simple = !wide && cell.zerowidth().is_none();
            frame.text(line, column, text, run, simple);
        }

        let line = content.cursor.point.line.0 + offset;
        if content.cursor.shape != CursorShape::Hidden
            && (0..self.size.lines as i32).contains(&line)
        {
            frame.cursor = Some((line as usize, content.cursor.point.column.0));
        }
        frame
    }
}

fn defaults(cx: &App) -> Defaults {
    Defaults {
        foreground: cx.theme().foreground,
        background: cx.theme().background,
    }
}

struct Segment {
    line: usize,
    column: usize,
    /// The column a following cell needs to join this segment.
    next: Option<usize>,
    text: String,
    run: TextRun,
}

/// What one paint draws.
#[derive(Default)]
struct Frame {
    fills: Vec<(usize, Range<usize>, Hsla)>,
    segments: Vec<Segment>,
    cursor: Option<(usize, usize)>,
}

impl Frame {
    fn fill(&mut self, line: usize, columns: Range<usize>, color: Hsla) {
        if let Some((last_line, last, last_color)) = self.fills.last_mut()
            && *last_line == line
            && last.end == columns.start
            && *last_color == color
        {
            last.end = columns.end;
        } else {
            self.fills.push((line, columns, color));
        }
    }

    fn text(&mut self, line: usize, column: usize, text: String, run: TextRun, simple: bool) {
        if simple
            && let Some(last) = self.segments.last_mut()
            && last.line == line
            && last.next == Some(column)
            && last.run.color == run.color
            && last.run.font == run.font
            && last.run.underline == run.underline
            && last.run.strikethrough == run.strikethrough
        {
            last.text.push_str(&text);
            last.run.len += run.len;
            last.next = Some(column + 1);
            return;
        }
        self.segments.push(Segment {
            line,
            column,
            next: simple.then_some(column + 1),
            text,
            run,
        });
    }

    fn paint(
        self,
        origin: Point<Pixels>,
        cell: gpui_kit::Size<Pixels>,
        font_size: Pixels,
        focused: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let at = |line: usize, column: usize| {
            origin + point(cell.width * column as f32, cell.height * line as f32)
        };
        for (line, columns, color) in self.fills {
            let width = cell.width * columns.len() as f32;
            let bounds = Bounds::new(at(line, columns.start), size(width, cell.height));
            window.paint_quad(fill(bounds, color));
        }
        if let Some((line, column)) = self.cursor {
            let bounds = Bounds::new(at(line, column), cell);
            let color = cx.theme().foreground;
            window.paint_quad(if focused {
                fill(bounds, color.opacity(0.5))
            } else {
                outline(bounds, color.opacity(0.5), BorderStyle::Solid)
            });
        }
        for segment in self.segments {
            let width = segment.next.is_some().then_some(cell.width);
            let shaped = window.text_system().shape_line(
                segment.text.into(),
                font_size,
                &[segment.run],
                width,
            );
            // A glyph that cannot be drawn leaves its cell empty; the rest still paints.
            let _ = shaped.paint(
                at(segment.line, segment.column),
                cell.height,
                TextAlign::Left,
                None,
                window,
                cx,
            );
        }
    }
}

/// Receives typed characters, after dead keys, AltGr and input methods.
impl EntityInputHandler for Terminal {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: 0..0,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        None
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !text.is_empty() {
            self.input(text.as_bytes().to_vec(), cx);
        }
    }

    /// Text still being composed is not sent; only the final result is.
    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        _: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let cursor = self.term.lock().grid().cursor.point;
        let offset = point(
            self.size.cell.width * cursor.column.0 as f32,
            self.size.cell.height * cursor.line.0 as f32,
        );
        Some(Bounds::new(self.origin + offset, self.size.cell))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Render for Terminal {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let focus = self.focus.clone();
        div()
            .id("terminal")
            .role(Role::Terminal)
            .aria_label("Terminal")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .p(PADDING)
            .bg(cx.theme().background)
            .cursor_text()
            .on_action(cx.listener(|this, _: &Copy, _, cx| {
                this.copy(cx);
            }))
            .on_action(cx.listener(|this, _: &Paste, _, cx| this.paste(cx)))
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        let font = font(cx.theme().mono_font_family.clone());
                        let font_size = cx.theme().mono_font_size;
                        let text = window.text_system();
                        let id = text.resolve_font(&font);
                        let width = text.em_advance(id, font_size).unwrap_or(font_size * 0.6);
                        let cell = size(width, (font_size * 1.4).round());

                        window.handle_input(
                            &focus,
                            ElementInputHandler::new(bounds, this.clone()),
                            cx,
                        );
                        this.update(cx, |this, _| this.resize(bounds, cell));
                        let frame = this.read(cx).frame(&font, cx);
                        let focused = focus.is_focused(window);
                        frame.paint(bounds.origin, cell, font_size, focused, window, cx);
                    },
                )
                .size_full(),
            )
    }
}
