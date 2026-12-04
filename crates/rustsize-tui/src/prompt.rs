//! Inline path prompt for the picker's "Scan a custom directory..." row.
//!
//! The prompt is part of [`PickerState`]: while [`PickerState::prompt`] is
//! `Some`, the caller should route raw terminal events into
//! [`PickerState::handle_prompt_event`] instead of [`crate::action_for_key`].
//! That method understands editing keys and -- when the terminal enables it --
//! crossterm's [`crossterm::event::Event::Paste`] bracketed-paste events.
//!
//! The caller never needs to inspect the text buffer to learn the result:
//!
//! ```no_run
//! use crossterm::event::Event;
//! use rustsize_tui::{PickerState, PromptOutcome};
//!
//! # fn example(picker: &mut PickerState, event: Event) {
//! match picker.handle_prompt_event(event) {
//!     PromptOutcome::Accepted(path) => {
//!         // Start scanning `path`.
//!     }
//!     PromptOutcome::Canceled => {
//!         // Esc: the prompt closed, the picker selection is unchanged.
//!     }
//!     PromptOutcome::Quit => {
//!         // Ctrl+C while editing: leave the application.
//!     }
//!     PromptOutcome::Changed | PromptOutcome::Ignored => {}
//! }
//! # }
//! ```
//!
//! Open the prompt with [`PickerState::open_custom_prompt`] when the user
//! activates the custom row, or construct a [`PathPrompt`] yourself and assign
//! it to [`PickerState::prompt`].

use std::path::PathBuf;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::model::PickerState;

/// Result of feeding one terminal event to an open path prompt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PromptOutcome {
    /// The event did not affect the prompt.
    Ignored,
    /// The text, cursor or validation state changed; redraw.
    Changed,
    /// Enter accepted a valid directory. The prompt is closed and the path is
    /// ready to scan.
    Accepted(PathBuf),
    /// Esc cancelled the prompt. The picker selection is unchanged.
    Canceled,
    /// Ctrl+C was pressed while editing; quit the application.
    Quit,
}

/// Editable one-line path field with inline validation state.
///
/// `cursor` is a byte offset that always sits on a `char` boundary, so
/// multi-byte paths edit and render correctly.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PathPrompt {
    input: String,
    cursor: usize,
    error: Option<String>,
}

impl PathPrompt {
    /// Create a prompt, placing the cursor at the end of `initial`.
    pub fn new(initial: impl Into<String>) -> Self {
        let input = initial.into();
        let cursor = input.len();
        Self {
            input,
            cursor,
            error: None,
        }
    }

    /// Current text.
    pub fn input(&self) -> &str {
        &self.input
    }

    /// Cursor position as a byte offset into [`Self::input`].
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Inline validation message, set by [`Self::validate`].
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Whether the field is empty.
    pub fn is_empty(&self) -> bool {
        self.input.is_empty()
    }

    /// Insert text at the cursor, dropping control characters. Newlines and
    /// tabs from a paste are discarded so the path stays on one line.
    pub fn insert_str(&mut self, text: &str) {
        let filtered: String = text.chars().filter(|ch| !ch.is_control()).collect();
        if filtered.is_empty() {
            return;
        }
        self.input.insert_str(self.cursor, &filtered);
        self.cursor += filtered.len();
        self.error = None;
    }

    /// Insert one character at the cursor.
    pub fn insert_char(&mut self, ch: char) {
        if ch.is_control() {
            return;
        }
        self.input.insert(self.cursor, ch);
        self.cursor += ch.len_utf8();
        self.error = None;
    }

