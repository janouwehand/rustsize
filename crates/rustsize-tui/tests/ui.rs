//! Ratatui TestBackend snapshots for the picker and browser.

use std::time::Duration;

use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use ratatui::Terminal;
use rustsize_tui::browser::render_browser;
use rustsize_tui::input::Action;
use rustsize_tui::model::{
    row_at, BrowserState, EntryId, PickerState, ScanMode, ScanState, ScanStats, SearchEntry,
    ViewEntry, ViewMode, ViewSnapshot, Volume,
};
use rustsize_tui::picker::render_picker;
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

fn render_browser_buffer(
    state: &mut BrowserState,
    theme: &Theme,
    width: u16,
    height: u16,
) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| render_browser(frame, state, theme))
        .expect("draw browser");
    terminal.backend().buffer().clone()
}

fn render_browser_text(state: &mut BrowserState, theme: &Theme, width: u16, height: u16) -> String {
    buffer_text(&render_browser_buffer(state, theme, width, height))
}

/// Foreground colour of the first cell of `needle` anywhere in the buffer.
fn color_at(buffer: &Buffer, needle: &str) -> Option<Color> {
    for y in 0..buffer.area.height {
        let cells: Vec<&str> = (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect();
        let row = cells.concat();
        if let Some(byte_index) = row.find(needle) {
            let column = row[..byte_index].chars().count() as u16;
            return Some(buffer[(column, y)].fg);
        }
    }
    None
}

fn render_picker_text(state: &PickerState, theme: &Theme, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).expect("test terminal");
    terminal
        .draw(|frame| render_picker(frame, state, theme))
        .expect("draw picker");
    buffer_text(terminal.backend().buffer())
}

fn sample_entries() -> Vec<ViewEntry> {
    vec![
        ViewEntry::new(
            EntryId::new(1, 10, 1),
            "AppData",
            true,
            0,
            gib(68.2),
            12_000,
        ),
        ViewEntry::new(
            EntryId::new(1, 11, 1),
            "Downloads",
            true,
            0,
            gib(22.8),
            4_200,
        ),
        ViewEntry::new(
            EntryId::new(1, 12, 1),
            "Documents",
            true,
            0,
            gib(14.1),
            2_500,
        ),
        ViewEntry::new(EntryId::new(1, 13, 1), "Pictures", true, 0, gib(7.3), 900),
    ]
}

fn gib(value: f64) -> u64 {
    (value * GIB as f64) as u64
}

fn sample_stats() -> ScanStats {
    ScanStats {
        phase: None,
        state: ScanState::Scanning,
        discovered_allocated: gib(112.4),
        discovered_logical: gib(120.0),
        elapsed: Duration::from_millis(9_200),
        records_done: 182_492,
        records_total: Some(1_240_000),
        unresolved: 18_321,
        skipped: 0,
        rate_per_second: 210_000,
        error: None,
        reasons: Vec::new(),
    }
}

fn sample_state() -> BrowserState {
    let mut state = BrowserState::new();
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into(), "Users".into()], sample_entries()),
        sample_stats(),
    );
    state
}

#[test]
fn menu_hit_testing_and_selection() {
    let mut state = sample_state();
    assert!(state.open_menu());
    render_browser_text(&mut state, &Theme::default(), 100, 28);
    let menu = state.menu.as_mut().unwrap();
    let area = menu.rows_area;
    assert_eq!(area.height, 4);
    assert_eq!(menu.row_at(area.x, area.y), Some(0));
    assert_eq!(menu.row_at(area.x + area.width - 1, area.y + 3), Some(3));
    assert_eq!(menu.row_at(area.x - 1, area.y), None);
    assert_eq!(menu.row_at(area.x + area.width, area.y), None);
    assert_eq!(menu.row_at(area.x, area.y - 1), None);
    assert_eq!(menu.row_at(area.x, area.y + area.height), None);
    menu.select_index(2);
    assert_eq!(menu.selected, 2);
    menu.select_index(4);
    assert_eq!(menu.selected, 2);
}

