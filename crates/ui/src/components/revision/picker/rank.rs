//! Multi-token matching, ref hydration, and 6-tier relevance ranking for search.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use file_types::CommitHash;

use super::build::PickerPool;
use crate::Commit;
use crate::services::SEARCH_BATCH_SIZE;

#[derive(Clone, Copy)]
enum MatchOrigin {
    ExactSearch,
    Local,
}

struct RankedCommit {
    commit: Commit,
    tier: u8,
    order: usize,
}

/// Returns `true` when all whitespace-separated lowercase `tokens` appear in `"working tree worktree"` or `summary`.
pub(super) fn worktree_matches(summary: &str, tokens: &[String]) -> bool {
    let summary_lower = summary.to_lowercase();
    tokens
        .iter()
        .all(|t| "working tree worktree".contains(t.as_str()) || summary_lower.contains(t.as_str()))
}

/// Hydrates, deduplicates, filters, and ranks commits for `query` across `refs`, `searched`, and `browse`.
///
/// Returns `(matched_commits, all_commits_with_lookup_tail)`.
pub(super) fn rank_commits(pool: &PickerPool, query: &str) -> (Vec<Commit>, Vec<Commit>) {
    let trimmed = query.trim();
    let tokens: Vec<String> = trimmed.split_whitespace().map(str::to_lowercase).collect();
    let exact_search = pool.searched_query.as_deref() == Some(trimmed);

    // Build a decoration/metadata hydration index from `refs` and `browse`.
    let mut meta_by_hash: HashMap<&CommitHash, &Commit> =
        HashMap::with_capacity(pool.refs.len() + pool.browse.len());
    for commit in pool.refs.iter().chain(pool.browse.iter()) {
        meta_by_hash.entry(&commit.hash).or_insert(commit);
    }

    let mut matched: Vec<RankedCommit> = Vec::new();
    let mut index_by_hash: HashMap<CommitHash, usize> = HashMap::new();

    let mut record = |commit: &Commit, origin: MatchOrigin| {
        let mut hydrated = commit.clone();
        if let Some(meta) = meta_by_hash.get(&commit.hash) {
            merge_metadata(&mut hydrated, meta);
        }
        // Also merge from `browse` if `refs` matched first without `parents`.
        if hydrated.parents.is_empty()
            && let Some(b) = pool.browse.iter().find(|b| b.hash == hydrated.hash)
        {
            merge_metadata(&mut hydrated, b);
        }
        let tier = rank_tier(&hydrated, &tokens, origin);
        if let Some(&idx) = index_by_hash.get(&hydrated.hash) {
            let existing = &mut matched[idx];
            merge_metadata(&mut existing.commit, &hydrated);
            if tier < existing.tier {
                existing.tier = tier;
            }
            return;
        }
        let order = matched.len();
        index_by_hash.insert(hydrated.hash.clone(), order);
        matched.push(RankedCommit {
            commit: hydrated,
            tier,
            order,
        });
    };

    let first_page_end = if exact_search {
        pool.searched.len().min(SEARCH_BATCH_SIZE)
    } else {
        pool.searched.len()
    };

    for commit in pool.refs.iter() {
        if commit_matches_tokens(commit, &tokens) {
            record(commit, MatchOrigin::Local);
        }
    }

    for commit in pool.searched[..first_page_end].iter() {
        if exact_search || commit_matches_tokens(commit, &tokens) {
            record(
                commit,
                if exact_search {
                    MatchOrigin::ExactSearch
                } else {
                    MatchOrigin::Local
                },
            );
        }
    }

    for commit in pool.browse.iter() {
        if commit_matches_tokens(commit, &tokens) {
            record(commit, MatchOrigin::Local);
        }
    }

    matched.sort_by_key(|entry| (entry.tier, Reverse(entry.commit.timestamp), entry.order));

    let mut commits: Vec<Commit> = matched.into_iter().map(|entry| entry.commit).collect();
    let mut seen: HashSet<CommitHash> = HashSet::with_capacity(commits.len());
    for commit in &commits {
        seen.insert(commit.hash.clone());
    }

    // Append lazy-loaded search tail pages in stream order so scrolling down never shifts earlier rows.
    for commit in pool.searched[first_page_end..].iter() {
        if seen.insert(commit.hash.clone()) {
            let mut hydrated = commit.clone();
            if let Some(meta) = meta_by_hash.get(&commit.hash) {
                merge_metadata(&mut hydrated, meta);
            }
            commits.push(hydrated);
        }
    }

    let matched_count = commits.len();

    // Keep full `browse` + `refs` tail in `commits` for metadata/resolution lookups, matching browse order.
    for commit in pool.browse.iter().chain(pool.refs.iter()) {
        if seen.insert(commit.hash.clone()) {
            commits.push(commit.clone());
        }
    }

    (commits[..matched_count].to_vec(), commits)
}

