//! Pure revision-endpoint domain logic shared by `App`, `RevisionHeader`, and `RevisionPicker`.

pub(crate) mod format;
pub mod header;
pub mod inspector;
pub mod picker;

pub use header::{RevisionHeader, RevisionHeaderProps};
pub use inspector::{CommitInspector, CommitInspectorProps};
pub use picker::{RevisionPicker, RevisionPickerProps};

use file_types::{CommitHash, Rev};
use loom::{Node, Scope, SetState, component, rsx, use_state};

use super::split::{Split, SplitProps};
use crate::{Commit, RangeBase, RevisionRange};

/// Which header slot `RevisionPicker` is currently choosing for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerTarget {
    From,
    To,
    Commit,
}

/// Two-pane revision browser pairing [`CommitInspector`] on the left with
/// [`RevisionPicker`] on the right.
#[component]
pub fn RevisionBrowser(
    scope: &mut Scope,
    target: PickerTarget,
    size: u16,
    set_size: SetState<u16>,
) -> Node {
    let (highlighted, set_highlighted) = use_state(scope, || None::<Rev>);

    rsx! {
        Split {
            size: *size,
            set_size: *set_size,
            CommitInspector { rev: highlighted }
            RevisionPicker { key: *target as u32, on_highlight: Some(set_highlighted) }
        }
    }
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

fn flip_base(base: RangeBase) -> RangeBase {
    match base {
        RangeBase::Direct => RangeBase::MergeBase,
        RangeBase::MergeBase => RangeBase::Direct,
    }
}

/// Toggles between `Direct` and `MergeBase` when the active range supports it.
pub fn toggle_range_base(range: &RevisionRange, commits: &[Commit]) -> Option<RevisionRange> {
    match range {
        RevisionRange::Range { from, to, base } => Some(RevisionRange::Range {
            from: from.clone(),
            to: to.clone(),
            base: flip_base(*base),
        }),
        RevisionRange::WorkingTree { from, base } => {
            let from_is_head =
                from == "HEAD" || find_commit(from, commits).is_some_and(|commit| commit.current);
            if from_is_head {
                None
            } else {
                Some(RevisionRange::WorkingTree {
                    from: from.clone(),
                    base: flip_base(*base),
                })
            }
        }
        RevisionRange::Worktree | RevisionRange::Commit(_) | RevisionRange::Staged(_) => None,
    }
}

/// Swaps the two endpoints when both sides are commits, preserving `RangeBase`.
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

/// Switches from range mode into single-commit mode anchored at the target commit.
pub fn enter_commit_mode(range: &RevisionRange, commits: &[Commit]) -> Option<RevisionRange> {
    let target = match range {
        RevisionRange::Commit(_) => return None,
        RevisionRange::Range { to, .. } => to.clone(),
        RevisionRange::Worktree | RevisionRange::WorkingTree { .. } | RevisionRange::Staged(_) => {
            head_commit(commits)
                .map(|commit| commit.hash.as_str().to_owned())
                .unwrap_or_else(|| "HEAD".to_owned())
        }
    };
    Some(RevisionRange::Commit(target))
}

/// Expands a single-commit review into its equivalent `parent..commit` range,
/// falling back to `Worktree` for a root commit with no parent.
pub fn expand_commit_to_range(rev: &str, commits: &[Commit]) -> RevisionRange {
    let Some(commit) = find_commit(rev, commits) else {
        return RevisionRange::Worktree;
    };
    let Some(parent) = commit.parents.first() else {
        return RevisionRange::Worktree;
    };
    RevisionRange::Range {
        from: parent.as_str().to_owned(),
        to: commit.hash.as_str().to_owned(),
        base: RangeBase::Direct,
    }
}

fn from_rev_string(range: &RevisionRange, commits: &[Commit]) -> String {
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

fn resolve_rev_to_commit(rev: &str, commits: &[Commit]) -> Rev {
    let hash = find_commit(rev, commits)
        .map(|commit| commit.hash.clone())
        .unwrap_or_else(|| CommitHash::new(rev));
    Rev::Commit(hash)
}

/// Initial revision to highlight when opening the picker for `target`.
pub fn initial_for_target(
    target: PickerTarget,
    range: &RevisionRange,
    commits: &[Commit],
) -> Option<Rev> {
    match target {
        PickerTarget::From => {
            let from = match range {
                RevisionRange::Commit(rev) => find_commit(rev, commits)
                    .and_then(|commit| commit.parents.first())
                    .map(|parent| parent.as_str().to_owned())
                    .unwrap_or_else(|| rev.clone()),
                _ => from_rev_string(range, commits),
            };
            Some(resolve_rev_to_commit(&from, commits))
        }
        PickerTarget::To => match range {
            RevisionRange::Worktree | RevisionRange::WorkingTree { .. } => Some(Rev::Worktree),
            RevisionRange::Staged(_) => None,
            RevisionRange::Commit(to) | RevisionRange::Range { to, .. } => {
                Some(resolve_rev_to_commit(to, commits))
            }
        },
        PickerTarget::Commit => match range {
            RevisionRange::Commit(rev) | RevisionRange::Range { to: rev, .. } => {
                Some(resolve_rev_to_commit(rev, commits))
            }
            RevisionRange::Worktree
            | RevisionRange::WorkingTree { .. }
            | RevisionRange::Staged(_) => {
                let head = from_rev_string(&RevisionRange::Worktree, commits);
                Some(resolve_rev_to_commit(&head, commits))
            }
        },
    }
}

/// Applies a picked revision to `target` of `range`, preserving `RangeBase`.
pub fn apply_picked_revision(
    target: PickerTarget,
    picked: Rev,
    range: &RevisionRange,
    commits: &[Commit],
) -> Option<RevisionRange> {
    let head_hash = head_commit(commits).map(|commit| commit.hash.as_str());
    match target {
        PickerTarget::Commit => {
            let Rev::Commit(hash) = picked else {
                return None;
            };
            Some(RevisionRange::Commit(hash.as_str().to_owned()))
        }
        PickerTarget::From => {
            let Rev::Commit(hash) = picked else {
                return None;
            };
            let picked_str = hash.as_str().to_owned();
            let is_head = head_hash == Some(picked_str.as_str());
            match range {
                RevisionRange::Worktree => {
                    if is_head {
                        Some(RevisionRange::Worktree)
                    } else {
                        Some(RevisionRange::WorkingTree {
                            from: picked_str,
                            base: RangeBase::MergeBase,
                        })
                    }
                }
                RevisionRange::WorkingTree { base, .. } => {
                    if is_head {
                        Some(RevisionRange::Worktree)
                    } else {
                        Some(RevisionRange::WorkingTree {
                            from: picked_str,
                            base: *base,
                        })
                    }
                }
                RevisionRange::Staged(_) => Some(RevisionRange::Staged(picked_str)),
                RevisionRange::Range { to, base, .. } => Some(RevisionRange::Range {
                    from: picked_str,
                    to: to.clone(),
                    base: *base,
                }),
                RevisionRange::Commit(to) => Some(RevisionRange::Range {
                    from: picked_str,
                    to: to.clone(),
                    base: RangeBase::MergeBase,
                }),
            }
        }
        PickerTarget::To => {
            let (from, base) = match range {
                RevisionRange::Worktree => (from_rev_string(range, commits), RangeBase::MergeBase),
                RevisionRange::WorkingTree { from, base } => (from.clone(), *base),
                RevisionRange::Range { from, base, .. } => (from.clone(), *base),
                RevisionRange::Staged(from) | RevisionRange::Commit(from) => {
                    (from.clone(), RangeBase::MergeBase)
                }
            };
            let from_is_head = matches!(range, RevisionRange::Worktree)
                || from == "HEAD"
                || find_commit(&from, commits).is_some_and(|commit| commit.current);
            match picked {
                Rev::Worktree => {
                    if from_is_head {
                        Some(RevisionRange::Worktree)
                    } else {
                        Some(RevisionRange::WorkingTree { from, base })
                    }
                }
                Rev::Commit(hash) => Some(RevisionRange::Range {
                    from,
                    to: hash.as_str().to_owned(),
                    base,
                }),
                Rev::Index | Rev::Conflict(_) => None,
            }
        }
    }
}
