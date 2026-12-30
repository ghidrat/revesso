//! Timings on stderr when `IDE_METRICS` is set.

use std::sync::OnceLock;
use std::time::Instant;

use gpui_kit::Window;

static START: OnceLock<Instant> = OnceLock::new();

pub fn start() {
    if std::env::var_os("IDE_METRICS").is_some() {
        let _ = START.set(Instant::now());
    }
}

/// Logs when the next frame starts and when the one after it does. The gap between them
/// is how long the first took to draw, rounded up to the display's refresh.
pub fn next_frame(label: &'static str, window: &Window) {
    let Some(start) = START.get() else {
        return;
    };
    let begin = Instant::now();
    window.on_next_frame(move |window, _| {
        let waited = begin.elapsed();
        window.on_next_frame(move |_, _| {
            eprintln!(
                "[{label}] espera {:.1} ms, desenho {:.1} ms, {:.1} ms desde o início",
                waited.as_secs_f64() * 1000.,
                (begin.elapsed() - waited).as_secs_f64() * 1000.,
                start.elapsed().as_secs_f64() * 1000.
            );
        });
        window.refresh();
    });
}

/// Logs the time since launch.
pub fn mark(label: &str) {
    if let Some(start) = START.get() {
        eprintln!("[{label}] {:.1} ms", start.elapsed().as_secs_f64() * 1000.);
    }
}