fn merge_metadata(target: &mut Commit, source: &Commit) {
    if !target.current && source.current {
        target.current = true;
    }
    if !target.origin_head && source.origin_head {
        target.origin_head = true;
    }
    if target.parents.is_empty() && !source.parents.is_empty() {
        target.parents = source.parents.clone();
    }
    if target.branches.is_empty() && !source.branches.is_empty() {
        target.branches = source.branches.clone();
    }
    if target.remotes.is_empty() && !source.remotes.is_empty() {
        target.remotes = source.remotes.clone();
    }
    if target.tags.is_empty() && !source.tags.is_empty() {
        target.tags = source.tags.clone();
    }
}

fn is_hex_sha(token: &str) -> bool {
    (4..=40).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hash_matches_token(hash_lower: &str, token: &str) -> bool {
    hash_lower.contains(token)
        || (is_hex_sha(token) && (hash_lower.starts_with(token) || token.starts_with(hash_lower)))
}

fn ref_tip_matches_token(commit: &Commit, token: &str) -> bool {
    (commit.current && "head".contains(token))
        || commit
            .branches
            .iter()
            .any(|b| b.to_lowercase().contains(token))
        || commit
            .remotes
            .iter()
            .any(|r| r.to_lowercase().contains(token))
        || commit.tags.iter().any(|tag| {
            let tl = tag.to_lowercase();
            tl.contains(token) || format!("tag: {tl}").contains(token)
        })
}

/// Returns `true` when all `tokens` match `commit`'s locally stored fields.
pub(super) fn commit_matches_tokens(commit: &Commit, tokens: &[String]) -> bool {
    if tokens.is_empty() {
        return true;
    }
    let hash_lower = commit.hash.as_str().to_lowercase();
    let subject_lower = commit.subject.to_lowercase();
    let author_lower = commit.author.to_lowercase();
    let date_lower = commit.date.to_lowercase();

    tokens.iter().all(|token| {
        let t = token.as_str();
        ref_tip_matches_token(commit, t)
            || hash_matches_token(&hash_lower, t)
            || subject_lower.contains(t)
            || author_lower.contains(t)
            || date_lower.contains(t)
    })
}

/// 6-tier relevance ranking:
/// - Tier 0: Exact revision / hash prefix (`HEAD`, exact branch/remote/tag, or hex SHA prefix)
/// - Tier 1: Ref name prefix
/// - Tier 2: Ref name substring (`branch`, `remote`, `tag`, `HEAD`)
/// - Tier 3: Subject prefix or word-start match
/// - Tier 4: Subject / author / date / hash substring
/// - Tier 5: Deep commit body or author email match from `CommitSearchService`
fn rank_tier(commit: &Commit, tokens: &[String], origin: MatchOrigin) -> u8 {
    let hash_lower = commit.hash.as_str().to_lowercase();
    if tokens.len() == 1 {
        let needle = tokens[0].as_str();
        if (needle == "head" && commit.current)
            || commit
                .branches
                .iter()
                .any(|b| b.eq_ignore_ascii_case(needle))
            || commit.tags.iter().any(|t| t.eq_ignore_ascii_case(needle))
            || commit
                .remotes
                .iter()
                .any(|r| r.eq_ignore_ascii_case(needle))
            || (is_hex_sha(needle)
                && (hash_lower.starts_with(needle) || needle.starts_with(&hash_lower)))
        {
            return 0;
        }

        if commit
            .branches
            .iter()
            .any(|b| b.to_lowercase().starts_with(needle))
            || commit
                .tags
                .iter()
                .any(|t| t.to_lowercase().starts_with(needle))
            || commit.remotes.iter().any(|r| {
                let rl = r.to_lowercase();
                rl.starts_with(needle)
                    || rl
                        .split_once('/')
                        .is_some_and(|(_, tail)| tail.starts_with(needle))
            })
        {
            return 1;
        }
    }

    if tokens.iter().all(|t| ref_tip_matches_token(commit, t)) {
        return 2;
    }

    let subject_lower = commit.subject.to_lowercase();
    if tokens.len() == 1 && subject_lower.starts_with(tokens[0].as_str()) {
        return 3;
    }
    let subject_words: Vec<&str> = subject_lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if !subject_words.is_empty()
        && tokens
            .iter()
            .all(|t| subject_words.iter().any(|w| w.starts_with(t.as_str())))
    {
        return 3;
    }

    if matches!(origin, MatchOrigin::Local) || commit_matches_tokens(commit, tokens) {
        return 4;
    }

    5
}
