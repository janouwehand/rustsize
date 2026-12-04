//! View state and the adapter boundary to the scan engine.
//!
//! `rustsize-core` publishes `ViewportSnapshot` rows keyed by
//! `EntryId { volume, record, sequence }`. The CLI converts those into the
//! [`ViewSnapshot`] / [`ViewEntry`] values below (see [`EntryId::new`]) and
//! hands them to [`BrowserState::apply_snapshot`]. That conversion is the
//! only coupling point, keeping this crate independent of the engine.

use std::cell::Cell;
use std::cmp::Ordering;
use std::ops::Range;
use std::path::PathBuf;
use std::time::Duration;

use ratatui::layout::Rect;

use crate::input::Action;
use crate::menu::ActionMenu;
use crate::prompt::PathPrompt;
use crate::search::{SearchOutcome, SearchState};

/// Stable row identity. `volume`, `record` and `sequence` identify the MFT
/// record used for navigation; `name_index` distinguishes the several names a
/// record can have (hardlinks, DOS aliases) so that selection addresses one
/// visible row.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct EntryId {
    pub volume: u64,
    pub record: u64,
    pub sequence: u16,
    pub name_index: usize,
}

impl EntryId {
    pub const fn new(volume: u64, record: u64, sequence: u16) -> Self {
        Self {
            volume,
            record,
            sequence,
            name_index: 0,
        }
    }

    pub const fn with_name_index(
        volume: u64,
        record: u64,
        sequence: u16,
        name_index: usize,
    ) -> Self {
        Self {
            volume,
            record,
            sequence,
            name_index,
        }
    }
}

/// One directory child as shown in the browser.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewEntry {
    pub id: EntryId,
    pub name: String,
    pub is_dir: bool,
    /// Attributed contribution within the current scope. Non-canonical link
    /// rows carry zero here.
    pub logical: u64,
    pub allocated: u64,
    pub file_count: u64,
    /// `0` canonical, `1` hardlink alias, `2` DOS alias. See the accounting
    /// contract in the specification (section 6).
    pub link_status: u8,
    /// Logical size of the underlying file, shown in details. For canonical
    /// rows this matches [`Self::logical`]; link rows describe the real file.
    pub details_logical: u64,
    /// Allocated size of the underlying file, shown in details.
    pub details_allocated: u64,
}

impl ViewEntry {
    pub const LINK_CANONICAL: u8 = 0;
    pub const LINK_HARDLINK: u8 = 1;
    pub const LINK_DOS_ALIAS: u8 = 2;

    pub fn new(
        id: EntryId,
        name: impl Into<String>,
        is_dir: bool,
        logical: u64,
        allocated: u64,
        file_count: u64,
    ) -> Self {
        Self {
            id,
            name: name.into(),
            is_dir,
            logical,
            allocated,
            file_count,
            link_status: Self::LINK_CANONICAL,
            details_logical: logical,
            details_allocated: allocated,
        }
    }

    /// Whether this row is the deterministic in-scope owner of the file.
    pub fn is_canonical(&self) -> bool {
        self.link_status == Self::LINK_CANONICAL
    }

    pub fn value(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Allocated => self.allocated,
            Metric::Logical => self.logical,
        }
    }
}

/// One matching path in the search view.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SearchEntry {
    pub id: EntryId,
    pub name: String,
    /// Path relative to the search root, components joined with `\`.
    pub path: String,
    pub is_dir: bool,
    pub logical: u64,
    pub allocated: u64,
    pub file_count: u64,
}

impl SearchEntry {
    pub fn value(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Allocated => self.allocated,
            Metric::Logical => self.logical,
        }
    }
}

/// Answer to one search request.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SearchResult {
    pub query: String,
    pub entries: Vec<SearchEntry>,
    /// Total number of matches, which can exceed `entries.len()`.
    pub total: usize,
    pub truncated: bool,
    pub error: Option<String>,
}

/// Active accounting metric.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Metric {
    #[default]
    Allocated,
    Logical,
}

impl Metric {
    pub fn toggled(self) -> Self {
        match self {
            Self::Allocated => Self::Logical,
            Self::Logical => Self::Allocated,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Allocated => "Allocated",
            Self::Logical => "Logical",
        }
    }
}

/// Sort key cycled by `S`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SortField {
    #[default]
    Size,
    Name,
    Files,
}

