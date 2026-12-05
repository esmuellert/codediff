//! Parses `git log` commit records.
//!
//! Fields are NUL-terminated. Decorations stay as Git spelled them under
//! `--decorate=full`; the repository layer turns records into [`crate::Commit`].

use crate::Repo;
use crate::error::{Error, Result};
use crate::git::{rev_parse, run};

/// Which commit walk ordering `git log` should use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Topological,
    CommitDate,
    AuthorDate,
}

impl Order {
    fn flag(self) -> &'static str {
        match self {
            Order::Topological => "--topo-order",
            Order::CommitDate => "--date-order",
            Order::AuthorDate => "--author-date-order",
        }
    }
}

/// One raw record of `git log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub hash: String,
    pub parents: Vec<String>,
    pub decorations: Vec<String>,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub timestamp: i64,
}

/// One raw record of `git show --no-walk` with full hash, author email, and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailEntry {
    pub full_hash: String,
    pub entry: Entry,
    pub author_email: String,
    pub body: String,
}

const FORMAT: &str = "--format=%h%x00%p%x00%D%x00%s%x00%an%x00%cs%x00%ct%x00";
const DETAIL_FORMAT: &str =
    "--format=%H%x00%h%x00%p%x00%D%x00%an%x00%ae%x00%cs%x00%ct%x00%s%x00%b%x00";

/// Which root references `git log` starts walking from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Smart,
    All,
}

const FORMAT_NO_DECORATE: &str = "--format=%h%x00%p%x00%x00%s%x00%an%x00%cs%x00%ct%x00";

fn push_unique_ref(refs: &mut Vec<String>, item: &str) {
    if !item.is_empty() && !refs.iter().any(|seen| seen == item) {
        refs.push(item.to_owned());
    }
}

fn smart_roots(repo: &Repo) -> Result<Vec<String>> {
    let args = [
        "for-each-ref",
        "--format=%(HEAD)%00%(refname)%00%(*objectname)%00%(objectname)%00%(upstream)%00%(symref)",
        "refs/heads",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
        "refs/remotes/origin/master",
    ];
    let out = run::run(&repo.root, &args)?;
    let text = std::str::from_utf8(&out).map_err(|_| Error::NotUtf8 {
        command: "git for-each-ref".to_owned(),
    })?;

    let mut checked_out: Option<String> = None;
    let mut upstream: Option<String> = None;
    let mut trunks: Vec<String> = Vec::new();
    let mut local_heads: Vec<(String, String)> = Vec::new();
    let mut origin_head_branch: Option<String> = None;
    for line in text.lines() {
        let mut cols = line.split('\0');
        let head = cols.next().unwrap_or("");
        let refname = cols.next().unwrap_or("");
        let peeled = cols.next().unwrap_or("");
        let oid = cols.next().unwrap_or("");
        let up = cols.next().unwrap_or("");
        let symref = cols.next().unwrap_or("");
        let target = if !peeled.is_empty() { peeled } else { oid };
        if head == "*" {
            if !target.is_empty() {
                checked_out = Some(target.to_owned());
            }
            if !up.is_empty() {
                upstream = Some(up.to_owned());
            }
        }
        if let Some(branch) = refname.strip_prefix("refs/heads/")
            && !target.is_empty()
        {
            local_heads.push((branch.to_owned(), target.to_owned()));
        }
        if refname == "refs/remotes/origin/HEAD" {
            push_unique_ref(&mut trunks, target);
            if let Some(default_branch) = symref.strip_prefix("refs/remotes/origin/")
                && !default_branch.is_empty()
            {
                origin_head_branch = Some(default_branch.to_owned());
            }
        } else if matches!(
            refname,
            "refs/heads/main"
                | "refs/heads/master"
                | "refs/remotes/origin/main"
                | "refs/remotes/origin/master"
        ) {
            push_unique_ref(&mut trunks, target);
        }
    }
    if let Some(default_branch) = origin_head_branch {
        for (branch, target) in &local_heads {
            if branch == &default_branch {
                push_unique_ref(&mut trunks, target);
            }
        }
    }

    let mut roots = Vec::new();
    match checked_out {
        Some(head_oid) => push_unique_ref(&mut roots, &head_oid),
        None => {
            if let Ok(head) = rev_parse::resolve(repo, "HEAD") {
                push_unique_ref(&mut roots, head.as_str());
            }
        }
    }
    if let Some(up) = upstream {
        push_unique_ref(&mut roots, &up);
    }
    for trunk in trunks {
        push_unique_ref(&mut roots, &trunk);
    }
    Ok(roots)
}

