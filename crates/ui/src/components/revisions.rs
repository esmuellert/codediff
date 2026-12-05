//! Pure revision-endpoint domain logic shared by `App`, `RevisionHeader`, and `RevisionPicker`.

use crate::{RangeBase, RevisionRange};
use file_types::{CommitHash, Rev};

use crate::Commit;

/// Which endpoint pill is currently active.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevisionSide {
    Left,
    Right,
}

/// Which item the revision picker is currently highlighting for inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectedRev {
    Worktree,
    Commit(Box<Commit>),
}

/// Revision names needed to resolve `HEAD` and the active revisions of `range`.
pub fn range_revs(range: &RevisionRange) -> Vec<String> {
    let mut revs = vec!["HEAD".to_owned()];
    let mut push = |rev: &str| {
        if !revs.iter().any(|seen| seen == rev) {
            revs.push(rev.to_owned());
        }
    };
    match range {
        RevisionRange::Worktree => {}
        RevisionRange::Commit(rev)
        | RevisionRange::Staged(rev)
        | RevisionRange::WorkingTree { from: rev, .. } => push(rev),
        RevisionRange::Range { from, to, .. } => {
            push(from);
            push(to);
        }
    }
    revs
}

/// Returns the currently checked-out commit, if present in `commits`.
pub fn head_commit(commits: &[Commit]) -> Option<&Commit> {
    commits.iter().find(|commit| commit.current)
}

/// Finds a commit matching `rev` by commit hash, hash prefix, branch, remote, or tag.
pub use crate::find_commit;

/// Swaps the two endpoints when both sides are commits.
pub fn swap_revision_range(range: &RevisionRange) -> Option<RevisionRange> {
    match range {
        RevisionRange::Range { from, to, base } => Some(RevisionRange::Range {
            from: to.clone(),
            to: from.clone(),
            base: *base,
        }),
        RevisionRange::Worktree
        | RevisionRange::Commit(_)
        | RevisionRange::WorkingTree { .. }
        | RevisionRange::Staged(_) => None,
    }
}

fn left_rev_string(range: &RevisionRange, commits: &[Commit]) -> String {
    match range {
        RevisionRange::Worktree => head_commit(commits)
            .map(|commit| commit.hash.as_str().to_owned())
            .unwrap_or_else(|| "HEAD".to_owned()),
        RevisionRange::Commit(rev)
        | RevisionRange::WorkingTree { from: rev, .. }
        | RevisionRange::Staged(rev)
        | RevisionRange::Range { from: rev, .. } => rev.clone(),
    }
}

/// Initial revision to highlight when opening the picker for `side`.
pub fn initial_for_side(
    side: RevisionSide,
    range: &RevisionRange,
    commits: &[Commit],
) -> Option<Rev> {
    match side {
        RevisionSide::Left => {
            let left = left_rev_string(range, commits);
            let hash = find_commit(&left, commits)
                .map(|commit| commit.hash.clone())
                .unwrap_or_else(|| CommitHash::new(left));
            Some(Rev::Commit(hash))
        }
        RevisionSide::Right => match range {
            RevisionRange::Worktree | RevisionRange::WorkingTree { .. } => Some(Rev::Worktree),
            RevisionRange::Staged(_) => None,
            RevisionRange::Commit(to) | RevisionRange::Range { to, .. } => {
                let hash = find_commit(to, commits)
                    .map(|commit| commit.hash.clone())
                    .unwrap_or_else(|| CommitHash::new(to));
                Some(Rev::Commit(hash))
            }
        },
    }
}

/// Applies a picked revision to `side` of `range`.
pub fn apply_picked_revision(
    side: RevisionSide,
    picked: Rev,
    range: &RevisionRange,
    commits: &[Commit],
) -> Option<RevisionRange> {
    let head_hash = head_commit(commits).map(|commit| commit.hash.as_str());
    match side {
        RevisionSide::Left => {
            let Rev::Commit(hash) = picked else {
                return None;
            };
            let picked_str = hash.as_str().to_owned();
            let is_head = head_hash == Some(picked_str.as_str());
            match range {
                RevisionRange::Worktree | RevisionRange::WorkingTree { .. } => {
                    if is_head {
                        Some(RevisionRange::Worktree)
                    } else {
                        Some(RevisionRange::WorkingTree {
                            from: picked_str,
                            base: RangeBase::Direct,
                        })
                    }
                }
                RevisionRange::Staged(_) => Some(RevisionRange::Staged(picked_str)),
                RevisionRange::Commit(to) | RevisionRange::Range { to, .. } => {
                    Some(RevisionRange::Range {
                        from: picked_str,
                        to: to.clone(),
                        base: RangeBase::Direct,
                    })
                }
            }
        }
        RevisionSide::Right => {
            let left = left_rev_string(range, commits);
            let left_is_head = matches!(range, RevisionRange::Worktree)
                || left == "HEAD"
                || find_commit(&left, commits).is_some_and(|commit| commit.current);
            match picked {
                Rev::Worktree => {
                    if left_is_head {
                        Some(RevisionRange::Worktree)
                    } else {
                        Some(RevisionRange::WorkingTree {
                            from: left,
                            base: RangeBase::Direct,
                        })
                    }
                }
                Rev::Commit(hash) => Some(RevisionRange::Range {
                    from: left,
                    to: hash.as_str().to_owned(),
                    base: RangeBase::Direct,
                }),
                Rev::Index | Rev::Conflict(_) => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picking_worktree_on_right_when_left_is_named_head_branch_returns_worktree() {
        let commits = vec![
            Commit {
                hash: CommitHash::new("6152138abcdef"),
                parents: vec![CommitHash::new("fb0d76c111111")],
                current: true,
                origin_head: false,
                branches: vec!["main".to_owned()],
                remotes: Vec::new(),
                tags: Vec::new(),
                subject: "head".to_owned(),
                author: "Alex".to_owned(),
                date: "now".to_owned(),
                timestamp: 0,
            },
            Commit {
                hash: CommitHash::new("fb0d76c111111"),
                parents: Vec::new(),
                current: false,
                origin_head: false,
                branches: Vec::new(),
                remotes: Vec::new(),
                tags: vec!["v0.1.0".to_owned()],
                subject: "old".to_owned(),
                author: "Alex".to_owned(),
                date: "yesterday".to_owned(),
                timestamp: 0,
            },
        ];
        let range = RevisionRange::Range {
            from: "main".to_owned(),
            to: "v0.1.0".to_owned(),
            base: RangeBase::Direct,
        };
        assert_eq!(
            apply_picked_revision(RevisionSide::Right, Rev::Worktree, &range, &commits),
            Some(RevisionRange::Worktree)
        );
    }
}
