//! Cancellable, multi-token, streaming Git commit search.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::Repo;
use crate::error::{Error, Result};
use crate::git::cat_file::CommitLookup;
use crate::git::{cat_file, log, rev_parse};

const FIRST_STREAM_BATCH_SIZE: usize = 16;
const STREAM_BATCH_SIZE: usize = 256;
const RECORD_SEP: u8 = 0x1e;
const STREAM_FORMAT: &str =
    "--format=%H%x00%h%x00%p%x00%an%x00%ae%x00%cs%x00%ct%x00%s%x00%b%x00%x1e";

/// Cancellation token for an in-flight commit search.
///
/// Calling [`SearchCancel::cancel`] sets the cancellation flag and kills any
/// active `git log` child process immediately.
#[derive(Debug, Default)]
pub struct SearchCancel {
    cancelled: AtomicBool,
    child: Mutex<Option<Child>>,
}

impl SearchCancel {
    /// Creates an active, uncancelled search token.
    pub fn new() -> Self {
        Self::default()
    }

    /// Cancels the search and terminates any running `git log` child process.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Whether [`SearchCancel::cancel`] has been called.
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn register_child(&self, mut child: Child) -> bool {
        let mut guard = self.child.lock().unwrap();
        if self.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return false;
        }
        *guard = Some(child);
        true
    }

    fn reap_child(&self) {
        if let Some(mut child) = self.child.lock().unwrap().take() {
            let _ = child.wait();
        }
    }
}

impl Drop for SearchCancel {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Continuation cursor for resuming a paginated commit search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchCursor {
    pub(crate) stage: u8,
    pub(crate) stage_skip: usize,
    pub(crate) seen: HashSet<String>,
}

/// Request parameters for [`stream_page`].
pub struct PageQuery<'a> {
    pub query: &'a str,
    pub cursor: Option<&'a SearchCursor>,
    pub limit: usize,
    pub cancel: &'a SearchCancel,
}

