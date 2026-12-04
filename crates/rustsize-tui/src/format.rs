//! Formatting helpers shared by the views.

use std::time::Duration;

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];

/// Display width of a string in terminal cells.
pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Display width of a single character in terminal cells.
pub fn char_width(ch: char) -> usize {
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

/// Replace terminal control characters so names cannot corrupt the view.
pub fn sanitize(text: &str) -> String {
    text.chars()
        .map(|ch| if ch.is_control() { '?' } else { ch })
        .collect()
}

/// Truncate to a display width, appending an ellipsis when clipped.
pub fn truncate_width(text: &str, max_width: usize, ellipsis: &str) -> String {
    if max_width == 0 {
        return String::new();
    }
    if display_width(text) <= max_width {
        return text.to_string();
    }
    let ellipsis_width = display_width(ellipsis);
    if max_width <= ellipsis_width {
        return ellipsis.chars().take(max_width).collect();
    }
    let budget = max_width - ellipsis_width;
    let mut out = String::new();
    let mut used = 0;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + width > budget {
            break;
        }
        out.push(ch);
        used += width;
    }
    out.push_str(ellipsis);
    out
}

/// Pad on the right up to a display width.
pub fn pad_right(text: &str, width: usize) -> String {
    let mut out = text.to_string();
    let current = display_width(text);
    if current < width {
        out.push_str(&" ".repeat(width - current));
    }
    out
}

/// Pad on the left up to a display width.
pub fn pad_left(text: &str, width: usize) -> String {
    let current = display_width(text);
    if current < width {
        format!("{}{text}", " ".repeat(width - current))
    } else {
        text.to_string()
    }
}

fn unit_index(bytes: u64) -> usize {
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    unit
}

fn scaled(bytes: u64, unit: usize) -> f64 {
    bytes as f64 / 1024f64.powi(unit as i32)
}

fn trim_decimal(value: f64) -> String {
    let text = format!("{value:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_string)
}

/// Human readable byte count, e.g. `112.4 GiB` or `342 GiB`.
pub fn human_bytes(bytes: u64) -> String {
    let unit = unit_index(bytes);
    format!("{} {}", trim_decimal(scaled(bytes, unit)), UNITS[unit])
}

/// Shared-unit pair used by the picker: `342 / 512 GiB`.
pub fn bytes_pair(used: u64, total: u64) -> String {
    let unit = unit_index(used.max(total));
    format!(
        "{} / {} {}",
        trim_decimal(scaled(used, unit)),
        trim_decimal(scaled(total, unit)),
        UNITS[unit]
    )
}

/// Thousands-separated integer: `182,492`.
pub fn format_count(value: u64) -> String {
    let digits = value.to_string();
    let length = digits.len();
    let mut out = String::with_capacity(length + length / 3);
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (length - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Elapsed scan time, e.g. `9.2 s` or `2m 05.0s`.
pub fn format_elapsed(elapsed: Duration) -> String {
    let seconds = elapsed.as_secs_f64();
    if seconds < 60.0 {
        format!("{seconds:.1} s")
    } else {
        let minutes = (seconds / 60.0).floor();
        let rest = seconds - minutes * 60.0;
        format!("{minutes:.0}m {rest:04.1}s")
    }
}

/// Number of filled cells for a ratio in `0.0..=1.0`.
pub fn filled_cells(ratio: f64, width: usize) -> usize {
    if width == 0 {
        return 0;
    }
    let ratio = if ratio.is_finite() {
        ratio.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut filled = (ratio * width as f64).round() as usize;
    if ratio > 0.0 && filled == 0 {
        filled = 1;
    }
    filled.min(width)
}

/// Proportional bar of the requested width.
pub fn bar(ratio: f64, width: usize, full: char, empty: char) -> String {
    let filled = filled_cells(ratio, width);
    let mut out = String::with_capacity(width);
    for _ in 0..filled {
        out.push(full);
    }
    for _ in filled..width {
        out.push(empty);
    }
    out
}

/// Percentage of `total`, or `None` when there is no denominator.
pub fn share_percent(value: u64, total: u64) -> Option<f64> {
    if total == 0 {
        None
    } else {
        Some(value as f64 / total as f64 * 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_bytes() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(1024), "1 KiB");
        assert_eq!(human_bytes(342 * 1024 * 1024 * 1024), "342 GiB");
        assert_eq!(
            bytes_pair(342 * 1024 * 1024 * 1024, 512 * 1024 * 1024 * 1024),
            "342 / 512 GiB"
        );
        assert_eq!(format_count(182_492), "182,492");
    }

    #[test]
    fn truncates_by_display_width() {
        assert_eq!(truncate_width("AppData", 10, "…"), "AppData");
        assert_eq!(truncate_width("ApplicationData", 6, "…"), "Appli…");
        // Wide glyphs count as two cells.
        assert_eq!(truncate_width("日本語", 5, "…"), "日本…");
    }

    #[test]
    fn builds_bars() {
        assert_eq!(bar(0.0, 4, '#', '-'), "----");
        assert_eq!(bar(1.0, 4, '#', '-'), "####");
        assert_eq!(bar(0.5, 4, '#', '-'), "##--");
        assert_eq!(bar(0.01, 4, '#', '-'), "#---");
    }
}
