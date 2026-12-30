//! One look for the whole app: a quiet ground, a single accent, hairlines instead of boxes.

use std::borrow::Cow;
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::CursorBlink;
use gpui_kit::component::{ActiveTheme, Theme, v_flex};
use gpui_kit::*;

use crate::appearance;
use crate::preferences::Preferences;

gpui_kit::assets::icon_assets!(
    ExtraIcons,
    [
        ArrowUp,
        Blocks,
        CircleCheck,
        CircleDashed,
        CircleX,
        Download,
        FileDiff,
        Files,
        FolderInput,
        MessageSquare,
        Palette,
        SquarePen,
        Swords,
        TriangleAlert,
        Upload,
        UserRound
    ]
);

/// The component icons, plus the few the default bundle leaves out.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => gpui_kit::assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut icons = gpui_kit::assets::Assets.list(path)?;
        icons.extend(ExtraIcons.list(path)?);
        Ok(icons)
    }
}

pub fn init(cx: &mut App) {
    let inter = Cow::Borrowed(include_bytes!("../assets/Inter.ttf").as_slice());
    // Without it, text falls back to the system font.
    let _ = cx.text_system().add_fonts(vec![inter]);

    let theme = Theme::global_mut(cx);
    // Focus still shows, as a hairline instead of a thick halo.
    theme.focus_ring = false;
    // A caret that blinks forever repaints an idle window forever.
    theme.cursor_blink =
        CursorBlink::blinking(Duration::from_millis(500)).with_idle_timeout(Duration::from_secs(5));
    Preferences::read(cx).appearance().apply(cx);
}

/// The quietest text: hints, status and section labels.
pub fn faint(cx: &App) -> Hsla {
    appearance::extras(cx).faint
}

/// The corner of buttons that stand alone.
pub fn pill(cx: &App) -> Pixels {
    appearance::extras(cx).pill
}

/// A small heading over a panel.
pub fn section(label: &'static str, cx: &App) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(faint(cx))
        .child(label.to_uppercase())
}

/// A row that is one big button, with `content` instead of a label.
pub fn row(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    content: impl IntoElement,
) -> Button {
    Button::new(id)
        .ghost()
        .h_auto()
        .w_full()
        .px_2()
        .py_1p5()
        .accessibility_label(label)
        .child(
            v_flex()
                .w_full()
                .min_w_0()
                .whitespace_normal()
                .line_height(relative(1.45))
                .child(content),
        )
}

/// A key and what it does.
pub fn shortcut(keys: &'static str, action: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .justify_between()
        .gap_8()
        .text_size(px(13.))
        .text_color(faint(cx))
        .child(action)
        .child(div().text_color(cx.theme().muted_foreground).child(keys))
}
