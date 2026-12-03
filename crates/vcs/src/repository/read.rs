//! Reading one file: its content on one side, or raw bytes at a revision.

use file_types::{DiffVersion, File, FileContent, RepoPath};

use crate::error::Error;
use crate::git;

use super::{Repository, Source};

impl Repository {
    /// Reads one side of a file, including the old path of a rename.
    pub fn get_file_content(
        &mut self,
        file: &File,
        version: DiffVersion,
    ) -> crate::Result<FileContent> {
        let Source::Git { blobs, .. } = &mut self.source else {
            return Err(Error::Fake(format!("cannot read {}", file.path())));
        };
        tracing::info!(path = %file.path(), ?version, "reading file");
        if blobs.is_none() {
            *blobs = Some(crate::git::cat_file::Batch::open(&self.repo)?);
        }
        git::read(
            &self.repo,
            blobs.as_mut().expect("just opened"),
            file,
            version,
        )
    }

    /// Reads raw bytes at a revision for verification.
    ///
    /// Returns `None` when the path is absent.
    pub fn get_raw_content(
        &mut self,
        rev: &str,
        path: &RepoPath,
    ) -> crate::Result<Option<Vec<u8>>> {
        let Source::Git { blobs, .. } = &mut self.source else {
            return Ok(None);
        };
        if blobs.is_none() {
            *blobs = Some(crate::git::cat_file::Batch::open(&self.repo)?);
        }
        blobs.as_mut().expect("just opened").read(rev, path)
    }
}