impl SortField {
    pub fn label(self) -> &'static str {
        match self {
            Self::Size => "Size",
            Self::Name => "Name",
            Self::Files => "Files",
        }
    }
}

/// Sort state including direction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sort {
    pub field: SortField,
    pub descending: bool,
}

impl Default for Sort {
    fn default() -> Self {
        Self {
            field: SortField::Size,
            descending: true,
        }
    }
}

impl Sort {
    /// Size desc -> size asc -> name asc -> name desc -> files desc -> files asc.
    pub fn cycle(&mut self) {
        *self = match (self.field, self.descending) {
            (SortField::Size, true) => Self {
                field: SortField::Size,
                descending: false,
            },
            (SortField::Size, false) => Self {
                field: SortField::Name,
                descending: false,
            },
            (SortField::Name, false) => Self {
                field: SortField::Name,
                descending: true,
            },
            (SortField::Name, true) => Self {
                field: SortField::Files,
                descending: true,
            },
            (SortField::Files, true) => Self {
                field: SortField::Files,
                descending: false,
            },
            (SortField::Files, false) => Self {
                field: SortField::Size,
                descending: true,
            },
        };
    }
}

/// Views reachable with `Tab`: the browser list, search results and largest files.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ViewMode {
    #[default]
    List,
    Search,
    Largest,
}

impl ViewMode {
    pub fn cycle_next(self) -> Self {
        match self {
            Self::List => Self::Search,
            Self::Search => Self::Largest,
            Self::Largest => Self::List,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Search => "Search",
            Self::Largest => "Largest files",
        }
    }
}

/// Scan lifecycle as far as the UI needs to know.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScanState {
    #[default]
    Scanning,
    Complete,
    /// Best-effort live scan that finished with rejected or unresolved
    /// records. Results are browsable; this is a warning, not a failure.
    Partial,
    Error,
}

impl ScanState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Scanning => "SCANNING",
            Self::Complete => "COMPLETE",
            Self::Partial => "PARTIAL",
            Self::Error => "ERROR",
        }
    }
}

/// Scan progress and counters rendered in the status/progress footer.
#[derive(Clone, Debug)]
pub struct ScanStats {
    pub state: ScanState,
    pub phase: Option<String>,
    pub discovered_allocated: u64,
    pub discovered_logical: u64,
    pub elapsed: Duration,
    pub records_done: u64,
    pub records_total: Option<u64>,
    pub unresolved: u64,
    pub skipped: u64,
    pub rate_per_second: u64,
    pub error: Option<String>,
    /// Per-reason record counts shown by the diagnostics overlay (spec 5.3
    /// and 10). The CLI worker populates this; the TUI only reads it.
    ///
    /// Expected shape: one `(reason, count)` entry per non-zero reason, where
    /// `reason` is a display label mirrored from the `rustsize-ntfs` `Reason`
    /// variants (`Malformed`, `Io`, `DuplicateAttribute`, `InvalidReference`,
    /// `Cycle`, `Incomplete`, `ResourceLimit`). Prefix the label with
    /// `rejected: ` or `unresolved: ` to place it in the matching diagnostics
    /// section, e.g. `("rejected: Malformed", 12)` or
    /// `("unresolved: Incomplete", 3)`. Unprefixed labels are listed under
    /// "Other reasons". An empty vector means no breakdown is available and
    /// the overlay shows a neutral note instead of a table.
    pub reasons: Vec<(String, u64)>,
}

impl Default for ScanStats {
    fn default() -> Self {
        Self {
            state: ScanState::Scanning,
            phase: None,
            discovered_allocated: 0,
            discovered_logical: 0,
            elapsed: Duration::ZERO,
            records_done: 0,
            records_total: None,
            unresolved: 0,
            skipped: 0,
            rate_per_second: 0,
            error: None,
            reasons: Vec::new(),
        }
    }
}

