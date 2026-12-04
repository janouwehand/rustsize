//! State and event routing for the selected entry's action menu.

use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::layout::Rect;

use crate::model::{row_at, BrowserState, ViewEntry};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    Details,
    Reveal,
    Open,
    CopyPath,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MenuItem {
    pub action: MenuAction,
    pub label: &'static str,
    pub hotkey: char,
}

pub const FILE_ITEMS: &[MenuItem] = &[
    MenuItem {
        action: MenuAction::Reveal,
        label: "Reveal in Explorer",
        hotkey: 'r',
    },
    MenuItem {
        action: MenuAction::Open,
        label: "Open",
        hotkey: 'o',
    },
    MenuItem {
        action: MenuAction::Details,
        label: "Details",
        hotkey: 'd',
    },
    MenuItem {
        action: MenuAction::CopyPath,
        label: "Copy path",
        hotkey: 'c',
    },
];

pub const DIR_ITEMS: &[MenuItem] = &[
    MenuItem {
        action: MenuAction::Reveal,
        label: "Reveal in Explorer",
        hotkey: 'r',
    },
    MenuItem {
        action: MenuAction::Open,
        label: "Open in Explorer",
        hotkey: 'o',
    },
    MenuItem {
        action: MenuAction::Details,
        label: "Details",
        hotkey: 'd',
    },
    MenuItem {
        action: MenuAction::CopyPath,
        label: "Copy path",
        hotkey: 'c',
    },
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActionMenu {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub selected: usize,
    pub rows_area: Rect,
}

impl ActionMenu {
    pub fn new(entry: &ViewEntry, path: PathBuf) -> Self {
        Self {
            name: entry.name.clone(),
            path,
            is_dir: entry.is_dir,
            selected: 0,
            rows_area: Rect::default(),
        }
    }

    pub fn items(&self) -> &'static [MenuItem] {
        if self.is_dir {
            DIR_ITEMS
        } else {
            FILE_ITEMS
        }
    }

    pub fn selected_action(&self) -> MenuAction {
        self.items()[self.selected.min(self.items().len() - 1)].action
    }

    pub fn move_by(&mut self, delta: isize) {
        self.selected = self
            .selected
            .saturating_add_signed(delta)
            .min(self.items().len() - 1);
    }

    pub fn row_at(&self, column: u16, row: u16) -> Option<usize> {
        if column < self.rows_area.x
            || column.saturating_sub(self.rows_area.x) >= self.rows_area.width
        {
            return None;
        }
        row_at(self.rows_area, 0, row, self.items().len())
    }

    pub fn select_index(&mut self, index: usize) {
        if index < self.items().len() {
            self.selected = index;
        }
    }

    pub fn select_hotkey(&mut self, ch: char) -> Option<MenuAction> {
        let index = self
            .items()
            .iter()
            .position(|item| item.hotkey.eq_ignore_ascii_case(&ch))?;
        self.selected = index;
        Some(self.items()[index].action)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuOutcome {
    Ignored,
    Changed,
    Run(MenuAction),
    Closed,
}

impl BrowserState {
    pub fn menu_active(&self) -> bool {
        self.menu.is_some()
    }

    pub fn open_menu(&mut self) -> bool {
        let Some(entry) = self.selection() else {
            return false;
        };
        let path = self
            .selection_path()
            .unwrap_or_else(|| self.path_for(&entry));
        let menu = ActionMenu::new(&entry, path);
        self.menu = Some(menu);
        self.show_help = false;
        self.show_diagnostics = false;
        self.show_details = false;
        true
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
    }

    pub fn handle_menu_event(&mut self, event: Event) -> MenuOutcome {
        let Event::Key(key) = event else {
            return MenuOutcome::Ignored;
        };
        if key.kind == KeyEventKind::Release {
            return MenuOutcome::Ignored;
        }
        let Some(menu) = self.menu.as_mut() else {
            return MenuOutcome::Ignored;
        };
        match key.code {
            KeyCode::Esc => {
                self.close_menu();
                MenuOutcome::Closed
            }
            KeyCode::Enter => {
                let action = menu.selected_action();
                self.close_menu();
                MenuOutcome::Run(action)
            }
            KeyCode::Up | KeyCode::Char('k') => {
                menu.move_by(-1);
                MenuOutcome::Changed
            }
            KeyCode::Down | KeyCode::Char('j') => {
                menu.move_by(1);
                MenuOutcome::Changed
            }
            KeyCode::Home => {
                menu.selected = 0;
                MenuOutcome::Changed
            }
            KeyCode::End => {
                menu.selected = menu.items().len() - 1;
                MenuOutcome::Changed
            }
            KeyCode::Char(ch) => {
                if let Some(action) = menu.select_hotkey(ch) {
                    self.close_menu();
                    MenuOutcome::Run(action)
                } else {
                    MenuOutcome::Ignored
                }
            }
            _ => MenuOutcome::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Action;
    use crate::model::{EntryId, SearchEntry, ViewMode};
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn entry(name: &str, is_dir: bool) -> ViewEntry {
        ViewEntry::new(EntryId::new(1, 1, 1), name, is_dir, 0, 0, 0)
    }

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    #[test]
    fn paths_and_opening() {
        let mut state = BrowserState::new();
        state.root_path = PathBuf::from(r"C:\dev");
        state.breadcrumb = vec![r"C:\dev (best-effort live scan)".into(), "study".into()];
        let dir = entry("AI200", true);
        let expected = PathBuf::from(r"C:\dev").join("study").join("AI200");
        assert_eq!(state.path_for(&dir), expected);
        assert!(!state.open_menu());
        state.selected = Some(dir.id);
        state.entries.push(dir);
        state.show_help = true;
        state.show_diagnostics = true;
        state.show_details = true;
        assert!(state.open_menu());
        let menu = state.menu.as_ref().unwrap();
        assert_eq!(menu.name, "AI200");
        assert_eq!(menu.path, expected);
        assert_eq!(state.selected_path(), Some(expected));
        assert_eq!(menu.items(), DIR_ITEMS);
        assert!(!state.show_help && !state.show_diagnostics && !state.show_details);
        state.entries[0].is_dir = false;
        assert!(state.open_menu());
        assert_eq!(state.menu.as_ref().unwrap().items(), FILE_ITEMS);
    }

    #[test]
    fn search_selection_targets_the_matching_path() {
        let mut state = BrowserState::new();
        state.root_path = PathBuf::from(r"C:\");
        state.view = ViewMode::Search;
        let hit = SearchEntry {
            id: EntryId::new(1, 77, 1),
            name: "artifacts.vhd".into(),
            path: r"Program Files\WSL\tools\artifacts.vhd".into(),
            is_dir: false,
            logical: 10,
            allocated: 16,
            file_count: 1,
        };
        state.search.selected = Some(hit.id);
        state.search.entries.push(hit);
        // A stale list selection must not leak into the menu.
        let stale = entry("hiberfil.sys", false);
        state.selected = Some(stale.id);
        state.entries.push(stale);

        assert!(state.open_menu());
        let menu = state.menu.as_ref().unwrap();
        assert_eq!(menu.name, "artifacts.vhd");
        assert_eq!(
            menu.path,
            PathBuf::from(r"C:\Program Files\WSL\tools\artifacts.vhd")
        );
        assert_eq!(state.selected_path(), Some(menu.path.clone()));
    }

    #[test]
    fn routes_menu_events() {
        let mut state = BrowserState::new();
        let item = entry("file", false);
        state.selected = Some(item.id);
        state.entries.push(item);
        state.open_menu();
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Up)),
            MenuOutcome::Changed
        );
        assert_eq!(state.menu.as_ref().unwrap().selected, 0);
        assert_eq!(
            state.handle_menu_event(key(KeyCode::End)),
            MenuOutcome::Changed
        );
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Down)),
            MenuOutcome::Changed
        );
        assert_eq!(state.menu.as_ref().unwrap().selected, 3);
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Home)),
            MenuOutcome::Changed
        );
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Char('j'))),
            MenuOutcome::Changed
        );
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Enter)),
            MenuOutcome::Run(MenuAction::Open)
        );
        assert!(!state.menu_active());
        state.open_menu();
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Char('x'))),
            MenuOutcome::Ignored
        );
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Char('R'))),
            MenuOutcome::Run(MenuAction::Reveal)
        );
        state.open_menu();
        assert_eq!(
            state.handle_menu_event(key(KeyCode::Esc)),
            MenuOutcome::Closed
        );
        assert!(!state.menu_active());
        assert_eq!(
            state.handle_menu_event(Event::Resize(1, 1)),
            MenuOutcome::Ignored
        );
    }

    #[test]
    fn escape_layers_and_notice() {
        let mut state = BrowserState::new();
        state.show_details = true;
        state.show_help = true;
        state.notice = Some("old".into());
        assert!(state.apply(Action::Escape));
        assert!(!state.show_details && state.show_help);
        assert_eq!(state.notice, None);
        assert!(state.apply(Action::Escape));
        assert!(!state.show_help);
        assert!(state.apply(Action::Actions));
    }
}
