//! Main browser (specification 2.2) plus help overlay.

use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use ratatui::Frame;

use crate::format;
use crate::menu::ActionMenu;
use crate::model::{BrowserState, Metric, ScanState, ViewEntry, ViewMode};
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Section {
    Header,
    Scope,
    Rule,
    Status,
    Spacer,
    SearchBar,
    Columns,
    Rows,
    Progress,
    Notice,
    Footer,
}

struct Columns {
    name: usize,
    allocated: usize,
    share: usize,
    usage: usize,
}

impl Columns {
    fn for_width(width: u16) -> Self {
        let width = width as usize;
        let allocated = 12;
        if width >= 78 {
            let share = 7;
            let usage = 14;
            let name = width.saturating_sub(2 + 2 + allocated + 2 + share + 2 + usage);
            Self {
                name: name.max(8),
                allocated,
                share,
                usage,
            }
        } else if width >= 54 {
            let usage = 10;
            let name = width.saturating_sub(2 + 2 + allocated + 2 + usage);
            Self {
                name: name.max(8),
                allocated,
                share: 0,
                usage,
            }
        } else {
            let name = width.saturating_sub(2 + 2 + allocated);
            Self {
                name: name.max(6),
                allocated,
                share: 0,
                usage: 0,
            }
        }
    }
}

/// Draw the browser. `state` is mutable only so scrolling can track the
/// selection as it updates `offset` and `viewport_rows`.
pub fn render_browser(frame: &mut Frame, state: &mut BrowserState, theme: &Theme) {
    let area = frame.area();
    state.rows_area = Rect::default();
    if area.width == 0 || area.height == 0 {
        return;
    }

    let compact = area.height < 12;
    let show_status = !compact;
    let show_progress = area.height >= 14;
    let show_footer = area.height >= 8;

    let mut specs: Vec<(Constraint, Section)> = vec![(Constraint::Length(1), Section::Header)];
    if !state.scope_note.is_empty() {
        specs.push((Constraint::Length(1), Section::Scope));
    }
    specs.push((Constraint::Length(1), Section::Rule));
    if show_status {
        specs.push((Constraint::Length(1), Section::Status));
        specs.push((Constraint::Length(1), Section::Spacer));
    }
    if state.view == ViewMode::Search {
        specs.push((Constraint::Length(1), Section::SearchBar));
    }
    specs.push((Constraint::Length(1), Section::Columns));
    specs.push((Constraint::Min(1), Section::Rows));
    if show_progress {
        specs.push((Constraint::Length(1), Section::Rule));
        specs.push((Constraint::Length(2), Section::Progress));
    }
    // Temporary messages live on their own single row directly above the
    // footer hints, never inside the list area. Long text is truncated there
    // and the full detail stays in the diagnostics overlay.
    if show_footer && active_notice(state).is_some() {
        specs.push((Constraint::Length(1), Section::Notice));
    }
    if show_footer {
        specs.push((Constraint::Length(1), Section::Footer));
    }

    let constraints: Vec<Constraint> = specs.iter().map(|(constraint, _)| *constraint).collect();
    let chunks = Layout::vertical(constraints).split(area);
    let columns = Columns::for_width(area.width);

    for (chunk, (_, section)) in chunks.iter().zip(&specs) {
        match section {
            Section::Header => {
                frame.render_widget(
                    Paragraph::new(header_line(state, theme, area.width)),
                    *chunk,
                );
            }
            Section::Scope => {
                frame.render_widget(
                    Paragraph::new(scope_line(state, theme, chunk.width)),
                    *chunk,
                );
            }
            Section::Rule => {
                frame.render_widget(Paragraph::new(rule_line(chunk.width, theme)), *chunk);
            }
            Section::Status => {
                frame.render_widget(
                    Paragraph::new(status_line(state, theme, chunk.width)),
                    *chunk,
                );
            }
            Section::Spacer => frame.render_widget(Paragraph::new(""), *chunk),
            Section::SearchBar => {
                frame.render_widget(
                    Paragraph::new(search_bar_line(state, theme, chunk.width)),
                    *chunk,
                );
            }
            Section::Columns => {
                frame.render_widget(Paragraph::new(column_header(&columns, theme)), *chunk);
            }
            Section::Rows => {
                state.rows_area = *chunk;
                match state.view {
                    ViewMode::List => render_rows(frame, *chunk, state, &columns, theme),
                    ViewMode::Largest => render_largest(frame, *chunk, state, &columns, theme),
                    ViewMode::Search => render_search(frame, *chunk, state, &columns, theme),
                }
            }
            Section::Progress => {
                frame.render_widget(
                    Paragraph::new(progress_lines(state, theme, chunk.width)),
                    *chunk,
                );
            }
            Section::Notice => {
                frame.render_widget(
                    Paragraph::new(notice_line(state, theme, chunk.width)),
                    *chunk,
                );
            }
            Section::Footer => {
                frame.render_widget(
                    Paragraph::new(footer_line(state, theme, area.width)),
                    *chunk,
                );
            }
        }
    }

    if state.show_help {
        render_help(frame, theme);
    }
    if state.show_diagnostics {
        render_diagnostics(frame, state, theme);
    }
    if state.show_details {
        render_details(frame, state, theme);
    }
    if let Some(menu) = &mut state.menu {
        render_menu(frame, menu, theme);
    }
}

