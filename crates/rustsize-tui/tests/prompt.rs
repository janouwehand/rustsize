//! Ratatui TestBackend coverage for the inline custom-directory prompt.

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::Terminal;
use rustsize_tui::model::{PickerState, ScanMode, Volume};
use rustsize_tui::picker::render_picker;
use rustsize_tui::prompt::{PathPrompt, PromptOutcome};
use rustsize_tui::theme::Theme;

const GIB: u64 = 1024 * 1024 * 1024;

fn buffer_text(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        if y > 0 {
            out.push('\n');
        }
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
    }
    out
}

fn render_picker_text(state: &PickerState, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| render_picker(frame, state, &Theme::default()))
        .expect("draw picker");
    buffer_text(terminal.backend().buffer())
}

fn sample_picker() -> PickerState {
    let mut c = Volume::new("C:", "Windows", "NTFS", 512 * GIB, 170 * GIB);
    c.mode = ScanMode::Mft;
    let volumes = vec![
        c,
        Volume::new("D:", "Development", "NTFS", 931 * GIB, 307 * GIB),
        Volume::new("E:", "Backup", "exFAT", 931 * GIB, 651 * GIB),
    ];
    PickerState::new(volumes)
}

fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn type_text(picker: &mut PickerState, text: &str) {
    for ch in text.chars() {
        assert_eq!(
            picker.handle_prompt_event(key(KeyCode::Char(ch))),
            PromptOutcome::Changed
        );
    }
}

fn existing_dir() -> std::path::PathBuf {
    std::env::temp_dir()
}

#[test]
fn prompt_opens_with_an_editable_field() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();

    assert!(picker.prompt_active());
    assert!(picker.is_custom_selected());

    let text = render_picker_text(&picker, 80, 22);
    assert!(text.contains("Path"), "{text}");
    assert!(text.contains("type or paste a path"), "{text}");
    assert!(text.contains("Type a path"), "{text}");
    assert!(text.contains("Enter Scan"), "{text}");
    assert!(text.contains("Esc Back"), "{text}");
}

#[test]
fn prompt_edits_with_cursor_backspace_and_paste() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();

    type_text(&mut picker, "C:\\User");
    assert_eq!(picker.prompt.as_ref().unwrap().input(), "C:\\User");

    // Left, insert, Home, insert, End, backspace.
    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::Left)),
        PromptOutcome::Changed
    );
    type_text(&mut picker, "!");
    assert_eq!(picker.prompt.as_ref().unwrap().input(), "C:\\Use!r");

    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::Home)),
        PromptOutcome::Changed
    );
    type_text(&mut picker, ">");
    assert_eq!(picker.prompt.as_ref().unwrap().input(), ">C:\\Use!r");

    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::End)),
        PromptOutcome::Changed
    );
    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::Backspace)),
        PromptOutcome::Changed
    );
    assert_eq!(picker.prompt.as_ref().unwrap().input(), ">C:\\Use!");

    // Bracketed paste replaces the cursor position and drops newlines.
    let mut prompt = PathPrompt::new("C:\\");
    prompt.insert_str("Program Files\r\n");
    assert_eq!(prompt.input(), "C:\\Program Files");

    let pasted = existing_dir().display().to_string();
    assert_eq!(
        picker.handle_prompt_event(Event::Paste(pasted.clone())),
        PromptOutcome::Changed
    );
    assert!(picker.prompt.as_ref().unwrap().input().ends_with(&pasted));
    assert!(render_picker_text(&picker, 80, 22).contains(">C:\\Use!"));
}

#[test]
fn prompt_accept_returns_the_validated_path() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();

    let expected = existing_dir();
    let pasted = format!("  {}  ", expected.display());
    assert_eq!(
        picker.handle_prompt_event(Event::Paste(pasted)),
        PromptOutcome::Changed
    );

    let outcome = picker.handle_prompt_event(key(KeyCode::Enter));
    assert_eq!(outcome, PromptOutcome::Accepted(expected.clone()));
    assert!(!picker.prompt_active());
    assert_eq!(
        picker.custom_dir.as_deref(),
        Some(expected.display().to_string().as_str())
    );

    // Back on the picker list, with the accepted path remembered for the hint.
    let text = render_picker_text(&picker, 80, 22);
    assert!(!text.contains("Esc Back"), "{text}");
    assert!(text.contains("Custom directory:"), "{text}");
}

#[test]
fn invalid_path_is_shown_inline_and_keeps_the_prompt_open() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();

    let missing = std::env::temp_dir()
        .join("rustsize-tui-prompt-test-missing-directory")
        .display()
        .to_string();
    assert_eq!(
        picker.handle_prompt_event(Event::Paste(missing)),
        PromptOutcome::Changed
    );
    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::Enter)),
        PromptOutcome::Changed
    );

    assert!(picker.prompt_active());
    assert_eq!(
        picker.prompt.as_ref().unwrap().error(),
        Some("Path does not exist")
    );
    assert!(picker.custom_dir.is_none());

    let text = render_picker_text(&picker, 80, 22);
    assert!(text.contains("Path does not exist"), "{text}");
    // The marker carries the state without relying on colour alone.
    assert!(text.contains('\u{2715}'), "{text}");
}

#[test]
fn esc_from_prompt_closes_it_and_leaves_selection_unchanged() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();
    let selection = picker.selected;
    type_text(&mut picker, "C:\\Us");

    assert_eq!(
        picker.handle_prompt_event(key(KeyCode::Esc)),
        PromptOutcome::Canceled
    );
    assert!(!picker.prompt_active());
    assert_eq!(picker.selected, selection);
    assert!(picker.is_custom_selected());

    let text = render_picker_text(&picker, 80, 20);
    assert!(!text.contains("Path"), "{text}");
    assert!(text.contains("Select   Enter Scan   Esc Quit"), "{text}");

    // Back in the picker, navigation works again.
    picker.apply(rustsize_tui::Action::Up);
    assert_eq!(picker.choice(), rustsize_tui::PickerChoice::Volume(2));
}

#[test]
fn ntfs_paths_show_the_mft_scope_note() {
    let mut picker = sample_picker();
    picker.open_custom_prompt();
    assert_eq!(
        picker.handle_prompt_event(Event::Paste("C:\\Users\\me".to_string())),
        PromptOutcome::Changed
    );

    let note = picker.prompt_mft_note().expect("ntfs note");
    assert!(note.contains("whole C: volume"), "{note}");

    let text = render_picker_text(&picker, 100, 22);
    assert!(
        text.contains("MFT mode indexes the whole C: volume"),
        "{text}"
    );

    // A non-NTFS volume gets no note.
    let mut picker = sample_picker();
    picker.open_custom_prompt();
    picker.handle_prompt_event(Event::Paste("E:\\Backups".to_string()));
    assert!(picker.prompt_mft_note().is_none());
}
