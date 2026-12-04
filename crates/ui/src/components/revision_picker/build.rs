//! Pure candidate and list-item construction for [`super::RevisionPicker`].

use std::collections::BTreeSet;
use std::rc::Rc;

use file_types::{CommitHash, Rev};

use super::commit_entry::{Capsule, ColumnWidths, expanded_capsule_rows};
use super::commit_graph::max_graph_width_for_pane;
use crate::Commit;

/// One item in the scrollable revision list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ListItem {
    Worktree {
        candidate_index: usize,
        line_y: u32,
    },
    Separator {
        line_y: u32,
    },
    Commit {
        commit_index: usize,
        graph_index: Option<usize>,
        candidate_index: usize,
        line_y: u32,
        height: u16,
        expanded_rows: Rc<[Vec<Capsule>]>,
    },
}

impl ListItem {
    pub(super) fn line_y(&self) -> u32 {
        match self {
            Self::Worktree { line_y, .. }
            | Self::Separator { line_y }
            | Self::Commit { line_y, .. } => *line_y,
        }
    }

    pub(super) fn height(&self) -> u16 {
        match self {
            Self::Worktree { .. } | Self::Separator { .. } => 1,
            Self::Commit { height, .. } => *height,
        }
    }
}

/// Selectable candidates and the list items that frame them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RevisionList {
    pub candidates: Vec<Rev>,
    pub commits: Vec<Commit>,
    pub items: Vec<ListItem>,
    pub total_lines: u32,
    pub column_widths: ColumnWidths,
}

impl RevisionList {
    pub fn item_for_candidate(&self, candidate: usize) -> Option<u32> {
        self.items.iter().find_map(|item| match item {
            ListItem::Worktree {
                candidate_index,
                line_y,
            }
            | ListItem::Commit {
                candidate_index,
                line_y,
                ..
            } if *candidate_index == candidate => Some(*line_y),
            _ => None,
        })
    }

    pub fn item_at_line(&self, line: u32) -> Option<(usize, u16)> {
        if line >= self.total_lines || self.items.is_empty() {
            return None;
        }
        let idx = self
            .items
            .partition_point(|item| item.line_y() <= line)
            .checked_sub(1)?;
        let item = &self.items[idx];
        let offset = line.saturating_sub(item.line_y());
        (offset < u32::from(item.height())).then_some((idx, offset as u16))
    }

