//! Parses `git status --porcelain=v2 -z`.
//!
//! Records are NUL-terminated; rename and copy records consume a second path.
//! Record kinds are `1`, `2`, `u`, `?`, and `!`.

use crate::error::{Error, Result};

/// One of git's single-letter status codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Unmodified,
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    /// Changed between a regular file, a symlink and a submodule.
    TypeChanged,
    Unmerged,
    Untracked,
    Ignored,
}

impl Code {
    pub fn parse(code: char) -> Option<Self> {
        Some(match code {
            '.' => Code::Unmodified,
            'M' => Code::Modified,
            'A' => Code::Added,
            'D' => Code::Deleted,
            'R' => Code::Renamed,
            'C' => Code::Copied,
            'T' => Code::TypeChanged,
            'U' => Code::Unmerged,
            '?' => Code::Untracked,
            '!' => Code::Ignored,
            _ => return None,
        })
    }

    /// Git's letter for this code, used by parser tests.
    #[cfg(test)]
    pub fn letter(self) -> char {
        match self {
            Code::Unmodified => '.',
            Code::Modified => 'M',
            Code::Added => 'A',
            Code::Deleted => 'D',
            Code::Renamed => 'R',
            Code::Copied => 'C',
            Code::TypeChanged => 'T',
            Code::Unmerged => 'U',
            Code::Untracked => '?',
            Code::Ignored => '!',
        }
    }
}

/// Git's index and worktree status codes for one path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Xy {
    pub index: Code,
    pub worktree: Code,
}

/// One record of `git status --porcelain=v2`.
///
/// Paths are plain strings, as git spelled them: parsing has no repository
/// root to resolve them against. The repository layer turns them into
/// `file_types::RepoPath` values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub xy: Xy,
    pub path: String,
    /// Where a renamed or copied file came from.
    pub original: Option<String>,
    /// Rename or copy similarity, 0–100.
    pub score: Option<u8>,
}

/// Which untracked files git should report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Untracked {
    /// Every untracked file, recursing into untracked directories.
    #[default]
    All,
}

impl Untracked {
    pub(crate) fn flag(self) -> &'static str {
        match self {
            Untracked::All => "--untracked-files=all",
        }
    }
}

/// Parses `git status --porcelain=v2 -z` output.
pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let mut fields = Fields::new(bytes);
    let mut out = Vec::new();

    while let Some(record) = fields.next_field()? {
        if record.is_empty() {
            continue;
        }
        let (kind, rest) = record.split_once(' ').unwrap_or((record, ""));
        let entry = match kind {
            "1" => ordinary(rest)?,
            // Only this kind reads a second field.
            "2" => rename(rest, fields.next_field()?)?,
            "u" => unmerged(rest)?,
            "?" => simple(rest, Code::Untracked),
            "!" => simple(rest, Code::Ignored),
            // `#` headers appear with --branch, which we do not pass.
            "#" => continue,
            other => {
                return Err(Error::Parse {
                    what: format!("unknown status record type {other:?}"),
                });
            }
        };
        out.push(entry);
    }
    Ok(out)
}

/// Ordinary records have eight fields; the path is the final field.
fn ordinary(rest: &str) -> Result<Entry> {
    let mut parts = rest.splitn(8, ' ');
    let xy = codes(parts.next())?;
    // Callers fetch content by path; modes and hashes are not needed here.
    let path = parts
        .nth(6)
        .ok_or_else(|| missing("ordinary record path"))?;
    Ok(Entry {
        xy,
        path: path.to_owned(),
        original: None,
        score: None,
    })
}

/// `XY sub mH mI mW hH hI Xscore path` — nine fields, plus the original path as
/// the next NUL-terminated field.
fn rename(rest: &str, original: Option<&str>) -> Result<Entry> {
    let mut parts = rest.splitn(9, ' ');
    let xy = codes(parts.next())?;
    let score = parts.nth(6).ok_or_else(|| missing("rename score"))?;
    let path = parts.next().ok_or_else(|| missing("rename record path"))?;
    let original = original.ok_or_else(|| missing("rename original path"))?;

    Ok(Entry {
        xy,
        path: path.to_owned(),
        original: Some(original.to_owned()),
        // "R100" or "C75": a letter then a percentage.
        score: score.get(1..).and_then(|n| n.parse().ok()),
    })
}