#[test]
fn picker_shows_volumes_in_spec_style() {
    let mut c = Volume::new("C:", "Windows", "NTFS", 512 * GIB, 170 * GIB);
    c.mode = ScanMode::Mft;
    let volumes = vec![
        c,
        Volume::new("D:", "Development", "NTFS", 931 * GIB, 307 * GIB),
        Volume::new("E:", "Backup", "exFAT", 931 * GIB, 651 * GIB),
    ];
    let state = PickerState::new(volumes);
    let text = render_picker_text(&state, &Theme::default(), 80, 20);

    assert!(text.contains("RUSTSIZE"), "{text}");
    assert!(text.contains("Disk space analyzer"), "{text}");
    assert!(text.contains("v0.1.0"), "{text}");
    assert!(text.contains("Select a volume or directory"), "{text}");
    assert!(text.contains("> C:  Windows"), "{text}");
    assert!(text.contains("NTFS"), "{text}");
    assert!(text.contains("342 / 512 GiB"), "{text}");
    assert!(text.contains("624 / 931 GiB"), "{text}");
    assert!(text.contains("+ Scan a custom directory..."), "{text}");
    assert!(
        text.contains("MFT accelerated / elevation may be required"),
        "{text}"
    );
    assert!(text.contains("Select   Enter Scan   Esc Quit"), "{text}");
}

#[test]
fn picker_hit_testing_and_selection() {
    let mut state = PickerState::new(vec![
        Volume::new("C:", "Windows", "NTFS", 1, 0),
        Volume::new("D:", "Data", "NTFS", 1, 0),
    ]);
    render_picker_text(&state, &Theme::default(), 80, 20);
    assert_eq!(state.row_at(0, 5), Some(0));
    assert_eq!(state.row_at(79, 6), Some(1));
    assert_eq!(state.row_at(0, 7), None);
    assert_eq!(state.row_at(0, 8), Some(2));
    assert_eq!(state.row_at(80, 5), None);
    assert_eq!(state.row_at(0, 4), None);
    assert_eq!(state.row_at(0, 9), None);
    state.select_index(2);
    assert!(state.is_custom_selected());
    state.select_index(3);
    assert_eq!(state.selected, 2);
    render_picker_text(&state, &Theme::default(), 80, 6);
    assert_eq!(state.row_at(0, 5), Some(0));
    assert_eq!(state.row_at(0, 6), None);
}

#[test]
fn browser_with_data_shows_columns_and_progress() {
    let mut state = sample_state();
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);

    assert!(text.contains("C:\\"), "{text}");
    assert!(text.contains("Users"), "{text}");
    assert!(text.contains("SCANNING"), "{text}");
    assert!(text.contains("Allocated:"), "{text}");
    assert!(text.contains("112.4 GiB"), "{text}");
    assert!(text.contains("9.2 s"), "{text}");
    assert!(text.contains("182,492 records"), "{text}");
    assert!(text.contains("NAME"), "{text}");
    assert!(text.contains("ALLOCATED"), "{text}");
    assert!(text.contains("SHARE"), "{text}");
    assert!(text.contains("USAGE"), "{text}");
    assert!(text.contains("AppData"), "{text}");
    assert!(text.contains("60.7%"), "{text}");
    assert!(text.contains("MFT records:"), "{text}");
    assert!(text.contains("1,240,000"), "{text}");
    assert!(text.contains("Unresolved: 18,321"), "{text}");
    assert!(text.contains("210,000 records/s"), "{text}");
    assert!(text.contains("Tab View"), "{text}");
    assert!(text.contains('█'), "{text}");
}

