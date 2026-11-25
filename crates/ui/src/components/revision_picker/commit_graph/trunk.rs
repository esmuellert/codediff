//! Trunk spine discovery (`main` / `master` default branch, falling back to `HEAD`)
//! with foxtrot merge detection.

use std::collections::{HashMap, HashSet};

use crate::Commit;

const FOXTROT_MAX_TOPIC_COMMITS: usize = 12;
const FOXTROT_MAX_ROW_SPAN: usize = 15;

pub(super) struct Trunk {
    pub(super) root_row: Option<usize>,
    is_trunk: Vec<bool>,
    next_parent_row: Vec<Option<usize>>,
}

impl Trunk {
    pub(super) fn compute(commits: &[Commit], rows_by_hash: &HashMap<&str, usize>) -> Self {
        let count = commits.len();
        let mut is_trunk = vec![false; count];
        let mut next_parent_row = vec![None; count];

        let root_row = find_default_branch_row(commits)
            .or_else(|| commits.iter().position(|commit| commit.current));

        let mut current_row = root_row;
        while let Some(row) = current_row.filter(|&row| !is_trunk[row]) {
            is_trunk[row] = true;
            next_parent_row[row] = choose_trunk_parent(commits, rows_by_hash, &commits[row])
                .and_then(|hash| rows_by_hash.get(hash).copied());
            current_row = next_parent_row[row];
        }

        Self {
            root_row,
            is_trunk,
            next_parent_row,
        }
    }

    pub(super) fn contains(&self, row: usize) -> bool {
        self.is_trunk.get(row).copied().unwrap_or(false)
    }

    pub(super) fn next_row(&self, row: usize) -> Option<usize> {
        self.next_parent_row.get(row).copied().flatten()
    }
}

fn find_default_branch_row(commits: &[Commit]) -> Option<usize> {
    let main_row = topmost_ref_row(commits, "main", "origin/main");
    main_row.or_else(|| topmost_ref_row(commits, "master", "origin/master"))
}

fn topmost_ref_row(commits: &[Commit], local_name: &str, remote_name: &str) -> Option<usize> {
    commits.iter().position(|commit| {
        commit.branches.iter().any(|branch| branch == local_name)
            || commit.remotes.iter().any(|remote| remote == remote_name)
    })
}

fn choose_trunk_parent<'a>(
    commits: &'a [Commit],
    rows_by_hash: &HashMap<&'a str, usize>,
    commit: &'a Commit,
) -> Option<&'a str> {
    let first_parent = commit.parents.first()?.as_str();
    let Some(second_parent) = commit.parents.get(1).map(|hash| hash.as_str()) else {
        return Some(first_parent);
    };
    let (Some(&first_row), Some(&second_row)) = (
        rows_by_hash.get(first_parent),
        rows_by_hash.get(second_parent),
    ) else {
        return Some(first_parent);
    };
    if first_row >= second_row {
        return Some(first_parent);
    }

    let second_first_parent = commits[second_row]
        .parents
        .first()
        .map(|hash| hash.as_str());
    let max_convergence_row = second_first_parent
        .and_then(|hash| rows_by_hash.get(hash))
        .copied()
        .unwrap_or(second_row)
        .max(second_row);
    let convergence_hashes = [second_parent, second_first_parent.unwrap_or("")];

    if (max_convergence_row - first_row) <= FOXTROT_MAX_ROW_SPAN
        && is_short_topic_branch(
            commits,
            rows_by_hash,
            first_parent,
            &convergence_hashes,
            max_convergence_row,
        )
    {
        Some(second_parent)
    } else {
        Some(first_parent)
    }
}

fn is_short_topic_branch<'a>(
    commits: &'a [Commit],
    rows_by_hash: &HashMap<&'a str, usize>,
    start_hash: &'a str,
    convergence_hashes: &[&'a str],
    max_convergence_row: usize,
) -> bool {
    let mut stack = vec![start_hash];
    let mut visited = HashSet::new();
    let mut visited_count = 0usize;

    while let Some(hash) = stack.pop() {
        if convergence_hashes.contains(&hash) || !visited.insert(hash) {
            continue;
        }
        visited_count += 1;
        let Some(&row) = rows_by_hash.get(hash) else {
            return false;
        };
        let commit = &commits[row];
        let carries_mainline_or_release = commit
            .branches
            .iter()
            .any(|branch| branch == "main" || branch == "master")
            || commit.tags.iter().any(|tag| tag.starts_with('v'));
        if visited_count > FOXTROT_MAX_TOPIC_COMMITS
            || row >= max_convergence_row
            || commit.parents.is_empty()
            || carries_mainline_or_release
        {
            return false;
        }
        stack.extend(commit.parents.iter().map(|parent| parent.as_str()));
    }

    visited_count > 0
}
