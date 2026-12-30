//! Movement. Everything here ends by itself, so a window at rest costs nothing, and all of
//! it stands still when the user or the system asks for less motion.

use std::time::Duration;

use gpui_kit::*;

fn settle(value: f32) -> f32 {
    1. - (1. - value).powi(4)
}

/// Fades content in as it rises into place. It plays once, when `id` first appears.
pub fn rise<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnimationElement<E> {
    element.with_animation(
        id,
        Animation::new(Duration::from_millis(220)).with_easing(settle),
        |element, value| element.opacity(value).top(px(8. * (1. - value))),
    )
}

/// Fades content in as it slides from the left edge.
pub fn slide<E: Styled + IntoElement + 'static>(
    id: impl Into<ElementId>,
    element: E,
) -> AnimationElement<E> {
    element.with_animation(
        id,
        Animation::new(Duration::from_millis(200)).with_easing(settle),
        |element, value| element.opacity(value).left(px(-10. * (1. - value))),
    )
}