#[test]
fn browser_empty_but_scanning_is_explicit() {
    let mut state = BrowserState::new();
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into()], Vec::new()),
        sample_stats(),
    );
    let text = render_browser_text(&mut state, &Theme::default(), 80, 20);

    assert!(text.contains("SCANNING"), "{text}");
    assert!(text.contains("Scanning"), "{text}");
    assert!(text.contains("no entries discovered yet"), "{text}");
    assert!(text.contains("MFT records:"), "{text}");
    assert!(!text.contains("AppData"), "{text}");
}

#[test]
fn small_terminal_hides_secondary_columns() {
    let mut state = sample_state();
    let text = render_browser_text(&mut state, &Theme::default(), 60, 18);

    assert!(text.contains("AppData"), "{text}");
    assert!(text.contains("ALLOCATED"), "{text}");
    assert!(!text.contains("SHARE"), "{text}");
    assert!(text.contains("MFT records:"), "{text}");
    for line in text.lines() {
        assert!(line.chars().count() <= 60, "line too wide: {line:?}");
    }
}

#[test]
fn selection_survives_resize() {
    let entries: Vec<ViewEntry> = (0..30)
        .map(|i| {
            ViewEntry::new(
                EntryId::new(1, i, 1),
                format!("folder{i:02}"),
                true,
                0,
                1000 - i,
                1,
            )
        })
        .collect();
    let mut state = BrowserState::new();
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into()], entries),
        sample_stats(),
    );
    let selected = EntryId::new(1, 15, 1);
    state.selected = Some(selected);

    let large = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(large.contains("> folder15"), "{large}");
    assert_eq!(state.selected, Some(selected));

    let small = render_browser_text(&mut state, &Theme::default(), 60, 18);
    assert!(small.contains("> folder15"), "{small}");
    assert_eq!(state.selected, Some(selected));

    let again = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(again.contains("> folder15"), "{again}");
    assert_eq!(state.selected, Some(selected));
}

#[test]
fn row_hit_testing_respects_bounds_and_offset() {
    let rows = Rect::new(2, 5, 20, 3);
    assert_eq!(row_at(rows, 4, 5, 8), Some(4));
    assert_eq!(row_at(rows, 4, 7, 8), Some(6));
    assert_eq!(row_at(rows, 4, 4, 8), None);
    assert_eq!(row_at(rows, 4, 8, 8), None);
    assert_eq!(row_at(rows, 4, 7, 6), None);
    assert_eq!(row_at(Rect::default(), 0, 0, 1), None);
}

#[test]
fn rendered_rows_support_selection_at_multiple_heights() {
    let mut state = sample_state();
    for height in [18, 28] {
        render_browser_buffer(&mut state, &Theme::default(), 80, height);
        let rows = state.rows_area;
        assert!(rows.height >= 3);
        let index = row_at(rows, state.offset, rows.y + 2, state.entries.len()).unwrap();
        state.select_index(index);
        assert_eq!(state.selected_index(), Some(index));
        let selected = state.selected_index();
        if let Some(index) = row_at(
            rows,
            state.offset,
            rows.y + rows.height,
            state.entries.len(),
        ) {
            state.select_index(index);
        }
        assert_eq!(state.selected_index(), selected);
    }
}

#[test]
fn ascii_fallback_uses_plain_glyphs() {
    let mut state = sample_state();
    let theme = Theme::ascii();
    let text = render_browser_text(&mut state, &theme, 100, 28);

    assert!(text.contains('#'), "{text}");
    assert!(!text.contains('█'), "{text}");
    assert!(!text.contains('░'), "{text}");
    assert!(text.contains("Up/Down"), "{text}");
    assert!(text.contains("SCANNING *"), "{text}");
}