impl ScanStats {
    pub fn discovered(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Allocated => self.discovered_allocated,
            Metric::Logical => self.discovered_logical,
        }
    }

    /// State used for presentation, refining a raw `Error` frame into `Partial`
    /// when it carries best-effort live-scan counters (spec 5.4).
    ///
    /// The adapter maps the engine's `PartialError` phase onto `ScanState::Error`
    /// because a partial scan is not clean completion. That phase also covers
    /// fatal starts such as access denied or a malformed stream, so this
    /// distinction requires accepted records plus skip/unresolved counters:
    /// a scan that finished a read and kept results is a warning, while a fatal
    /// failure produced none. `Cancelled` frames stay `Error`.
    pub fn display_state(&self) -> ScanState {
        let best_effort = self.state == ScanState::Error
            && self.phase.as_deref() == Some("PartialError")
            && self.records_done > 0
            && (self.skipped > 0 || self.unresolved > 0);
        if best_effort {
            ScanState::Partial
        } else {
            self.state
        }
    }

    /// Short one-line explanation of a best-effort partial result. The full
    /// engine message stays available through the diagnostics overlay, so this
    /// line never repeats the long raw error (which would overflow one row).
    pub fn partial_note(&self) -> String {
        let access_denied = self.error.as_deref().is_some_and(|error| {
            let error = error.to_ascii_lowercase();
            error.contains("access is denied") || error.contains("access denied")
        });
        if access_denied {
            "Limited access; scanned with traversal".to_string()
        } else {
            format!(
                "Scan incomplete; rejected {}, unresolved {}",
                self.skipped, self.unresolved
            )
        }
    }
}

/// One coherent viewport snapshot for the current directory.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ViewSnapshot {
    pub breadcrumb: Vec<String>,
    pub entries: Vec<ViewEntry>,
    pub total_logical: u64,
    pub total_allocated: u64,
}

impl ViewSnapshot {
    /// Build a snapshot and derive totals from the supplied rows.
    pub fn with_entries(breadcrumb: Vec<String>, entries: Vec<ViewEntry>) -> Self {
        let mut total_logical = 0u64;
        let mut total_allocated = 0u64;
        for entry in &entries {
            total_logical = total_logical.saturating_add(entry.logical);
            total_allocated = total_allocated.saturating_add(entry.allocated);
        }
        Self {
            breadcrumb,
            entries,
            total_logical,
            total_allocated,
        }
    }

    pub fn total(&self, metric: Metric) -> u64 {
        match metric {
            Metric::Allocated => self.total_allocated,
            Metric::Logical => self.total_logical,
        }
    }
}

/// A snapshot plus the counters that arrived with it.
#[derive(Clone, Debug)]
pub struct SnapshotFrame {
    pub snapshot: ViewSnapshot,
    pub stats: ScanStats,
    /// Optional subdued line rendered under the breadcrumb, e.g. the MFT
    /// volume-versus-scope explanation (spec 2.1). Empty hides the line.
    pub scope_note: String,
    /// Largest-file rankings for the current scope, one list per metric.
    pub largest_logical: Vec<ViewEntry>,
    pub largest_allocated: Vec<ViewEntry>,
}

/// Adapter implemented by the CLI around the index worker.
pub trait BrowserDataSource {
    /// Return the newest frame, or `None` when nothing changed.
    fn poll(&mut self) -> Option<SnapshotFrame>;

    /// Ask the source to resolve a search query. The default ignores it.
    fn request_search(&mut self, _query: String) {}

    /// Return the newest search answer, or `None` when nothing is ready.
    fn poll_search(&mut self) -> Option<SearchResult> {
        None
    }
}

/// Map a screen row to an entry index, respecting the visible area and offset.
pub fn row_at(rows: Rect, offset: usize, y: u16, len: usize) -> Option<usize> {
    if rows.width == 0 || y < rows.y || y.saturating_sub(rows.y) >= rows.height {
        return None;
    }
    let index = offset.checked_add(usize::from(y - rows.y))?;
    (index < len).then_some(index)
}

