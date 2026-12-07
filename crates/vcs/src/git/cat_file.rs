//! Reads stored Git objects through `git cat-file --batch`.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::error::{Error, Result};
use crate::git::log;
use crate::git::run;
use crate::repo::Repo;
use file_types::RepoPath;

/// Outcome of looking up a revision as a commit via `cat-file --batch`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitLookup {
    Found(Box<log::DetailEntry>),
    Ambiguous,
    Missing,
}

#[derive(Debug)]
enum BatchObject {
    Found {
        oid: String,
        obj_type: String,
        bytes: Vec<u8>,
    },
    Ambiguous,
    Missing,
}

/// A `git cat-file --batch` process, kept open.
#[derive(Debug)]
pub struct Batch {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Batch {
    pub fn open(repo: &Repo) -> Result<Self> {
        let mut child = Command::new("git")
            .arg("--no-optional-locks")
            .args(["cat-file", "--batch"])
            .current_dir(&repo.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|source| Error::Spawn {
                command: "git cat-file --batch".to_owned(),
                source,
            })?;

        let stdin = child.stdin.take().expect("stdin was piped");
        let stdout = BufReader::new(child.stdout.take().expect("stdout was piped"));
        Ok(Self {
            child,
            stdin,
            stdout,
        })
    }

    fn read_spec(&mut self, spec: &str) -> Result<BatchObject> {
        if spec.is_empty() || spec.contains(['\n', '\r', '\0']) {
            return Ok(BatchObject::Missing);
        }

        writeln!(self.stdin, "{spec}").map_err(Self::broken)?;
        self.stdin.flush().map_err(Self::broken)?;

        let mut header = String::new();
        if self.stdout.read_line(&mut header).map_err(Self::broken)? == 0 {
            return Err(Self::broken(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            )));
        }
        let header = header.trim_end_matches(['\r', '\n']);

        if header.ends_with(" ambiguous") {
            return Ok(BatchObject::Ambiguous);
        }
        if header.ends_with(" missing") {
            return Ok(BatchObject::Missing);
        }

        // "<oid> <type> <size>"
        let mut parts = header.split(' ');
        let oid = parts.next().ok_or_else(|| Error::Parse {
            what: format!("cat-file header {header:?}"),
        })?;
        let obj_type = parts.next().ok_or_else(|| Error::Parse {
            what: format!("cat-file header {header:?}"),
        })?;
        let size: usize = parts
            .next()
            .and_then(|n| n.parse().ok())
            .filter(|_| parts.next().is_none())
            .ok_or_else(|| Error::Parse {
                what: format!("cat-file header {header:?}"),
            })?;

        let mut content = vec![0u8; size];
        std::io::Read::read_exact(&mut self.stdout, &mut content).map_err(Self::broken)?;
        // Consume the newline after the object.
        let mut newline = [0u8; 1];
        std::io::Read::read_exact(&mut self.stdout, &mut newline).map_err(Self::broken)?;

        Ok(BatchObject::Found {
            oid: oid.to_owned(),
            obj_type: obj_type.to_owned(),
            bytes: content,
        })
    }

    /// Reads `path` at `rev`. Returns `Ok(None)` if the object doesn't exist
    /// (file added or deleted relative to that revision).
    pub fn read(&mut self, rev: &str, path: &RepoPath) -> Result<Option<Vec<u8>>> {
        // `cat-file` expects a repository-relative `rev:path`.
        match self.read_spec(&format!("{rev}:{path}"))? {
            BatchObject::Found { bytes, .. } => Ok(Some(bytes)),
            BatchObject::Ambiguous | BatchObject::Missing => Ok(None),
        }
    }

    /// Resolves `rev` to a commit object, reporting ambiguity for short hex prefixes.
    pub fn read_commit(&mut self, rev: &str, abbrev_len: usize) -> Result<CommitLookup> {
        if rev.is_empty()
            || rev
                .bytes()
                .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
        {
            return Ok(CommitLookup::Missing);
        }
        match self.read_spec(&format!("{rev}^{{commit}}"))? {
            BatchObject::Found {
                oid,
                obj_type,
                bytes,
            } => Ok(if obj_type == "commit" {
                parse_commit_object(&oid, &bytes, abbrev_len)
                    .map_or(CommitLookup::Missing, |d| CommitLookup::Found(Box::new(d)))
            } else {
                CommitLookup::Missing
            }),
            BatchObject::Ambiguous => Ok(CommitLookup::Ambiguous),
            BatchObject::Missing => {
                // `cat-file --batch` reports `<hex>^{commit} missing` when `<hex>` itself is
                // ambiguous across commits, so re-probe bare hex prefixes to detect ambiguity.
                if (4..=40).contains(&rev.len()) && rev.bytes().all(|b| b.is_ascii_hexdigit()) {
                    match self.read_spec(rev)? {
                        BatchObject::Ambiguous => Ok(CommitLookup::Ambiguous),
                        BatchObject::Found {
                            oid,
                            obj_type,
                            bytes,
                        } if obj_type == "commit" => {
                            Ok(parse_commit_object(&oid, &bytes, abbrev_len)
                                .map_or(CommitLookup::Missing, |d| {
                                    CommitLookup::Found(Box::new(d))
                                }))
                        }
                        BatchObject::Found { .. } | BatchObject::Missing => {
                            Ok(CommitLookup::Missing)
                        }
                    }
                } else {
                    Ok(CommitLookup::Missing)
                }
            }
        }
    }

