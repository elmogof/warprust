//! Traducción de teclas de winit a secuencias de bytes para el PTY.

use alacritty_terminal::term::TermMode;
use winit::event::KeyEvent;
use winit::keyboard::{Key, ModifiersState, NamedKey};

/// Convierte una pulsación en los bytes que espera el programa en el PTY.
/// Devuelve `None` si la tecla no produce entrada (p. ej. solo Shift).
pub fn key_to_bytes(event: &KeyEvent, mods: ModifiersState, mode: TermMode) -> Option<Vec<u8>> {
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let alt = mods.alt_key();

    let seq: Option<Vec<u8>> = match &event.logical_key {
        Key::Named(named) => named_key(*named, app_cursor, mods).map(|s| s.as_bytes().to_vec()),
        Key::Character(s) if mods.control_key() => ctrl_char(s).map(|b| vec![b]),
        _ => None,
    };

    let mut bytes = match seq {
        Some(b) => b,
        None => event.text.as_ref()?.as_bytes().to_vec(),
    };
    if bytes.is_empty() {
        return None;
    }
    // Alt como Meta: prefijo ESC (comportamiento estándar de xterm).
    if alt && !matches!(event.logical_key, Key::Named(_)) {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

fn named_key(key: NamedKey, app_cursor: bool, mods: ModifiersState) -> Option<&'static str> {
    let arrows = |n: &'static str, a: &'static str| Some(if app_cursor { a } else { n });
    Some(match key {
        NamedKey::Enter => "\r",
        NamedKey::Backspace => {
            if mods.control_key() {
                "\x08"
            } else {
                "\x7f"
            }
        }
        NamedKey::Tab => {
            if mods.shift_key() {
                "\x1b[Z"
            } else {
                "\t"
            }
        }
        NamedKey::Escape => "\x1b",
        NamedKey::Space => {
            if mods.control_key() {
                "\0"
            } else {
                " "
            }
        }
        NamedKey::ArrowUp => return arrows("\x1b[A", "\x1bOA"),
        NamedKey::ArrowDown => return arrows("\x1b[B", "\x1bOB"),
        NamedKey::ArrowRight => return arrows("\x1b[C", "\x1bOC"),
        NamedKey::ArrowLeft => return arrows("\x1b[D", "\x1bOD"),
        NamedKey::Home => return arrows("\x1b[H", "\x1bOH"),
        NamedKey::End => return arrows("\x1b[F", "\x1bOF"),
        NamedKey::Insert => "\x1b[2~",
        NamedKey::Delete => "\x1b[3~",
        NamedKey::PageUp => "\x1b[5~",
        NamedKey::PageDown => "\x1b[6~",
        NamedKey::F1 => "\x1bOP",
        NamedKey::F2 => "\x1bOQ",
        NamedKey::F3 => "\x1bOR",
        NamedKey::F4 => "\x1bOS",
        NamedKey::F5 => "\x1b[15~",
        NamedKey::F6 => "\x1b[17~",
        NamedKey::F7 => "\x1b[18~",
        NamedKey::F8 => "\x1b[19~",
        NamedKey::F9 => "\x1b[20~",
        NamedKey::F10 => "\x1b[21~",
        NamedKey::F11 => "\x1b[23~",
        NamedKey::F12 => "\x1b[24~",
        _ => return None,
    })
}

/// Ctrl+letra → código de control (Ctrl+C = 0x03, Ctrl+[ = ESC, ...).
fn ctrl_char(s: &str) -> Option<u8> {
    let c = s.chars().next()?.to_ascii_lowercase();
    match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '7' | '-' => Some(0x1f),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::ctrl_char;

    #[test]
    fn ctrl_letters() {
        assert_eq!(ctrl_char("c"), Some(3));
        assert_eq!(ctrl_char("C"), Some(3));
        assert_eq!(ctrl_char("["), Some(0x1b));
        assert_eq!(ctrl_char("é"), None);
    }
}
