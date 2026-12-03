//! Pure candidate and list-item construction for [`super::RevisionPicker`].

use std::collections::BTreeSet;
use std::rc::Rc;

use file_types::{CommitHash, Rev};

use super::capsules::{Capsule, CapsuleKind, cell_width, deduplicated_refs};
use crate::Commit;

const MAX_DRAWER_LINES: usize = 8;

/// One item in the scrollable revision list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ListItem {
    Worktree {
        candidate_index: usize,
    },
    Separator,
    Commit {
        commit_index: usize,
        graph_index: Option<usize>,
        candidate_index: usize,
    },
    RefDrawer {
        commit_index: usize,
        graph_index: Option<usize>,
        pills: Rc<[Capsule]>,
    },
}

/// Selectable candidates and the list items that frame them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RevisionList {
    pub candidates: Vec<Rev>,
    pub commits: Vec<Commit>,
    pub items: Vec<ListItem>,
}

impl RevisionList {
    pub fn item_for_candidate(&self, candidate: usize) -> Option<usize> {
        self.items.iter().position(|item| match item {
            ListItem::Worktree { candidate_index }
            | ListItem::Commit {
                candidate_index, ..
            } => *candidate_index == candidate,
            ListItem::Separator | ListItem::RefDrawer { .. } => false,
        })
    }

    pub fn candidate_at_item(&self, item_index: usize) -> Option<usize> {
        match self.items.get(item_index)? {
            ListItem::Worktree { candidate_index }
            | ListItem::Commit {
                candidate_index, ..
            } => Some(*candidate_index),
            ListItem::Separator | ListItem::RefDrawer { .. } => None,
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

    if let Some(summary) = pool.worktree_summary.as_deref()
        && (!filtering || worktree_matches(summary, &needle))
    {
        let candidate_index = candidates.len();
        candidates.push(Rev::Worktree);
        items.push(ListItem::Worktree { candidate_index });
    }

    if !filtering {
        let mut commits = pool.browse.as_ref().clone();
        if !commits.is_empty() {
            if !items.is_empty() {
                items.push(ListItem::Separator);
            }
            for (commit_index, commit) in commits.iter().enumerate() {
                let candidate_index = candidates.len();
                candidates.push(Rev::Commit(commit.hash.clone()));
                items.push(ListItem::Commit {
                    commit_index,
                    graph_index: Some(commit_index),
                    candidate_index,
                });
                if expanded_refs.contains(&commit.hash) {
                    push_drawer_items(
                        &mut items,
                        commit_index,
                        Some(commit_index),
                        commit,
                        pane_width,
                    );
                }
            }
        } else {
            commits.extend(pool.refs.iter().cloned());
        }
        return RevisionList {
            candidates,
            commits,
            items,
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
            items.push(ListItem::Separator);
        }
        for (commit_index, commit) in commits.iter().enumerate() {
            let candidate_index = candidates.len();
            candidates.push(Rev::Commit(commit.hash.clone()));
            items.push(ListItem::Commit {
                commit_index,
                graph_index: None,
                candidate_index,
            });
            if expanded_refs.contains(&commit.hash) {
                push_drawer_items(&mut items, commit_index, None, commit, pane_width);
            }
        }
    }

    for commit in pool.browse.iter().chain(pool.refs.iter()) {
        push_unique(&mut commits, commit);
    }

    RevisionList {
        candidates,
        commits,
        items,
    }
}

fn push_drawer_items(
    items: &mut Vec<ListItem>,
    commit_index: usize,
    graph_index: Option<usize>,
    commit: &Commit,
    pane_width: u16,
) {
    let all_pills = deduplicated_refs(commit);
    if all_pills.len() <= 1 {
        return;
    }
    let graph_margin = if graph_index.is_some() {
        (pane_width / 3).clamp(6, 12)
    } else {
        1
    };
    let wrap_budget = pane_width.saturating_sub(graph_margin + 2).max(20);

    let mut lines: Vec<Vec<Capsule>> = Vec::new();
    let mut current: Vec<Capsule> = Vec::new();
    let mut used = 0u16;
    let mut overflow = 0usize;

    for (idx, pill) in all_pills.iter().enumerate() {
        let pill_w = 2 + cell_width(&pill.label);
        let gap = u16::from(!current.is_empty());
        if !current.is_empty() && used + gap + pill_w > wrap_budget {
            if lines.len() + 1 >= MAX_DRAWER_LINES {
                overflow = all_pills.len() - idx;
                break;
            }
            lines.push(std::mem::take(&mut current));
            used = 0;
        }
        let gap = u16::from(!current.is_empty());
        used += gap + pill_w;
        current.push(pill.clone());
    }
    if overflow > 0 {
        if current.len() > 1 {
            current.pop();
            overflow += 1;
        }
        current.push(Capsule {
            label: format!("+{overflow} more"),
            kind: CapsuleKind::Overflow,
        });
    }
    if !current.is_empty() {
        lines.push(current);
    }
    for line_pills in lines {
        items.push(ListItem::RefDrawer {
            commit_index,
            graph_index,
            pills: Rc::from(line_pills),
        });
    }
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
