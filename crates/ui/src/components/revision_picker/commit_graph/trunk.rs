//! Trunk spine discovery (`main` / `master` default branch, falling back to `HEAD`)
//! with foxtrot merge detection.

use std::collections::{HashMap, HashSet};

use file_types::CommitHash;

use super::CommitGraph;
use crate::Commit;

const FOXTROT_MAX_TOPIC_COMMITS: usize = 12;
const FOXTROT_MAX_SPAN: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct Trunk {
    pub(super) root_index: Option<usize>,
    is_trunk: Vec<bool>,
    next_parent: Vec<Option<usize>>,
}

impl Trunk {
    pub(super) fn compute(commits: &[Commit], indices_by_hash: &HashMap<&str, usize>) -> Self {
        let count = commits.len();
        let mut is_trunk = vec![false; count];
        let mut next_parent = vec![None; count];

        let root_index = find_default_branch_index(commits)
            .or_else(|| commits.iter().position(|commit| commit.current));

        let mut current = root_index;
        while let Some(index) = current.filter(|&index| !is_trunk[index]) {
            is_trunk[index] = true;
            next_parent[index] = choose_trunk_parent(commits, indices_by_hash, &commits[index])
                .and_then(|hash| indices_by_hash.get(hash).copied());
            current = next_parent[index];
        }

        Self {
            root_index,
            is_trunk,
            next_parent,
        }
    }

    pub(super) fn contains(&self, index: usize) -> bool {
        self.is_trunk.get(index).copied().unwrap_or(false)
    }

    pub(super) fn next_index(&self, index: usize) -> Option<usize> {
        self.next_parent.get(index).copied().flatten()
    }
}

fn find_default_branch_index(commits: &[Commit]) -> Option<usize> {
    if let Some(origin_head_index) = commits.iter().position(|commit| commit.origin_head) {
        let mut best_index = origin_head_index;
        for remote in &commits[origin_head_index].remotes {
            if let Some(local_name) = remote.strip_prefix("origin/")
                && let Some(idx) = topmost_ref_index(commits, local_name, remote)
                && idx < best_index
            {
                best_index = idx;
            }
        }
        return Some(best_index);
    }

    [
        ("main", "origin/main"),
        ("master", "origin/master"),
        ("dev", "origin/dev"),
        ("develop", "origin/develop"),
        ("trunk", "origin/trunk"),
    ]
    .into_iter()
    .find_map(|(local, remote)| topmost_ref_index(commits, local, remote))
}

fn topmost_ref_index(commits: &[Commit], local_name: &str, remote_name: &str) -> Option<usize> {
    commits.iter().position(|commit| {
        commit.branches.iter().any(|branch| branch == local_name)
            || commit.remotes.iter().any(|remote| remote == remote_name)
    })
}

fn choose_trunk_parent<'a>(
    commits: &'a [Commit],
    indices_by_hash: &HashMap<&'a str, usize>,
    commit: &'a Commit,
) -> Option<&'a str> {
    let first_parent = commit.parents.first()?.as_str();
    let Some(second_parent) = commit.parents.get(1).map(|hash| hash.as_str()) else {
        return Some(first_parent);
    };
    let (Some(&first_index), Some(&second_index)) = (
        indices_by_hash.get(first_parent),
        indices_by_hash.get(second_parent),
    ) else {
        return Some(first_parent);
    };
    if first_index >= second_index {
        return Some(first_parent);
    }

    let second_first_parent = commits[second_index]
        .parents
        .first()
        .map(|hash| hash.as_str());
    let max_convergence_index = second_first_parent
        .and_then(|hash| indices_by_hash.get(hash))
        .copied()
        .unwrap_or(second_index)
        .max(second_index);
    let convergence_hashes = [second_parent, second_first_parent.unwrap_or("")];

    if (max_convergence_index - first_index) <= FOXTROT_MAX_SPAN
        && is_short_topic_branch(
            commits,
            indices_by_hash,
            first_parent,
            &convergence_hashes,
            max_convergence_index,
        )
    {
        Some(second_parent)
    } else {
        Some(first_parent)
    }
}

