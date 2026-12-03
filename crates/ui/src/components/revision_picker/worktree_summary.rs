//! Lazily loads the worktree changed-file summary when `RevisionPicker` needs it.

use std::collections::HashSet;
use std::rc::Rc;

use loom::{Scope, use_memo};

use crate::RevisionRange;
use crate::components::vcs_resource::use_vcs_resource;
use crate::services::{VcsService, WatcherService};

fn format_worktree_summary(count: usize) -> String {
    match count {
        0 => "clean".to_owned(),
        1 => "changed · 1 file".to_owned(),
        n => format!("changed · {n} files"),
    }
}

pub(super) fn use_worktree_summary(
    scope: &mut Scope,
    enabled: bool,
    vcs: Option<&Rc<VcsService>>,
    watcher: Option<&Rc<WatcherService>>,
) -> Option<Rc<str>> {
    let (files, _) = use_vcs_resource(
        scope,
        enabled,
        vcs,
        watcher,
        true,
        |_, _| None,
        |vcs, &on, resolver| {
            if on {
                vcs.list_files(RevisionRange::Worktree, resolver);
            }
        },
    );
    let summary = use_memo(scope, files.clone(), move || {
        let listed = files.as_ref()?;
        let unique: HashSet<&str> = listed.iter().map(|file| file.path().as_str()).collect();
        Some(Rc::<str>::from(format_worktree_summary(unique.len())))
    });
    enabled.then(|| summary.as_ref().clone()).flatten()
}
