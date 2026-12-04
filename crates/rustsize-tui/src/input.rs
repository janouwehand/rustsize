//! Keyboard contract from specification 2.3.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Semantic action produced by the key map. Application-level actions such as
/// search, largest files and rescan are included.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Up,
    Down,
    Enter,
    Actions,
    Back,
    Home,
    End,
    PageUp,
    PageDown,
    CycleView,
    Sort,
    Metric,
    Help,
    Diagnostics,
    Search,
    Largest,
    Rescan,
    VolumePicker,
    Escape,
    Quit,
}

/// Translate a crossterm key event into an action.
pub fn action_for_key(key: KeyEvent) -> Option<Action> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('c' | 'C') if control => Some(Action::Quit),
        KeyCode::Char('q' | 'Q') => Some(Action::Quit),
        KeyCode::Char('v' | 'V') => Some(Action::VolumePicker),
        KeyCode::Char('s' | 'S') => Some(Action::Sort),
        KeyCode::Char('m' | 'M') => Some(Action::Metric),
        KeyCode::Char('r' | 'R') => Some(Action::Rescan),
        KeyCode::Char('l' | 'L') => Some(Action::Largest),
        KeyCode::Char('d' | 'D') => Some(Action::Diagnostics),
        KeyCode::Char('o' | 'O') => Some(Action::Actions),
        KeyCode::Char('/') => Some(Action::Search),
        KeyCode::Char('?') => Some(Action::Help),
        KeyCode::Up => Some(Action::Up),
        KeyCode::Down => Some(Action::Down),
        KeyCode::Right | KeyCode::Enter => Some(Action::Enter),
        KeyCode::Left | KeyCode::Backspace => Some(Action::Back),
        KeyCode::Home => Some(Action::Home),
        KeyCode::End => Some(Action::End),
        KeyCode::PageUp => Some(Action::PageUp),
        KeyCode::PageDown => Some(Action::PageDown),
        KeyCode::Tab => Some(Action::CycleView),
        KeyCode::Esc => Some(Action::Escape),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn maps_navigation_keys() {
        assert_eq!(action_for_key(key(KeyCode::Up)), Some(Action::Up));
        assert_eq!(action_for_key(key(KeyCode::Right)), Some(Action::Enter));
        assert_eq!(action_for_key(key(KeyCode::Enter)), Some(Action::Enter));
        assert_eq!(action_for_key(key(KeyCode::Backspace)), Some(Action::Back));
        assert_eq!(
            action_for_key(key(KeyCode::PageDown)),
            Some(Action::PageDown)
        );
        assert_eq!(action_for_key(key(KeyCode::Tab)), Some(Action::CycleView));
        assert_eq!(action_for_key(key(KeyCode::Char('?'))), Some(Action::Help));
    }

    #[test]
    fn maps_letter_keys_case_insensitively() {
        assert_eq!(action_for_key(key(KeyCode::Char('s'))), Some(Action::Sort));
        assert_eq!(
            action_for_key(key(KeyCode::Char('M'))),
            Some(Action::Metric)
        );
        assert_eq!(action_for_key(key(KeyCode::Char('q'))), Some(Action::Quit));
        assert_eq!(
            action_for_key(key(KeyCode::Char('o'))),
            Some(Action::Actions)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('O'))),
            Some(Action::Actions)
        );
        assert_eq!(
            action_for_key(key(KeyCode::Char('D'))),
            Some(Action::Diagnostics)
        );
    }

    #[test]
    fn ignores_releases_and_unknown_keys() {
        let release = KeyEvent {
            kind: KeyEventKind::Release,
            ..key(KeyCode::Up)
        };
        assert_eq!(action_for_key(release), None);
        assert_eq!(action_for_key(key(KeyCode::F(5))), None);
    }
}