/// Browser state. Navigation is expressed through stable [`EntryId`] values so
/// incoming batches can re-sort without losing the selection.
#[derive(Clone, Debug)]
pub struct BrowserState {
    pub root_path: PathBuf,
    pub menu: Option<ActionMenu>,
    pub show_details: bool,
    pub notice: Option<String>,
    pub breadcrumb: Vec<String>,
    pub entries: Vec<ViewEntry>,
    pub selected: Option<EntryId>,
    pub offset: usize,
    /// Area occupied by rows in the most recent render.
    pub rows_area: Rect,
    pub metric: Metric,
    pub sort: Sort,
    pub view: ViewMode,
    pub stats: ScanStats,
    pub show_help: bool,
    pub show_diagnostics: bool,
    /// Authoritative known totals for the current directory, used for SHARE.
    pub total_logical: u64,
    pub total_allocated: u64,
    /// Optional subdued line under the breadcrumb (spec 2.1).
    pub scope_note: String,
    /// Full detail behind the engine-fallback note. It is never drawn inline;
    /// the diagnostics overlay shows it so the one-line notice and the scope
    /// line can stay short.
    pub engine_note: Option<String>,
    /// Largest-file rankings supplied with each frame.
    pub largest_logical: Vec<ViewEntry>,
    pub largest_allocated: Vec<ViewEntry>,
    pub largest_selected: Option<EntryId>,
    pub largest_offset: usize,
    /// Search editor and result list (spec 2.3, `/`).
    pub search: SearchState,
    /// Updated on every render and used by Page Up/Page Down.
    pub viewport_rows: usize,
}

impl Default for BrowserState {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserState {
    pub fn new() -> Self {
        Self {
            root_path: PathBuf::new(),
            menu: None,
            show_details: false,
            notice: None,
            breadcrumb: Vec::new(),
            entries: Vec::new(),
            selected: None,
            offset: 0,
            rows_area: Rect::default(),
            metric: Metric::default(),
            sort: Sort::default(),
            view: ViewMode::default(),
            stats: ScanStats::default(),
            show_help: false,
            show_diagnostics: false,
            total_logical: 0,
            total_allocated: 0,
            scope_note: String::new(),
            engine_note: None,
            largest_logical: Vec::new(),
            largest_allocated: Vec::new(),
            largest_selected: None,
            largest_offset: 0,
            search: SearchState::default(),
            viewport_rows: 10,
        }
    }

    /// Replace the visible directory contents while preserving selection.
    pub fn apply_snapshot(&mut self, snapshot: ViewSnapshot, stats: ScanStats) {
        let ViewSnapshot {
            breadcrumb,
            entries,
            total_logical,
            total_allocated,
        } = snapshot;
        self.breadcrumb = breadcrumb;
        self.entries = entries;
        self.stats = stats;
        if total_logical == 0 && total_allocated == 0 && !self.entries.is_empty() {
            self.total_logical = self
                .entries
                .iter()
                .fold(0u64, |acc, e| acc.saturating_add(e.logical));
            self.total_allocated = self
                .entries
                .iter()
                .fold(0u64, |acc, e| acc.saturating_add(e.allocated));
        } else {
            self.total_logical = total_logical;
            self.total_allocated = total_allocated;
        }
        self.sort_entries();
        self.ensure_selection();
        self.clamp_offset();
    }

    pub fn apply_stats(&mut self, stats: ScanStats) {
        self.stats = stats;
    }

    /// Pull one frame from a data source. Returns `true` when a frame applied.
    pub fn poll_source(&mut self, source: &mut dyn BrowserDataSource) -> bool {
        if let Some(result) = source.poll_search() {
            self.search.apply_result(result, self.sort, self.metric);
        }
        if let Some(frame) = source.poll() {
            let SnapshotFrame {
                snapshot,
                stats,
                scope_note,
                largest_logical,
                largest_allocated,
            } = frame;
            self.scope_note = scope_note;
            self.largest_logical = largest_logical;
            self.largest_allocated = largest_allocated;
            self.ensure_largest_selection();
            self.apply_snapshot(snapshot, stats);
            true
        } else {
            false
        }
    }

    pub fn total(&self) -> u64 {
        match self.metric {
            Metric::Allocated => self.total_allocated,
            Metric::Logical => self.total_logical,
        }
    }

    pub fn selected_index(&self) -> Option<usize> {
        let id = self.selected?;
        self.entries.iter().position(|entry| entry.id == id)
    }

    /// Select a row if it exists.
    pub fn select_index(&mut self, index: usize) {
        if let Some(entry) = self.entries.get(index) {
            self.selected = Some(entry.id);
        }
    }

    pub fn selected_entry(&self) -> Option<&ViewEntry> {
        if self.view == ViewMode::Largest {
            self.largest_selected_index()
                .map(|index| &self.largest_entries()[index])
        } else {
            self.selected_index().map(|index| &self.entries[index])
        }
    }

