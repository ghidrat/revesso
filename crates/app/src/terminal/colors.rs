use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use gpui_kit::{Hsla, Rgba, rgb};

const ANSI: [u32; 16] = [
    0x1e1e1e, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xc8ccd4, 0x6b7280,
    0xef8b93, 0xb0d999, 0xf0d197, 0x84c3f7, 0xd79be8, 0x7cccd6, 0xffffff,
];

/// The theme's own colors, for cells that set none.
#[derive(Clone, Copy)]
pub struct Defaults {
    pub foreground: Hsla,
    pub background: Hsla,
}

/// Resolves a cell color. Programs may redefine entries of the palette.
pub fn resolve(color: Color, palette: &Colors, defaults: Defaults) -> Hsla {
    match color {
        Color::Spec(color) => hsla(color),
        Color::Indexed(index) => palette[index as usize].map_or_else(|| indexed(index), hsla),
        Color::Named(name) => palette[name].map_or_else(|| named(name, defaults), hsla),
    }
}

/// The color a program gets when it asks for palette entry `index`.
pub fn query(index: usize, palette: &Colors, defaults: Defaults) -> Rgb {
    let color = palette[index].map(hsla).unwrap_or_else(|| {
        if index < 256 {
            indexed(index as u8)
        } else if index == NamedColor::Background as usize {
            defaults.background
        } else {
            defaults.foreground
        }
    });
    let color = Rgba::from(color);
    let byte = |value: f32| (value * 255.).round() as u8;
    Rgb {
        r: byte(color.r),
        g: byte(color.g),
        b: byte(color.b),
    }
}

fn hsla(color: Rgb) -> Hsla {
    rgb(u32::from_be_bytes([0, color.r, color.g, color.b])).into()
}

fn indexed(index: u8) -> Hsla {
    let color = match index {
        0..=15 => ANSI[index as usize],
        16..=231 => {
            let level = |step: u32| if step == 0 { 0 } else { 55 + 40 * step };
            let index = index as u32 - 16;
            level(index / 36) << 16 | level(index / 6 % 6) << 8 | level(index % 6)
        }
        _ => (8 + 10 * (index as u32 - 232)) * 0x010101,
    };
    rgb(color).into()
}

fn named(name: NamedColor, defaults: Defaults) -> Hsla {
    match name as usize {
        index @ 0..=15 => indexed(index as u8),
        _ if name == NamedColor::Background => defaults.background,
        index
            if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&index) =>
        {
            indexed((index - NamedColor::DimBlack as usize) as u8).opacity(0.7)
        }
        _ if name == NamedColor::DimForeground => defaults.foreground.opacity(0.7),
        _ => defaults.foreground,
    }
}
