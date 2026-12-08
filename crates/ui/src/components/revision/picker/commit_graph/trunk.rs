//! Trunk spine discovery (`main` / `master` default branch, falling back to `HEAD`)
//! with foxtrot merge detection.

use std::collections::{HashMap, HashSet};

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
