//! Comparison modes accepted by the Git backend.

/// How the starting point of a comparison is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RangeBase {
    /// Compare directly against `from` (`git diff from ...`).
    #[default]
    Direct,
    /// Compare against the merge-base of `from` and target (`git diff $(git merge-base from target) ...`).
    MergeBase,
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
