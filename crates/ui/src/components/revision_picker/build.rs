//! Pure candidate and display-row construction for [`super::RevisionPicker`].

use std::rc::Rc;

use file_types::Rev;

use crate::Commit;

/// One row in the scrollable revision list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DisplayRow {
    Worktree {
        candidate_index: usize,
    },
    Separator,
    Commit {
        commit_index: usize,
        graph_index: Option<usize>,
        candidate_index: usize,
    },
}

/// Selectable candidates and the display rows that frame them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RevisionList {
    pub candidates: Vec<Rev>,
    pub commits: Vec<Commit>,
    pub rows: Vec<DisplayRow>,
}

impl RevisionList {
    pub fn row_for_candidate(&self, candidate: usize) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            DisplayRow::Worktree { candidate_index }
            | DisplayRow::Commit {
                candidate_index, ..
            } => *candidate_index == candidate,
            DisplayRow::Separator => false,
        })
    }

    pub fn candidate_at_row(&self, row_index: usize) -> Option<usize> {
        match self.rows.get(row_index)? {
            DisplayRow::Worktree { candidate_index }
            | DisplayRow::Commit {
                candidate_index, ..
            } => Some(*candidate_index),
            DisplayRow::Separator => None,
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

pub(super) fn build_list(pool: &PickerPool, query: &str) -> RevisionList {
    let trimmed = query.trim();
    let needle = trimmed.to_lowercase();
    let filtering = !needle.is_empty();

    let mut candidates = Vec::new();
    let mut rows = Vec::new();

    if let Some(summary) = pool.worktree_summary.as_deref()
        && (!filtering || worktree_matches(summary, &needle))
    {
        let candidate_index = candidates.len();
        candidates.push(Rev::Worktree);
        rows.push(DisplayRow::Worktree { candidate_index });
    }

    if !filtering {
        let mut commits = pool.browse.as_ref().clone();
        if !commits.is_empty() {
            if !rows.is_empty() {
                rows.push(DisplayRow::Separator);
            }
            for (commit_index, commit) in commits.iter().enumerate() {
                let candidate_index = candidates.len();
                candidates.push(Rev::Commit(commit.hash.clone()));
                rows.push(DisplayRow::Commit {
                    commit_index,
                    graph_index: Some(commit_index),
                    candidate_index,
                });
            }
        } else {
            commits.extend(pool.refs.iter().cloned());
        }
        return RevisionList {
            candidates,
            commits,
            rows,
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
        if !rows.is_empty() {
            rows.push(DisplayRow::Separator);
        }
        for (commit_index, commit) in commits.iter().enumerate() {
            let candidate_index = candidates.len();
            candidates.push(Rev::Commit(commit.hash.clone()));
            rows.push(DisplayRow::Commit {
                commit_index,
                graph_index: None,
                candidate_index,
            });
        }
    }

    for commit in pool.browse.iter().chain(pool.refs.iter()) {
        push_unique(&mut commits, commit);
    }

    RevisionList {
        candidates,
        commits,
        rows,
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
