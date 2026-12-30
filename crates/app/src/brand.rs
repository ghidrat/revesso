//! The name and the mark. Revesso is "rever" (to review) with "avesso" (the back side), and an
//! old word for what is turned around. The mark is an R beside its own back: the right half is
//! the letter, the left half is a solid block with the letter, reversed, cut out of it.

use std::time::Duration;

use gpui_kit::*;

pub const NAME: &str = "revesso";
pub const LINE: &str = "Todo código de IA tem um avesso.";

/// The shapes of the mark, on a square of 64. The letter comes last.
pub const PIECES: [&[(f32, f32)]; 4] = [
    &[(4., 4.), (18., 4.), (4., 18.)],
    &[(4., 18.), (18., 32.), (4., 60.)],
    &[(18., 60.), (32., 34.), (32., 60.)],
    &[
        (32., 4.),
        (46., 4.),
        (60., 18.),
        (46., 32.),
        (60., 60.),
        (46., 60.),
        (32., 34.),
    ],
];

fn draw(side: Pixels, color: Hsla, value: f32) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let unit = side / 64.;
            for (ix, piece) in PIECES.iter().enumerate() {
                // The back comes first, piece by piece; the letter turns out from it.
                let part = ((value - ix as f32 * 0.15) / 0.55).clamp(0., 1.);
                let part = 1. - (1. - part).powi(3);
                let turned = ix == PIECES.len() - 1;
                let mut path = PathBuilder::fill();
                for (ix, (x, y)) in piece.iter().enumerate() {
                    // From its mirror image, over the middle line, to its place.
                    let x = if turned {
                        32. + (x - 32.) * (2. * part - 1.)
                    } else {
                        *x
                    };
                    let at = bounds.origin + point(unit * x, unit * *y);
                    match ix {
                        0 => path.move_to(at),
                        _ => path.line_to(at),
                    }
                }
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, color.opacity(part));
                }
            }
        },
    )
    .size(side)
}

pub fn mark(side: Pixels, color: Hsla) -> impl IntoElement {
    draw(side, color, 1.)
}

/// The mark coming together, once, when `id` first appears.
pub fn entrance(id: impl Into<ElementId>, side: Pixels, color: Hsla) -> impl IntoElement {
    div().size(side).with_animation(
        id,
        Animation::new(Duration::from_millis(900)),
        move |element, value| element.child(draw(side, color, value)),
    )
}
