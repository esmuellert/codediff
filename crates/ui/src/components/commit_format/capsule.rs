//! Ref/PR pill capsules, deduplication, width fitting, and painting.

use loom::Paint;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::text::{cell_width, extract_pr_and_subject, middle_ellipsis};
use crate::Commit;
use crate::components::pill::{Pill, PillFill};
use crate::theme::{Rgb, Theme, blend};

const SPOTLIGHT_DIM_ALPHA: u32 = 30;
const PILL_BG_ALPHA: u32 = 22;
const PILL_DIM_BG_ALPHA: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CapsuleType {
    HeadBranch,
    LocalBranch,
    RemoteBranch,
    Tag,
    Overflow,
    Pr,
}

impl CapsuleType {
    pub(crate) fn is_branch(self) -> bool {
        matches!(
            self,
            Self::HeadBranch | Self::LocalBranch | Self::RemoteBranch
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Capsule {
    pub label: String,
    pub capsule_type: CapsuleType,
}

impl Capsule {
    pub(crate) fn color(&self, theme: &Theme) -> Color {
        match self.capsule_type {
            CapsuleType::HeadBranch => theme.change.gained,
            CapsuleType::LocalBranch => theme.tree.directory,
            CapsuleType::RemoteBranch => theme.code.constant,
            CapsuleType::Tag => theme.change.modified,
            CapsuleType::Overflow => theme.tree.count,
            CapsuleType::Pr => theme.code.keyword,
        }
    }

    pub(crate) fn paint(
        &self,
        paint: &mut Paint<'_>,
        area: Rect,
        theme: &Theme,
        base: Style,
        dimmed: bool,
    ) -> u16 {
        let fg_color = self.color(theme);
        let outer_bg = base.bg.or(theme.normal.bg);
        let fg = match (fg_color, outer_bg) {
            (Color::Rgb(fr, fg_g, fb), Some(Color::Rgb(br, bg_g, bb))) if dimmed => Color::from(
                blend(Rgb(fr, fg_g, fb), Rgb(br, bg_g, bb), SPOTLIGHT_DIM_ALPHA),
            ),
            _ => fg_color,
        };
        let alpha = if dimmed {
            PILL_DIM_BG_ALPHA
        } else {
            PILL_BG_ALPHA
        };
        Pill::paint(
            paint,
            area.x,
            area.y,
            [(self.label.as_str(), fg)],
            PillFill::Tinted(fg_color, alpha),
            outer_bg,
        )
    }

    pub(crate) fn from_commit(commit: &Commit) -> Vec<Self> {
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
                capsules.push(Self {
                    label,
                    capsule_type: CapsuleType::HeadBranch,
                });
            } else {
                capsules.push(Self {
                    label: "HEAD".to_owned(),
                    capsule_type: CapsuleType::HeadBranch,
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
            capsules.push(Self {
                label,
                capsule_type: CapsuleType::LocalBranch,
            });
        }

        for remote in &commit.remotes {
            if !consumed_remotes.iter().any(|c| c == remote) {
                capsules.push(Self {
                    label: remote.clone(),
                    capsule_type: CapsuleType::RemoteBranch,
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
            capsules.push(Self {
                label: tag.to_owned(),
                capsule_type: CapsuleType::Tag,
            });
        }

        capsules
    }

    pub(crate) fn branches_and_pr(commit: &Commit) -> Vec<Self> {
        let mut out: Vec<Self> = Self::from_commit(commit)
            .into_iter()
            .filter(|capsule| capsule.capsule_type.is_branch())
            .collect();
        if let (Some(pr), _) = extract_pr_and_subject(&commit.subject) {
            out.push(Self {
                label: pr,
                capsule_type: CapsuleType::Pr,
            });
        }
        out
    }

    pub(crate) fn tags(commit: &Commit) -> Vec<Self> {
        Self::from_commit(commit)
            .into_iter()
            .filter(|capsule| capsule.capsule_type == CapsuleType::Tag)
            .collect()
    }

    pub(crate) fn wrap_lines(capsules: &[Self], width: u16) -> Vec<Vec<Self>> {
        if capsules.is_empty() || width <= 2 {
            return Vec::new();
        }
        let mut lines = Vec::new();
        let mut current = Vec::new();
        let mut used = 0u16;

        for pill in capsules {
            let mut item = pill.clone();
            let mut pill_w = 2 + cell_width(&item.label);
            if pill_w > width {
                item.label = middle_ellipsis(&item.label, width.saturating_sub(2).max(1));
                pill_w = 2 + cell_width(&item.label);
            }
            let gap = u16::from(!current.is_empty());
            if !current.is_empty() && used + gap + pill_w > width {
                lines.push(std::mem::take(&mut current));
                used = 0;
            }
            let gap = u16::from(!current.is_empty());
            used += gap + pill_w;
            current.push(item);
        }
        if !current.is_empty() {
            lines.push(current);
        }
        lines
    }

    pub(crate) fn collapse_line(capsules: &[Self], width: u16) -> (Vec<Self>, bool) {
        if capsules.is_empty() {
            return (Vec::new(), false);
        }
        let total = capsules.len();
        let total_w: u16 = capsules
            .iter()
            .enumerate()
            .map(|(i, c)| u16::from(i > 0) + 2 + cell_width(&c.label))
            .sum();
        if total_w <= width {
            return (capsules.to_vec(), false);
        }

        for keep in (1..total).rev() {
            let overflow_label = format!("+{}", total - keep);
            let overflow_w = 1 + 2 + cell_width(&overflow_label);
            let kept_w: u16 = capsules[..keep]
                .iter()
                .enumerate()
                .map(|(i, c)| u16::from(i > 0) + 2 + cell_width(&c.label))
                .sum();
            if kept_w + overflow_w <= width {
                let mut line = capsules[..keep].to_vec();
                line.push(Self {
                    label: overflow_label,
                    capsule_type: CapsuleType::Overflow,
                });
                return (line, true);
            }
        }

        let mut first = capsules[0].clone();
        if total == 1 {
            first.label = middle_ellipsis(&first.label, width.saturating_sub(2).max(1));
            return (vec![first], false);
        }

        let overflow_label = format!("+{}", total - 1);
        let overflow_w = 1 + 2 + cell_width(&overflow_label);
        let label_budget = width.saturating_sub(overflow_w + 2).max(1);
        first.label = middle_ellipsis(&first.label, label_budget);
        (
            vec![
                first,
                Self {
                    label: overflow_label,
                    capsule_type: CapsuleType::Overflow,
                },
            ],
            true,
        )
    }

    pub(crate) fn fit_within(capsules: &mut [Self], budget: u16) {
        let count = capsules.len();
        if count == 0 {
            return;
        }
        let sep_total = (count as u16).saturating_sub(1);
        let overflow_w: u16 = capsules
            .iter()
            .filter(|c| c.capsule_type == CapsuleType::Overflow)
            .map(|c| 2 + cell_width(&c.label))
            .sum();
        let adjustable_indices: Vec<usize> = capsules
            .iter()
            .enumerate()
            .filter(|(_, c)| c.capsule_type != CapsuleType::Overflow)
            .map(|(idx, _)| idx)
            .collect();
        if adjustable_indices.is_empty() {
            return;
        }
        let available = budget.saturating_sub(sep_total + overflow_w);
        let needed: u16 = adjustable_indices
            .iter()
            .map(|&idx| 2 + cell_width(&capsules[idx].label))
            .sum();
        if needed <= available {
            return;
        }
        let mut remaining = available;
        let mut unsettled = adjustable_indices;
        loop {
            if unsettled.is_empty() {
                return;
            }
            let fair = remaining / (unsettled.len() as u16);
            let mut progressed = false;
            unsettled.retain(|&idx| {
                let cap_w = 2 + cell_width(&capsules[idx].label);
                if cap_w <= fair {
                    remaining = remaining.saturating_sub(cap_w);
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
        let per_capsule = (remaining / (unsettled.len() as u16)).saturating_sub(2);
        if per_capsule < 3 {
            return;
        }
        for idx in unsettled {
            if cell_width(&capsules[idx].label) > per_capsule {
                capsules[idx].label = middle_ellipsis(&capsules[idx].label, per_capsule);
            }
        }
    }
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
