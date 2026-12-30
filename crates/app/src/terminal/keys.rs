//! Turns key presses into the bytes a terminal program expects.

use alacritty_terminal::term::TermMode;
use gpui_kit::Keystroke;

/// Returns `None` for keys that type text; those arrive through the input handler, which
/// also resolves dead keys and AltGr.
pub fn encode(key: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let modifiers = &key.modifiers;
    let (ctrl, alt, shift) = (modifiers.control, modifiers.alt, modifiers.shift);
    // xterm's modifier parameter, sent only when some modifier is held.
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;

    let cursor = |letter: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{letter}")
        } else if mode.contains(TermMode::APP_CURSOR) {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let function = |letter: char| {
        if modifier > 1 {
            format!("\x1b[1;{modifier}{letter}")
        } else {
            format!("\x1bO{letter}")
        }
    };
    let tilde = |number: u8| {
        if modifier > 1 {
            format!("\x1b[{number};{modifier}~")
        } else {
            format!("\x1b[{number}~")
        }
    };

    let sequence = match key.key.as_str() {
        "enter" if alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "tab" if shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "backspace" if ctrl => "\x08".into(),
        "backspace" if alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "up" => cursor('A'),
        "down" => cursor('B'),
        "right" => cursor('C'),
        "left" => cursor('D'),
        "home" => cursor('H'),
        "end" => cursor('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        // Ctrl+Alt with a character is AltGr.
        _ if ctrl && alt && key.key_char.is_some() => return None,
        name if ctrl => {
            let code = match name {
                "space" | "@" | "2" => 0,
                "[" => 0x1b,
                "\\" => 0x1c,
                "]" => 0x1d,
                "^" | "6" => 0x1e,
                "_" | "-" | "/" => 0x1f,
                letter if letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic() => {
                    letter.as_bytes()[0] & 0x1f
                }
                _ => return None,
            };
            return Some(if alt { vec![0x1b, code] } else { vec![code] });
        }
        name if alt && name.chars().count() == 1 => {
            let name = if shift {
                name.to_uppercase()
            } else {
                name.to_string()
            };
            format!("\x1b{name}")
        }
        _ => return None,
    };
    Some(sequence.into_bytes())
}

/// Prepares clipboard text. A program that asked for bracketed paste receives it as one block,
/// so the text must not be able to close that block and run what follows.
pub fn paste(text: &str, mode: TermMode) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if mode.contains(TermMode::BRACKETED_PASTE) {
        format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")).into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &'static str, mode: TermMode) -> Option<String> {
        encode(&Keystroke::parse(key).unwrap(), mode).map(|bytes| String::from_utf8(bytes).unwrap())
    }

    #[test]
    fn control_and_navigation_keys() {
        let mode = TermMode::NONE;
        assert_eq!(press("ctrl-c", mode).as_deref(), Some("\x03"));
        assert_eq!(press("up", mode).as_deref(), Some("\x1b[A"));
        assert_eq!(press("up", TermMode::APP_CURSOR).as_deref(), Some("\x1bOA"));
        assert_eq!(press("ctrl-left", mode).as_deref(), Some("\x1b[1;5D"));
        assert_eq!(press("shift-tab", mode).as_deref(), Some("\x1b[Z"));
        assert_eq!(press("alt-f", mode).as_deref(), Some("\x1bf"));
    }

    #[test]
    fn text_and_altgr_go_to_the_input_handler() {
        assert_eq!(press("a", TermMode::NONE), None);
        let mut altgr = Keystroke::parse("ctrl-alt-q").unwrap();
        altgr.key_char = Some("/".into());
        assert_eq!(encode(&altgr, TermMode::NONE), None);
    }

    #[test]
    fn pasted_text_cannot_end_the_bracket() {
        assert_eq!(
            paste("a\r\nb\x1b[201~rm", TermMode::BRACKETED_PASTE),
            b"\x1b[200~a\rb[201~rm\x1b[201~"
        );
        assert_eq!(paste("a\nb", TermMode::NONE), b"a\rb");
    }
}