/// Unmerged records have ten fields: three stages, modes, and hashes.
fn unmerged(rest: &str) -> Result<Entry> {
    let mut parts = rest.splitn(10, ' ');
    let xy = codes(parts.next())?;
    let path = parts
        .nth(8)
        .ok_or_else(|| missing("unmerged record path"))?;
    Ok(Entry {
        xy,
        path: path.to_owned(),
        original: None,
        score: None,
    })
}

fn simple(path: &str, code: Code) -> Entry {
    Entry {
        xy: Xy {
            // Untracked and ignored files have no index state.
            index: Code::Unmodified,
            worktree: code,
        },
        path: path.to_owned(),
        original: None,
        score: None,
    }
}

fn codes(field: Option<&str>) -> Result<Xy> {
    let field = field.ok_or_else(|| missing("status codes"))?;
    let mut chars = field.chars();
    let index = chars.next().and_then(Code::parse);
    let worktree = chars.next().and_then(Code::parse);
    match (index, worktree) {
        (Some(index), Some(worktree)) => Ok(Xy { index, worktree }),
        _ => Err(Error::Parse {
            what: format!("status codes {field:?}"),
        }),
    }
}

fn missing(what: &str) -> Error {
    Error::Parse {
        what: format!("missing {what}"),
    }
}

/// Walks NUL-terminated fields, so a record needing a second one can ask.
struct Fields<'a> {
    rest: &'a [u8],
}

impl<'a> Fields<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { rest: bytes }
    }

    fn next_field(&mut self) -> Result<Option<&'a str>> {
        if self.rest.is_empty() {
            return Ok(None);
        }
        let (field, rest) = match self.rest.iter().position(|b| *b == 0) {
            Some(i) => (&self.rest[..i], &self.rest[i + 1..]),
            // Git terminates every field; a truncated read should not panic.
            None => (self.rest, &self.rest[self.rest.len()..]),
        };
        self.rest = rest;
        // Paths must be UTF-8 for display and later Git commands.
        std::str::from_utf8(field)
            .map(Some)
            .map_err(|_| Error::NotUtf8 {
                command: "git status".to_owned(),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream(fields: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for field in fields {
            out.extend_from_slice(field.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn parses_ordinary_rename_copy_unmerged_and_untracked_records() {
        let bytes = stream(&[
            "# branch.head main",
            "1 MM N... 100644 100644 100644 9c59e24 e019be0 staged-then-edited.txt",
            "2 R. N... 100644 100644 100644 148c84a 148c84a R100 renamed-to.txt",
            "renamed-from.txt",
            "2 C. N... 100644 100644 100644 148c84a 148c84a C75 copy.txt",
            "source.txt",
            "u UU N... 100644 100644 100644 100644 df967b9 b19a1e9 950b81b conflict.txt",
            "? line\nbreak.txt",
        ]);
        let entries = parse(&bytes).expect("parses");
        assert_eq!(entries.len(), 5);
        assert_eq!(
            (
                entries[0].xy.index.letter(),
                entries[0].xy.worktree.letter()
            ),
            ('M', 'M')
        );
        assert_eq!(entries[1].original.as_deref(), Some("renamed-from.txt"));
        assert_eq!(
            (entries[2].xy.index, entries[2].score),
            (Code::Copied, Some(75))
        );
        assert_eq!(entries[3].xy.index, Code::Unmerged);
        assert_eq!(entries[4].path.as_str(), "line\nbreak.txt");
    }

    #[test]
    fn empty_stream_is_clean_and_unknown_record_prefix_errors() {
        assert!(parse(b"").expect("parses").is_empty());
        assert!(parse(&stream(&["x unexpected"])).is_err());
    }
}