    /// Remove the character before the cursor.
    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let previous = self.previous_boundary(self.cursor);
        self.input.replace_range(previous..self.cursor, "");
        self.cursor = previous;
        self.error = None;
    }

    /// Remove the character after the cursor.
    pub fn delete(&mut self) {
        if self.cursor >= self.input.len() {
            return;
        }
        let next = self.next_boundary(self.cursor);
        self.input.replace_range(self.cursor..next, "");
        self.error = None;
    }

    /// Move one character to the left.
    pub fn move_left(&mut self) {
        self.cursor = self.previous_boundary(self.cursor);
    }

    /// Move one character to the right.
    pub fn move_right(&mut self) {
        self.cursor = self.next_boundary(self.cursor);
    }

    /// Move to the start of the field.
    pub fn home(&mut self) {
        self.cursor = 0;
    }

    /// Move to the end of the field.
    pub fn end(&mut self) {
        self.cursor = self.input.len();
    }

    /// Validate the current text. On failure the message is stored in
    /// [`Self::error`] for inline display; on success the error clears.
    pub fn validate(&mut self) -> Result<PathBuf, String> {
        match validate_directory(&self.input) {
            Ok(path) => {
                self.error = None;
                Ok(path)
            }
            Err(message) => {
                self.error = Some(message.clone());
                Err(message)
            }
        }
    }

    fn previous_boundary(&self, from: usize) -> usize {
        if from == 0 {
            return 0;
        }
        let mut index = from - 1;
        while index > 0 && !self.input.is_char_boundary(index) {
            index -= 1;
        }
        index
    }

    fn next_boundary(&self, from: usize) -> usize {
        if from >= self.input.len() {
            return self.input.len();
        }
        let mut index = from + 1;
        while index < self.input.len() && !self.input.is_char_boundary(index) {
            index += 1;
        }
        index
    }
}

/// Check that `input` names an existing directory.
///
/// Whitespace around the path is ignored. The returned path is the trimmed
/// value, ready to hand to the scanner.
pub fn validate_directory(input: &str) -> Result<PathBuf, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a directory path".to_string());
    }
    let path = PathBuf::from(trimmed);
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(path),
        Ok(_) => Err("That path is a file, not a directory".to_string()),
        Err(_) => Err("Path does not exist".to_string()),
    }
}

impl PickerState {
    /// Open the path prompt for the custom-directory row, seeding it with the
    /// last accepted path when one exists.
    pub fn open_custom_prompt(&mut self) {
        self.selected = self.volumes.len();
        let seed = self.custom_dir.clone().unwrap_or_default();
        self.prompt = Some(PathPrompt::new(seed));
    }

    /// Whether the path prompt is currently open.
    pub fn prompt_active(&self) -> bool {
        self.prompt.is_some()
    }

    /// Close the prompt without accepting anything.
    pub fn cancel_prompt(&mut self) {
        self.prompt = None;
    }