fn render_largest(
    frame: &mut Frame,
    area: Rect,
    state: &mut BrowserState,
    columns: &Columns,
    theme: &Theme,
) {
    let range = state.largest_visible_range(area.height as usize);
    if state.largest_entries().is_empty() {
        frame.render_widget(
            Paragraph::new(largest_empty_lines(state, theme)).alignment(Alignment::Center),
            area,
        );
        return;
    }

    let total = state.total();
    let metric = state.metric;
    let selected = state.largest_selected;
    let lines: Vec<Line<'static>> = state.largest_entries()[range]
        .iter()
        .map(|entry| {
            entry_line(
                entry,
                selected == Some(entry.id),
                total,
                metric,
                columns,
                theme,
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

/// Compact centered empty state for the largest view, matching the list view's
/// scan-state wording and theme styles.
fn largest_empty_lines(state: &BrowserState, theme: &Theme) -> Vec<Line<'static>> {
    match state.stats.display_state() {
        ScanState::Scanning => vec![
            Line::from(Span::styled(
                format!(
                    "{} Indexing{} no files yet.",
                    theme.glyphs.dot, theme.glyphs.ellipsis
                ),
                theme.warning(),
            )),
            Line::from(Span::styled(
                "Largest files will appear as the scan progresses.",
                theme.dim(),
            )),
        ],
        ScanState::Error => vec![
            Line::from(Span::styled("Scan failed.", theme.danger())),
            Line::from(Span::styled("No files could be indexed.", theme.dim())),
        ],
        ScanState::Complete | ScanState::Partial => vec![
            Line::from(Span::styled("No files found.", theme.success())),
            Line::from(Span::styled(
                "No files were indexed in this scope.",
                theme.dim(),
            )),
        ],
    }
}

fn header_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let mut left_width = format::display_width("RUSTSIZE");
    let mut spans = vec![Span::styled(
        "RUSTSIZE".to_string(),
        theme.accent().add_modifier(Modifier::BOLD),
    )];
    if !state.breadcrumb.is_empty() {
        let path = format!(
            "{}{}",
            theme.glyphs.sep,
            state.breadcrumb.join(theme.glyphs.sep)
        );
        left_width += format::display_width(&path);
        spans.push(Span::styled(path, theme.body()));
    }
    if state.view != ViewMode::List {
        let view = format!("  -  {}", state.view.label());
        left_width += format::display_width(&view);
        spans.push(Span::styled(view, theme.dim()));
    }

    let (label, style) = state_badge(state, theme);
    let label_width = format::display_width(&label);
    let gap = (width as usize).saturating_sub(left_width + label_width);
    spans.push(Span::raw(" ".repeat(gap)));
    spans.push(Span::styled(label, style.add_modifier(Modifier::BOLD)));
    Line::from(spans)
}

/// Subdued scope explanation under the breadcrumb (spec 2.1).
fn scope_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let text = format::truncate_width(
        &format::sanitize(&state.scope_note),
        width as usize,
        theme.glyphs.ellipsis,
    );
    Line::from(Span::styled(text, theme.dim()))
}

fn state_badge(state: &BrowserState, theme: &Theme) -> (String, Style) {
    let glyphs = &theme.glyphs;
    match state.stats.display_state() {
        ScanState::Scanning => (
            format!("{} {}", ScanState::Scanning.label(), glyphs.dot),
            theme.warning(),
        ),
        ScanState::Complete => (
            format!("{} {}", ScanState::Complete.label(), glyphs.check),
            theme.success(),
        ),
        ScanState::Partial => (
            format!("{} {}", ScanState::Partial.label(), glyphs.warn),
            theme.warning(),
        ),
        ScanState::Error => (
            format!("{} {}", ScanState::Error.label(), glyphs.cross),
            theme.danger(),
        ),
    }
}

fn status_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let discovered = state.stats.discovered(state.metric);
    let details = if width < 70 {
        format!(
            ": {}  |  {}  |  {} rec",
            format::human_bytes(discovered),
            format::format_elapsed(state.stats.elapsed),
            format::format_count(state.stats.records_done),
        )
    } else {
        format!(
            ": {} discovered  |  {}  |  {} records",
            format::human_bytes(discovered),
            format::format_elapsed(state.stats.elapsed),
            format::format_count(state.stats.records_done),
        )
    };
    Line::from(vec![
        Span::styled(
            state.metric.label().to_string(),
            theme.accent().add_modifier(Modifier::BOLD),
        ),
        Span::styled(details, theme.body()),
    ])
}

