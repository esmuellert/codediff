//! Lists branches, remote-tracking refs, and tags via `git for-each-ref`.

use crate::Repo;
use crate::error::{Error, Result};
use crate::git::run;

/// One repository reference resolved to its target commit metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub current: bool,
    pub refname: String,
    pub hash: String,
    pub subject: String,
    pub author: String,
    pub date: String,
    pub timestamp: i64,
}

const FORMAT: &str = "--format=%(HEAD)%00%(refname)%00%(symref)%00%(objecttype)%00%(objectname:short)%00%(*objecttype)%00%(*objectname:short)%00%(contents:subject)%00%(*contents:subject)%00%(authorname)%00%(*authorname)%00%(committerdate:short)%00%(*committerdate:short)%00%(committerdate:unix)%00%(*committerdate:unix)%00";

/// Lists non-symbolic refs under `refs/heads`, `refs/remotes`, and `refs/tags`
/// sorted newest-first by peeled committer timestamp.
pub fn list(repo: &Repo) -> Result<Vec<Entry>> {
    let args = [
        "for-each-ref",
        "--sort=-committerdate",
        FORMAT,
        "refs/heads",
        "refs/remotes",
        "refs/tags",
    ];
    let mut entries = parse(&run::run(&repo.root, &args)?)?;
    entries.sort_by_key(|a| std::cmp::Reverse(a.timestamp));
    Ok(entries)
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Entry>> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::NotUtf8 {
        command: "git for-each-ref".to_owned(),
    })?;
    if text.is_empty() {
        return Ok(Vec::new());
    }

    let mut fields = text.split('\0');
    let mut entries = Vec::new();
    while let Some(head_flag) = fields.next() {
        let head_flag = head_flag.trim_start_matches(['\n', '\r']);
        if head_flag.is_empty() {
            continue;
        }
        let refname = next_field(&mut fields, "refname")?;
        let symref = next_field(&mut fields, "symref")?;
        let object_type = next_field(&mut fields, "objecttype")?;
        let object_hash = next_field(&mut fields, "objectname")?;
        let peeled_type = next_field(&mut fields, "*objecttype")?;
        let peeled_hash = next_field(&mut fields, "*objectname")?;
        let subject = next_field(&mut fields, "contents:subject")?;
        let peeled_subject = next_field(&mut fields, "*contents:subject")?;
        let author = next_field(&mut fields, "authorname")?;
        let peeled_author = next_field(&mut fields, "*authorname")?;
        let date = next_field(&mut fields, "committerdate:short")?;
        let peeled_date = next_field(&mut fields, "*committerdate:short")?;
        let unix = next_field(&mut fields, "committerdate:unix")?;
        let peeled_unix = next_field(&mut fields, "*committerdate:unix")?;

        if !symref.is_empty() || refname.ends_with("/HEAD") {
            continue;
        }

        let (hash, commit_subject, commit_author, commit_date, commit_unix) =
            if object_type == "commit" {
                (object_hash, subject, author, date, unix)
            } else if peeled_type == "commit" {
                (
                    peeled_hash,
                    peeled_subject,
                    peeled_author,
                    peeled_date,
                    peeled_unix,
                )
            } else {
                continue;
            };

        if hash.is_empty() {
            continue;
        }

        entries.push(Entry {
            current: head_flag == "*",
            refname: refname.to_owned(),
            hash: hash.to_owned(),
            subject: commit_subject.to_owned(),
            author: commit_author.to_owned(),
            date: commit_date.to_owned(),
            timestamp: commit_unix.parse::<i64>().unwrap_or(0),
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
    fn parses_branches_peels_annotated_tags_and_skips_symrefs_and_blobs() {
        let mut bytes = record(&[
            "*",
            "refs/heads/main",
            "",
            "commit",
            "fb0d76c",
            "",
            "",
            "head subject",
            "",
            "Alice",
            "",
            "2026-09-10",
            "",
            "1789000000",
            "",
        ]);
        bytes.extend_from_slice(&record(&[
            " ",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
            "commit",
            "fb0d76c",
            "",
            "",
            "head subject",
            "",
            "Alice",
            "",
            "2026-09-10",
            "",
            "1789000000",
            "",
        ]));
        bytes.extend_from_slice(&record(&[
            " ",
            "refs/tags/v1.0.0",
            "",
            "tag",
            "aaaaaaa",
            "commit",
            "09d43b9",
            "tag annotation",
            "tagged commit subject",
            "",
            "Bob",
            "",
            "2026-09-01",
            "",
            "1788000000",
        ]));
        bytes.extend_from_slice(&record(&[
            " ",
            "refs/tags/blob-tag",
            "",
            "blob",
            "63499e4",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
            "",
        ]));

        let parsed = parse(&bytes).expect("parses");
        assert_eq!(parsed.len(), 2);
        assert!(parsed[0].current);
        assert_eq!(parsed[0].refname, "refs/heads/main");
        assert_eq!(parsed[0].hash, "fb0d76c");
        assert_eq!(parsed[0].subject, "head subject");

        assert!(!parsed[1].current);
        assert_eq!(parsed[1].refname, "refs/tags/v1.0.0");
        assert_eq!(parsed[1].hash, "09d43b9");
        assert_eq!(parsed[1].subject, "tagged commit subject");
        assert_eq!(parsed[1].author, "Bob");
        assert_eq!(parsed[1].date, "2026-09-01");
    }
}