fn search_entry(record: u64, path: &str, allocated: u64) -> SearchEntry {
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
fn search_view_shows_query_pattern_and_results() {
    let mut state = sample_state();
    state.view = ViewMode::Search;
    state.search.begin();
    for ch in "*.jpg;*ano*.p*".chars() {
        state.handle_search_event(Event::Key(KeyEvent::new(
            KeyCode::Char(ch),
            KeyModifiers::NONE,
        )));
    }
    state.search.entries = vec![
        search_entry(1, "Photos\\holiday.jpg", gib(2.0)),
        search_entry(2, "Music\\piano.png", gib(1.5)),
    ];
    state.search.total = 2;
    state.search.selected = Some(EntryId::new(1, 1, 1));

    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(text.contains("Search"), "{text}");
    assert!(text.contains("*.jpg;*ano*.p*"), "{text}");
    assert!(text.contains("2 matches"), "{text}");
    assert!(text.contains("Photos\\holiday.jpg"), "{text}");
    assert!(text.contains("Music\\piano.png"), "{text}");
    assert!(text.contains("> Photos\\holiday.jpg"), "{text}");
    assert!(text.contains("; separate"), "{text}");
}

#[test]
fn empty_search_explains_wildcards() {
    let mut state = sample_state();
    state.begin_search();
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(text.contains("Search indexed paths."), "{text}");
    assert!(text.contains("*.jpg;*ano*.p*"), "{text}");
    assert!(text.contains("wildcard"), "{text}");
}

#[test]
fn help_overlay_lists_shortcuts() {
    let mut state = sample_state();
    state.show_help = true;
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);

    assert!(text.contains("Help"), "{text}");
    assert!(text.contains("Cycle sort field and direction"), "{text}");
    assert!(text.contains("Toggle logical / allocated size"), "{text}");
}

#[test]
fn complete_and_error_states_are_labelled() {
    let mut state = sample_state();
    state.stats.state = ScanState::Complete;
    let complete = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(complete.contains("COMPLETE"), "{complete}");

    state.stats.state = ScanState::Error;
    state.stats.error = Some("Access denied opening volume".to_string());
    let error = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(error.contains("ERROR"), "{error}");
    assert!(error.contains("Access denied opening volume"), "{error}");
}

/// A finished best-effort live scan with rejected/unresolved records is a
/// warning, never a hard error (spec 2.2 and 5.4).
fn partial_scan_state() -> BrowserState {
    let mut state = sample_state();
    state.stats.state = ScanState::Error;
    state.stats.phase = Some("PartialError".to_string());
    state.stats.skipped = 438;
    state.stats.unresolved = 6;
    state.stats.error = Some("Best-effort live scan; rejected 438, unresolved 6".to_string());
    state
}

#[test]
fn partial_scan_is_amber_with_counters_and_results() {
    let theme = Theme::default();
    let mut state = partial_scan_state();
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);

    assert!(text.contains("PARTIAL"), "{text}");
    assert!(
        text.contains("Scan incomplete; rejected 438, unresolved 6"),
        "{text}"
    );
    assert!(!text.contains("ERROR"), "{text}");
    assert!(!text.contains("Scan error:"), "{text}");

    // Results stay browsable.
    assert!(text.contains("AppData"), "{text}");
    assert!(text.contains("Downloads"), "{text}");
    assert!(text.contains("> AppData"), "{text}");

    // Amber badge and one-line note above the footer, not red.
    assert_eq!(color_at(&buffer, "PARTIAL"), Some(theme.scanning));
    assert_eq!(
        color_at(&buffer, "Scan incomplete; rejected 438"),
        Some(theme.scanning)
    );
}

#[test]
fn fatal_error_stays_red_even_with_phase() {
    let theme = Theme::default();
    let mut state = BrowserState::new();
    // A fatal start (access denied, malformed stream) reads no records.
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into()], Vec::new()),
        ScanStats {
            state: ScanState::Error,
            phase: Some("PartialError".to_string()),
            records_done: 0,
            unresolved: 1,
            error: Some("Access denied opening volume".to_string()),
            ..ScanStats::default()
        },
    );
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);

    assert!(text.contains("ERROR"), "{text}");
    assert!(!text.contains("PARTIAL"), "{text}");
    assert!(
        text.contains("Scan error: Access denied opening volume"),
        "{text}"
    );
    assert_eq!(color_at(&buffer, "ERROR"), Some(theme.error));
}

