//! Ref/PR pill capsules, deduplication, width fitting, and painting.

use loom::Paint;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use super::text::{cell_width, extract_pr_and_subject, middle_ellipsis};
use crate::components::pill::{Pill, PillFill};
use crate::theme::{Rgb, Theme, blend};
use crate::{Commit, find_commit, head_commit};

pub(crate) const ICON_BRANCH: &str = "\u{f418}";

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

/// Returns the currently checked-out branch name, or its short hash when detached.
pub(crate) fn current_branch(commits: &[Commit]) -> Option<String> {
    let head = head_commit(commits)?;
    if let Some(branch) = head.branches.first() {
        return Some(branch.clone());
    }
    Some(short_hash(head.hash.as_str()).to_owned())
}

/// Formatted single-endpoint badge (icon with trailing space, color, and label).
pub(crate) struct RevBadge {
    pub icon: &'static str,
    pub color: Color,
    pub text: String,
}

impl RevBadge {
    fn from_commit(commit: &Commit, theme: &Theme) -> Self {
        if let Some(branch) = commit.branches.first() {
            return Self::branch(branch.clone(), theme);
        }
        if let Some(remote) = commit.remotes.first() {
            return Self::branch(remote.clone(), theme);
        }
        if let Some(tag) = commit.tags.first() {
            return Self::tag(tag.clone(), theme);
        }
        if let (Some(pr), _) = extract_pr_and_subject(&commit.subject) {
            return Self {
                icon: concat!("\u{f407}", " "),
                color: theme.code.keyword,
                text: pr,
            };
        }
        Self::commit(short_hash(commit.hash.as_str()).to_owned(), theme)
    }

    fn branch(text: String, theme: &Theme) -> Self {
        Self {
            icon: concat!("\u{f418}", " "),
            color: theme.tree.directory,
            text,
        }
    }

    fn tag(text: String, theme: &Theme) -> Self {
        Self {
            icon: concat!("\u{f412}", " "),
            color: theme.change.modified,
            text,
        }
    }

    fn commit(text: String, theme: &Theme) -> Self {
        Self {
            icon: concat!("\u{f417}", " "),
            color: theme.tree.previous,
            text,
        }
    }

    pub(crate) fn head(commits: &[Commit], theme: &Theme) -> Self {
        head_commit(commits)
            .map(|commit| Self::from_commit(commit, theme))
            .unwrap_or_else(|| Self::commit("HEAD".to_owned(), theme))
    }

    pub(crate) fn rev(rev: &str, commits: &[Commit], theme: &Theme) -> Self {
        if rev == "HEAD" {
            return Self::head(commits, theme);
        }
        if let Some(commit) = find_commit(rev, commits) {
            if commit.branches.iter().any(|b| b == rev) || commit.remotes.iter().any(|r| r == rev) {
                return Self::branch(rev.to_owned(), theme);
            }
            if commit.tags.iter().any(|t| t == rev) {
                return Self::tag(rev.to_owned(), theme);
            }
            return Self::from_commit(commit, theme);
        }
        Self::commit(display_rev(rev).to_owned(), theme)
    }

    pub(crate) fn worktree(theme: &Theme) -> Self {
        Self {
            icon: concat!("\u{e5fe}", " "),
            color: theme.change.modified,
            text: "Working tree".to_owned(),
        }
    }

    pub(crate) fn index(theme: &Theme) -> Self {
        Self {
            icon: concat!("\u{f046}", " "),
            color: theme.tree.previous,
            text: "Index".to_owned(),
        }
    }

    pub(crate) fn range_pair(
        range: &crate::RevisionRange,
        commits: &[Commit],
        theme: &Theme,
    ) -> (Self, Self, bool) {
        match range {
            crate::RevisionRange::Worktree => {
                (Self::head(commits, theme), Self::worktree(theme), false)
            }
            crate::RevisionRange::Staged(rev) => {
                (Self::rev(rev, commits, theme), Self::index(theme), false)
            }
            crate::RevisionRange::WorkingTree { from, base } => (
                Self::rev(from, commits, theme),
                Self::worktree(theme),
                *base == crate::RangeBase::MergeBase,
            ),
            crate::RevisionRange::Range { from, to, base } => (
                Self::rev(from, commits, theme),
                Self::rev(to, commits, theme),
                *base == crate::RangeBase::MergeBase,
            ),
            crate::RevisionRange::Commit(_) => unreachable!("commit mode handled separately"),
        }
    }

    pub(crate) fn commit_badge(
        rev: &str,
        commits: &[Commit],
        avail: u16,
        mode_w: u16,
        meta_w: u16,
    ) -> (String, Option<String>, bool) {
        let commit = find_commit(rev, commits);
        let hash = commit
            .map_or_else(|| display_rev(rev), |c| short_hash(c.hash.as_str()))
            .to_owned();
        let fixed_w = 1 + mode_w + 1 + Pill::width([concat!("\u{f417}", " "), &hash, " ▾"]) + 1;
        let fit = |res: u16| (avail >= fixed_w + res + 12).then(|| avail - fixed_w - res - 2);
        let (show_meta, budget) = if avail == 0 {
            (meta_w > 0, Some(60))
        } else if meta_w > 0 && avail >= fixed_w + 2 + meta_w {
            (true, fit(2 + meta_w))
        } else {
            (false, fit(0))
        };
        let subject = commit
            .map(|c| c.subject.as_str())
            .filter(|s| !s.is_empty())
            .zip(budget)
            .map(|(s, b)| format!("  {}", super::text::truncate(s, b)));
        (hash, subject, show_meta)
    }

    pub(crate) fn meta_items(
        repo_name: Option<&str>,
        commits: &[Commit],
        theme: &Theme,
    ) -> (Vec<(String, Color)>, u16) {
        let repo = repo_name.filter(|n| !n.is_empty()).map(str::to_owned);
        let branch = current_branch(commits).map(|b| {
            format!(
                "{}{ICON_BRANCH} {b}",
                if repo.is_some() { "  " } else { "" }
            )
        });
        let mut out = Vec::new();
        let mut width = 0u16;
        for (text, fg) in [(repo, theme.tree.previous), (branch, theme.tree.directory)] {
            if let Some(text) = text {
                width += cell_width(&text);
                out.push((text, fg));
            }
        }
        (out, width)
    }
}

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