fn column_header(columns: &Columns, theme: &Theme) -> Line<'static> {
    let mut text = format::pad_right("NAME", columns.name);
    text.push_str("  ");
    text.push_str(&format::pad_left("ALLOCATED", columns.allocated));
    if columns.share > 0 {
        text.push_str("  ");
        text.push_str(&format::pad_left("SHARE", columns.share));
    }
    if columns.usage > 0 {
        text.push_str("  ");
        text.push_str(&format::pad_right("USAGE", columns.usage));
    }
    Line::from(Span::styled(text, theme.dim().add_modifier(Modifier::BOLD)))
}

fn render_rows(
    frame: &mut Frame,
    area: Rect,
    state: &mut BrowserState,
    columns: &Columns,
    theme: &Theme,
) {
    let rows = area.height as usize;
    let range = state.visible_range(rows);
    if state.entries.is_empty() {
        frame.render_widget(
            Paragraph::new(empty_lines(state, theme)).alignment(Alignment::Center),
            area,
        );
        return;
    }

    let total = state.total();
    let selected = state.selected;
    let metric = state.metric;
    let mut lines: Vec<Line<'static>> = Vec::with_capacity(range.len());
    for entry in &state.entries[range] {
        lines.push(entry_line(
            entry,
            selected == Some(entry.id),
            total,
            metric,
            columns,
            theme,
        ));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

/// Query line shown above the search results, including match counts and the
/// editing cursor. Colour is an accent; the text always carries the signal.
fn search_bar_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let query = state.search.query();
    let mut spans = vec![Span::styled(
        "Search  ".to_string(),
        theme.accent().add_modifier(Modifier::BOLD),
    )];
    if state.search.is_editing() {
        let cursor = state.search.input_cursor().min(query.len());
        let before = format::sanitize(&query[..cursor]);
        let after = format::sanitize(&query[cursor..]);
        spans.push(Span::styled(before, theme.body()));
        spans.push(Span::styled("|".to_string(), theme.accent()));
        spans.push(Span::styled(after, theme.body()));
    } else if query.is_empty() {
        spans.push(Span::styled("(press / to type a pattern)", theme.dim()));
    } else {
        spans.push(Span::styled(format::sanitize(query), theme.body()));
    }

    let suffix = if let Some(error) = &state.search.error {
        format!("   ! {}", format::sanitize(error))
    } else if state.search.pending {
        "   searching...".to_string()
    } else if state.search.total > 0 {
        let shown = state.search.entries.len();
        if state.search.truncated && shown < state.search.total {
            format!(
                "   {} matches (showing {})",
                format::format_count(state.search.total as u64),
                format::format_count(shown as u64)
            )
        } else {
            format!(
                "   {} matches",
                format::format_count(state.search.total as u64)
            )
        }
    } else if !query.is_empty() {
        "   no matches".to_string()
    } else {
        String::new()
    };
    if !suffix.is_empty() {
        let style = if state.search.error.is_some() {
            theme.danger()
        } else if state.search.pending {
            theme.warning()
        } else {
            theme.dim()
        };
        spans.push(Span::styled(suffix, style));
    }
    let line = Line::from(spans);
    let _ = width;
    line
}

fn render_search(
    frame: &mut Frame,
    area: Rect,
    state: &mut BrowserState,
    columns: &Columns,
    theme: &Theme,
) {
    if state.search.entries.is_empty() {
        frame.render_widget(
            Paragraph::new(search_empty_lines(state, theme)).alignment(Alignment::Center),
            area,
        );
        return;
    }
    let range = state
        .search
        .visible_range(area.height as usize, &mut state.viewport_rows);
    let total = state.total();
    let metric = state.metric;
    let selected = state.search.selected;
    let lines: Vec<Line<'static>> = state.search.entries[range]
        .iter()
        .map(|entry| {
            let name = if entry.is_dir {
                format!("{}\\", entry.path)
            } else {
                entry.path.clone()
            };
            let row = ViewEntry::new(
                entry.id,
                name,
                entry.is_dir,
                entry.logical,
                entry.allocated,
                entry.file_count,
            );
            entry_line(
                &row,
                selected == Some(entry.id),
                total,
                metric,
                columns,
                theme,
            )
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn search_empty_lines(state: &BrowserState, theme: &Theme) -> Vec<Line<'static>> {
    if let Some(error) = &state.search.error {
        return vec![
            Line::from(Span::styled(
                format!("! {}", format::sanitize(error)),
                theme.danger(),
            )),
            Line::from(Span::styled(
                "Use * as a wildcard and separate patterns with ;",
                theme.dim(),
            )),
        ];
    }
    if state.search.pending {
        return vec![
            Line::from(Span::styled(
                format!("Searching{}", theme.glyphs.ellipsis),
                theme.warning(),
            )),
            Line::from(Span::styled(
                "Results appear as indexed records match.",
                theme.dim(),
            )),
        ];
    }
    let query = state.search.query().trim();
    if query.is_empty() {
        return vec![
            Line::from(Span::styled("Search indexed paths.", theme.body())),
            Line::from(Span::styled(
                "Type a name pattern, e.g. *.jpg;*ano*.p*",
                theme.dim(),
            )),
            Line::from(Span::styled(
                "Use * as a wildcard and separate patterns with ;",
                theme.dim(),
            )),
        ];
    }
    vec![
        Line::from(Span::styled(
            format!("No matches for {}", format::sanitize(query)),
            theme.warning(),
        )),
        Line::from(Span::styled(
            "Try a broader pattern or check the scope.",
            theme.dim(),
        )),
    ]
}

fn empty_lines(state: &BrowserState, theme: &Theme) -> Vec<Line<'static>> {
    match state.stats.display_state() {
        ScanState::Scanning => vec![
            Line::from(Span::styled(
                format!(
                    "{} Scanning{} no entries discovered yet.",
                    theme.glyphs.dot, theme.glyphs.ellipsis
                ),
                theme.warning(),
            )),
            Line::from(Span::styled(
                "Results will appear as records arrive.",
                theme.dim(),
            )),
        ],
        ScanState::Complete => vec![
            Line::from(Span::styled("Directory is empty.", theme.success())),
            Line::from(Span::styled(
                "No files or folders were found in this scope.",
                theme.dim(),
            )),
        ],
        ScanState::Partial => vec![
            Line::from(Span::styled(
                format!(
                    "{} Best-effort live scan{} no entries could be read.",
                    theme.glyphs.warn, theme.glyphs.ellipsis
                ),
                theme.warning(),
            )),
            Line::from(Span::styled(
                "Press D for the full scan details.".to_string(),
                theme.dim(),
            )),
        ],
        ScanState::Error => vec![
            Line::from(Span::styled("Scan failed.", theme.danger())),
            Line::from(Span::styled(
                state
                    .stats
                    .error
                    .clone()
                    .unwrap_or_else(|| "No partial results are available.".to_string()),
                theme.dim(),
            )),
        ],
    }
}

fn entry_line(
    entry: &ViewEntry,
    selected: bool,
    total: u64,
    metric: Metric,
    columns: &Columns,
    theme: &Theme,
) -> Line<'static> {
    let marker = if selected { theme.glyphs.selected } else { " " };
    let annotation = match entry.link_status {
        ViewEntry::LINK_HARDLINK => Some(format!(" {} link", theme.glyphs.arrow_right)),
        ViewEntry::LINK_DOS_ALIAS => Some(" alias".to_string()),
        _ => None,
    };
    let annotation_width = annotation.as_deref().map_or(0, format::display_width);
    // Keep the annotation inside the name column so the numeric columns stay
    // aligned; drop it on very narrow terminals rather than crushing the name.
    let (name_width, annotation) = if annotation_width > 0 && columns.name > annotation_width + 4 {
        (columns.name - annotation_width, annotation)
    } else {
        (columns.name, None)
    };
    let name = format::truncate_width(
        &format::sanitize(&entry.name),
        name_width,
        theme.glyphs.ellipsis,
    );
    let padded_name = format::pad_right(&name, name_width);
    let value = entry.value(metric);
    let allocated = format::human_bytes(value);
    let share = format::share_percent(value, total);
    let share_text = share.map_or_else(|| "--".to_string(), |p| format!("{p:.1}%"));
    // Non-canonical link rows contribute no bytes to the scope, so their bar
    // stays empty even when the row is the selection.
    let ratio = if entry.is_canonical() {
        share.map_or(0.0, |p| p / 100.0)
    } else {
        0.0
    };

    let mut text = format!("{marker:<2}");
    text.push_str(&padded_name);
    if let Some(annotation) = &annotation {
        text.push_str(annotation);
    }
    text.push_str("  ");
    text.push_str(&format::pad_left(&allocated, columns.allocated));
    if columns.share > 0 {
        text.push_str("  ");
        text.push_str(&format::pad_left(&share_text, columns.share));
    }
    let bar = if columns.usage > 0 {
        format::bar(
            ratio,
            columns.usage,
            theme.glyphs.bar_full,
            theme.glyphs.bar_empty,
        )
    } else {
        String::new()
    };
    if columns.usage > 0 {
        text.push_str("  ");
        text.push_str(&bar);
    }

    if selected {
        return Line::from(Span::styled(text, theme.selected()));
    }

    let mut spans = vec![Span::styled(
        format!("{marker:<2}{padded_name}"),
        theme.body(),
    )];
    if let Some(annotation) = annotation {
        spans.push(Span::styled(annotation, theme.dim()));
    }
    spans.push(Span::raw("  "));
    spans.push(Span::styled(
        format::pad_left(&allocated, columns.allocated),
        theme.body(),
    ));
    if columns.share > 0 {
        spans.push(Span::raw("  "));
        spans.push(Span::styled(
            format::pad_left(&share_text, columns.share),
            theme.dim(),
        ));
    }
    if columns.usage > 0 {
        spans.push(Span::raw("  "));
        let filled = format::filled_cells(ratio, columns.usage);
        let filled_bar: String = bar.chars().take(filled).collect();
        let empty_bar: String = bar.chars().skip(filled).collect();
        spans.push(Span::styled(
            filled_bar,
            Style::default().fg(theme.bar_fill),
        ));
        spans.push(Span::styled(
            empty_bar,
            Style::default().fg(theme.bar_empty),
        ));
    }
    Line::from(spans)
}

fn progress_lines(state: &BrowserState, theme: &Theme, width: u16) -> Vec<Line<'static>> {
    let stats = &state.stats;
    let display = stats.display_state();
    let state_style = match display {
        ScanState::Scanning | ScanState::Partial => theme.warning(),
        ScanState::Complete => theme.success(),
        ScanState::Error => theme.danger(),
    };

    if display == ScanState::Error {
        let message = stats
            .error
            .clone()
            .unwrap_or_else(|| "Scan failed".to_string());
        return vec![
            Line::from(Span::styled(
                format!("Scan error: {}", format::sanitize(&message)),
                theme.danger(),
            )),
            counters_line(state, theme, width),
        ];
    }

    let mut first = vec![Span::styled("MFT records: ".to_string(), theme.dim())];
    let done = format::format_count(stats.records_done);
    match stats.records_total {
        Some(total) if total > 0 => {
            first.push(Span::styled(done, theme.body()));
            first.push(Span::styled(
                format!(" / ~{}", format::format_count(total)),
                theme.dim(),
            ));
            let ratio = stats.records_done as f64 / total as f64;
            let percent = (ratio * 100.0).clamp(0.0, 100.0).round();
            first.push(Span::styled(
                format!(
                    "   [{}]",
                    format::bar(ratio, 14, theme.glyphs.bar_full, theme.glyphs.bar_empty)
                ),
                state_style,
            ));
            first.push(Span::styled(format!(" ~{percent:.0}%"), theme.body()));
        }
        _ => {
            first.push(Span::styled(done, theme.body()));
            let marker = if display == ScanState::Partial {
                "   [best-effort]"
            } else {
                "   [scanning...]"
            };
            first.push(Span::styled(marker.to_string(), state_style));
        }
    }

    // Partial results keep the record line and the neutral counters. The
    // readable "not fully scanned" message is the one-line notice above the
    // footer, not a second paragraph in this fixed-height progress block.
    vec![Line::from(first), counters_line(state, theme, width)]
}