    /// The selected row as a plain entry, including search hits. Search rows
    /// are owned because their path presentation differs from the list rows.
    pub fn selection(&self) -> Option<ViewEntry> {
        match self.view {
            ViewMode::Search => self.search.selected_entry().map(|entry| {
                ViewEntry::new(
                    entry.id,
                    entry.name.clone(),
                    entry.is_dir,
                    entry.logical,
                    entry.allocated,
                    entry.file_count,
                )
            }),
            ViewMode::Largest => self
                .largest_selected_index()
                .map(|index| self.largest_entries()[index].clone()),
            ViewMode::List => self
                .selected_index()
                .map(|index| self.entries[index].clone()),
        }
    }

    /// Full filesystem path of the selection in the active view.
    pub fn selection_path(&self) -> Option<PathBuf> {
        match self.view {
            ViewMode::Search => self
                .search
                .selected_entry()
                .map(|entry| self.root_path.join(&entry.path)),
            ViewMode::Largest => self
                .selection()
                .map(|entry| self.root_path.join(&entry.name)),
            ViewMode::List => self.selection().map(|entry| self.path_for(&entry)),
        }
    }

    /// Derive the entry path; breadcrumb[0] is a display label, not a path component.
    pub fn path_for(&self, entry: &ViewEntry) -> PathBuf {
        let mut path = self.root_path.clone();
        for component in self.breadcrumb.iter().skip(1) {
            path.push(component);
        }
        path.push(&entry.name);
        path
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.selection_path()
    }

    pub fn largest_entries(&self) -> &[ViewEntry] {
        match self.metric {
            Metric::Logical => &self.largest_logical,
            Metric::Allocated => &self.largest_allocated,
        }
    }

    pub fn largest_selected_index(&self) -> Option<usize> {
        let id = self.largest_selected?;
        self.largest_entries()
            .iter()
            .position(|entry| entry.id == id)
    }

    fn ensure_largest_selection(&mut self) {
        if self.largest_selected_index().is_none() {
            self.largest_selected = self.largest_entries().first().map(|entry| entry.id);
        }
        if self.largest_selected.is_none() {
            self.largest_offset = 0;
        }
    }

    fn move_largest(&mut self, delta: isize) {
        let len = self.largest_entries().len();
        if len == 0 {
            return;
        }
        let current = self.largest_selected_index().unwrap_or(0);
        let next = current.saturating_add_signed(delta).min(len - 1);
        self.largest_selected = Some(self.largest_entries()[next].id);
    }

    pub fn largest_visible_range(&mut self, rows: usize) -> Range<usize> {
        let rows = rows.max(1);
        self.viewport_rows = rows;
        let len = self.largest_entries().len();
        if len == 0 {
            self.largest_offset = 0;
            return 0..0;
        }
        let selected = self.largest_selected_index().unwrap_or(0);
        if selected < self.largest_offset {
            self.largest_offset = selected;
        } else if selected >= self.largest_offset + rows {
            self.largest_offset = selected + 1 - rows;
        }
        self.largest_offset = self.largest_offset.min(len.saturating_sub(rows));
        self.largest_offset..(self.largest_offset + rows).min(len)
    }

    /// Open the search view with the query field focused.
    pub fn begin_search(&mut self) {
        self.view = ViewMode::Search;
        self.search.begin();
    }

    /// Close the search editor and return to the list view.
    pub fn end_search(&mut self) {
        self.search.stop_editing();
        if self.view == ViewMode::Search {
            self.view = ViewMode::List;
        }
    }

    pub fn search_editing(&self) -> bool {
        self.view == ViewMode::Search && self.search.is_editing()
    }

    /// Clear search results belonging to a scan that is being replaced.
    pub fn reset_search(&mut self) {
        self.search.clear_results();
    }