/// Lists up to `limit` raw commit records in `order` and `scope`, skipping the first `skip`.
pub fn list(
    repo: &Repo,
    order: Order,
    scope: Scope,
    skip: usize,
    limit: usize,
) -> Result<Vec<Entry>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let skipped = format!("--skip={skip}");
    let count = format!("-n{limit}");
    let roots = match scope {
        Scope::Smart => smart_roots(repo)?,
        Scope::All => Vec::new(),
    };

    let mut args = vec!["log", order.flag(), "--decorate=full", "--ignore-missing"];
    if roots.is_empty() {
        args.extend_from_slice(&["--branches", "--tags", "--remotes"]);
    }
    if skip > 0 {
        args.push(&skipped);
    }
    args.push(&count);
    args.push(FORMAT);
    if roots.is_empty() {
        args.push("HEAD");
    } else {
        for root in &roots {
            args.push(root.as_str());
        }
    }
    args.push("--");

    parse(&run::run(&repo.root, &args)?)
}

fn is_hex_prefix(query: &str) -> bool {
    (4..=40).contains(&query.len()) && query.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Searches the entire repository across commit messages, authors, and commit hash prefixes.
pub fn search(repo: &Repo, query: &str, limit: usize) -> Result<Vec<Entry>> {
    let needle = query.trim();
    if limit == 0 || needle.is_empty() {
        return Ok(Vec::new());
    }

    let count = format!("-n{limit}");
    let grep_arg = format!("--grep={needle}");
    let author_arg = format!("--author={needle}");
    let run_query = |filter: &str| {
        parse(&run::run(
            &repo.root,
            &[
                "log",
                "--all",
                "--decorate=full",
                "--date-order",
                "-i",
                "-F",
                filter,
                &count,
                FORMAT,
            ],
        )?)
    };

    let mut combined = run_query(&grep_arg)?;
    for entry in run_query(&author_arg)? {
        if !combined.iter().any(|seen| seen.hash == entry.hash) {
            combined.push(entry);
        }
    }
    combined.sort_by_key(|entry| std::cmp::Reverse(entry.timestamp));

    let mut entries = Vec::with_capacity(combined.len().min(limit));
    if is_hex_prefix(needle)
        && let Ok(mut resolved) = resolve(repo, &[needle.to_owned()])
        && let Some(exact) = resolved.pop()
    {
        entries.push(exact);
    }
    for entry in combined {
        if entries.len() >= limit {
            break;
        }
        if !entries.iter().any(|seen| seen.hash == entry.hash) {
            entries.push(entry);
        }
    }
    entries.truncate(limit);
    Ok(entries)
}

fn checked_out_branch(repo: &Repo) -> Option<String> {
    let head = std::fs::read_to_string(repo.control_dir.join("HEAD")).ok()?;
    let target = head.trim().strip_prefix("ref: ")?;
    target.starts_with("refs/heads/").then(|| target.to_owned())
}

/// Resolves `revs` to deduplicated commit records in caller order.
pub fn resolve(repo: &Repo, revs: &[String]) -> Result<Vec<Entry>> {
    // Fast path for the startup `Worktree` / `Staged("HEAD")` / `Against("HEAD")` header query:
    // when `HEAD` points at a local branch, avoid `--decorate=full` (which walks every loose tag
    // file on disk) and attach `HEAD -> refs/heads/<branch>` directly!
    if revs.len() == 1
        && revs[0] == "HEAD"
        && let Some(branch_ref) = checked_out_branch(repo)
    {
        let args = [
            "log",
            "--no-walk=unsorted",
            "--no-decorate",
            "--ignore-missing",
            FORMAT_NO_DECORATE,
            &branch_ref,
            "--",
        ];
        let mut entries = parse(&run::run(&repo.root, &args)?)?;
        if let Some(entry) = entries.first_mut() {
            if checked_out_branch(repo).as_deref() == Some(branch_ref.as_str()) {
                entry.decorations.push(format!("HEAD -> {branch_ref}"));
                return Ok(entries);
            }
        } else {
            return Ok(entries);
        }
    }

    let mut oids: Vec<String> = Vec::new();
    for rev in revs {
        if let Ok(hash) = rev_parse::resolve(repo, rev)
            && !oids.iter().any(|seen| seen == hash.as_str())
        {
            oids.push(hash.as_str().to_owned());
        }
    }
    if oids.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec!["log", "--no-walk=unsorted", "--decorate=full", FORMAT];
    for oid in &oids {
        args.push(oid.as_str());
    }
    args.push("--");
    parse(&run::run(&repo.root, &args)?)
}

/// Fetches full metadata and commit message body for a resolved commit oid.
pub fn detail(repo: &Repo, oid: &str) -> Result<DetailEntry> {
    let args = [
        "show",
        "--no-walk",
        "-s",
        "--decorate=full",
        DETAIL_FORMAT,
        "--end-of-options",
        oid,
        "--",
    ];
    parse_detail(&run::run(&repo.root, &args)?)
}

/// Parses NUL-delimited `git show --no-walk` output into one [`DetailEntry`].
pub fn parse_detail(bytes: &[u8]) -> Result<DetailEntry> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::NotUtf8 {
        command: "git show".to_owned(),
    })?;
    let mut fields = text.split('\0');
    let full_hash = next_field(&mut fields, "commit full hash")?
        .trim_start_matches(['\n', '\r'])
        .to_owned();
    if full_hash.is_empty() {
        return Err(Error::Parse {
            what: "missing commit full hash".to_owned(),
        });
    }
    let hash = next_field(&mut fields, "commit hash")?.to_owned();
    let parents = next_field(&mut fields, "commit parents")?
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .map(str::to_owned)
        .collect();
    let decorations = next_field(&mut fields, "commit decorations")?
        .split(", ")
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect();
    let author = next_field(&mut fields, "commit author")?.to_owned();
    let author_email = next_field(&mut fields, "commit author email")?.to_owned();
    let date = next_field(&mut fields, "commit date")?.to_owned();
    let timestamp = next_field(&mut fields, "commit timestamp")?
        .parse::<i64>()
        .unwrap_or(0);
    let subject = next_field(&mut fields, "commit subject")?.to_owned();
    let body = next_field(&mut fields, "commit body")?
        .trim_end_matches(['\r', '\n'])
        .to_owned();

    Ok(DetailEntry {
        full_hash,
        entry: Entry {
            hash,
            parents,
            decorations,
            subject,
            author,
            date,
            timestamp,
        },
        author_email,
        body,
    })
}

