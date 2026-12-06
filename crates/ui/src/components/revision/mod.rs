//! Revision browser, target selection, and picker state transitions.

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
use crate::{Commit, RangeBase, RevisionRange, find_commit, is_head_rev};

/// Which header slot `RevisionPicker` is currently choosing for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerTarget {
    From,
    To,
    Commit,
}

impl PickerTarget {
    /// Initial revision to highlight when opening the picker for `self`.
    pub(super) fn initial(self, range: &RevisionRange, commits: &[Commit]) -> Option<Rev> {
        let rev = match self {
            Self::From => match range {
                RevisionRange::Commit(rev) => find_commit(rev, commits)
                    .and_then(|commit| commit.parents.first())
                    .map(|parent| parent.as_str().to_owned())
                    .unwrap_or_else(|| rev.clone()),
                _ => range.from_rev(commits),
            },
            Self::To => match range {
                RevisionRange::Worktree | RevisionRange::WorkingTree { .. } => {
                    return Some(Rev::Worktree);
                }
                RevisionRange::Staged(_) => return None,
                RevisionRange::Commit(to) | RevisionRange::Range { to, .. } => to.clone(),
            },
            Self::Commit => match range {
                RevisionRange::Commit(rev) | RevisionRange::Range { to: rev, .. } => rev.clone(),
                RevisionRange::Worktree
                | RevisionRange::WorkingTree { .. }
                | RevisionRange::Staged(_) => RevisionRange::Worktree.from_rev(commits),
            },
        };
        let hash = find_commit(&rev, commits)
            .map(|commit| commit.hash.clone())
            .unwrap_or_else(|| CommitHash::new(rev));
        Some(Rev::Commit(hash))
    }

    /// Applies a picked revision to `self` of `range`, preserving `RangeBase`.
    pub(super) fn apply(
        self,
        picked: Rev,
        range: &RevisionRange,
        commits: &[Commit],
    ) -> Option<RevisionRange> {
        match self {
            Self::Commit => {
                let Rev::Commit(hash) = picked else {
                    return None;
                };
                Some(RevisionRange::Commit(hash.as_str().to_owned()))
            }
            Self::From => {
                let Rev::Commit(hash) = picked else {
                    return None;
                };
                let picked_str = hash.as_str().to_owned();
                let is_head = is_head_rev(&picked_str, commits);
                match range {
                    RevisionRange::Worktree | RevisionRange::WorkingTree { .. } if is_head => {
                        Some(RevisionRange::Worktree)
                    }
                    RevisionRange::Worktree => Some(RevisionRange::WorkingTree {
                        from: picked_str,
                        base: RangeBase::MergeBase,
                    }),
                    RevisionRange::WorkingTree { base, .. } => Some(RevisionRange::WorkingTree {
                        from: picked_str,
                        base: *base,
                    }),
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
            Self::To => {
                let (from, base) = match range {
                    RevisionRange::Worktree => (range.from_rev(commits), RangeBase::MergeBase),
                    RevisionRange::WorkingTree { from, base }
                    | RevisionRange::Range { from, base, .. } => (from.clone(), *base),
                    RevisionRange::Staged(from) | RevisionRange::Commit(from) => {
                        (from.clone(), RangeBase::MergeBase)
                    }
                };
                let from_is_head =
                    matches!(range, RevisionRange::Worktree) || is_head_rev(&from, commits);
                match picked {
                    Rev::Worktree if from_is_head => Some(RevisionRange::Worktree),
                    Rev::Worktree => Some(RevisionRange::WorkingTree { from, base }),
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