    /// Route a raw terminal event while the search query has focus.
    pub fn handle_search_event(&mut self, event: crossterm::event::Event) -> SearchOutcome {
        self.search.handle_event(event)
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

    pub fn page(&mut self, direction: isize) {
        let step = self.viewport_rows.max(1) as isize;
        self.move_by(direction * step);
    }

    /// Compute the visible row range, keeping the selection on screen.
    pub fn visible_range(&mut self, rows: usize) -> Range<usize> {
        let rows = rows.max(1);
        self.viewport_rows = rows;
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
        let max_offset = self.entries.len().saturating_sub(rows);
        self.offset = self.offset.min(max_offset);
        let end = (self.offset + rows).min(self.entries.len());
        self.offset..end
    }

    /// Apply local actions. Application actions such as Enter, Back, Quit and
    /// volume switching are handled by the CLI and return `false` here.
    pub fn apply(&mut self, action: Action) -> bool {
        self.notice = None;
        // The details overlay is modal: only Escape leaves it. The CLI handles
        // Quit before local actions, so the application can still be exited.
        if self.show_details && action != Action::Escape {
            return true;
        }
        if self.view == ViewMode::Search {
            match action {
                Action::Up => {
                    self.search.move_by(-1);
                    return true;
                }
                Action::Down => {
                    self.search.move_by(1);
                    return true;
                }
                Action::Home => {
                    self.search.home();
                    return true;
                }
                Action::End => {
                    self.search.end();
                    return true;
                }
                Action::PageUp => {
                    self.search.move_by(-(self.viewport_rows.max(1) as isize));
                    return true;
                }
                Action::PageDown => {
                    self.search.move_by(self.viewport_rows.max(1) as isize);
                    return true;
                }
                Action::Search | Action::Enter => {
                    self.search.begin();
                    return true;
                }
                Action::Back => {
                    self.end_search();
                    return true;
                }
                _ => {}
            }
        }
        if self.view == ViewMode::Largest {
            match action {
                Action::Up => {
                    self.move_largest(-1);
                    return true;
                }
                Action::Down => {
                    self.move_largest(1);
                    return true;
                }
                Action::Home => {
                    self.largest_selected = self.largest_entries().first().map(|e| e.id);
                    self.largest_offset = 0;
                    return true;
                }
                Action::End => {
                    self.largest_selected = self.largest_entries().last().map(|e| e.id);
                    return true;
                }
                Action::PageUp => {
                    self.move_largest(-(self.viewport_rows.max(1) as isize));
                    return true;
                }
                Action::PageDown => {
                    self.move_largest(self.viewport_rows.max(1) as isize);
                    return true;
                }
                Action::Back
                    if !self.menu_active() && !self.show_help && !self.show_diagnostics =>
                {
                    self.view = ViewMode::List;
                    return true;
                }
                _ => {}
            }
        }
        match action {
            Action::Actions => {
                self.open_menu();
                true
            }
            Action::Up => {
                self.move_by(-1);
                true
            }
            Action::Down => {
                self.move_by(1);
                true
            }
            Action::Home => {
                self.home();
                true
            }
            Action::End => {
                self.end();
                true
            }
            Action::PageUp => {
                self.page(-1);
                true
            }
            Action::PageDown => {
                self.page(1);
                true
            }
            Action::CycleView => {
                self.view = self.view.cycle_next();
                self.search.stop_editing();
                if self.view == ViewMode::Search {
                    self.search.begin();
                }
                true
            }
            Action::Search => {
                self.begin_search();
                true
            }
            Action::Largest => {
                self.view = ViewMode::Largest;
                true
            }
            Action::Sort => {
                self.sort.cycle();
                self.sort_entries();
                self.search.sort(self.sort, self.metric);
                true
            }
            Action::Metric => {
                self.metric = self.metric.toggled();
                self.sort_entries();
                self.ensure_largest_selection();
                self.search.sort(self.sort, self.metric);
                true
            }
            Action::Help => {
                self.close_menu();
                self.show_details = false;
                self.show_help = !self.show_help;
                if self.show_help {
                    self.show_diagnostics = false;
                }
                true
            }
            Action::Diagnostics => {
                self.close_menu();
                self.show_details = false;
                self.show_diagnostics = !self.show_diagnostics;
                if self.show_diagnostics {
                    self.show_help = false;
                }
                true
            }
            Action::Escape => {
                if self.menu_active() {
                    self.close_menu();
                    true
                } else if self.show_details {
                    self.show_details = false;
                    true
                } else if self.show_diagnostics {
                    self.show_diagnostics = false;
                    true
                } else if self.show_help {
                    self.show_help = false;
                    true
                } else if self.view != ViewMode::List {
                    self.search.stop_editing();
                    self.view = ViewMode::List;
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn sort_entries(&mut self) {
        let sort = self.sort;
        let metric = self.metric;
        self.entries
            .sort_by(|a, b| compare_entries(a, b, sort, metric));
    }

    fn ensure_selection(&mut self) {
        if self.entries.is_empty() {
            self.selected = None;
            self.offset = 0;
            return;
        }
        let still_present = self
            .selected
            .is_some_and(|id| self.entries.iter().any(|entry| entry.id == id));
        if !still_present {
            self.selected = Some(self.entries[0].id);
        }
    }

    fn clamp_offset(&mut self) {
        let max_offset = self.entries.len().saturating_sub(self.viewport_rows.max(1));
        self.offset = self.offset.min(max_offset);
    }
}

fn compare_entries(a: &ViewEntry, b: &ViewEntry, sort: Sort, metric: Metric) -> Ordering {
    let base = match sort.field {
        SortField::Size => a.value(metric).cmp(&b.value(metric)),
        SortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortField::Files => a.file_count.cmp(&b.file_count),
    };
    let ordered = if sort.descending {
        base.reverse()
    } else {
        base
    };
    ordered.then_with(|| a.id.cmp(&b.id))
}

/// Engine hint shown by the picker.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ScanMode {
    #[default]
    Auto,
    Mft,
    Traversal,
}

impl ScanMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Mft => "MFT",
            Self::Traversal => "Traversal",
        }
    }
}

/// A mounted volume row in the picker.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Volume {
    pub mount: String,
    pub label: String,
    pub filesystem: String,
    pub total: u64,
    pub free: u64,
    pub mode: ScanMode,
    /// Overrides the default explanatory note when set.
    pub note: Option<String>,
}

impl Volume {
    pub fn new(
        mount: impl Into<String>,
        label: impl Into<String>,
        filesystem: impl Into<String>,
        total: u64,
        free: u64,
    ) -> Self {
        Self {
            mount: mount.into(),
            label: label.into(),
            filesystem: filesystem.into(),
            total,
            free,
            mode: ScanMode::Auto,
            note: None,
        }
    }

