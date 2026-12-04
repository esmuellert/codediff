//! Ref/PR pill capsules, deduplication, width fitting, and middle-ellipsis.

use loom::Paint;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

use crate::Commit;
use crate::theme::{Rgb, Theme, blend};

pub(super) const SPOTLIGHT_DIM_ALPHA: u32 = 30;
const PILL_BG_ALPHA: u32 = 22;
const PILL_DIM_BG_ALPHA: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::components::revision_picker) enum CapsuleKind {
    HeadBranch,
    LocalBranch,
    RemoteBranch,
    Tag,
    Overflow,
    Pr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::components::revision_picker) struct Capsule {
    pub label: String,
    pub kind: CapsuleKind,
}

impl Capsule {
    pub(super) fn color(&self, theme: &Theme) -> Color {
        match self.kind {
            CapsuleKind::HeadBranch => theme.change.gained,
            CapsuleKind::LocalBranch => theme.tree.directory,
            CapsuleKind::RemoteBranch => theme.code.constant,
            CapsuleKind::Tag => theme.change.modified,
            CapsuleKind::Overflow => theme.tree.count,
            CapsuleKind::Pr => theme.code.keyword,
        }
    }
}

pub(in crate::components::revision_picker) fn cell_width(text: &str) -> u16 {
    line_index::LineIndex::new(text, 1).width().0 as u16
}

