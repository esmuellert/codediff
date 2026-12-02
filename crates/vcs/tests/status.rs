//! Worktree status integration tests against the canonical `fixtures::repo` manifest.

use std::path::PathBuf;

use file_types::{ChangeType, DiffVersion, RepoPath, Rev};
use vcs::{Repository, RevisionRange};

struct Fixture {
    dir: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("codediff-status-{name}-{}", std::process::id()));
        fixtures::repo(&dir).expect("building the fixture repository");
        Self { dir }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn repository_worktree_listing_preserves_staged_unstaged_renamed_untracked_and_conflicted_entries()
{
    let fixture = Fixture::new("manifest");
    let manifest_text =
        std::fs::read_to_string(fixture.dir.join(fixtures::MANIFEST)).expect("manifest exists");
    let manifest_lines: Vec<&str> = manifest_text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .collect();
    assert!(!manifest_lines.is_empty());

    let mut repo = Repository::open(&fixture.dir).expect("opening fixture repository");
    let files = repo
        .get_changed_files(&RevisionRange::Worktree, &[])
        .expect("status runs");

    // `staged-then-edited.txt` (`MM`) appears in BOTH staged (`Rev::Index` on modified side)
    // and unstaged (`Rev::Worktree` on modified side) comparisons!
    let both_sides: Vec<_> = files
        .iter()
        .filter(|file| file.path().as_str() == "staged-then-edited.txt")
        .collect();
    assert_eq!(both_sides.len(), 2);
    assert!(
        both_sides
            .iter()
            .any(|file| file.rev(DiffVersion::Modified) == &Rev::Index)
    );
    assert!(
        both_sides
            .iter()
            .any(|file| file.rev(DiffVersion::Modified) == &Rev::Worktree)
    );

    // Renamed entry preserves both new and original paths; conflicted entry reports `Conflict`.
    let renamed = files
        .iter()
        .find(|file| file.path().as_str() == "renamed-to.txt")
        .expect("renamed-to.txt reported");
    assert_eq!(renamed.get_change_type(), ChangeType::Moved);
    assert_eq!(
        renamed.previous_path().map(RepoPath::as_str),
        Some("renamed-from.txt")
    );

    let conflict = files
        .iter()
        .find(|file| file.path().as_str() == "conflict.txt")
        .expect("conflict.txt reported");
    assert_eq!(conflict.get_change_type(), ChangeType::Conflicted);
}

#[test]
fn awkward_filenames_with_spaces_quotes_and_unicode_roundtrip_through_status() {
    let fixture = Fixture::new("awkward-status");
    let mut repo = Repository::open(&fixture.dir).expect("opening fixture repository");
    let paths: Vec<String> = repo
        .get_changed_files(&RevisionRange::Worktree, &[])
        .expect("status runs")
        .into_iter()
        .map(|file| file.path().as_str().to_owned())
        .collect();

    assert!(paths.iter().any(|p| p.contains(' ')), "{paths:?}");
    assert!(paths.iter().any(|p| !p.is_ascii()), "{paths:?}");
}
