//! Search view state: an editable query field and the results it produced.
//!
//! The view accepts one or more `*` wildcards separated by `;`, for example
//! `*.jpg;*ano*.p*`. Matching itself lives in `rustsize-core`; this module only
//! owns the terminal interaction and the displayed rows.

use std::ops::Range;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::model::{EntryId, Metric, SearchEntry, SearchResult, Sort, SortField};
use crate::prompt::PathPrompt;

/// Result of feeding one terminal event to an active search editor.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SearchOutcome {
    /// The event did not affect the search field.
    Ignored,
    /// The query or selection changed; redraw.
    Changed,
    /// Enter submitted this query; the caller should run it.
    Submitted(String),
    /// Esc asked to leave the search view.
    Exit,
    /// Tab asked to cycle to the next view.
    CycleView,
    /// Ctrl+C while editing; quit the application.
    Quit,
}

/// Search editor and result list.
#[derive(Clone, Debug, Default)]
pub struct SearchState {
    input: PathPrompt,
    editing: bool,
    pub entries: Vec<SearchEntry>,
    pub selected: Option<EntryId>,
    pub offset: usize,
    pub total: usize,
    pub truncated: bool,
    pub error: Option<String>,
    pub pending: bool,
}

impl SearchState {
    /// Query text exactly as typed.
    pub fn query(&self) -> &str {
        self.input.input()
    }

    /// Cursor byte offset into [`Self::query`], used to draw the caret.
    pub fn input_cursor(&self) -> usize {
        self.input.cursor()
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    /// Focus the query field, keeping the previous text and results.
    pub fn begin(&mut self) {
        self.editing = true;
        self.error = None;
    }

    /// Leave the query field. Results stay available until the view closes.
    pub fn stop_editing(&mut self) {
        self.editing = false;
    }

    /// Mark a submitted query as being resolved by the data source.
    pub fn mark_pending(&mut self) {
        self.pending = true;
        self.error = None;
    }

    /// Drop results that belonged to a previous scan.
    pub fn clear_results(&mut self) {
        self.entries.clear();
        self.selected = None;
        self.offset = 0;
        self.total = 0;
        self.truncated = false;
        self.error = None;
        self.pending = false;
    }

    /// Apply results from the data source. Stale answers for an older query are
    /// dropped so a slow search cannot overwrite a newer one.
    pub fn apply_result(&mut self, result: SearchResult, sort: Sort, metric: Metric) {
        if result.query.trim() != self.input.input().trim() {
            return;
        }
        self.entries = result.entries;
        self.total = result.total;
        self.truncated = result.truncated;
        self.error = result.error;
        self.pending = false;
        self.sort(sort, metric);
        self.ensure_selection();
    }

    /// Re-sort the current results with the browser sort state.
    pub fn sort(&mut self, sort: Sort, metric: Metric) {
        self.entries.sort_by(|a, b| compare(a, b, sort, metric));
    }

    pub fn selected_index(&self) -> Option<usize> {
        let id = self.selected?;
        self.entries.iter().position(|entry| entry.id == id)
    }

    pub fn selected_entry(&self) -> Option<&SearchEntry> {
        self.selected_index().map(|index| &self.entries[index])
    }

    pub fn move_by(&mut self, delta: isize) {
        if self.entries.is_empty() {
            return;
        }
        let last = self.entries.len() - 1;
        let current = self.selected_index().unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, last as isize) as usize;
        self.selected = Some(self.entries[next].id);
    }

    pub fn home(&mut self) {
        if let Some(first) = self.entries.first() {
            self.selected = Some(first.id);
            self.offset = 0;
        }
    }

    pub fn end(&mut self) {
        if let Some(last) = self.entries.last() {
            self.selected = Some(last.id);
        }
    }

    fn ensure_selection(&mut self) {
        if self.entries.is_empty() {
            self.selected = None;
            self.offset = 0;
            return;
        }
        let present = self
            .selected
            .is_some_and(|id| self.entries.iter().any(|entry| entry.id == id));
        if !present {
            self.selected = Some(self.entries[0].id);
            self.offset = 0;
        }
    }

    /// Visible row range, keeping the selection on screen.
    pub fn visible_range(&mut self, rows: usize, viewport_rows: &mut usize) -> Range<usize> {
        let rows = rows.max(1);
        *viewport_rows = rows;
        if self.entries.is_empty() {
            self.offset = 0;
            return 0..0;
        }
        let selected = self.selected_index().unwrap_or(0);
        if selected < self.offset {
            self.offset = selected;
        } else if selected >= self.offset + rows {
            self.offset = selected + 1 - rows;
        }
        self.offset = self.offset.min(self.entries.len().saturating_sub(rows));
        let end = (self.offset + rows).min(self.entries.len());
        self.offset..end
    }