/// Parses NUL-delimited `git log` output into raw entries.
pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::NotUtf8 {
        command: "git log".to_owned(),
    })?;
    if text.is_empty() {
        return Ok(Vec::new());
    }

    let mut fields = text.split('\0');
    let mut entries = Vec::new();
    while let Some(hash) = fields.next() {
        // Git writes a trailing newline after each record's final NUL.
        let hash = hash.trim_start_matches(['\n', '\r']);
        if hash.is_empty() {
            continue;
        }
        let parents = next_field(&mut fields, "commit parents")?
            .split_whitespace()
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        let decorations = next_field(&mut fields, "commit decorations")?
            .split(", ")
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .map(str::to_owned)
            .collect();
        let subject = next_field(&mut fields, "commit subject")?.to_owned();
        let author = next_field(&mut fields, "commit author")?.to_owned();
        let date = next_field(&mut fields, "commit date")?.to_owned();
        let timestamp = next_field(&mut fields, "commit timestamp")?
            .parse::<i64>()
            .unwrap_or(0);

        entries.push(Entry {
            hash: hash.to_owned(),
            parents,
            decorations,
            subject,
            author,
            date,
            timestamp,
        });
    }
    Ok(entries)
}

fn next_field<'a>(fields: &mut std::str::Split<'a, char>, what: &str) -> Result<&'a str> {
    fields.next().ok_or_else(|| Error::Parse {
        what: format!("missing {what}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(fields: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for field in fields {
            out.extend_from_slice(field.as_bytes());
            out.push(0);
        }
        out.push(b'\n');
        out
    }

    #[test]
    fn nul_delimited_records_keep_special_characters_and_merge_parents() {
        let mut bytes = record(&[
            "63e1cbe",
            "09d43b9 8339837",
            "HEAD -> refs/heads/main, refs/remotes/origin/main",
            "fix: pipe | comma , quote \" and 'apostrophe'",
            "Author, Jr. <x>",
            "2026-09-09",
            "1789000000",
        ]);
        bytes.extend_from_slice(&record(&[
            "09d43b9",
            "",
            "tag: refs/tags/v0.1.0",
            "initial",
            "Bot",
            "2026-09-01",
            "1788000000",
        ]));

        let entries = parse(&bytes).expect("parses");
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].hash, "63e1cbe");
        assert_eq!(entries[0].parents, vec!["09d43b9", "8339837"]);
        assert_eq!(
            entries[0].decorations,
            vec!["HEAD -> refs/heads/main", "refs/remotes/origin/main"]
        );
        assert_eq!(
            entries[0].subject,
            "fix: pipe | comma , quote \" and 'apostrophe'"
        );
        assert_eq!(entries[0].author, "Author, Jr. <x>");
        assert_eq!(entries[0].date, "2026-09-09");
        assert!(entries[1].parents.is_empty());
    }

    #[test]
    fn empty_log_output_returns_no_entries() {
        assert!(parse(b"").expect("parses").is_empty());
    }

    #[test]
    fn truncated_record_is_reported_as_parse_error() {
        assert!(parse(b"63e1cbe\0only-parents\0").is_err());
        assert!(parse(b"63e1cbe\0p\0\0subj\0author").is_err());
    }
}