fn diagnostics_state() -> BrowserState {
    let mut state = sample_state();
    state.stats.phase = Some("Scanning".to_string());
    state.stats.reasons = vec![
        ("rejected: Malformed".to_string(), 438),
        ("rejected: InvalidReference".to_string(), 12),
        ("unresolved: Incomplete".to_string(), 6),
        ("Mystery".to_string(), 2),
    ];
    state.show_diagnostics = true;
    state
}

#[test]
fn diagnostics_overlay_lists_reasons_and_phase() {
    let mut state = diagnostics_state();
    let text = render_browser_text(&mut state, &Theme::default(), 100, 32);

    assert!(text.contains("Diagnostics"), "{text}");
    assert!(text.contains("Scan phase"), "{text}");
    assert!(text.contains("Scanning"), "{text}");
    assert!(text.contains("Records read"), "{text}");
    assert!(text.contains("182,492"), "{text}");
    assert!(text.contains("Skipped"), "{text}");
    assert!(text.contains("Rejected by reason"), "{text}");
    assert!(text.contains("Malformed record"), "{text}");
    assert!(text.contains("Invalid reference"), "{text}");
    assert!(text.contains("Unresolved by reason"), "{text}");
    assert!(text.contains("Incomplete mapping"), "{text}");
    assert!(text.contains("Other reasons"), "{text}");
    assert!(text.contains("Mystery"), "{text}");
}

#[test]
fn escape_closes_diagnostics_overlay() {
    let mut state = BrowserState::new();
    state.show_diagnostics = true;
    assert!(state.apply(Action::Escape));
    assert!(!state.show_diagnostics);
    assert!(!state.show_help);
}

#[test]
fn diagnostics_without_reasons_shows_neutral_note() {
    let mut state = sample_state();
    state.show_diagnostics = true;
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);

    assert!(text.contains("Diagnostics"), "{text}");
    assert!(
        text.contains("No rejected/unresolved breakdown available."),
        "{text}"
    );
    assert!(!text.contains("Rejected by reason"), "{text}");
}

fn link_state() -> BrowserState {
    let mut canonical = ViewEntry::new(
        EntryId::new(1, 20, 1),
        "report.pdf",
        false,
        gib(10.0),
        gib(10.0),
        1,
    );
    canonical.link_status = ViewEntry::LINK_CANONICAL;

    let mut hardlink = ViewEntry::new(EntryId::new(1, 21, 1), "report-copy.pdf", false, 0, 0, 0);
    hardlink.link_status = ViewEntry::LINK_HARDLINK;
    hardlink.details_logical = gib(10.0);
    hardlink.details_allocated = gib(10.0);

    let mut dos = ViewEntry::new(EntryId::new(1, 22, 1), "REPORT~1.PDF", false, 0, 0, 0);
    dos.link_status = ViewEntry::LINK_DOS_ALIAS;
    dos.details_logical = gib(10.0);
    dos.details_allocated = gib(10.0);

    let mut state = BrowserState::new();
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into()], vec![canonical, hardlink, dos]),
        ScanStats::default(),
    );
    state
}

#[test]
fn hardlink_alias_row_is_annotated_and_contributes_nothing() {
    let theme = Theme::default();
    let mut state = link_state();
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);

    assert!(text.contains("report-copy.pdf"), "{text}");
    assert!(text.contains("→ link"), "{text}");
    // The annotation is subdued, never the signal.
    assert_eq!(color_at(&buffer, "→ link"), Some(theme.muted));

    let row = text
        .lines()
        .find(|line| line.contains("report-copy.pdf"))
        .expect("hardlink row");
    assert!(row.contains(" 0 B"), "zero attribution: {row:?}");
    assert!(!row.contains('█'), "usage bar must stay empty: {row:?}");
}

