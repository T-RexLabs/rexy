//! Encode crossterm input for the terminal modes selected by the editor.
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui_core::layout::Rect;
use vt100::{MouseProtocolEncoding, MouseProtocolMode, Screen};

pub(super) fn encode(event: &Event, screen: &Screen, area: Rect) -> Vec<u8> {
    match event {
        Event::Key(k) if k.kind != KeyEventKind::Release => {
            key(*k, screen.application_cursor()).into_bytes()
        }
        Event::Paste(text) if screen.bracketed_paste() => {
            format!("\x1b[200~{text}\x1b[201~").into_bytes()
        }
        Event::Paste(text) => text.as_bytes().to_vec(),
        Event::Mouse(m) => mouse(*m, screen, area),
        _ => Vec::new(),
    }
}

fn mods(m: KeyModifiers) -> u8 {
    u8::from(m.contains(KeyModifiers::SHIFT))
        + 2 * u8::from(m.contains(KeyModifiers::ALT))
        + 4 * u8::from(m.contains(KeyModifiers::CONTROL))
}

fn key(k: KeyEvent, application: bool) -> String {
    let modifiers = mods(k.modifiers);
    let seq = |letter: char, ss3: bool| {
        if modifiers != 0 {
            format!("\x1b[1;{}{letter}", modifiers + 1)
        } else if ss3 {
            format!("\x1bO{letter}")
        } else {
            format!("\x1b[{letter}")
        }
    };
    let tilde = |n: u8| {
        if modifiers == 0 {
            format!("\x1b[{n}~")
        } else {
            format!("\x1b[{n};{}~", modifiers + 1)
        }
    };
    let ch = match k.code {
        KeyCode::Up => return seq('A', application),
        KeyCode::Down => return seq('B', application),
        KeyCode::Right => return seq('C', application),
        KeyCode::Left => return seq('D', application),
        KeyCode::Home => return seq('H', application),
        KeyCode::End => return seq('F', application),
        KeyCode::Insert => return tilde(2),
        KeyCode::Delete => return tilde(3),
        KeyCode::PageUp => return tilde(5),
        KeyCode::PageDown => return tilde(6),
        KeyCode::F(n @ 1..=4) => return seq(char::from(b'P' + n - 1), true),
        KeyCode::F(n @ 5..=12) => {
            return tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)])
        }
        KeyCode::BackTab => return "\x1b[Z".into(),
        KeyCode::Tab => '\t',
        KeyCode::Enter => '\r',
        KeyCode::Esc => '\x1b',
        KeyCode::Backspace => '\x7f',
        KeyCode::Null => '\0',
        KeyCode::Char(ch) if k.modifiers.contains(KeyModifiers::CONTROL) => control(ch),
        KeyCode::Char(ch) => ch,
        _ => return String::new(),
    };
    if k.modifiers.contains(KeyModifiers::ALT) {
        format!("\x1b{ch}")
    } else {
        ch.to_string()
    }
}

fn control(ch: char) -> char {
    match ch.to_ascii_uppercase() {
        ' ' | '@' | '2' => '\0',
        '3' => '\x1b',
        '4' => '\x1c',
        '5' => '\x1d',
        '6' => '\x1e',
        '7' => '\x1f',
        '8' | '?' => '\x7f',
        key @ 'A'..='_' => char::from(key as u8 & 31),
        _ => ch,
    }
}

fn button(b: MouseButton) -> u8 {
    match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    }
}

fn mouse(event: MouseEvent, screen: &Screen, area: Rect) -> Vec<u8> {
    let mode = screen.mouse_protocol_mode();
    if mode == MouseProtocolMode::None || area.is_empty() {
        return Vec::new();
    }
    let (button_code, release) = match event.kind {
        MouseEventKind::Down(b) => (button(b), false),
        MouseEventKind::Up(b) if mode != MouseProtocolMode::Press => (button(b), true),
        MouseEventKind::Drag(b)
            if matches!(
                mode,
                MouseProtocolMode::ButtonMotion | MouseProtocolMode::AnyMotion
            ) =>
        {
            (32 + button(b), false)
        }
        MouseEventKind::Moved if mode == MouseProtocolMode::AnyMotion => (35, false),
        MouseEventKind::ScrollUp => (64, false),
        MouseEventKind::ScrollDown => (65, false),
        MouseEventKind::ScrollLeft => (66, false),
        MouseEventKind::ScrollRight => (67, false),
        _ => return Vec::new(),
    };
    let x = event.column.saturating_sub(area.x).min(area.width - 1) + 1;
    let y = event.row.saturating_sub(area.y).min(area.height - 1) + 1;
    let flags = mods(event.modifiers) * 4;
    match screen.mouse_protocol_encoding() {
        MouseProtocolEncoding::Sgr => format!(
            "\x1b[<{};{x};{y}{}",
            button_code + flags,
            if release { 'm' } else { 'M' }
        )
        .into_bytes(),
        encoding => {
            let code = if release { 3 } else { button_code };
            let mut out = vec![27, b'[', b'M', 32 + code + flags];
            for coordinate in [x, y] {
                let encoded = 32 + u32::from(coordinate);
                if encoding == MouseProtocolEncoding::Utf8 {
                    if let Some(c) = char::from_u32(encoded) {
                        out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                    } else {
                        return Vec::new();
                    }
                } else if let Ok(byte) = u8::try_from(encoded) {
                    out.push(byte);
                } else {
                    return Vec::new();
                }
            }
            out
        }
    }
}