    fn broken(source: std::io::Error) -> Error {
        Error::Spawn {
            command: "git cat-file --batch".to_owned(),
            source,
        }
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // Stop and reap the child process.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn parse_commit_object(oid: &str, bytes: &[u8], abbrev_len: usize) -> Option<log::DetailEntry> {
    let text = String::from_utf8_lossy(bytes);
    let (headers, message) = text.split_once("\n\n").unwrap_or((&text, ""));

    let mut parents = Vec::new();
    let mut author_name = String::new();
    let mut author_email = String::new();
    let mut committer_name = String::new();
    let mut committer_ts = 0i64;
    let mut committer_date = String::new();

    for line in headers.lines() {
        if let Some(parent) = line.strip_prefix("parent ") {
            let short = &parent[..parent.len().min(abbrev_len)];
            if !short.is_empty() {
                parents.push(short.to_owned());
            }
        } else if let Some(rest) = line.strip_prefix("author ") {
            (author_name, author_email) = parse_person(rest);
        } else if let Some(rest) = line.strip_prefix("committer ") {
            (committer_name, _) = parse_person(rest);
            (committer_ts, committer_date) = parse_committer_time(rest);
        }
    }

    let author = if !author_name.is_empty() {
        author_name
    } else {
        committer_name
    };
    let (subject_raw, body_raw) = message.split_once("\n\n").unwrap_or((message, ""));
    let subject = subject_raw
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_owned();
    let body = body_raw.trim_end_matches(['\r', '\n']).to_owned();

    let hash = oid[..oid.len().min(abbrev_len)].to_owned();
    Some(log::DetailEntry {
        full_hash: oid.to_owned(),
        entry: log::Entry {
            hash,
            parents,
            decorations: Vec::new(),
            subject,
            author,
            date: committer_date,
            timestamp: committer_ts,
        },
        author_email,
        body,
    })
}

fn parse_person(line: &str) -> (String, String) {
    match line.find(" <") {
        Some(idx) => {
            let name = line[..idx].to_owned();
            let after = &line[idx + 2..];
            let email = match after.find('>') {
                Some(end) => after[..end].to_owned(),
                None => String::new(),
            };
            (name, email)
        }
        None => (line.to_owned(), String::new()),
    }
}

fn parse_committer_time(line: &str) -> (i64, String) {
    let mut parts = line.rsplitn(3, ' ');
    let tz = parts.next().unwrap_or("+0000");
    let ts_str = parts.next().unwrap_or("0");
    let ts = ts_str.parse::<i64>().unwrap_or(0);
    let offset = parse_tz_offset(tz);
    let date = format_date_ymd(ts.saturating_add(offset));
    (ts, date)
}

fn parse_tz_offset(tz: &str) -> i64 {
    let bytes = tz.as_bytes();
    if bytes.len() != 5 || (bytes[0] != b'+' && bytes[0] != b'-') {
        return 0;
    }
    let hours: i64 = tz[1..3].parse().unwrap_or(0);
    let mins: i64 = tz[3..5].parse().unwrap_or(0);
    let total = hours * 3600 + mins * 60;
    if bytes[0] == b'-' { -total } else { total }
}

fn format_date_ymd(local_unix: i64) -> String {
    let days = local_unix.div_euclid(86_400);
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

/// Reads a blob through checkout filters.
///
/// This uses an unbatched command because filtered batch sizes break framing.
pub fn read_filtered(repo: &Repo, rev: &str, path: &RepoPath) -> Result<Option<Vec<u8>>> {
    let spec = format!("{rev}:{path}");
    match run::run(&repo.root, &["cat-file", "--filters", &spec]) {
        Ok(bytes) => Ok(Some(bytes)),
        // Preserve corruption and filter errors.
        Err(Error::Git { stderr, .. }) if is_missing(&stderr) => Ok(None),
        Err(other) => Err(other),
    }
}

/// Whether Git's error text indicates a missing object.
fn is_missing(stderr: &str) -> bool {
    stderr.contains("does not exist")
        || stderr.contains("Not a valid object name")
        || stderr.contains("unknown revision")
        || stderr.ends_with("missing")
        || stderr.contains("exists on disk, but not in")
}