#[test]
fn dos_alias_row_is_annotated_and_contributes_nothing() {
    let theme = Theme::default();
    let mut state = link_state();
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);

    assert!(text.contains("REPORT~1.PDF"), "{text}");
    assert!(text.contains(" alias"), "{text}");
    assert_eq!(color_at(&buffer, " alias"), Some(theme.muted));

    let row = text
        .lines()
        .find(|line| line.contains("REPORT~1.PDF"))
        .expect("dos alias row");
    assert!(row.contains(" 0 B"), "zero attribution: {row:?}");
    assert!(!row.contains('█'), "usage bar must stay empty: {row:?}");
}

#[test]
fn selecting_a_long_name_does_not_highlight_its_dos_alias() {
    let long_id = EntryId::with_name_index(1, 30, 1, 0);
    let alias_id = EntryId::with_name_index(1, 30, 1, 1);
    let long = ViewEntry::new(long_id, "Program Files (x86)", true, 0, gib(8.0), 900);
    let mut alias = ViewEntry::new(alias_id, "PROGRA~2", true, 0, 0, 0);
    alias.link_status = ViewEntry::LINK_DOS_ALIAS;

    let mut state = BrowserState::new();
    state.apply_snapshot(
        ViewSnapshot::with_entries(vec!["C:\\".into()], vec![long, alias]),
        sample_stats(),
    );
    state.selected = Some(long_id);

    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    let long_row = text
        .lines()
        .find(|line| line.contains("Program Files (x86)"))
        .expect("long name row");
    let alias_row = text
        .lines()
        .find(|line| line.contains("PROGRA~2"))
        .expect("alias row");
    assert!(
        long_row.starts_with('>'),
        "long name is selected: {long_row:?}"
    );
    assert!(
        !alias_row.starts_with('>'),
        "alias of the same record must not be selected: {alias_row:?}"
    );
    assert_eq!(state.selected, Some(long_id));

    // Selecting the alias row addresses that row, not the canonical row that
    // shares its record identity.
    state.selected = Some(alias_id);
    state.move_by(-1);
    assert_eq!(state.selected, Some(long_id));
}

#[test]
fn canonical_row_is_unchanged_without_link_annotation() {
    let mut state = link_state();
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);

    let row = text
        .lines()
        .find(|line| line.contains("report.pdf"))
        .expect("canonical row");
    assert!(!row.contains("link"), "no annotation: {row:?}");
    assert!(!row.contains("alias"), "no annotation: {row:?}");
    assert!(row.contains("10 GiB"), "{row:?}");
    assert!(row.contains('█'), "canonical row keeps its bar: {row:?}");
}

#[test]
fn scope_note_renders_subdued_under_breadcrumb() {
    let theme = Theme::default();
    let mut state = sample_state();
    state.scope_note = "MFT indexes C:\\ entirely; scope: C:\\dev".to_string();
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);

    assert!(
        text.contains("MFT indexes C:\\ entirely; scope: C:\\dev"),
        "{text}"
    );
    assert_eq!(
        color_at(&buffer, "MFT indexes C:\\ entirely"),
        Some(theme.muted)
    );

    let lines: Vec<&str> = text.lines().collect();
    let breadcrumb = lines
        .iter()
        .position(|line| line.contains("Users"))
        .expect("breadcrumb");
    let note = lines
        .iter()
        .position(|line| line.contains("scope: C:\\dev"))
        .expect("scope note");
    let status = lines
        .iter()
        .position(|line| line.contains("Allocated:"))
        .expect("status");
    assert!(breadcrumb < note && note < status, "{text}");
}

#[test]
fn empty_scope_note_renders_no_extra_line() {
    let mut state = sample_state();
    assert!(state.scope_note.is_empty());
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(!text.contains("scope:"), "{text}");
}