fn counters_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let stats = &state.stats;
    let text = if width < 70 {
        format!(
            "Unresolved: {} | Skipped: {} | {} rec/s",
            format::format_count(stats.unresolved),
            format::format_count(stats.skipped),
            format::format_count(stats.rate_per_second),
        )
    } else {
        format!(
            "Unresolved: {} | Skipped: {} | Scan rate: {} records/s",
            format::format_count(stats.unresolved),
            format::format_count(stats.skipped),
            format::format_count(stats.rate_per_second),
        )
    };
    Line::from(Span::styled(text, theme.dim()))
}

fn footer_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let glyphs = &theme.glyphs;
    if state.view == ViewMode::Search {
        let text = if state.search.is_editing() {
            "Type pattern  * wildcard  ; separate  Enter Search  Esc Back  Tab View"
        } else {
            "Up/Down Select  / Edit  Enter Edit  Esc Back  Tab View"
        };
        return Line::from(Span::styled(text.to_string(), theme.dim()));
    }
    let hints = if width >= 74 {
        format!(
            "{} Select  {} Enter  {} Back  Tab View  S Sort  / Search  O Actions  ? Help",
            glyphs.up_down, glyphs.arrow_right, glyphs.arrow_left
        )
    } else {
        format!("{} Select  Enter/Back  Tab  S  ?", glyphs.up_down)
    };
    Line::from(Span::styled(hints, theme.dim()))
}

