//! Volume picker (specification 2.1).

use ratatui::layout::{Alignment, Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::format;
use crate::model::{PickerState, Volume};
use crate::theme::Theme;

/// Draw the volume picker into the whole frame.
///
/// When [`PickerState::prompt`] is open the custom-directory row is replaced by
/// the inline path prompt, with validation and any NTFS/MFT note underneath.
pub fn render_picker(frame: &mut Frame, state: &PickerState, theme: &Theme) {
    let area = frame.area();
    let rows_y = area.y.saturating_add(5);
    state.rows_area.set(Rect::new(
        area.x,
        rows_y.min(area.bottom()),
        area.width,
        (state.volumes.len().saturating_add(2).min(u16::MAX as usize) as u16)
            .min(area.bottom().saturating_sub(rows_y)),
    ));
    if area.width == 0 || area.height == 0 {
        return;
    }
    let width = area.width as usize;
    let bar_width = width.saturating_sub(46).clamp(6, 16);

    let mut lines: Vec<Line<'static>> = vec![
        header_line(area.width, &state.version, theme),
        rule_line(width, theme),
        Line::raw(""),
        Line::from(Span::styled("Select a volume or directory", theme.body())),
        Line::raw(""),
    ];

    for (index, volume) in state.volumes.iter().enumerate() {
        lines.push(volume_line(
            volume,
            index == state.selected,
            bar_width,
            theme,
        ));
    }

    lines.push(Line::raw(""));
    lines.push(custom_line(state.is_custom_selected(), theme));
    lines.push(Line::raw(""));

    let mut cursor: Option<Position> = None;

    if let Some(prompt) = state.prompt.as_ref() {
        let prefix = "  Path  ";
        let prefix_width = format::display_width(prefix);
        let field_width = width.saturating_sub(prefix_width);
        let (visible, cursor_column) = visible_input(prompt.input(), prompt.cursor(), field_width);
        let row = lines.len() as u16;
        cursor = Some(Position::new(
            (prefix_width + cursor_column).min(width.saturating_sub(1)) as u16,
            row,
        ));

        let mut spans = vec![
            Span::styled(prefix.to_string(), theme.accent()),
            Span::styled(visible, theme.body()),
        ];
        if prompt.is_empty() {
            spans.push(Span::styled(
                "type or paste a path".to_string(),
                theme.dim(),
            ));
        }
        lines.push(Line::from(spans));

        if let Some(error) = prompt.error() {
            lines.push(Line::from(vec![
                Span::styled(format!("  {} ", theme.glyphs.cross), theme.danger()),
                Span::styled(format::sanitize(error), theme.danger()),
            ]));
        } else if let Some(note) = state.prompt_mft_note() {
            lines.push(Line::from(Span::styled(
                format!("  note  {}", format::sanitize(&note)),
                theme.dim(),
            )));
        } else {
            lines.push(Line::from(Span::styled(
                "  Enter a directory path and press Enter",
                theme.dim(),
            )));
        }

        lines.push(Line::raw(""));
        lines.push(Line::from(Span::styled(
            format!("{} Type a path   Enter Scan   Esc Back", theme.glyphs.dot),
            theme.dim(),
        )));
    } else {
        if state.volumes.is_empty() {
            lines.push(Line::from(Span::styled(
                "No mounted volumes discovered.",
                theme.dim(),
            )));
        } else if let Some(volume) = state.selected_volume() {
            lines.push(Line::from(vec![
                Span::styled(format!("{}  ", volume.mount), theme.accent()),
                Span::styled(format::sanitize(&volume.status_note()), theme.dim()),
            ]));
        } else {
            let hint = state
                .custom_dir
                .as_deref()
                .filter(|path| !path.is_empty())
                .map_or_else(
                    || "Enter a directory path, then press Enter".to_string(),
                    |path| format!("Custom directory: {}", format::sanitize(path)),
                );
            lines.push(Line::from(Span::styled(hint, theme.dim())));
        }

        lines.push(Line::from(Span::styled(
            format!("{} Select   Enter Scan   Esc Quit", theme.glyphs.up_down),
            theme.dim(),
        )));
    }

    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Left), area);
    if let Some(position) = cursor {
        frame.set_cursor_position(position);
    }
}