    /// Route a raw terminal event while the query field has focus.
    pub fn handle_event(&mut self, event: Event) -> SearchOutcome {
        match event {
            Event::Paste(text) => {
                self.input.insert_str(&text);
                self.error = None;
                SearchOutcome::Changed
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_key(key),
            _ => SearchOutcome::Ignored,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> SearchOutcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && matches!(key.code, KeyCode::Char('c' | 'C')) {
            return SearchOutcome::Quit;
        }
        if !control {
            match key.code {
                KeyCode::Esc => {
                    self.editing = false;
                    return SearchOutcome::Exit;
                }
                KeyCode::Tab => {
                    self.editing = false;
                    return SearchOutcome::CycleView;
                }
                KeyCode::Enter => {
                    if self.input.input().trim().is_empty() {
                        self.error = Some("Enter a search pattern".to_string());
                        return SearchOutcome::Changed;
                    }
                    self.editing = false;
                    self.pending = true;
                    self.error = None;
                    return SearchOutcome::Submitted(self.input.input().to_string());
                }
                _ => {}
            }
        }
        if self.editing {
            let handled = match key.code {
                KeyCode::Char(ch) if !control && !ch.is_control() => {
                    self.input.insert_char(ch);
                    true
                }
                KeyCode::Backspace => {
                    self.input.backspace();
                    true
                }
                KeyCode::Delete => {
                    self.input.delete();
                    true
                }
                KeyCode::Left => {
                    self.input.move_left();
                    true
                }
                KeyCode::Right => {
                    self.input.move_right();
                    true
                }
                KeyCode::Home => {
                    self.input.home();
                    true
                }
                KeyCode::End => {
                    self.input.end();
                    true
                }
                _ => false,
            };
            if handled {
                self.error = None;
                return SearchOutcome::Changed;
            }
        }
        SearchOutcome::Ignored
    }
}

fn compare(a: &SearchEntry, b: &SearchEntry, sort: Sort, metric: Metric) -> std::cmp::Ordering {
    let base = match sort.field {
        SortField::Size => a.value(metric).cmp(&b.value(metric)),
        SortField::Name => a.path.to_lowercase().cmp(&b.path.to_lowercase()),
        SortField::Files => a.file_count.cmp(&b.file_count),
    };
    let ordered = if sort.descending {
        base.reverse()
    } else {
        base
    };
    ordered.then_with(|| a.id.cmp(&b.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    fn key(code: KeyCode) -> Event {
        Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(state: &mut SearchState, text: &str) {
        for ch in text.chars() {
            state.handle_event(key(KeyCode::Char(ch)));
        }
    }

    fn result(query: &str, entries: Vec<SearchEntry>) -> SearchResult {
        SearchResult {
            query: query.to_string(),
            total: entries.len(),
            entries,
            truncated: false,
            error: None,
        }
    }

    fn hit(record: u64, path: &str, allocated: u64) -> SearchEntry {
        SearchEntry {
            id: EntryId::new(1, record, 1),
            name: path.rsplit('\\').next().unwrap_or(path).to_string(),
            path: path.to_string(),
            is_dir: false,
            logical: allocated,
            allocated,
            file_count: 1,
        }
    }

    #[test]
    fn accepts_wildcards_and_semicolons_then_submits() {
        let mut state = SearchState::default();
        state.begin();
        type_text(&mut state, "*.jpg;*ano*.p*");
        assert_eq!(state.query(), "*.jpg;*ano*.p*");
        assert_eq!(
            state.handle_event(key(KeyCode::Enter)),
            SearchOutcome::Submitted("*.jpg;*ano*.p*".to_string())
        );
        assert!(!state.is_editing());
        assert!(state.pending);
    }

    #[test]
    fn empty_query_is_rejected_before_submitting() {
        let mut state = SearchState::default();
        state.begin();
        assert_eq!(
            state.handle_event(key(KeyCode::Enter)),
            SearchOutcome::Changed
        );
        assert_eq!(state.error.as_deref(), Some("Enter a search pattern"));
        assert!(state.is_editing());
    }

    #[test]
    fn escape_and_tab_leave_the_editor() {
        let mut state = SearchState::default();
        state.begin();
        assert_eq!(state.handle_event(key(KeyCode::Esc)), SearchOutcome::Exit);
        assert!(!state.is_editing());
        state.begin();
        assert_eq!(
            state.handle_event(key(KeyCode::Tab)),
            SearchOutcome::CycleView
        );
    }

    #[test]
    fn applies_results_and_navigates_selection() {
        let mut state = SearchState::default();
        state.begin();
        type_text(&mut state, "*.jpg");
        state.mark_pending();
        state.apply_result(
            result(
                "*.jpg",
                vec![
                    hit(1, "a\\one.jpg", 10),
                    hit(2, "b\\two.jpg", 30),
                    hit(3, "c\\three.jpg", 20),
                ],
            ),
            Sort::default(),
            Metric::Allocated,
        );
        assert_eq!(state.total, 3);
        assert!(!state.pending);
        // Size descending by default.
        assert_eq!(state.entries[0].path, "b\\two.jpg");
        state.move_by(1);
        assert_eq!(state.selected_entry().unwrap().path, "c\\three.jpg");
    }

    #[test]
    fn ignores_results_for_a_stale_query() {
        let mut state = SearchState::default();
        state.begin();
        type_text(&mut state, "new");
        state.mark_pending();
        state.apply_result(
            result("old", vec![hit(1, "old.jpg", 10)]),
            Sort::default(),
            Metric::Allocated,
        );
        assert!(state.entries.is_empty());
        assert!(state.pending, "the new query is still pending");
    }
}
