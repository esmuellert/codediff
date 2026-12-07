//! Pure candidate and list-item construction for [`super::RevisionPicker`].

use std::collections::BTreeSet;
use std::rc::Rc;

use file_types::{CommitHash, Rev};

use ratatui::layout::Rect;

use super::commit_entry::{Capsule, ColumnWidths, EntryCapsules, EntryColumns};
use super::commit_graph::{CommitGraph, Spotlight, SymbolSet, graph_end_x};
use super::rank::{rank_commits, worktree_matches};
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
        can_expand: bool,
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
    pub graph: Rc<CommitGraph>,
    pub symbol_set: SymbolSet,
}

pub(super) fn build_list(
    pool: &PickerPool,
    query: &str,
    expanded_refs: &BTreeSet<CommitHash>,
    pane_width: u16,
) -> RevisionList {
    let trimmed = query.trim();
    let tokens: Vec<String> = trimmed.split_whitespace().map(str::to_lowercase).collect();
    let filtering = !tokens.is_empty();

    let mut candidates = Vec::new();
    let mut items = Vec::new();
    let mut total_lines = 0u32;

    if let Some(summary) = pool.worktree_summary.as_deref()
        && (!filtering || worktree_matches(summary, &tokens))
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
        if commits.is_empty() {
            commits.extend(pool.refs.iter().cloned());
        }
        let column_widths = ColumnWidths::from_commits(&commits);
        if !pool.browse.is_empty() {
            if !items.is_empty() {
                items.push(ListItem::Separator {
                    line_y: total_lines,
                });
                total_lines += 1;
            }
            for (commit_index, commit) in commits.iter().enumerate() {
                let candidate_index = candidates.len();
                candidates.push(Rev::Commit(commit.hash.clone()));
                let cells = pool.graph.clipped_cells(
                    commit_index,
                    &commits,
                    pane_width,
                    &Spotlight::NONE,
                    pool.symbol_set,
                );
                let (can_expand, expanded_rows) = commit_expansion(
                    commit,
                    expanded_refs,
                    pane_width,
                    graph_end_x(0, pane_width, &cells),
                    !cells.is_empty(),
                    column_widths,
                );
                push_commit_item(
                    &mut items,
                    &mut total_lines,
                    commit_index,
                    Some(commit_index),
                    candidate_index,
                    can_expand,
                    expanded_rows,
                );
            }
        }
        return RevisionList {
            candidates,
            commits,
            items,
            total_lines,
            column_widths,
        };
    }

    let (matched_commits, commits) = rank_commits(pool, trimmed);
    let matched_count = matched_commits.len();
    let column_widths = ColumnWidths::from_commits(&commits);

    if matched_count > 0 {
        if !items.is_empty() {
            items.push(ListItem::Separator {
                line_y: total_lines,
            });
            total_lines += 1;
        }
        for (commit_index, commit) in commits[..matched_count].iter().enumerate() {
            let candidate_index = candidates.len();
            candidates.push(Rev::Commit(commit.hash.clone()));
            let (can_expand, expanded_rows) =
                commit_expansion(commit, expanded_refs, pane_width, 1, false, column_widths);
            push_commit_item(
                &mut items,
                &mut total_lines,
                commit_index,
                None,
                candidate_index,
                can_expand,
                expanded_rows,
            );
        }
    }
    RevisionList {
        candidates,
        commits,
        items,
        total_lines,
        column_widths,
    }
}

fn commit_expansion(
    commit: &Commit,
    expanded_refs: &BTreeSet<CommitHash>,
    pane_width: u16,
    graph_end: u16,
    has_graph: bool,
    column_widths: ColumnWidths,
) -> (bool, Rc<[Vec<Capsule>]>) {
    let cols = EntryColumns::compute(
        Rect::new(0, 0, pane_width, 1),
        graph_end,
        has_graph,
        column_widths,
    );
    let caps = EntryCapsules::new(commit, cols.text_width, false);
    let can_expand = !caps.overflow.is_empty();
    let expanded_rows = if can_expand && expanded_refs.contains(&commit.hash) {
        let wrap_budget = pane_width.saturating_sub(cols.text_x);
        Rc::from(Capsule::wrap_lines(&caps.overflow, wrap_budget))
    } else {
        Rc::from([])
    };
    (can_expand, expanded_rows)
}

fn push_commit_item(
    items: &mut Vec<ListItem>,
    total_lines: &mut u32,
    commit_index: usize,
    graph_index: Option<usize>,
    candidate_index: usize,
    can_expand: bool,
    expanded_rows: Rc<[Vec<Capsule>]>,
) {
    let height = 1 + expanded_rows.len() as u16;
    items.push(ListItem::Commit {
        commit_index,
        graph_index,
        candidate_index,
        line_y: *total_lines,
        height,
        can_expand,
        expanded_rows,
    });
    *total_lines += u32::from(height);
}
