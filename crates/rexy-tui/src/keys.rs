use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(crate) fn list_navigation(mut key: KeyEvent) -> KeyEvent {
    if key.modifiers == KeyModifiers::CONTROL {
        key.code = match key.code {
            KeyCode::Char('n') => KeyCode::Down,
            KeyCode::Char('p') => KeyCode::Up,
            _ => return key,
        };
        key.modifiers = KeyModifiers::NONE;
    }
    key
}