/// The single temporary message shown above the footer hints. A command
/// notice wins over the scan state; the scan note only appears while a
/// best-effort scan is incomplete. Both are already short and one line.
fn active_notice(state: &BrowserState) -> Option<String> {
    if let Some(notice) = &state.notice {
        return Some(notice.clone());
    }
    (state.stats.display_state() == ScanState::Partial).then(|| state.stats.partial_note())
}

fn notice_line(state: &BrowserState, theme: &Theme, width: u16) -> Line<'static> {
    let Some(notice) = active_notice(state) else {
        return Line::default();
    };
    let text = format!("! {}", format::sanitize(&notice));
    Line::from(Span::styled(
        format::truncate_width(&text, width as usize, theme.glyphs.ellipsis),
        theme.warning(),
    ))
}

fn rule_line(width: u16, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(
        theme.glyphs.rule.to_string().repeat(width as usize),
        theme.rule_style(),
    ))
}

fn render_help(frame: &mut Frame, theme: &Theme) {
    let area = centered(frame.area(), 62, 22);
    frame.render_widget(Clear, area);
    let glyphs = &theme.glyphs;
    let rows = [
        (glyphs.up_down, "Move selection"),
        (glyphs.arrow_right, "Enter directory / file actions"),
        (glyphs.arrow_left, "Return to parent"),
        ("O", "Actions for selected file or folder"),
        ("Home / End", "First / last row"),
        ("PgUp / PgDn", "Scroll one viewport"),
        ("Tab", "Cycle views"),
        ("S", "Cycle sort field and direction"),
        ("M", "Toggle logical / allocated size"),
        ("D", "Diagnostics overlay"),
        ("/", "Search indexed paths"),
        ("L", "Largest files view"),
        ("R", "Rescan current scope"),
        ("V", "Return to volume picker"),
        ("Esc", "Close overlay / secondary view"),
        ("Q", "Quit and restore terminal"),
    ];
    let mut lines = Vec::with_capacity(rows.len());
    for (key, action) in rows {
        lines.push(Line::from(vec![
            Span::styled(format!(" {key:<14}"), theme.accent()),
            Span::styled(action.to_string(), theme.body()),
        ]));
    }
    let block = Block::bordered()
        .title(" Help ")
        .border_style(theme.accent());
    frame.render_widget(Paragraph::new(lines).block(block).style(theme.body()), area);
}