    /// Feed one terminal event to the open prompt.
    ///
    /// Returns [`PromptOutcome::Accepted`] with the validated path, or
    /// [`PromptOutcome::Canceled`] when Esc was pressed. Events are ignored
    /// when no prompt is open.
    pub fn handle_prompt_event(&mut self, event: Event) -> PromptOutcome {
        if !self.prompt_active() {
            return PromptOutcome::Ignored;
        }
        match event {
            Event::Paste(text) => {
                if let Some(prompt) = self.prompt.as_mut() {
                    prompt.insert_str(&text);
                }
                PromptOutcome::Changed
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => self.handle_prompt_key(key),
            _ => PromptOutcome::Ignored,
        }
    }

    fn handle_prompt_key(&mut self, key: KeyEvent) -> PromptOutcome {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        if control && matches!(key.code, KeyCode::Char('c' | 'C')) {
            return PromptOutcome::Quit;
        }

        match key.code {
            KeyCode::Esc => {
                self.prompt = None;
                return PromptOutcome::Canceled;
            }
            KeyCode::Enter => {
                let accepted = self
                    .prompt
                    .as_mut()
                    .and_then(|prompt| prompt.validate().ok());
                if let Some(path) = accepted {
                    self.custom_dir = Some(path.display().to_string());
                    self.prompt = None;
                    return PromptOutcome::Accepted(path);
                }
                return PromptOutcome::Changed;
            }
            _ => {}
        }

        let Some(prompt) = self.prompt.as_mut() else {
            return PromptOutcome::Ignored;
        };
        let handled = match key.code {
            KeyCode::Char(ch) if !control && !ch.is_control() => {
                prompt.insert_char(ch);
                true
            }
            KeyCode::Backspace => {
                prompt.backspace();
                true
            }
            KeyCode::Delete => {
                prompt.delete();
                true
            }
            KeyCode::Left => {
                prompt.move_left();
                true
            }
            KeyCode::Right => {
                prompt.move_right();
                true
            }
            KeyCode::Home => {
                prompt.home();
                true
            }
            KeyCode::End => {
                prompt.end();
                true
            }
            _ => false,
        };
        if handled {
            PromptOutcome::Changed
        } else {
            PromptOutcome::Ignored
        }
    }

    /// One-line explanation shown under the prompt when the typed path lands on
    /// an NTFS volume. MFT scanning indexes the whole volume, so the displayed
    /// scope would be a subdirectory of what is actually indexed.
    pub fn prompt_mft_note(&self) -> Option<String> {
        let prompt = self.prompt.as_ref()?;
        let path = prompt.input().trim();
        if path.is_empty() {
            return None;
        }
        let volume = self
            .volumes
            .iter()
            .find(|volume| volume_covers(&volume.mount, path))?;
        if !volume.filesystem.eq_ignore_ascii_case("NTFS") {
            return None;
        }
        Some(format!(
            "MFT mode indexes the whole {} volume, even when scanning a subdirectory.",
            volume.mount
        ))
    }
}

fn volume_covers(mount: &str, path: &str) -> bool {
    let mount = mount.trim();
    if mount.is_empty() {
        return false;
    }
    if let Some(prefix) = mount.strip_suffix(':') {
        let expected = prefix.len() + 1;
        let head = path.get(..expected);
        let tail = path.get(expected..);
        return head.is_some_and(|head| head.eq_ignore_ascii_case(mount))
            && tail.is_some_and(|tail| matches!(tail.chars().next(), None | Some('\\' | '/')));
    }
    let path = std::path::Path::new(path);
    path.starts_with(std::path::Path::new(mount))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_text_with_cursor_and_paste() {
        let mut prompt = PathPrompt::new("");
        prompt.insert_str("C:\\Users");
        assert_eq!(prompt.input(), "C:\\Users");
        assert_eq!(prompt.cursor(), 8);

        prompt.move_left();
        prompt.insert_char('!');
        assert_eq!(prompt.input(), "C:\\User!s");
        assert_eq!(prompt.cursor(), 8);

        prompt.home();
        prompt.insert_char('>');
        assert_eq!(prompt.input(), ">C:\\User!s");

        prompt.end();
        prompt.backspace();
        assert_eq!(prompt.input(), ">C:\\User!");
        prompt.delete(); // no-op at end
        assert_eq!(prompt.input(), ">C:\\User!");
    }

    #[test]
    fn paste_drops_control_characters() {
        let mut prompt = PathPrompt::new("");
        prompt.insert_str("C:\\one\r\ntwo\tthree");
        assert_eq!(prompt.input(), "C:\\onetwothree");
    }

    #[test]
    fn cursor_respects_multibyte_boundaries() {
        let mut prompt = PathPrompt::new("café");
        prompt.backspace();
        assert_eq!(prompt.input(), "caf");
        assert_eq!(prompt.cursor(), 3);

        prompt.move_left();
        prompt.move_right();
        prompt.insert_char('!');
        assert_eq!(prompt.input(), "caf!");
    }

    #[test]
    fn validation_reports_missing_paths() {
        let mut prompt = PathPrompt::new("   ");
        assert_eq!(prompt.validate(), Err("Enter a directory path".to_string()));
        assert_eq!(prompt.error(), Some("Enter a directory path"));

        let mut prompt = PathPrompt::new(missing_path());
        assert!(prompt.validate().is_err());
        assert_eq!(prompt.error(), Some("Path does not exist"));

        // Editing clears a stale error.
        prompt.insert_char('x');
        assert_eq!(prompt.error(), None);
    }

    fn missing_path() -> String {
        std::env::temp_dir()
            .join("rustsize-tui-prompt-does-not-exist")
            .display()
            .to_string()
    }
}
