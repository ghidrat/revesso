//! What the user can change about the look. Everything is derived from a few choices, and
//! text always keeps enough contrast, whatever colors are picked.

use std::fmt::Write as _;
use std::path::Path;
use std::rc::Rc;

use gpui_kit::component::{Theme, ThemeConfig, ThemeMode};
use gpui_kit::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::preferences::Preferences;

const TEMPLATE: &str = include_str!("../assets/theme.json");
/// Text and controls against the ground, from WCAG AA.
const READABLE: f32 = 4.5;

/// A color as `#rrggbb`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub [u8; 3]);

impl Color {
    pub const fn new(value: u32) -> Self {
        let [_, r, g, b] = value.to_be_bytes();
        Self([r, g, b])
    }

    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim().trim_start_matches('#');
        if digits.len() != 6 {
            return None;
        }
        u32::from_str_radix(digits, 16).ok().map(Self::new)
    }

    fn mix(self, other: Self, amount: f32) -> Self {
        let mut mixed = self.0;
        for (channel, other) in mixed.iter_mut().zip(other.0) {
            *channel = (*channel as f32 + (other as f32 - *channel as f32) * amount).round() as u8;
        }
        Self(mixed)
    }

    fn luminance(self) -> f32 {
        let [r, g, b] = self.0.map(|channel| {
            let channel = channel as f32 / 255.;
            match channel <= 0.04045 {
                true => channel / 12.92,
                false => ((channel + 0.055) / 1.055).powf(2.4),
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    pub fn contrast(self, other: Self) -> f32 {
        let (one, two) = (self.luminance() + 0.05, other.luminance() + 0.05);
        one.max(two) / one.min(two)
    }

    pub fn is_light(self) -> bool {
        self.contrast(Self::new(0)) > self.contrast(Self::new(0xffffff))
    }

    /// The opposite end of the scale: what text on this color uses.
    fn ink(self) -> Self {
        match self.is_light() {
            true => Self::new(0x111111),
            false => Self::new(0xffffff),
        }
    }

    /// This color, moved away from `ground` only as far as it takes to be read on it.
    pub fn readable(self, ground: Self, contrast: f32) -> Self {
        let end = match ground.is_light() {
            true => Self::new(0),
            false => Self::new(0xffffff),
        };
        (0..=20)
            .map(|step| self.mix(end, step as f32 / 20.))
            .find(|color| color.contrast(ground) >= contrast)
            .unwrap_or(end)
    }

    pub fn hsla(self) -> Hsla {
        let [r, g, b] = self.0;
        rgb(u32::from_be_bytes([0, r, g, b])).into()
    }
}

impl From<Hsla> for Color {
    fn from(color: Hsla) -> Self {
        let color = Rgba::from(color);
        Self([color.r, color.g, color.b].map(|value| (value.clamp(0., 1.) * 255.).round() as u8))
    }
}

impl From<Color> for String {
    fn from(Color([r, g, b]): Color) -> Self {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

impl TryFrom<String> for Color {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        Self::parse(&text).ok_or("cor precisa ser #rrggbb")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Syntax {
    #[default]
    Classic,
    Mono,
    Ember,
    Tide,
}

/// The colors of code: keyword, string, number, type and comment.
type Inks = [Color; 5];

impl Syntax {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Classic, "Clássica"),
        (Self::Mono, "Monocromo"),
        (Self::Ember, "Brasa"),
        (Self::Tide, "Maré"),
    ];

    pub fn inks(self, ground: Color) -> Inks {
        let ink = ground.ink();
        let inks = match self {
            Self::Classic => [0xc586c0, 0x98c379, 0xd19a66, 0xe5c07b, 0x7f8d9c].map(Color::new),
            Self::Ember => [0xff8f6b, 0xe8c37a, 0xf2a65a, 0xffd9a0, 0x95857a].map(Color::new),
            Self::Tide => [0x7cc4ff, 0x8fe3c8, 0xb3a7ff, 0xa8d8ff, 0x7a90a1].map(Color::new),
            Self::Mono => [1., 0.72, 0.72, 0.88, 0.5].map(|amount| ground.mix(ink, amount)),
        };
        inks.map(|color| color.readable(ground, READABLE))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Corners {
    Sharp,
    #[default]
    Soft,
    Round,
}

impl Corners {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::Sharp, "Retos"),
        (Self::Soft, "Suaves"),
        (Self::Round, "Redondos"),
    ];

    /// For controls and for cards.
    fn radii(self) -> (u8, u8) {
        match self {
            Self::Sharp => (2, 3),
            Self::Soft => (8, 14),
            Self::Round => (12, 20),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Motion {
    #[default]
    System,
    On,
    Off,
}

impl Motion {
    pub const ALL: [(Self, &'static str); 3] = [
        (Self::System, "Sistema"),
        (Self::On, "Sim"),
        (Self::Off, "Não"),
    ];
}

pub const GROUNDS: [(Color, &str); 5] = [
    (Color::new(0x0a0a0a), "Carvão"),
    (Color::new(0x000000), "Preto"),
    (Color::new(0x0b0e14), "Noite"),
    (Color::new(0x120d0a), "Café"),
    (Color::new(0xfaf9f6), "Papel"),
];

/// Besides the ink of the ground itself, which is the default.
pub const ACCENTS: [(Color, &str); 6] = [
    (Color::new(0xffb454), "Âmbar"),
    (Color::new(0xff7a59), "Coral"),
    (Color::new(0xf57fb0), "Rosa"),
    (Color::new(0xb794f6), "Lilás"),
    (Color::new(0x5fa8ff), "Azul"),
    (Color::new(0x4cc38a), "Verde"),
];

pub const SIZES: std::ops::RangeInclusive<u8> = 10..=24;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Appearance {
    pub ground: Color,
    /// `None` follows the ground: white on dark, black on light.
    pub accent: Option<Color>,
    pub syntax: Syntax,
    /// `None` picks the best one installed.
    pub code_font: Option<String>,
    pub code_size: u8,
    pub corners: Corners,
    pub motion: Motion,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            ground: GROUNDS[0].0,
            accent: None,
            syntax: Syntax::default(),
            code_font: None,
            code_size: 13,
            corners: Corners::default(),
            motion: Motion::default(),
        }
    }
}

/// Colors and shapes the component theme has no place for.
#[derive(Clone, Copy)]
pub struct Extras {
    pub faint: Hsla,
    pub strong_line: Hsla,
    pub pill: Pixels,
}

struct Current {
    appearance: Appearance,
    extras: Extras,
}

impl Global for Current {}

pub fn current(cx: &App) -> &Appearance {
    &cx.global::<Current>().appearance
}

pub fn extras(cx: &App) -> Extras {
    cx.global::<Current>().extras
}

impl Appearance {
    /// Damaged or foreign values fall back to the defaults.
    pub fn from_json(value: &Value) -> Option<Self> {
        // A list would also be read, as fields in order.
        let value = value.is_object().then(|| value.clone())?;
        let mut appearance: Self = serde_json::from_value(value).ok()?;
        appearance.code_size = appearance.code_size.clamp(*SIZES.start(), *SIZES.end());
        Some(appearance)
    }

    pub fn accent(&self) -> Color {
        self.accent
            .unwrap_or(self.ground.ink())
            .readable(self.ground, READABLE)
    }

    /// Named colors for the theme template.
    fn colors(&self) -> Vec<(&'static str, Color)> {
        let ground = self.ground;
        let ink = ground.ink();
        let level = |amount: f32| ground.mix(ink, amount);
        let text = |amount: f32| level(amount).readable(ground, READABLE);
        let accent = self.accent();
        let [keyword, string, number, kind, comment] = self.syntax.inks(ground);
        let signal = |value: u32| Color::new(value).readable(ground, READABLE);
        vec![
            ("ground", ground),
            ("ink", ink),
            ("ink2", text(0.62)),
            ("ink3", text(0.457)),
            ("code", text(0.89)),
            ("number_line", level(0.32)),
            ("raised", level(0.03)),
            ("panel", level(0.045)),
            ("hover", level(0.045)),
            ("active", level(0.065)),
            ("active2", level(0.09)),
            ("active3", level(0.13)),
            ("line", level(0.085)),
            ("line2", level(0.115)),
            ("strong", level(0.2)),
            ("accent", accent),
            ("on_accent", accent.ink()),
            ("accent_hover", accent.mix(ground, 0.1)),
            ("accent_active", accent.mix(ground, 0.18)),
            ("red", signal(0xff5c5c)),
            ("green", signal(0x3fb950)),
            ("blue", signal(0x5fa8ff)),
            ("yellow", signal(0xf2c744)),
            ("magenta", signal(0xc586c0)),
            ("cyan", signal(0x7cccd6)),
            ("syntax_keyword", keyword),
            ("syntax_string", string),
            ("syntax_number", number),
            ("syntax_type", kind),
            ("syntax_comment", comment),
        ]
    }

    fn config(&self) -> ThemeConfig {
        let mut template: Value =
            serde_json::from_str(TEMPLATE).expect("the bundled theme is valid");
        fill(&mut template, &self.colors());
        let mode = match self.ground.is_light() {
            true => "light",
            false => "dark",
        };
        template["mode"] = mode.into();
        template["highlight"]["appearance"] = mode.into();
        let (radius, large) = self.corners.radii();
        template["radius"] = radius.into();
        template["radius.lg"] = large.into();
        template["mono_font.size"] = self.code_size.into();
        serde_json::from_value(template).expect("the bundled theme is valid")
    }

    /// Changes the whole app, at once.
    pub fn apply(self, cx: &mut App) {
        let ground = self.ground;
        let ink = ground.ink();
        let extras = Extras {
            faint: ground.mix(ink, 0.457).readable(ground, READABLE).hsla(),
            strong_line: ground.mix(ink, 0.27).hsla(),
            pill: match self.corners {
                Corners::Sharp => px(2.),
                _ => px(999.),
            },
        };
        let config = Rc::new(self.config());
        let font = self.code_font.clone().unwrap_or_else(default_code_font);
        cx.set_reduce_motion(match self.motion {
            Motion::System => !system_animates(),
            Motion::On => false,
            Motion::Off => true,
        });
        cx.set_global(Current {
            appearance: self,
            extras,
        });
        let theme = Theme::global_mut(cx);
        theme.mono_font_family = font.into();
        let mode = match ground.is_light() {
            true => {
                theme.light_theme = config;
                ThemeMode::Light
            }
            false => {
                theme.dark_theme = config;
                ThemeMode::Dark
            }
        };
        Theme::change(mode, None, cx);
    }

    /// Applies a change and remembers it.
    pub fn keep(self, cx: &mut App) {
        let value = serde_json::to_value(&self).unwrap_or_default();
        Preferences::update(cx, |preferences| preferences.set_appearance(value));
        self.apply(cx);
    }

    pub fn export(&self, path: &Path) -> std::io::Result<()> {
        let mut text = serde_json::to_string_pretty(self)?;
        let _ = writeln!(text);
        std::fs::write(path, text)
    }

    pub fn import(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        let value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        Self::from_json(&value).ok_or_else(|| "o arquivo não é uma aparência da IDE".into())
    }
}

/// Replaces `"@name"` and `"@name/percent"` by colors.
fn fill(value: &mut Value, colors: &[(&'static str, Color)]) {
    match value {
        Value::Object(fields) => fields.values_mut().for_each(|field| fill(field, colors)),
        Value::String(text) => {
            let Some(name) = text.strip_prefix('@') else {
                return;
            };
            let (name, alpha) = match name.split_once('/') {
                Some((name, percent)) => (name, percent.parse::<u32>().ok()),
                None => (name, None),
            };
            let color = colors.iter().find(|(known, _)| *known == name);
            let mut color = String::from(color.expect("the template names known colors").1);
            if let Some(percent) = alpha {
                let _ = write!(color, "{:02x}", percent * 255 / 100);
            }
            *text = color;
        }
        _ => {}
    }
}

fn default_code_font() -> String {
    // Asking the font list instead would enumerate every installed font during startup.
    let fonts = std::env::var_os("WINDIR").map(|windows| Path::new(&windows).join("Fonts"));
    let cascadia = fonts.is_some_and(|fonts| fonts.join("CascadiaMono.ttf").exists());
    match (cascadia, cfg!(windows)) {
        (true, _) => "Cascadia Mono",
        (false, true) => "Consolas",
        (false, false) => "DejaVu Sans Mono",
    }
    .into()
}

/// Whether the system shows animations inside windows.
#[cfg(windows)]
fn system_animates() -> bool {
    const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn SystemParametersInfoW(
            action: u32,
            parameter: u32,
            value: *mut std::ffi::c_void,
            flags: u32,
        ) -> i32;
    }
    let mut animates = 1i32;
    // SAFETY: this action writes one BOOL through the pointer, which outlives the call.
    let read = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
    };
    read == 0 || animates != 0
}

#[cfg(not(windows))]
fn system_animates() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn every_choice_gives_a_valid_theme_with_readable_text() {
        let odd = [0x808080, 0xffff00, 0x0000ff, 0xff0000].map(Color::new);
        let grounds = GROUNDS.map(|(ground, _)| ground).into_iter().chain(odd);
        for ground in grounds {
            for accent in [None, Some(ground), Some(Color::new(0xffff00))] {
                for (syntax, _) in Syntax::ALL {
                    let appearance = Appearance {
                        ground,
                        accent,
                        syntax,
                        ..Default::default()
                    };
                    assert!(appearance.config().highlight.is_some());
                    let colors = appearance.colors();
                    let color = |name| colors.iter().find(|(known, _)| *known == name).unwrap().1;
                    // Mid tones cannot reach the full contrast with either end.
                    let least = ground.contrast(ground.ink()).min(READABLE) - 0.01;
                    for name in [
                        "ink",
                        "ink2",
                        "ink3",
                        "code",
                        "accent",
                        "red",
                        "syntax_comment",
                    ] {
                        let contrast = color(name).contrast(ground);
                        assert!(contrast >= least, "{name} em {ground:?}: {contrast}");
                    }
                    assert!(color("on_accent").contrast(color("accent")) >= 4.4);
                }
            }
        }
    }

    #[core::prelude::v1::test]
    fn default_colors_stay_as_designed() {
        let colors = Appearance::default().colors();
        let color = |name| String::from(colors.iter().find(|(known, _)| *known == name).unwrap().1);
        assert_eq!(color("line"), "#1f1f1f");
        assert_eq!(color("active"), "#1a1a1a");
        assert_eq!(color("ink2"), "#a2a2a2");
        assert_eq!(color("accent"), "#ffffff");
    }

    #[core::prelude::v1::test]
    fn survives_a_round_trip_and_foreign_files() {
        let appearance = Appearance {
            accent: Color::parse("ff7a59"),
            code_font: Some("JetBrains Mono".into()),
            ..Default::default()
        };
        let value = serde_json::to_value(&appearance).unwrap();
        assert_eq!(Appearance::from_json(&value), Some(appearance));
        let odd = serde_json::json!({ "code_size": 200, "outro": 1 });
        assert_eq!(Appearance::from_json(&odd).unwrap().code_size, 24);
        for bad in [r#"{"ground":"azul"}"#, "[]", r#"{"code_size":-1}"#] {
            let value = serde_json::from_str(bad).unwrap();
            assert_eq!(Appearance::from_json(&value), None);
        }
    }
}
