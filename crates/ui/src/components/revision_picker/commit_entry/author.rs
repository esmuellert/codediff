//! Author name cleaning, compact formatting, and deterministic OKLCH colours.

use ratatui::style::Color;

use super::super::commit_graph::GraphColor;
use super::capsule::{cell_width, truncate};
use crate::theme::Theme;

pub(super) fn clean_author(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(stripped) = s.strip_suffix("[bot]").or_else(|| s.strip_suffix("[Bot]")) {
        let trimmed = stripped.trim_end();
        if !trimmed.is_empty() {
            s = trimmed;
        }
    }
    loop {
        let trimmed = strip_trailing_tag(s, '(', ')')
            .or_else(|| strip_trailing_tag(s, '[', ']'))
            .map(str::trim_end);
        match trimmed {
            Some(next) if !next.is_empty() => s = next,
            _ => break,
        }
    }
    if let Some((last, first)) = s.split_once(',')
        && !first.contains(',')
    {
        let last = last.trim();
        let first = first.trim();
        if !last.is_empty() && !first.is_empty() {
            return format!("{first} {last}");
        }
    }
    s.to_owned()
}

fn strip_trailing_tag(s: &str, open: char, close: char) -> Option<&str> {
    let inner = s.strip_suffix(close)?;
    let idx = inner.rfind(open)?;
    (idx > 0 && inner[..idx].ends_with(char::is_whitespace)).then_some(&inner[..idx])
}

pub(super) fn author_initials(raw: &str) -> String {
    let cleaned = clean_author(raw);
    let words: Vec<&str> = cleaned
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    if words.len() >= 2 {
        let first = words[0].chars().next().unwrap_or(' ');
        let mut buf = [0u8; 4];
        let first_str = first.encode_utf8(&mut buf);
        if cell_width(first_str) >= 2 {
            out.push(first);
            return out;
        }
        out.extend(first.to_uppercase());
        if let Some(last) = words.last().and_then(|w| w.chars().next()) {
            let last_str = last.encode_utf8(&mut buf);
            if cell_width(last_str) < 2 {
                out.extend(last.to_uppercase());
            }
        }
        return out;
    }
    for ch in words[0].chars() {
        let mut buf = [0u8; 4];
        let ch_str = ch.encode_utf8(&mut buf);
        let w = cell_width(ch_str);
        if out.is_empty() && w >= 2 {
            out.push(ch);
            break;
        }
        if cell_width(&out) + w > 2 {
            break;
        }
        out.extend(ch.to_uppercase());
        if cell_width(&out) >= 2 {
            break;
        }
    }
    out
}

pub(super) fn compact_author_name(raw: &str, max_cells: u16) -> String {
    let cleaned = clean_author(raw);
    if cell_width(&cleaned) <= max_cells {
        return cleaned;
    }
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.len() >= 2
        && let Some(last_initial) = words.last().and_then(|w| w.chars().next())
    {
        let first_part = words[..words.len() - 1].join(" ");
        let abbreviated = format!("{first_part} {last_initial}.");
        if cell_width(&abbreviated) <= max_cells {
            return abbreviated;
        }
        return truncate(&abbreviated, max_cells);
    }
    truncate(&cleaned, max_cells)
}

pub(super) fn author_seed(raw: &str) -> u16 {
    let cleaned = clean_author(raw);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for ch in cleaned.chars().filter(|c| !c.is_whitespace()) {
        for lower in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            for &byte in lower.encode_utf8(&mut buf).as_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
    (hash % 3600) as u16
}

pub(in crate::components::revision_picker) fn author_graph_color(raw: &str) -> GraphColor {
    GraphColor::Author(author_seed(raw))
}

pub(super) fn author_color(raw: &str, theme: &Theme) -> Color {
    graph_color_to_ratatui(author_graph_color(raw), theme)
}

pub(in crate::components::revision_picker) fn graph_color_to_ratatui(
    color: GraphColor,
    theme: &Theme,
) -> Color {
    match color {
        GraphColor::Default => theme.tree.marker,
        GraphColor::Author(seed) => {
            if matches!(theme.normal.bg, Some(Color::Rgb(..))) {
                let l = if theme.dark { 0.74 } else { 0.44 };
                oklch_to_srgb(l, 0.125, (seed % 360) as f32)
            } else {
                let palette = [
                    theme.border_focused.fg.unwrap_or(theme.tree.marker),
                    theme.change.gained,
                    theme.change.modified,
                    theme.code.keyword,
                    theme.code.property,
                    theme.change.untracked,
                ];
                palette[usize::from(seed) % palette.len()]
            }
        }
    }
}

fn oklch_to_srgb(l: f32, c: f32, h_deg: f32) -> Color {
    let h_rad = h_deg.to_radians();
    let a = c * h_rad.cos();
    let b = c * h_rad.sin();

    let l_ = l + 0.396_337_78 * a + 0.215_803_76 * b;
    let m_ = l - 0.105_561_35 * a - 0.063_854_17 * b;
    let s_ = l - 0.089_484_18 * a - 1.291_485_5 * b;

    let l3 = l_ * l_ * l_;
    let m3 = m_ * m_ * m_;
    let s3 = s_ * s_ * s_;

    let r_lin = 4.076_741_7 * l3 - 3.307_711_6 * m3 + 0.230_969_93 * s3;
    let g_lin = -1.268_438 * l3 + 2.609_757_4 * m3 - 0.341_319_4 * s3;
    let b_lin = -0.004_196_086_3 * l3 - 0.703_418_6 * m3 + 1.707_614_7 * s3;

    Color::Rgb(to_srgb_u8(r_lin), to_srgb_u8(g_lin), to_srgb_u8(b_lin))
}

fn to_srgb_u8(lin: f32) -> u8 {
    let clamped = lin.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        12.92 * clamped
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_bot_suffix_org_tags_and_inverted_names() {
        assert_eq!(clean_author("github-actions[bot]"), "github-actions");
        assert_eq!(clean_author("dependabot[Bot]"), "dependabot");
        assert_eq!(
            clean_author("Alexandria Montgomery (Vendor Corp)"),
            "Alexandria Montgomery"
        );
        assert_eq!(clean_author("John Doe [EXT]"), "John Doe");
        assert_eq!(clean_author("Chen, Alice"), "Alice Chen");
    }

    #[test]
    fn formats_initials_and_compact_names() {
        assert_eq!(author_initials("Alice Chen"), "AC");
        assert_eq!(author_initials("Robert James Miller"), "RM");
        assert_eq!(author_initials("github-actions[bot]"), "GA");
        assert_eq!(author_initials("alice"), "AL");
        assert_eq!(author_initials("李 明"), "李");
        assert_eq!(compact_author_name("Johnathan Smith", 12), "Johnathan S.");
    }

    #[test]
    fn seed_ignores_case_and_whitespace() {
        assert_eq!(author_seed("Bob Smith"), author_seed("bobsmith"));
        assert_eq!(author_seed("Chen, Alice"), author_seed("alice chen"));
    }

    #[test]
    fn oklch_produces_rgb_for_truecolor_and_palette_for_basic() {
        assert!(matches!(
            author_color("Alice Chen", &Theme::DARK),
            Color::Rgb(..)
        ));
        assert!(matches!(
            author_color("Alice Chen", &Theme::LIGHT),
            Color::Rgb(..)
        ));
        let basic = Theme::named("basic-dark").unwrap();
        assert!(!matches!(
            author_color("Alice Chen", &basic),
            Color::Rgb(..)
        ));
    }
}