fn is_short_topic_branch<'a>(
    commits: &'a [Commit],
    indices_by_hash: &HashMap<&'a str, usize>,
    start_hash: &'a str,
    convergence_hashes: &[&'a str],
    max_convergence_index: usize,
) -> bool {
    let mut stack = vec![start_hash];
    let mut visited = HashSet::new();
    let mut visited_count = 0usize;

    while let Some(hash) = stack.pop() {
        if convergence_hashes.contains(&hash) || !visited.insert(hash) {
            continue;
        }
        visited_count += 1;
        let Some(&index) = indices_by_hash.get(hash) else {
            return false;
        };
        let commit = &commits[index];
        let carries_mainline_or_release = commit.origin_head
            || commit.branches.iter().any(|branch| {
                matches!(
                    branch.as_str(),
                    "main" | "master" | "dev" | "develop" | "trunk"
                )
            })
            || commit.tags.iter().any(|tag| tag.starts_with('v'));
        if visited_count > FOXTROT_MAX_TOPIC_COMMITS
            || index >= max_convergence_index
            || commit.parents.is_empty()
            || carries_mainline_or_release
        {
            return false;
        }
        stack.extend(commit.parents.iter().map(|parent| parent.as_str()));
    }

    visited_count > 0
}

impl CommitGraph {
    pub fn jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let commit = commits.get(index)?;
        if commit.parents.is_empty() {
            return None;
        }

        if self.trunk.contains(index) {
            if commit.parents.len() > 1 {
                return self.trunk_merge_jump_target(index, commits);
            }
            return commit.parents.first().cloned();
        }

        self.side_branch_jump_target(index, commits)
    }

    fn trunk_merge_jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let commit = &commits[index];
        let parents = &self.parent_indices[index];
        let count = commits.len();
        let trunk_next = self.trunk.next_index(index);
        let side_pos = parents
            .iter()
            .position(|&parent_idx| (parent_idx < count).then_some(parent_idx) != trunk_next)
            .or_else(|| (commit.parents.len() > 1).then_some(1));

        if let Some(pos) = side_pos
            && let Some((fork_index, fork_base)) =
                self.trace_side_chain_to_trunk(parents[pos], &commit.parents[pos], commits)
            && fork_base != commit.hash
            && (fork_index != Some(index + 1)
                || commit.parents.len() == 1
                || trunk_next == fork_index)
        {
            return Some(fork_base);
        }

        if let Some(trunk_index) = trunk_next {
            return Some(commits[trunk_index].hash.clone());
        }
        side_pos
            .map(|pos| commit.parents[pos].clone())
            .or_else(|| commit.parents.first().cloned())
    }

    fn side_branch_jump_target(&self, index: usize, commits: &[Commit]) -> Option<CommitHash> {
        let first_parent = commits[index].parents.first()?;
        let count = commits.len();
        let first_index = self.parent_indices[index][0];
        if first_index >= count || first_index != index + 1 || self.trunk.contains(first_index) {
            return Some(first_parent.clone());
        }

        let mut current = first_index;
        let mut visited = vec![false; count];
        visited[index] = true;
        while !visited[current] {
            visited[current] = true;
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some(commits[current].hash.clone());
            };
            let parent_index = self.parent_indices[current][0];
            if parent_index >= count
                || self.trunk.contains(parent_index)
                || parent_index != current + 1
            {
                return Some(parent_hash.clone());
            }
            current = parent_index;
        }
        Some(first_parent.clone())
    }

    fn trace_side_chain_to_trunk(
        &self,
        start_index: usize,
        start_hash: &CommitHash,
        commits: &[Commit],
    ) -> Option<(Option<usize>, CommitHash)> {
        let count = commits.len();
        if start_index >= count {
            return Some((None, start_hash.clone()));
        }
        if self.trunk.contains(start_index) {
            return Some((Some(start_index), start_hash.clone()));
        }

        let mut current = start_index;
        let mut visited = vec![false; count];
        while !visited[current] {
            visited[current] = true;
            let Some(parent_hash) = commits[current].parents.first() else {
                return Some((Some(current), commits[current].hash.clone()));
            };
            let parent_index = self.parent_indices[current][0];
            if parent_index >= count {
                return Some((None, parent_hash.clone()));
            }
            if self.trunk.contains(parent_index) {
                return Some((Some(parent_index), parent_hash.clone()));
            }
            current = parent_index;
        }
        None
    }
}