/// Streams up to `request.limit` matching commit entries for `request.query` starting from
/// `request.cursor`, returning `Some(next_cursor)` when additional matches remain.
pub fn stream_page(
    repo: &Repo,
    commits_batch: &Mutex<Option<cat_file::Batch>>,
    abbrev_len: usize,
    request: PageQuery<'_>,
    on_batch: &mut dyn FnMut(Vec<log::Entry>),
) -> Result<Option<SearchCursor>> {
    let PageQuery {
        query,
        cursor,
        limit,
        cancel,
    } = request;
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if limit == 0 || tokens.is_empty() || cancel.is_cancelled() {
        return Ok(None);
    }

    let mut stage = cursor.map_or(0, |c| c.stage);
    let mut stage_skip = cursor.map_or(0, |c| c.stage_skip);
    let mut seen: HashSet<String> = cursor.map_or_else(HashSet::new, |c| c.seen.clone());
    let mut emitted_count = 0usize;
    let mut next_cursor: Option<SearchCursor> = None;

    // Stage 0: instant direct revision or 4..=40 hex-prefix lookup via `cat-file --batch`
    // and `rev-parse` disambiguation (for ambiguous prefixes like `"c949"`).
    if stage == 0 {
        let mut stage0_hits: Vec<log::Entry> = Vec::new();
        let mut short_circuit = false;

        if tokens.len() == 1
            && let Some(raw_token) = query.split_whitespace().next()
        {
            let (mut candidates, ambiguous) =
                lookup_candidates(repo, commits_batch, abbrev_len, raw_token)?;
            let hex = is_hex_prefix(raw_token);
            if ambiguous && hex {
                candidates.sort_by_key(|d| Reverse(d.entry.timestamp));
                stage0_hits = candidates.into_iter().map(|d| d.entry).collect();
                short_circuit = true;
            } else if !ambiguous && let Some(detail) = candidates.into_iter().next() {
                stage0_hits.push(detail.entry);
                short_circuit = hex;
            }
        } else if tokens.len() > 1 {
            let mut hex_hits = Vec::new();
            let mut hex_seen = HashSet::new();
            for raw_token in query.split_whitespace() {
                if !is_hex_prefix(raw_token) || cancel.is_cancelled() {
                    continue;
                }
                let (candidates, _) =
                    lookup_candidates(repo, commits_batch, abbrev_len, raw_token)?;
                for detail in candidates {
                    if matches_all_tokens(
                        &tokens,
                        &[
                            &detail.full_hash,
                            &detail.entry.hash,
                            &detail.entry.subject,
                            &detail.body,
                            &detail.entry.author,
                            &detail.author_email,
                            &detail.entry.date,
                        ],
                    ) && hex_seen.insert(detail.entry.hash.clone())
                    {
                        hex_hits.push(detail.entry);
                    }
                }
            }
            hex_hits.sort_by_key(|entry| Reverse(entry.timestamp));
            stage0_hits = hex_hits;
        }

        if cancel.is_cancelled() {
            return Ok(None);
        }

        let mut batch = Vec::new();
        for entry in stage0_hits {
            if seen.contains(&entry.hash) {
                continue;
            }
            if emitted_count >= limit {
                if !batch.is_empty() && !cancel.is_cancelled() {
                    on_batch(batch);
                }
                return Ok(Some(SearchCursor {
                    stage: 0,
                    stage_skip: 0,
                    seen,
                }));
            }
            seen.insert(entry.hash.clone());
            emitted_count += 1;
            batch.push(entry);
        }
        if !batch.is_empty() && !cancel.is_cancelled() {
            on_batch(batch);
        }
        if short_circuit || cancel.is_cancelled() {
            return Ok(None);
        }
        stage = 1;
        stage_skip = 0;
    }

    let primary = tokens
        .iter()
        .max_by_key(|t| t.len())
        .map(String::as_str)
        .unwrap_or("");
    let grep_arg = format!("--grep={primary}");
    let author_arg = format!("--author={primary}");
    let has_head = matches!(
        lookup_commit_via_batch(repo, commits_batch, abbrev_len, "HEAD")?,
        CommitLookup::Found(_)
    );
    let has_tags = if stage <= 4 {
        has_any_tags(repo)
    } else {
        false
    };

    let mut state = StreamState {
        tokens: &tokens,
        limit,
        seen: &mut seen,
        emitted_count: &mut emitted_count,
        batch_size: FIRST_STREAM_BATCH_SIZE,
        on_batch,
    };

    for pass_stage in stage..=4 {
        if cancel.is_cancelled() {
            return Ok(None);
        }
        if pass_stage >= 3 && !has_tags {
            break;
        }
        let pass_skip = if pass_stage == stage { stage_skip } else { 0 };
        let skip_arg = (pass_skip > 0).then(|| format!("--skip={pass_skip}"));
        let remaining_probe = (limit - *state.emitted_count) + 1;
        let max_count = (tokens.len() == 1)
            .then(|| format!("-n{}", remaining_probe.saturating_add(state.seen.len())));

        let mut args: Vec<&str> = Vec::with_capacity(14);
        args.push("log");
        match pass_stage {
            1 | 2 => {
                args.push("--branches");
                args.push("--remotes");
            }
            3 | 4 => {
                args.push("--tags");
                args.push("--not");
                args.push("--branches");
                args.push("--remotes");
            }
            _ => unreachable!(),
        }
        if has_head {
            args.push("HEAD");
        }
        args.push("--ignore-missing");
        args.push("--no-decorate");
        args.push("-i");
        args.push("-F");
        match pass_stage {
            1 | 3 => args.push(&grep_arg),
            2 | 4 => args.push(&author_arg),
            _ => unreachable!(),
        }
        if let Some(skip) = skip_arg.as_deref() {
            args.push(skip);
        }
        if let Some(count) = max_count.as_deref() {
            args.push(count);
        }
        args.extend_from_slice(&[STREAM_FORMAT, "--"]);

        let (consumed, has_more_in_pass) = run_stream_pass(repo, &args, cancel, &mut state)?;
        if cancel.is_cancelled() {
            return Ok(None);
        }
        if has_more_in_pass {
            next_cursor = Some(SearchCursor {
                stage: pass_stage,
                stage_skip: pass_skip + consumed,
                seen,
            });
            break;
        }
    }

    Ok(next_cursor)
}

fn is_hex_prefix(token: &str) -> bool {
    (4..=40).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_hexdigit())
}

fn lookup_candidates(
    repo: &Repo,
    commits_batch: &Mutex<Option<cat_file::Batch>>,
    abbrev_len: usize,
    raw_token: &str,
) -> Result<(Vec<log::DetailEntry>, bool)> {
    match lookup_commit_via_batch(repo, commits_batch, abbrev_len, raw_token)? {
        CommitLookup::Found(detail) => Ok((vec![*detail], false)),
        CommitLookup::Ambiguous if is_hex_prefix(raw_token) => Ok((
            lookup_ambiguous_hex_commits(repo, commits_batch, abbrev_len, raw_token)?,
            true,
        )),
        CommitLookup::Ambiguous => Ok((Vec::new(), true)),
        CommitLookup::Missing => Ok((Vec::new(), false)),
    }
}