/// Slice the input into the cells visible in `width`, scrolling horizontally so
/// the cursor stays on screen. Returns the visible text and the cursor column
/// relative to the start of the field.
fn visible_input(input: &str, cursor: usize, width: usize) -> (String, usize) {
    if width == 0 {
        return (String::new(), 0);
    }
    let cursor = cursor.min(input.len());
    let cursor_cells = format::display_width(&input[..cursor]);
    let start = if cursor_cells >= width {
        cursor_cells + 1 - width
    } else {
        0
    };

    let mut visible = String::new();
    let mut cells = 0usize;
    for ch in input.chars() {
        let char_width = format::char_width(ch);
        if cells + char_width <= start {
            cells += char_width;
            continue;
        }
        if cells < start {
            // A wide glyph straddles the viewport edge; skip it entirely.
            cells += char_width;
            continue;
        }
        if cells + char_width > width {
            break;
        }
        visible.push(ch);
        cells += char_width;
    }

    let column = cursor_cells.saturating_sub(start).min(width - 1);
    (visible, column)
}

fn header_line(width: u16, version: &str, theme: &Theme) -> Line<'static> {
    let title = " RUSTSIZE";
    let subtitle = " / Disk space analyzer";
    let version = format!("v{version} ");
    let used = format::display_width(title)
        + format::display_width(subtitle)
        + format::display_width(&version);
    let gap = (width as usize).saturating_sub(used);
    Line::from(vec![
        Span::styled(
            title.to_string(),
            theme.accent().add_modifier(Modifier::BOLD),
        ),
        Span::styled(subtitle.to_string(), theme.body()),
        Span::raw(" ".repeat(gap)),
        Span::styled(version, theme.dim()),
    ])
}

fn rule_line(width: usize, theme: &Theme) -> Line<'static> {
    Line::from(Span::styled(
        theme.glyphs.rule.to_string().repeat(width),
        theme.rule_style(),
    ))
}

fn custom_line(selected: bool, theme: &Theme) -> Line<'static> {
    let marker = if selected { theme.glyphs.selected } else { " " };
    let text = format!("{marker} + Scan a custom directory...");
    if selected {
        Line::from(Span::styled(text, theme.selected()))
    } else {
        Line::from(Span::styled(text, theme.body()))
    }
}

fn volume_line(volume: &Volume, selected: bool, bar_width: usize, theme: &Theme) -> Line<'static> {
    let used = volume.used();
    let ratio = if volume.total == 0 {
        0.0
    } else {
        used as f64 / volume.total as f64
    };
    let bar = format::bar(
        ratio,
        bar_width,
        theme.glyphs.bar_full,
        theme.glyphs.bar_empty,
    );
    let pair = format::bytes_pair(used, volume.total);
    let marker = if selected { theme.glyphs.selected } else { " " };
    let label = format::truncate_width(&format::sanitize(&volume.label), 12, theme.glyphs.ellipsis);
    let full = format!(
        "{marker} {}  {}  {}  {bar}  {pair}",
        format::pad_right(&volume.mount, 2),
        format::pad_right(&label, 12),
        format::pad_right(&volume.filesystem, 6),
    );

    if selected {
        return Line::from(Span::styled(full, theme.selected()));
    }

    let filled = format::filled_cells(ratio, bar_width);
    let filled_bar: String = bar.chars().take(filled).collect();
    let empty_bar: String = bar.chars().skip(filled).collect();
    let prefix = format!(
        "{marker} {}  {}  {}  ",
        format::pad_right(&volume.mount, 2),
        format::pad_right(&label, 12),
        format::pad_right(&volume.filesystem, 6),
    );
    Line::from(vec![
        Span::styled(prefix, theme.body()),
        Span::styled(filled_bar, Style::default().fg(theme.bar_fill)),
        Span::styled(empty_bar, Style::default().fg(theme.bar_empty)),
        Span::styled(format!("  {pair}"), theme.body()),
    ])
}