fn render_menu(frame: &mut Frame, menu: &mut ActionMenu, theme: &Theme) {
    let area = centered(frame.area(), 48, 8);
    menu.rows_area = Rect::default();
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width.saturating_sub(2) as usize;
    let path = format::sanitize(&menu.path.to_string_lossy());
    let path_line = format!(
        " {}",
        format::truncate_width(&path, width.saturating_sub(1), theme.glyphs.ellipsis)
    );
    let mut lines = vec![Line::from(Span::styled(
        format::pad_right(&path_line, width),
        theme.dim(),
    ))];
    for (index, item) in menu.items().iter().enumerate() {
        let selected = index == menu.selected;
        let marker = if selected { theme.glyphs.selected } else { " " };
        let text = format!(
            "{marker} [{}] {}",
            item.hotkey.to_ascii_uppercase(),
            item.label
        );
        let text = format::truncate_width(&text, width, theme.glyphs.ellipsis);
        lines.push(Line::from(Span::styled(
            format::pad_right(&text, width),
            if selected {
                theme.selected()
            } else {
                theme.body()
            },
        )));
    }
    lines.push(Line::from(Span::styled(
        "  Enter run   Esc close",
        theme.dim(),
    )));
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .title(" Actions ")
        .border_style(theme.accent());
    let inner = block.inner(area);
    menu.rows_area = Rect::new(
        inner.x,
        inner.y.saturating_add(1),
        inner.width,
        inner
            .height
            .saturating_sub(1)
            .min(menu.items().len() as u16),
    );
    frame.render_widget(Paragraph::new(lines).block(block).style(theme.body()), area);
}