fn action_state(is_dir: bool) -> BrowserState {
    let mut state = BrowserState::new();
    state.root_path = r"C:\dev".into();
    state.breadcrumb = vec!["root".into(), "study".into()];
    let entry = ViewEntry::new(EntryId::new(1, 42, 1), "example", is_dir, 1024, 2048, 1);
    state.selected = Some(entry.id);
    state.entries.push(entry);
    state
}

#[test]
fn directory_action_menu_renders() {
    let mut state = action_state(true);
    assert!(state.open_menu());
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    for label in [
        "Actions",
        "Details",
        "Reveal in Explorer",
        "Open in Explorer",
        "Copy path",
    ] {
        assert!(text.contains(label), "{text}");
    }
    render_browser_text(&mut state, &Theme::default(), 60, 18);
}

#[test]
fn file_action_menu_offers_open() {
    let mut state = action_state(false);
    assert!(state.open_menu());
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    assert!(text.contains("[O] Open"), "{text}");
    assert!(!text.contains("Open in Explorer"), "{text}");
}

#[test]
fn details_overlay_renders_selection() {
    let mut state = action_state(false);
    state.show_details = true;
    let text = render_browser_text(&mut state, &Theme::default(), 100, 28);
    for label in ["Details", "Path", "study", "Allocated", "Esc close"] {
        assert!(text.contains(label), "{text}");
    }
    render_browser_text(&mut state, &Theme::default(), 60, 18);
}

#[test]
fn notice_renders_on_its_own_row_above_footer_hints() {
    let mut state = action_state(false);
    state.notice = Some("Path no longer exists; rescan with R".into());
    let theme = Theme::default();
    let buffer = render_browser_buffer(&mut state, &theme, 100, 28);
    let text = buffer_text(&buffer);
    let lines: Vec<&str> = text.lines().collect();
    let notice_row = lines
        .iter()
        .position(|line| line.contains("Path no longer exists; rescan with R"))
        .expect("notice row");
    assert_eq!(notice_row + 1, lines.len() - 1, "{text}");
    assert!(lines[notice_row].contains("! "), "{text}");
    // The footer keeps the navigation hints instead of being replaced.
    assert!(lines.last().unwrap().contains("Help"), "{text}");
    assert_eq!(
        color_at(&buffer, "Path no longer exists"),
        Some(theme.scanning)
    );
}

#[test]
fn long_notice_is_truncated_to_one_row_above_the_footer() {
    let mut state = action_state(false);
    state.notice = Some(
        "raw volume access denied (Access is denied. (os error 5)); restart elevated or choose \
         traversal; using traversal"
            .into(),
    );
    let theme = Theme::default();
    let buffer = render_browser_buffer(&mut state, &theme, 60, 20);
    let text = buffer_text(&buffer);
    let lines: Vec<&str> = text.lines().collect();
    let notice_row = lines
        .iter()
        .position(|line| line.contains("raw volume access denied"))
        .expect("notice row");

    // Exactly one row, directly above the footer, clipped with an ellipsis.
    assert_eq!(notice_row + 1, lines.len() - 1, "{text}");
    assert!(lines[notice_row].ends_with('…'), "{text}");
    assert!(!lines[notice_row].contains("restart elevated"), "{text}");
    // The message never wraps into the list area.
    let rows_area = state.rows_area;
    for y in rows_area.y..rows_area.y.saturating_add(rows_area.height) {
        assert!(
            !lines[y as usize].contains("raw volume"),
            "notice leaked into rows: {text}"
        );
    }
}

#[test]
fn diagnostics_overlay_shows_full_engine_detail() {
    let mut state = sample_state();
    state.engine_note = Some(
        "raw volume access denied (Access is denied. (os error 5)); restart elevated or choose \
         traversal; using traversal"
            .to_string(),
    );
    state.show_diagnostics = true;
    let text = render_browser_text(&mut state, &Theme::default(), 100, 32);

    assert!(text.contains("Engine detail"), "{text}");
    assert!(text.contains("raw volume access denied"), "{text}");
    assert!(text.contains("restart elevated"), "{text}");
}