    pub fn used(&self) -> u64 {
        self.total.saturating_sub(self.free)
    }

    pub fn status_note(&self) -> String {
        if let Some(note) = &self.note {
            return note.clone();
        }
        match self.mode {
            ScanMode::Mft => "MFT accelerated / elevation may be required".to_string(),
            ScanMode::Traversal => "Directory traversal scan".to_string(),
            ScanMode::Auto => "Automatic engine selection".to_string(),
        }
    }
}

/// Result of activating the picker.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PickerChoice {
    Volume(usize),
    CustomDirectory,
}

/// Volume picker state. The caller supplies the discovered volumes.
#[derive(Clone, Debug)]
pub struct PickerState {
    pub volumes: Vec<Volume>,
    pub selected: usize,
    /// Rendered picker rows, including the separator before the custom row.
    pub rows_area: Cell<Rect>,
    pub custom_dir: Option<String>,
    /// Open inline path prompt, if any. See [`crate::prompt`].
    pub prompt: Option<PathPrompt>,
    pub version: String,
}

impl PickerState {
    pub fn new(volumes: Vec<Volume>) -> Self {
        let selected = volumes
            .iter()
            .position(|volume| volume.mount.eq_ignore_ascii_case("C:"))
            .unwrap_or(0);
        Self {
            volumes,
            selected,
            rows_area: Cell::new(Rect::default()),
            custom_dir: None,
            prompt: None,
            version: "0.1.0".to_string(),
        }
    }

    pub fn row_count(&self) -> usize {
        self.volumes.len() + 1
    }

    /// Map a visible picker cell to its selection index.
    pub fn row_at(&self, column: u16, row: u16) -> Option<usize> {
        let area = self.rows_area.get();
        if column < area.x || column.saturating_sub(area.x) >= area.width {
            return None;
        }
        let index = row_at(area, 0, row, self.volumes.len().saturating_add(2))?;
        if index < self.volumes.len() {
            Some(index)
        } else if index == self.volumes.len() + 1 {
            Some(self.volumes.len())
        } else {
            None
        }
    }

    pub fn select_index(&mut self, index: usize) {
        if index < self.row_count() {
            self.selected = index;
        }
    }

    pub fn is_custom_selected(&self) -> bool {
        self.selected == self.volumes.len()
    }