fn has_any_tags(repo: &Repo) -> bool {
    let common_dir = resolve_common_dir(&repo.control_dir);
    if let Ok(mut entries) = std::fs::read_dir(common_dir.join("refs/tags"))
        && entries.any(|entry| entry.is_ok())
    {
        return true;
    }
    std::fs::read_to_string(common_dir.join("packed-refs"))
        .is_ok_and(|contents| contents.contains("refs/tags/"))
}

fn resolve_common_dir(control_dir: &std::path::Path) -> std::path::PathBuf {
    let Ok(rel) = std::fs::read_to_string(control_dir.join("commondir")) else {
        return control_dir.to_path_buf();
    };
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return control_dir.to_path_buf();
    }
    let path = std::path::Path::new(trimmed);
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        control_dir.join(path)
    }
}

/// Resolves the repository's default short SHA length (matches `git log %h` / `for-each-ref`).
pub fn abbrev_length(repo: &Repo) -> usize {
    // Ask Git for the short length of the well-known empty tree OID; this respects
    // `core.abbrev` and Git's object-count auto scaling without failing on unborn repos.
    rev_parse::EMPTY_TREE
        .len()
        .min(
            crate::git::run::run_line(
                repo.root.as_path(),
                &["rev-parse", "--short", rev_parse::EMPTY_TREE],
            )
            .map(|s| s.len())
            .unwrap_or(7),
        )
        .max(4)
}

fn lookup_commit_via_batch(
    repo: &Repo,
    commits_batch: &Mutex<Option<cat_file::Batch>>,
    abbrev_len: usize,
    rev: &str,
) -> Result<CommitLookup> {
    let mut guard = commits_batch.lock().unwrap();
    if guard.is_none() {
        *guard = Some(cat_file::Batch::open(repo)?);
    }
    let result = guard
        .as_mut()
        .expect("just opened")
        .read_commit(rev, abbrev_len);
    if matches!(result, Err(Error::Spawn { .. })) {
        // Broken pipe or exited child: drop so the next query respawns cleanly.
        *guard = None;
    }
    result
}

/// Resolves an ambiguous 4..=40 hex prefix to all matching commits via Git's pack/idx index.
fn lookup_ambiguous_hex_commits(
    repo: &Repo,
    commits_batch: &Mutex<Option<cat_file::Batch>>,
    abbrev_len: usize,
    prefix: &str,
) -> Result<Vec<log::DetailEntry>> {
    let spec = format!("{prefix}^{{commit}}");
    let output = Command::new("git")
        .arg("--no-optional-locks")
        .args([
            "-c",
            "advice.objectNameWarning=true",
            "-c",
            "core.disambiguate=commit",
            "rev-parse",
            "--verify",
            "--end-of-options",
            &spec,
        ])
        .current_dir(&repo.root)
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("LANG", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(|source| Error::Spawn {
            command: format!("git rev-parse --verify --end-of-options {spec}"),
            source,
        })?;

    let mut candidate_oids = Vec::new();
    if output.status.success() {
        let resolved = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !resolved.is_empty() {
            candidate_oids.push(resolved);
        }
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        for oid in parse_ambiguous_commit_hints(&stderr) {
            if !candidate_oids.iter().any(|seen| seen == &oid) {
                candidate_oids.push(oid);
            }
        }
    }

    let mut entries = Vec::with_capacity(candidate_oids.len());
    for oid in candidate_oids {
        if let CommitLookup::Found(detail) =
            lookup_commit_via_batch(repo, commits_batch, abbrev_len, &oid)?
        {
            entries.push(*detail);
        }
    }
    Ok(entries)
}

fn parse_ambiguous_commit_hints(stderr: &str) -> Vec<String> {
    let mut oids = Vec::new();
    for line in stderr.lines() {
        let Some(rest) = line.trim_start().strip_prefix("hint:") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let Some(oid) = parts.next() else {
            continue;
        };
        let Some(obj_type) = parts.next() else {
            continue;
        };
        if obj_type == "commit"
            && (4..=40).contains(&oid.len())
            && oid.bytes().all(|b| b.is_ascii_hexdigit())
        {
            oids.push(oid.to_owned());
        }
    }
    oids
}

struct StreamState<'a> {
    tokens: &'a [String],
    limit: usize,
    seen: &'a mut HashSet<String>,
    emitted_count: &'a mut usize,
    batch_size: usize,
    on_batch: &'a mut dyn FnMut(Vec<log::Entry>),
}

