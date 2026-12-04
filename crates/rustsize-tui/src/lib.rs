//! Terminal user interface for RustSize.
//!
//! This crate owns the presentation layer described in the specification:
//! the volume picker (2.1), the live browser (2.2) and the keyboard contract
//! (2.3). It deliberately does not know about NTFS, scanning or the index.
//! The CLI adapts a [`model::BrowserDataSource`] to the scan engine and feeds
//! [`model::ViewSnapshot`] frames into [`model::BrowserState`].
//!
//! # Custom-directory prompt
//!
//! The picker's "Scan a custom directory..." row no longer scans the working
//! directory by itself. Activating the row opens an inline, editable path
//! field held in [`PickerState::prompt`]:
//!
//! 1. On Enter over the custom row, call [`PickerState::open_custom_prompt`].
//! 2. While [`PickerState::prompt_active`] is true, read terminal events with
//!    [`terminal::read_event`] (which also surfaces bracketed paste) and pass
//!    each one to [`PickerState::handle_prompt_event`].
//! 3. Match the returned [`PromptOutcome`]:
//!    - [`PromptOutcome::Accepted`] carries the validated [`std::path::PathBuf`]
//!      to scan; the prompt closes and the accepted text is retained in
//!      [`PickerState::custom_dir`].
//!    - [`PromptOutcome::Canceled`] (Esc) closes the prompt; the picker
//!      selection is unchanged.
//!    - [`PromptOutcome::Quit`] (Ctrl+C while editing) means exit the app.
//!    - [`PromptOutcome::Changed`] / [`PromptOutcome::Ignored`] just redraw.
//!
//! Validation messages are stored in [`PathPrompt::error`] and rendered inline
//! in red with a `✕` marker (ASCII `x`), so the state never depends on colour
//! alone. When the typed path resolves to a volume reported as NTFS,
//! [`PickerState::prompt_mft_note`] supplies the one-line note that MFT mode
//! indexes the whole containing volume.
//!
//! ```no_run
//! use crossterm::event::Event;
//! use rustsize_tui::{PickerState, PromptOutcome};
//!
//! # fn example(picker: &mut PickerState, event: Event) -> Option<std::path::PathBuf> {
//! match picker.handle_prompt_event(event) {
//!     PromptOutcome::Accepted(path) => Some(path),
//!     PromptOutcome::Canceled | PromptOutcome::Changed | PromptOutcome::Ignored => None,
//!     PromptOutcome::Quit => std::process::exit(0),
//! }
//! # }
//! ```

pub mod browser;
pub mod format;
pub mod input;
pub mod menu;
pub mod model;
pub mod picker;
pub mod prompt;
pub mod search;
pub mod terminal;
pub mod theme;

pub use browser::render_browser;
pub use input::{action_for_key, Action};
pub use menu::{ActionMenu, MenuAction, MenuItem, MenuOutcome};
pub use model::{
    BrowserDataSource, BrowserState, EntryId, Metric, PickerChoice, PickerState, ScanMode,
    ScanState, ScanStats, SearchEntry, SearchResult, SnapshotFrame, Sort, SortField, ViewEntry,
    ViewMode, ViewSnapshot, Volume,
};
pub use picker::render_picker;
pub use prompt::{validate_directory, PathPrompt, PromptOutcome};
pub use search::{SearchOutcome, SearchState};
pub use terminal::{read_action, read_event, restore_terminal, TerminalGuard, Tui};
pub use theme::{Glyphs, Theme};
