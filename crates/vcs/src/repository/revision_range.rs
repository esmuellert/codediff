//! Comparison modes accepted by the Git backend.

use super::commits::{Commit, find_commit, head_commit, is_head_rev};

/// How the starting point of a comparison is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RangeBase {
    /// Compare directly against `from` (`git diff from ...`).
    #[default]
    Direct,
    /// Compare against the merge-base of `from` and target (`git diff $(git merge-base from target) ...`).
    MergeBase,
}

impl RangeBase {
    /// Returns the opposite [`RangeBase`].
    pub fn toggled(self) -> Self {
        match self {
            Self::Direct => Self::MergeBase,
            Self::MergeBase => Self::Direct,
        }
    }
}

/// Which revisions a review compares.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RevisionRange {
    /// Working tree changes: index -> worktree and HEAD -> index.
    Worktree,
    /// Standalone single commit against its first parent (or the empty tree for a root commit).
    Commit(String),
    /// Working tree on disk against `from` (directly or from `merge-base(from, HEAD)`).
    WorkingTree { from: String, base: RangeBase },
    /// Commit `to` against `from` (directly or from `merge-base(from, to)`).
    Range {
        from: String,
        to: String,
        base: RangeBase,
    },
    /// Index (staged changes) against a revision.
    Staged(String),
}

impl RevisionRange {
    /// Revision names needed to resolve `HEAD` and the active endpoints of this range.
    pub fn revs(&self) -> Vec<String> {
        let mut revs = vec!["HEAD".to_owned()];
        let mut push = |rev: &str| {
            if !revs.iter().any(|seen| seen == rev) {
                revs.push(rev.to_owned());
            }
        };
        match self {
            Self::Worktree => {}
            Self::Commit(rev) | Self::Staged(rev) | Self::WorkingTree { from: rev, .. } => {
                push(rev);
            }
            Self::Range { from, to, .. } => {
                push(from);
                push(to);
            }
        }
        revs
    }

    /// Toggles between `Direct` and `MergeBase` when the active range supports it.
    pub fn toggle_base(&self, commits: &[Commit]) -> Option<Self> {
        match self {
            Self::Range { from, to, base } => Some(Self::Range {
                from: from.clone(),
                to: to.clone(),
                base: base.toggled(),
            }),
            Self::WorkingTree { from, base } if !is_head_rev(from, commits) => {
                Some(Self::WorkingTree {
                    from: from.clone(),
                    base: base.toggled(),
                })
            }
            Self::Worktree | Self::Commit(_) | Self::WorkingTree { .. } | Self::Staged(_) => None,
        }
    }

    /// Swaps the two endpoints when both sides are commits, preserving `RangeBase`.
    pub fn swap(&self) -> Option<Self> {
        match self {
            Self::Range { from, to, base } => Some(Self::Range {
                from: to.clone(),
                to: from.clone(),
                base: *base,
            }),
            Self::Worktree | Self::Commit(_) | Self::WorkingTree { .. } | Self::Staged(_) => None,
        }
    }

    /// Switches from range mode into single-commit mode anchored at the target commit.
    pub fn to_commit(&self, commits: &[Commit]) -> Option<Self> {
        let target = match self {
            Self::Commit(_) => return None,
            Self::Range { to, .. } => to.clone(),
            Self::Worktree | Self::WorkingTree { .. } | Self::Staged(_) => {
                Self::Worktree.from_rev(commits)
            }
        };
        Some(Self::Commit(target))
    }

    /// Expands a single-commit review into its equivalent `parent..commit` range,
    /// falling back to `Worktree` for a root commit with no parent.
    pub fn expand_commit(rev: &str, commits: &[Commit]) -> Self {
        let Some(commit) = find_commit(rev, commits) else {
            return Self::Worktree;
        };
        let Some(parent) = commit.parents.first() else {
            return Self::Worktree;
        };
        Self::Range {
            from: parent.as_str().to_owned(),
            to: commit.hash.as_str().to_owned(),
            base: RangeBase::Direct,
        }
    }

    /// Returns the left-hand revision string, resolving `Worktree` to `HEAD`'s hash when known.
    pub fn from_rev(&self, commits: &[Commit]) -> String {
        match self {
            Self::Worktree => head_commit(commits)
                .map(|commit| commit.hash.as_str().to_owned())
                .unwrap_or_else(|| "HEAD".to_owned()),
            Self::Commit(rev)
            | Self::WorkingTree { from: rev, .. }
            | Self::Staged(rev)
            | Self::Range { from: rev, .. } => rev.clone(),
        }
    }
}
