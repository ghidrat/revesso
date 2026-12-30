//! Drawings in cross stitch, eight by eight. The front of a cross stitch is an X and its back,
//! when well made, two upright lines: what someone has shows its front, what is missing its back.

use std::time::Duration;

use gpui_kit::*;

pub const SIDE: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Front,
    Back,
}

/// Reads a drawing with `#` for each stitch.
pub const fn pattern(rows: [&str; SIDE]) -> u64 {
    let mut stitches = 0;
    let mut y = 0;
    while y < SIDE {
        let row = rows[y].as_bytes();
        let mut x = 0;
        while x < SIDE {
            if row[x] == b'#' {
                stitches |= bit(x, y);
            }
            x += 1;
        }
        y += 1;
    }
    stitches
}

pub const fn bit(x: usize, y: usize) -> u64 {
    1 << (63 - (y * SIDE + x))
}

/// A drawing made up from `seed`, the same on both sides.
pub fn made_up(seed: u64) -> u64 {
    // SplitMix64, which spreads seeds that are close together.
    let mut value = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    value ^= value >> 31;
    let mut stitches = 0;
    for y in 0..SIDE {
        for x in 0..SIDE / 2 {
            if value & 1 == 1 {
                stitches |= bit(x, y) | bit(SIDE - 1 - x, y);
            }
            value >>= 1;
        }
    }
    stitches
}

/// Every line of a drawing on a cloth `side` wide, as start and end.
pub fn lines(pattern: u64, face: Face, side: f32) -> Vec<[(f32, f32); 2]> {
    let cell = side / SIDE as f32;
    let (near, far) = (cell * 0.18, cell * 0.82);
    let mut lines = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            if pattern & bit(x, y) == 0 {
                continue;
            }
            let at = |dx, dy| (x as f32 * cell + dx, y as f32 * cell + dy);
            lines.extend(match face {
                Face::Front => [
                    [at(near, near), at(far, far)],
                    [at(far, near), at(near, far)],
                ],
                Face::Back => [0.3, 0.7].map(|dx| [at(cell * dx, near), at(cell * dx, far)]),
            });
        }
    }
    lines
}

fn cloth(pattern: u64, face: Face, side: Pixels, color: Hsla, done: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let lines = lines(pattern, face, side.into());
            let shown = (lines.len() as f32 * done).ceil() as usize;
            let width = side / SIDE as f32 * if face == Face::Front { 0.2 } else { 0.12 };
            let mut path = PathBuilder::stroke(width.max(px(0.75)));
            for [from, to] in &lines[..shown.min(lines.len())] {
                let at = |(x, y): (f32, f32)| bounds.origin + point(px(x), px(y));
                path.move_to(at(*from));
                path.line_to(at(*to));
            }
            if shown > 0
                && let Ok(path) = path.build()
            {
                window.paint_path(path, color);
            }
        },
    )
    .size(side)
}

pub fn stitched(pattern: u64, face: Face, side: Pixels, color: Hsla) -> impl IntoElement {
    cloth(pattern, face, side, color, 1.)
}

/// Embroiders the drawing once, when `id` first appears.
pub fn embroider(
    id: impl Into<ElementId>,
    pattern: u64,
    side: Pixels,
    color: Hsla,
) -> impl IntoElement {
    div().size(side).with_animation(
        id,
        Animation::new(Duration::from_millis(700)),
        move |element, value| element.child(cloth(pattern, Face::Front, side, color, value)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn drawings_keep_their_place() {
        let corner = pattern([
            "#.......", "........", "........", "........", "........", "........", "........",
            ".......#",
        ]);
        assert_eq!(corner, bit(0, 0) | bit(7, 7));
        let lines = lines(corner, Face::Front, 80.);
        assert_eq!(lines.len(), 4);
        assert!(
            lines
                .iter()
                .flatten()
                .all(|(x, y)| (0. ..=80.).contains(x) && (0. ..=80.).contains(y))
        );
    }

    #[core::prelude::v1::test]
    fn made_up_drawings_are_mirrored_and_differ() {
        let (one, two) = (made_up(1), made_up(2));
        assert_ne!(one, two);
        for y in 0..SIDE {
            for x in 0..SIDE {
                assert_eq!(one & bit(x, y) == 0, one & bit(SIDE - 1 - x, y) == 0);
            }
        }
    }
}