pub(super) fn truncate(text: &str, cells: u16) -> String {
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

pub(super) fn middle_ellipsis(text: &str, max_cells: u16) -> String {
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

fn head_fitting_cells(text: &str, budget: u16) -> &str {
    let line = line_index::LineIndex::new(text, 1);
    let end = line.cell_to_byte(line_index::CellCol(u32::from(budget))).0 as usize;
    &text[..end]
}

fn tail_fitting_cells(text: &str, budget: u16) -> String {
    let mut chars: Vec<char> = Vec::new();
    let mut used = 0u16;
    for ch in text.chars().rev() {
        let mut buf = [0u8; 4];
        let w = cell_width(ch.encode_utf8(&mut buf));
        if used + w > budget {
            break;
        }
        used += w;
        chars.push(ch);
    }
    chars.into_iter().rev().collect()
}

pub(in crate::components::revision_picker) fn deduplicated_refs(commit: &Commit) -> Vec<Capsule> {
    let mut capsules = Vec::new();
    let mut consumed_remotes: Vec<String> = Vec::new();

    if commit.current {
        if let Some(first) = commit.branches.first() {
            let remote_name = format!("origin/{first}");
            let label = if commit.remotes.iter().any(|r| r == &remote_name) {
                consumed_remotes.push(remote_name);
                format!("⇅ {first}")
            } else {
                first.clone()
            };
            capsules.push(Capsule {
                label,
                kind: CapsuleKind::HeadBranch,
            });
        } else {
            capsules.push(Capsule {
                label: "HEAD".to_owned(),
                kind: CapsuleKind::HeadBranch,
            });
        }
    }

    let skip_first = usize::from(commit.current && !commit.branches.is_empty());
    for branch in commit.branches.iter().skip(skip_first) {
        let remote_name = format!("origin/{branch}");
        let label = if commit.remotes.iter().any(|r| r == &remote_name) {
            consumed_remotes.push(remote_name);
            format!("⇅ {branch}")
        } else {
            branch.clone()
        };
        capsules.push(Capsule {
            label,
            kind: CapsuleKind::LocalBranch,
        });
    }

    for remote in &commit.remotes {
        if !consumed_remotes.iter().any(|c| c == remote) {
            capsules.push(Capsule {
                label: remote.clone(),
                kind: CapsuleKind::RemoteBranch,
            });
        }
    }

    let mut ordered_tags: Vec<&str> = commit.tags.iter().map(String::as_str).collect();
    if ordered_tags.len() > 1
        && let Some(best_idx) = ordered_tags
            .iter()
            .enumerate()
            .min_by_key(|(idx, tag)| (tag_priority(tag), *idx))
            .map(|(idx, _)| idx)
    {
        let best = ordered_tags.remove(best_idx);
        ordered_tags.insert(0, best);
    }
    for tag in ordered_tags {
        capsules.push(Capsule {
            label: tag.to_owned(),
            kind: CapsuleKind::Tag,
        });
    }

    capsules
}

fn tag_priority(tag: &str) -> u8 {
    let is_semver = tag
        .strip_prefix('v')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    if is_semver && !tag.contains('@') && !tag.contains('/') {
        0
    } else if !tag.contains('@') && !tag.contains('/') {
        1
    } else {
        2
    }
}

fn is_branch_kind(kind: CapsuleKind) -> bool {
    matches!(
        kind,
        CapsuleKind::HeadBranch | CapsuleKind::LocalBranch | CapsuleKind::RemoteBranch
    )
}

fn split_inline_and_overflow_refs(commit: &Commit) -> (Vec<Capsule>, Vec<Capsule>) {
    let all = deduplicated_refs(commit);
    if all.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let primary_branch_idx = all.iter().position(|c| is_branch_kind(c.kind));
    let primary_tag_idx = all.iter().position(|c| c.kind == CapsuleKind::Tag);

    let mut inline = Vec::new();
    if let Some(idx) = primary_branch_idx {
        inline.push(all[idx].clone());
    }
    if let Some(idx) = primary_tag_idx {
        inline.push(all[idx].clone());
    }

    let overflow = all
        .into_iter()
        .enumerate()
        .filter(|(idx, _)| Some(*idx) != primary_branch_idx && Some(*idx) != primary_tag_idx)
        .map(|(_, c)| c)
        .collect();

    (inline, overflow)
}

pub(in crate::components::revision_picker) fn has_overflow_refs(commit: &Commit) -> bool {
    !split_inline_and_overflow_refs(commit).1.is_empty()
}

pub(super) fn inline_ref_capsules(commit: &Commit) -> Vec<Capsule> {
    let (mut inline, overflow) = split_inline_and_overflow_refs(commit);
    if !overflow.is_empty() {
        inline.push(Capsule {
            label: format!("+{}", overflow.len()),
            kind: CapsuleKind::Overflow,
        });
    }
    inline
}

pub(super) fn extract_pr_and_subject(subject: &str) -> (Option<String>, &str) {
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

pub(super) fn fg_style(base: Style, fg: Color, dimmed: bool) -> Style {
    if !dimmed {
        return base.fg(fg);
    }
    match (fg, base.bg) {
        (Color::Rgb(fr, fg_g, fb), Some(Color::Rgb(br, bg_g, bb))) => {
            let blended = blend(Rgb(fr, fg_g, fb), Rgb(br, bg_g, bb), SPOTLIGHT_DIM_ALPHA);
            base.fg(Color::from(blended))
        }
        _ => base.fg(fg).add_modifier(Modifier::DIM),
    }
}

pub(super) fn paint_capsule(
    paint: &mut Paint<'_>,
    area: Rect,
    capsule: &Capsule,
    theme: &Theme,
    base: Style,
    dimmed: bool,
) -> u16 {
    let (x, y) = (area.x, area.y);
    let fg_color = capsule.color(theme);
    let label_w = cell_width(&capsule.label);
    if let (Some(Color::Rgb(fr, fg_g, fb)), Some(Color::Rgb(br, bg_g, bb))) =
        (Some(fg_color), base.bg.or(theme.normal.bg))
    {
        let fg_rgb = Rgb(fr, fg_g, fb);
        let bg_rgb = Rgb(br, bg_g, bb);
        let pill_fg = if dimmed {
            Color::from(blend(fg_rgb, bg_rgb, SPOTLIGHT_DIM_ALPHA))
        } else {
            fg_color
        };
        let pill_bg = Color::from(blend(
            fg_rgb,
            bg_rgb,
            if dimmed {
                PILL_DIM_BG_ALPHA
            } else {
                PILL_BG_ALPHA
            },
        ));
        let cap_style = Style::new().fg(pill_bg).bg(Color::from(bg_rgb));
        let text_style = Style::new().fg(pill_fg).bg(pill_bg);
        paint.set(x, y, "\u{e0b6}", cap_style);
        paint.write(x + 1, y, &capsule.label, text_style);
        paint.set(x + 1 + label_w, y, "\u{e0b4}", cap_style);
        return label_w + 2;
    }

    let style = fg_style(base, fg_color, dimmed);
    paint.write(x, y, &format!("[{}]", capsule.label), style)
}

fn fit_ref_capsules(capsules: &mut [Capsule], budget: u16) {
    let count = capsules.len();
    if count == 0 {
        return;
    }
    let sep_total = (count as u16).saturating_sub(1);
    let overflow_w: u16 = capsules
        .iter()
        .filter(|c| c.kind == CapsuleKind::Overflow)
        .map(|c| 2 + cell_width(&c.label))
        .sum();
    let adjustable_indices: Vec<usize> = capsules
        .iter()
        .enumerate()
        .filter(|(_, c)| c.kind != CapsuleKind::Overflow)
        .map(|(idx, _)| idx)
        .collect();
    if adjustable_indices.is_empty() {
        return;
    }
    let available_for_refs = budget.saturating_sub(sep_total + overflow_w);
    let total_needed: u16 = adjustable_indices
        .iter()
        .map(|&idx| 2 + cell_width(&capsules[idx].label))
        .sum();
    if total_needed <= available_for_refs {
        return;
    }

    let mut remaining_budget = available_for_refs;
    let mut unsettled = adjustable_indices;
    loop {
        if unsettled.is_empty() {
            return;
        }
        let fair = remaining_budget / (unsettled.len() as u16);
        let mut progressed = false;
        unsettled.retain(|&idx| {
            let cap_w = 2 + cell_width(&capsules[idx].label);
            if cap_w <= fair {
                remaining_budget = remaining_budget.saturating_sub(cap_w);
                progressed = true;
                false
            } else {
                true
            }
        });
        if !progressed {
            break;
        }
    }

    if unsettled.is_empty() {
        return;
    }
    let per_capsule_budget = (remaining_budget / (unsettled.len() as u16)).saturating_sub(2);
    if per_capsule_budget < 3 {
        return;
    }
    for idx in unsettled {
        let current_w = cell_width(&capsules[idx].label);
        if current_w > per_capsule_budget {
            capsules[idx].label = middle_ellipsis(&capsules[idx].label, per_capsule_budget);
        }
    }
}

pub(super) fn layout_entry_refs(
    commit: &Commit,
    budget: u16,
) -> (Vec<Capsule>, Option<String>, &str) {
    let (pr_number, clean_subject) = extract_pr_and_subject(&commit.subject);
    let mut ref_capsules = inline_ref_capsules(commit);
    if !ref_capsules.is_empty() {
        let pr_w = pr_number.as_ref().map_or(0, |pr| 1 + 2 + cell_width(pr));
        let subject_w = if clean_subject.is_empty() {
            0
        } else {
            1 + cell_width(clean_subject)
        };
        let pr_and_subject_w = pr_w + subject_w;
        let min_subject_reserve = pr_and_subject_w.min(36).min(budget / 2);
        let ref_budget = budget.saturating_sub(min_subject_reserve);
        fit_ref_capsules(&mut ref_capsules, ref_budget);
    }
    (ref_capsules, pr_number, clean_subject)
}

pub(super) fn overflow_capsule_at(commit: &Commit, text_budget: u16, rel_x: u16) -> bool {
    if text_budget == 0 {
        return false;
    }
    let (ref_capsules, _, _) = layout_entry_refs(commit, text_budget);
    if ref_capsules.is_empty() {
        return false;
    }
    let mut used = 0u16;
    for (index, capsule) in ref_capsules.iter().enumerate() {
        let cap_w = 2 + cell_width(&capsule.label);
        let gap = u16::from(index > 0);
        if used + gap + cap_w > text_budget {
            break;
        }
        used += gap;
        if capsule.kind == CapsuleKind::Overflow {
            return rel_x >= used && rel_x < used + cap_w;
        }
        used += cap_w;
    }
    false
}

pub(in crate::components::revision_picker) fn expanded_capsule_rows(
    commit: &Commit,
    wrap_budget: u16,
) -> Vec<Vec<Capsule>> {
    let (_, overflow_pills) = split_inline_and_overflow_refs(commit);
    if overflow_pills.is_empty() || wrap_budget <= 2 {
        return Vec::new();
    }
    let mut lines: Vec<Vec<Capsule>> = Vec::new();
    let mut current: Vec<Capsule> = Vec::new();
    let mut used = 0u16;

    for mut pill in overflow_pills {
        let mut pill_w = 2 + cell_width(&pill.label);
        if pill_w > wrap_budget {
            pill.label = middle_ellipsis(&pill.label, wrap_budget.saturating_sub(2));
            pill_w = 2 + cell_width(&pill.label);
        }
        let gap = u16::from(!current.is_empty());
        if !current.is_empty() && used + gap + pill_w > wrap_budget {
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        let gap = u16::from(!current.is_empty());
        used += gap + pill_w;
        current.push(pill);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}