fn render_details(frame: &mut Frame, state: &BrowserState, theme: &Theme) {
    let area = centered(frame.area(), 68, 12);
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width.saturating_sub(2) as usize;
    let mut lines = Vec::new();
    if let Some(entry) = state.selection() {
        let path = state.selection_path().unwrap_or_default();
        let link = match entry.link_status {
            ViewEntry::LINK_HARDLINK => "hardlink",
            ViewEntry::LINK_DOS_ALIAS => "DOS alias",
            _ => "canonical",
        };
        let id = entry.id;
        let mut identity = format!("{}/{}/{}", id.volume, id.record, id.sequence);
        if id.name_index != 0 {
            identity.push_str(&format!("/{}", id.name_index));
        }
        let mut fields = vec![
            ("Name", entry.name.clone()),
            ("Path", path.to_string_lossy().into_owned()),
            (
                "Type",
                if entry.is_dir { "Folder" } else { "File" }.to_string(),
            ),
            ("Logical size", format::human_bytes(entry.logical)),
            ("Allocated size", format::human_bytes(entry.allocated)),
        ];
        if entry.is_dir {
            fields.push(("Files", format::format_count(entry.file_count)));
        }
        fields.push(("Link", link.to_string()));
        fields.push(("Identity", identity));
        for (label, value) in fields {
            let prefix = format!("{label:<16}");
            let value = format::truncate_width(
                &format::sanitize(&value),
                width.saturating_sub(format::display_width(&prefix)),
                theme.glyphs.ellipsis,
            );
            lines.push(Line::from(vec![
                Span::styled(prefix, theme.dim()),
                Span::styled(value, theme.body()),
            ]));
        }
        if !entry.is_canonical()
            && (entry.details_logical != entry.logical
                || entry.details_allocated != entry.allocated)
        {
            let mut values = Vec::new();
            if entry.details_logical != entry.logical {
                values.push(format!(
                    "File logical: {}",
                    format::human_bytes(entry.details_logical)
                ));
            }
            if entry.details_allocated != entry.allocated {
                values.push(format!(
                    "File allocated: {}",
                    format::human_bytes(entry.details_allocated)
                ));
            }
            lines.push(Line::from(Span::styled(values.join("  "), theme.body())));
        }
        lines.push(Line::from(Span::styled("Esc close", theme.dim())));
    } else {
        lines.push(Line::from(Span::styled("No selection", theme.dim())));
    }
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .title(" Details ")
        .border_style(theme.accent());
    frame.render_widget(Paragraph::new(lines).block(block).style(theme.body()), area);
}

/// Read-only diagnostics overlay (spec 5.3 and 10). It lists why records were
/// rejected or unresolved, the records read, skips and the current scan phase.
/// Every signal is textual; colour is only ever an accent, never the signal.
fn render_diagnostics(frame: &mut Frame, state: &BrowserState, theme: &Theme) {
    let lines = diagnostics_lines(state, theme);
    let area = frame.area();
    let height = (lines.len() as u16 + 2).max(4).min(area.height);
    let area = centered(area, 66, height);
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .title(" Diagnostics ")
        .border_style(theme.accent());
    frame.render_widget(Paragraph::new(lines).block(block).style(theme.body()), area);
}

fn diagnostics_lines(state: &BrowserState, theme: &Theme) -> Vec<Line<'static>> {
    let stats = &state.stats;
    let mut lines = Vec::new();

    let phase = stats
        .phase
        .clone()
        .unwrap_or_else(|| stats.display_state().label().to_string());

    let groups = split_reasons(&stats.reasons);
    let rejected_total = if groups.rejected.is_empty() {
        stats.skipped
    } else {
        reason_total(&groups.rejected)
    };

    lines.push(diagnostic_field("Scan phase", &phase, theme));
    lines.push(diagnostic_field(
        "Records read",
        &format::format_count(stats.records_done),
        theme,
    ));
    lines.push(diagnostic_field(
        "Rejected",
        &format::format_count(rejected_total),
        theme,
    ));
    lines.push(diagnostic_field(
        "Unresolved",
        &format::format_count(stats.unresolved),
        theme,
    ));
    lines.push(diagnostic_field(
        "Skipped",
        &format::format_count(stats.skipped),
        theme,
    ));
    if let Some(detail) = &state.engine_note {
        push_wrapped_field(&mut lines, "Engine detail", detail, theme);
    }
    lines.push(Line::from(""));

    if stats.reasons.is_empty() {
        lines.push(Line::from(Span::styled(
            "No rejected/unresolved breakdown available.",
            theme.dim(),
        )));
        return lines;
    }

    push_reason_section(&mut lines, "Rejected by reason", &groups.rejected, theme);
    push_reason_section(
        &mut lines,
        "Unresolved by reason",
        &groups.unresolved,
        theme,
    );
    if !groups.other.is_empty() {
        push_reason_section(&mut lines, "Other reasons", &groups.other, theme);
    }
    lines
}

