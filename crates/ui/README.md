# ui

The application UI for `codediff`. It owns the terminal-facing component tree, navigation, themes, and bridges to background services.

## Shape

`loom::Tree` mounts `components::App`. The root provides `ui::Context`, which contains the repository, selected file, typed user preferences, parsed key bindings, theme, and stable service handles.

```text
App
├─ RevisionHeader
├─ Split (review)
│  ├─ Explorer
│  └─ DiffViewer
│        ├─ DiffHeader
│        ├─ SideBySide
│        ├─ Inline
│        └─ SingleFile
└─ RevisionBrowser (when picking)
   ├─ CommitInspector
   └─ RevisionPicker
```

`Explorer` owns its loaded file list, selection, folds, and tree/list mode. `DiffViewer` requests the selected file's diff from `DiffService` (or opens a selected directory's files one card at a time), streams syntax chunks from `SyntaxService::use_spans` via `loom::observable`, chooses the layout, and keeps the active diff's screen state. `Gutter`, `CodeText`, and `Filler` receive the values they paint as props.

## Services and background work

- `WorkPool` runs normal interactive requests ahead of background prefetching across four worker threads, with zero UI callbacks.
- `VcsService` lists changed files, lists commits, and stages or unstages paths on the shared `WorkPool`, preserving synchronous Frame-0 cache reads for prefetched commits and refs.
- `CommitSearchService` runs preemptive, cancellable, streaming repository-wide commit searches on a single [`WorkPool`] slot so rapid typing cancels superseded `git log` processes without starving other workers.
- `DiffService` reads file contents and computes aligned diffs on the shared `WorkPool`, delivering into `loom::Resolver`.
- `SyntaxService` highlights diffed files in chunks on the shared `WorkPool` into `loom::Observer<(DiffVersion, Vec<Vec<Span>>)>`.
- Each service (`vcs`, `commit_search`, `diff`, `syntax`, `watcher`) splits its `Send + Sync` worker-thread backend (`mod.rs`) from its single-threaded Loom UI hooks (`hooks.rs`), sharing a bounded `lru.rs` cache across services.
- `WatcherService` multicasts `watcher::Refresh` values directly from the filesystem watcher thread into subscribed `loom::Observer<Refresh>` handles.

The UI thread never runs Git or computes a diff while painting. Background threads deliver directly into `loom` promises and observables, waking `loom::run` natively and marking only the target component's scope dirty. Selecting another file or directory invalidates the previous effect's liveness flag so worker threads skip superseded work immediately.

## Navigation

Explorer uses configurable bindings (by default `j`/`k`, the arrow keys, `Enter`, `i`, `Space`, and the right arrow), mouse clicks, and vertical wheel events. Diff views use configurable bindings (by default `j`/`k`, `h`/`l`, `0`, `$`, and the left arrow), mouse focus, and vertical or horizontal wheel events. `q` exits the application by default.

The main two-sided view starts side by side. When a diff view has focus, `t` switches between `SideBySide` and `Inline` and `w` toggles line wrapping (both are also available from the `View ▾` menu in `DiffHeader`). `DiffViewer` keeps one history entry per file: the entry stores the first `ViewLine` on screen and the first horizontal cell. Each layout resolves the same `ViewLine` in its own terminal-line sequence, so switching layouts preserves the visible screen position. `SingleFile` and `Explorer` do not respond to `t`.

Added, deleted, and untracked files are shown with `SingleFile`; they are not compared against an invented empty side. `SingleFile` keeps its own simple numeric position and does not use diff history.

## Rendering rules

`components::cells` paints terminal cells from line-indexed text. Diff backgrounds are applied first; syntax supplies foregrounds and text modifiers. Tabs, wide graphemes, clipped clusters, control characters, and bidi controls are handled before the text reaches the terminal.

Themes are compiled into the UI. When `ui.theme` is `auto`, `Theme::from_terminal` queries the terminal for its background colour and 24-bit colour support before starting the input loop, falling back to `Theme::from_environment`; a config file can select a built-in theme explicitly.

## Gallery and tests

The production component gallery is available through the binary:

```sh
codediff debug ui --list
codediff debug ui explorer/tree --snapshot --width 100 --height 24
```

The gallery includes deterministic stories for the production components and their edge cases. `loom::testing::Harness` renders components into a ratatui buffer, while codediff tests also exercise real PTYs for terminal takeover and restoration.