fn run_stream_pass(
    repo: &Repo,
    args: &[&str],
    cancel: &SearchCancel,
    state: &mut StreamState<'_>,
) -> Result<(usize, bool)> {
    if cancel.is_cancelled() {
        return Ok((0, false));
    }

    let mut child = Command::new("git")
        .arg("--no-optional-locks")
        .args(args)
        .current_dir(&repo.root)
        .env("GIT_PAGER", "cat")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| Error::Spawn {
            command: format!("git {}", args.join(" ")),
            source,
        })?;

    // Take stdout/stderr before storing `child` so `cancel()` can kill it from another
    // thread while this thread is blocked reading stdout.
    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take();
    if !cancel.register_child(child) {
        return Ok((0, false));
    }

    let mut reader = BufReader::new(stdout);
    let mut record = Vec::new();
    let mut pending: Vec<log::Entry> = Vec::with_capacity(state.batch_size);
    let mut consumed = 0usize;
    let mut has_more = false;

    loop {
        if cancel.is_cancelled() {
            break;
        }
        record.clear();
        let bytes_read = reader
            .read_until(RECORD_SEP, &mut record)
            .map_err(|source| Error::Spawn {
                command: format!("git {}", args.join(" ")),
                source,
            })?;
        if bytes_read == 0 {
            break;
        }
        if cancel.is_cancelled() {
            break;
        }

        if let Some(entry) = parse_stream_record(&record, state.tokens)? {
            if state.seen.contains(&entry.hash) {
                consumed += 1;
                continue;
            }
            if *state.emitted_count >= state.limit {
                // Probe hit the (limit + 1)-th match: stop before consuming it so the next
                // page starts right at this record.
                has_more = true;
                break;
            }
            state.seen.insert(entry.hash.clone());
            consumed += 1;
            *state.emitted_count += 1;
            pending.push(entry);
            if pending.len() >= state.batch_size {
                (state.on_batch)(std::mem::take(&mut pending));
                state.batch_size = STREAM_BATCH_SIZE;
            }
        } else {
            consumed += 1;
        }
    }

    if !pending.is_empty() && !cancel.is_cancelled() {
        (state.on_batch)(pending);
    }

    if has_more || cancel.is_cancelled() {
        if let Some(mut child) = cancel.child.lock().unwrap().take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        return Ok((consumed, has_more && !cancel.is_cancelled()));
    }

    // Read child exit status after EOF to propagate unexpected git errors.
    let child_opt = cancel.child.lock().unwrap().take();
    if let Some(mut child) = child_opt {
        let status = child.wait().map_err(|source| Error::Spawn {
            command: format!("git {}", args.join(" ")),
            source,
        })?;
        if !status.success() && !cancel.is_cancelled() {
            let mut err_bytes = Vec::new();
            if let Some(mut err_pipe) = stderr {
                let _ = std::io::Read::read_to_end(&mut err_pipe, &mut err_bytes);
            }
            return Err(Error::Git {
                command: format!("git {}", args.join(" ")),
                code: status.code(),
                stderr: String::from_utf8_lossy(&err_bytes).trim().to_owned(),
            });
        }
    } else {
        cancel.reap_child();
    }

    Ok((consumed, false))
}

fn parse_stream_record(record: &[u8], tokens: &[String]) -> Result<Option<log::Entry>> {
    let trimmed = record.strip_suffix(&[RECORD_SEP]).unwrap_or(record);
    let text = std::str::from_utf8(trimmed).map_err(|_| Error::NotUtf8 {
        command: "git log".to_owned(),
    })?;
    let trimmed_text = text.trim_start_matches(['\n', '\r']);
    if trimmed_text.is_empty() {
        return Ok(None);
    }

    let mut fields = trimmed_text.split('\0');
    let full_hash = fields.next().unwrap_or("");
    let hash = fields.next().unwrap_or("");
    if hash.is_empty() {
        return Ok(None);
    }
    let parents_raw = fields.next().unwrap_or("");
    let author = fields.next().unwrap_or("");
    let author_email = fields.next().unwrap_or("");
    let date = fields.next().unwrap_or("");
    let timestamp = fields.next().unwrap_or("").parse::<i64>().unwrap_or(0);
    let subject = fields.next().unwrap_or("");
    let body = fields.next().unwrap_or("");

    if tokens.len() > 1
        && !matches_all_tokens(
            tokens,
            &[full_hash, hash, subject, body, author, author_email, date],
        )
    {
        return Ok(None);
    }

    let parents = parents_raw
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();

    Ok(Some(log::Entry {
        hash: hash.to_owned(),
        parents,
        decorations: Vec::new(),
        subject: subject.to_owned(),
        author: author.to_owned(),
        date: date.to_owned(),
        timestamp,
    }))
}

fn matches_all_tokens(tokens: &[String], fields: &[&str]) -> bool {
    tokens.iter().all(|token| {
        fields
            .iter()
            .any(|field| field.to_lowercase().contains(token.as_str()))
    })
}
