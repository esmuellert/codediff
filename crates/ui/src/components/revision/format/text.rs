//! Terminal cell-width measurement, truncation, middle-ellipsis, hash/rev formatting, and PR extraction.

/// Truncates a commit hash to the 7-character display prefix.
pub(crate) fn short_hash(hash: &str) -> &str {
    &hash[..hash.len().min(7)]
}

/// Shortens hex commit IDs (>= 12 chars) to 7 chars while leaving symbolic refs intact.
pub(crate) fn display_rev(rev: &str) -> &str {
    if rev.len() >= 12 && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
        short_hash(rev)
    } else {
        rev
    }
}

pub(crate) fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

pub(crate) fn truncate(text: &str, cells: u16) -> String {
    let line = line_index::LineIndex::new(text, 1);
    if (line.width().0 as u16) <= cells {
        return text.to_owned();
    }
    if cells == 0 {
        return String::new();
    }
    let end = line
        .cell_to_byte(line_index::CellCol(u32::from(cells - 1)))
        .0 as usize;
    format!("{}…", &text[..end])
}

pub(crate) fn middle_ellipsis(text: &str, max_cells: u16) -> String {
    if cell_width(text) <= max_cells {
        return text.to_owned();
    }
    if max_cells <= 3 {
        return truncate(text, max_cells);
    }

    if let Some(slash) = text.find('/') {
        let prefix = &text[..=slash];
        let prefix_w = cell_width(prefix);
        if prefix_w + 3 <= max_cells {
            let tail_budget = max_cells - prefix_w - 1;
            let tail = tail_fitting_cells(&text[slash + 1..], tail_budget);
            if !tail.is_empty() {
                return format!("{prefix}…{tail}");
            }
        }
    }

    let head_budget = (max_cells - 1) / 2;
    let tail_budget = max_cells - 1 - head_budget;
    let head = head_fitting_cells(text, head_budget);
    let tail = tail_fitting_cells(text, tail_budget);
    format!("{head}…{tail}")
}

pub(crate) fn head_fitting_cells(text: &str, budget: u16) -> &str {
    let line = line_index::LineIndex::new(text, 1);
    let end = line.cell_to_byte(line_index::CellCol(u32::from(budget))).0 as usize;
    &text[..end]
}

pub(crate) fn tail_fitting_cells(text: &str, budget: u16) -> &str {
    if budget == 0 || text.is_empty() {
        return "";
    }
    let line = line_index::LineIndex::new(text, 1);
    let mut used = 0u16;
    let mut start = text.len();
    for grapheme in line.graphemes().collect::<Vec<_>>().into_iter().rev() {
        let w = grapheme.width as u16;
        if used.saturating_add(w) > budget {
            break;
        }
        used += w;
        start = grapheme.byte.0 as usize;
    }
    &text[start..]
}

pub(crate) fn extract_pr_and_subject(subject: &str) -> (Option<String>, &str) {
    if let Some(after_prefix) = subject.strip_prefix("Merged PR ") {
        let digits_len = after_prefix.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len > 0 && after_prefix[digits_len..].starts_with(':') {
            let pr = format!("#{}", &after_prefix[..digits_len]);
            let rest = after_prefix[digits_len + 1..].trim_start();
            return (Some(pr), rest);
        }
    }

    if let Some(after_prefix) = subject.strip_prefix("Merge pull request #") {
        let digits_len = after_prefix.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len > 0 {
            let pr = format!("#{}", &after_prefix[..digits_len]);
            let rest = after_prefix[digits_len..].trim_start();
            return (Some(pr), rest);
        }
    }

    if let Some(without_paren) = subject.strip_suffix(')')
        && let Some(open) = without_paren.rfind(" (#")
    {
        let digits = &without_paren[open + 3..];
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return (Some(format!("#{digits}")), subject[..open].trim_end());
        }
    }

    (None, subject)
}