    pub fn selected_volume(&self) -> Option<&Volume> {
        self.volumes.get(self.selected)
    }

    pub fn choice(&self) -> PickerChoice {
        if self.is_custom_selected() {
            PickerChoice::CustomDirectory
        } else {
            PickerChoice::Volume(self.selected)
        }
    }

    pub fn move_by(&mut self, delta: isize) {
        let last = self.row_count().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, last) as usize;
    }

    /// Local navigation only; Enter/Escape are handled by the CLI.
    pub fn apply(&mut self, action: Action) -> bool {
        match action {
            Action::Up => {
                self.move_by(-1);
                true
            }
            Action::Down => {
                self.move_by(1);
                true
            }
            Action::Home => {
                self.selected = 0;
                true
            }
            Action::End => {
                self.selected = self.row_count().saturating_sub(1);
                true
            }
            _ => false,
        }
    }
}

impl Default for PickerState {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(record: u64, name: &str, allocated: u64) -> ViewEntry {
        ViewEntry::new(EntryId::new(1, record, 1), name, true, 0, allocated, 1)
    }

    #[test]
    fn sorts_and_preserves_selection_by_id() {
        let mut state = BrowserState::new();
        let entries = vec![
            entry(1, "beta", 20),
            entry(2, "Alpha", 50),
            entry(3, "gamma", 10),
        ];
        state.apply_snapshot(
            ViewSnapshot::with_entries(vec!["C:\\".into()], entries),
            ScanStats::default(),
        );
        assert_eq!(state.entries[0].id, EntryId::new(1, 2, 1));
        state.move_by(1);
        state.move_by(1);
        let selected = state.selected;
        assert_eq!(selected, Some(EntryId::new(1, 3, 1)));

        // Incoming batch re-sorted by name; selection follows the identity.
        state.apply(Action::Sort); // size ascending
        state.apply(Action::Sort); // name ascending
        assert_eq!(state.selected, selected);
        assert_eq!(state.entries[0].name, "Alpha");
    }

    #[test]
    fn keeps_selection_visible_when_scrolling() {
        let mut state = BrowserState::new();
        let entries = (0..40)
            .map(|i| entry(i, &format!("dir{i:02}"), 100 - i))
            .collect();
        state.apply_snapshot(
            ViewSnapshot::with_entries(vec![], entries),
            ScanStats::default(),
        );
        state.end();
        assert_eq!(state.visible_range(5), 35..40);
        state.home();
        assert_eq!(state.visible_range(5), 0..5);
    }

    #[test]
    fn empty_snapshot_clears_selection() {
        let mut state = BrowserState::new();
        state.apply_snapshot(ViewSnapshot::default(), ScanStats::default());
        assert!(state.selected.is_none());
        assert_eq!(state.visible_range(10), 0..0);
    }

    #[test]
    fn partial_only_when_best_effort_scan_produced_results() {
        let mut stats = ScanStats {
            state: ScanState::Error,
            phase: Some("PartialError".into()),
            records_done: 182_492,
            skipped: 438,
            unresolved: 6,
            ..ScanStats::default()
        };
        assert_eq!(stats.display_state(), ScanState::Partial);

        // Fatal start: same phase but no accepted records.
        stats.records_done = 0;
        assert_eq!(stats.display_state(), ScanState::Error);

        // Cancelled is a fatal abort even with counters.
        stats.records_done = 182_492;
        stats.phase = Some("Cancelled".into());
        assert_eq!(stats.display_state(), ScanState::Error);

        // Clean completion stays complete.
        stats.state = ScanState::Complete;
        stats.phase = Some("Complete".into());
        assert_eq!(stats.display_state(), ScanState::Complete);
    }

    #[test]
    fn picker_defaults_to_c_and_moves_to_custom() {
        let volumes = vec![
            Volume::new("D:", "Data", "NTFS", 100, 40),
            Volume::new("C:", "Windows", "NTFS", 100, 40),
        ];
        let mut picker = PickerState::new(volumes);
        assert_eq!(picker.selected, 1);
        picker.apply(Action::Down);
        assert!(picker.is_custom_selected());
        assert_eq!(picker.choice(), PickerChoice::CustomDirectory);
        picker.apply(Action::Up);
        assert_eq!(picker.choice(), PickerChoice::Volume(1));
    }
}