    pub fn candidate_at_item(&self, item_index: usize) -> Option<usize> {
        match self.items.get(item_index)? {
            ListItem::Worktree {
                candidate_index, ..
            }
            | ListItem::Commit {
                candidate_index, ..
            } => Some(*candidate_index),
            ListItem::Separator { .. } => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct PickerPool {
    pub browse: Rc<Vec<Commit>>,
    pub refs: Rc<Vec<Commit>>,
    pub searched: Rc<Vec<Commit>>,
    pub searched_query: Option<String>,
    pub worktree_summary: Option<Rc<str>>,
}

pub(super) fn build_list(
    pool: &PickerPool,
    query: &str,
    expanded_refs: &BTreeSet<CommitHash>,
    pane_width: u16,
) -> RevisionList {
    let trimmed = query.trim();
    let needle = trimmed.to_lowercase();
    let filtering = !needle.is_empty();

    let mut candidates = Vec::new();
    let mut items = Vec::new();
    let mut total_lines = 0u32;

    if let Some(summary) = pool.worktree_summary.as_deref()
        && (!filtering || worktree_matches(summary, &needle))
    {
        let candidate_index = candidates.len();
        candidates.push(Rev::Worktree);
        items.push(ListItem::Worktree {
            candidate_index,
            line_y: total_lines,
        });
        total_lines += 1;
    }

    if !filtering {
        let mut commits = pool.browse.as_ref().clone();
        if !commits.is_empty() {
            if !items.is_empty() {
                items.push(ListItem::Separator {
                    line_y: total_lines,
                });
                total_lines += 1;
            }
            for (commit_index, commit) in commits.iter().enumerate() {
                let candidate_index = candidates.len();
                candidates.push(Rev::Commit(commit.hash.clone()));
                let expanded_rows = commit_expanded_rows(commit, expanded_refs, true, pane_width);
                push_commit_item(
                    &mut items,
                    &mut total_lines,
                    commit_index,
                    Some(commit_index),
                    candidate_index,
                    expanded_rows,
                );
            }
        } else {
            commits.extend(pool.refs.iter().cloned());
        }
        let column_widths = ColumnWidths::from_commits(&commits);
        return RevisionList {
            candidates,
            commits,
            items,
            total_lines,
            column_widths,
        };
    }

    fn push_unique(commits: &mut Vec<Commit>, commit: &Commit) {
        if !commits.iter().any(|seen| seen.hash == commit.hash) {
            commits.push(commit.clone());
        }
    }
    let mut commits: Vec<Commit> = Vec::new();

    for commit in pool.refs.iter() {
        if ref_tip_matches(commit, &needle) {
            push_unique(&mut commits, commit);
        }
    }

    let exact_search = pool.searched_query.as_deref() == Some(trimmed);
    for commit in pool.searched.iter() {
        if exact_search || commit_matches(commit, &needle) {
            push_unique(&mut commits, commit);
        }
    }

    for commit in pool.browse.iter() {
        if commit_matches(commit, &needle) {
            push_unique(&mut commits, commit);
        }
    }

    if !commits.is_empty() {
        if !items.is_empty() {
            items.push(ListItem::Separator {
                line_y: total_lines,
            });
            total_lines += 1;
        }
        for (commit_index, commit) in commits.iter().enumerate() {
            let candidate_index = candidates.len();
            candidates.push(Rev::Commit(commit.hash.clone()));
            let expanded_rows = commit_expanded_rows(commit, expanded_refs, false, pane_width);
            push_commit_item(
                &mut items,
                &mut total_lines,
                commit_index,
                None,
                candidate_index,
                expanded_rows,
            );
        }
    }

    for commit in pool.browse.iter().chain(pool.refs.iter()) {
        push_unique(&mut commits, commit);
    }

    let column_widths = ColumnWidths::from_commits(&commits);
    RevisionList {
        candidates,
        commits,
        items,
        total_lines,
        column_widths,
    }
}

fn commit_expanded_rows(
    commit: &Commit,
    expanded_refs: &BTreeSet<CommitHash>,
    has_graph: bool,
    pane_width: u16,
) -> Rc<[Vec<Capsule>]> {
    if !expanded_refs.contains(&commit.hash) {
        return Rc::from([]);
    }
    let graph_margin = if has_graph {
        max_graph_width_for_pane(pane_width).clamp(6, 12)
    } else {
        1
    };
    let wrap_budget = pane_width.saturating_sub(graph_margin + 2).max(20);
    Rc::from(expanded_capsule_rows(commit, wrap_budget))
}

fn push_commit_item(
    items: &mut Vec<ListItem>,
    total_lines: &mut u32,
    commit_index: usize,
    graph_index: Option<usize>,
    candidate_index: usize,
    expanded_rows: Rc<[Vec<Capsule>]>,
) {
    let height = 1 + expanded_rows.len() as u16;
    items.push(ListItem::Commit {
        commit_index,
        graph_index,
        candidate_index,
        line_y: *total_lines,
        height,
        expanded_rows,
    });
    *total_lines += u32::from(height);
}

fn worktree_matches(summary: &str, needle: &str) -> bool {
    contains_lowercase("working tree worktree", needle) || contains_lowercase(summary, needle)
}

fn ref_tip_matches(commit: &Commit, needle: &str) -> bool {
    if commit.current && "head".contains(needle) {
        return true;
    }
    commit
        .branches
        .iter()
        .any(|branch| contains_lowercase(branch, needle))
        || commit
            .remotes
            .iter()
            .any(|remote| contains_lowercase(remote, needle))
        || commit.tags.iter().any(|tag| {
            contains_lowercase(tag, needle) || contains_lowercase(&format!("tag: {tag}"), needle)
        })
}

fn commit_matches(commit: &Commit, needle: &str) -> bool {
    ref_tip_matches(commit, needle)
        || contains_lowercase(commit.hash.as_str(), needle)
        || (needle.len() >= 4
            && needle.bytes().all(|b| b.is_ascii_hexdigit())
            && needle.starts_with(&commit.hash.as_str().to_lowercase()))
        || contains_lowercase(&commit.subject, needle)
        || contains_lowercase(&commit.author, needle)
        || contains_lowercase(&commit.date, needle)
}

fn contains_lowercase(haystack: &str, needle_lower: &str) -> bool {
    haystack.to_lowercase().contains(needle_lower)
}