fn diagnostic_field(label: &str, value: &str, theme: &Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<16}"), theme.dim()),
        Span::styled(format::sanitize(value), theme.body()),
    ])
}

/// Print a long value across several rows so the full detail stays readable in
/// the fixed-width diagnostics overlay instead of being clipped.
fn push_wrapped_field(lines: &mut Vec<Line<'static>>, label: &str, value: &str, theme: &Theme) {
    let value = format::sanitize(value);
    let chars: Vec<char> = value.chars().collect();
    if chars.is_empty() {
        return;
    }
    for (index, chunk) in chars.chunks(48).enumerate() {
        let text: String = chunk.iter().collect();
        if index == 0 {
            lines.push(diagnostic_field(label, &text, theme));
        } else {
            lines.push(Line::from(Span::styled(
                format!("{:16}{text}", ""),
                theme.body(),
            )));
        }
    }
}

fn push_reason_section(
    lines: &mut Vec<Line<'static>>,
    title: &str,
    reasons: &[(String, u64)],
    theme: &Theme,
) {
    lines.push(Line::from(Span::styled(
        title.to_string(),
        theme.accent().add_modifier(Modifier::BOLD),
    )));
    if reasons.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("  {} none", theme.glyphs.dot),
            theme.dim(),
        )));
        return;
    }
    for (reason, count) in reasons {
        let label = format::truncate_width(
            &format::sanitize(&reason_label(reason)),
            36,
            theme.glyphs.ellipsis,
        );
        lines.push(Line::from(vec![
            Span::styled(format!("  {label:<38}"), theme.body()),
            Span::styled(format::format_count(*count), theme.body()),
        ]));
    }
}

/// Split the worker's flat `reasons` list into rejected, unresolved and
/// unprefixed entries, preserving order. See [`crate::model::ScanStats::reasons`].
struct ReasonGroups {
    rejected: Vec<(String, u64)>,
    unresolved: Vec<(String, u64)>,
    other: Vec<(String, u64)>,
}

fn split_reasons(reasons: &[(String, u64)]) -> ReasonGroups {
    let mut groups = ReasonGroups {
        rejected: Vec::new(),
        unresolved: Vec::new(),
        other: Vec::new(),
    };
    for (label, count) in reasons {
        let trimmed = label.trim();
        if let Some(rest) = stripped_prefix(trimmed, "rejected:") {
            groups.rejected.push((rest.to_string(), *count));
        } else if let Some(rest) = stripped_prefix(trimmed, "unresolved:") {
            groups.unresolved.push((rest.to_string(), *count));
        } else {
            groups.other.push((trimmed.to_string(), *count));
        }
    }
    groups
}

fn stripped_prefix<'a>(label: &'a str, prefix: &str) -> Option<&'a str> {
    let head = label.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let rest = label[prefix.len()..].trim();
    (!rest.is_empty()).then_some(rest)
}

fn reason_total(reasons: &[(String, u64)]) -> u64 {
    reasons
        .iter()
        .fold(0u64, |acc, (_, count)| acc.saturating_add(*count))
}

/// Friendly labels mirroring the `rustsize-ntfs` `Reason` variants (spec 5.3).
fn reason_label(reason: &str) -> String {
    match reason {
        "Malformed" => "Malformed record".to_string(),
        "Io" => "I/O error".to_string(),
        "DuplicateAttribute" => "Duplicate attribute".to_string(),
        "InvalidReference" => "Invalid reference".to_string(),
        "Cycle" => "Cyclic reference".to_string(),
        "Incomplete" => "Incomplete mapping".to_string(),
        "ResourceLimit" => "Resource limit".to_string(),
        other => other.to_string(),
    }
}

fn centered(area: Rect, max_width: u16, max_height: u16) -> Rect {
    let width = max_width.min(area.width);
    let height = max_height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}
