//! Loads the selected file or directory and chooses its view.

mod card;
mod cards;
mod code_text;
mod compact;
mod container;
mod filler;
mod fold;
mod gutter;
mod header;
mod inline;
mod navigation;
mod side_by_side;
mod single_file;
mod terminal_lines;
mod welcome;

pub use card::{DiffCard, DiffCardProps};
pub use cards::{DiffCards, DiffCardsProps};
pub use code_text::{CodeText, CodeTextProps};
pub use container::{DiffViewerContainer, DiffViewerContainerProps};
pub use filler::{Filler, FillerProps};
pub use gutter::{Gutter, GutterProps};
pub use header::{DiffHeader, DiffHeaderProps, DiffViewMenu, DiffViewMenuProps};
pub use navigation::use_diff_viewer_navigation;
pub use terminal_lines::{TerminalLine, terminal_line_pairs};

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use diff::DiffContent;
use file_types::{DiffVersion, File, Rev, ViewerMode};
use loom::{
    Bubble, Column, ColumnProps, Layout, Listeners, Node, Ref, Scope, SetState, Stack, StackProps,
    Text, TextProps, component, observable, promise, rsx, use_context, use_effect, use_ref,
    use_state,
};
use syntax::Span;

use super::context::{Context, Ui, directory_key};
use crate::keybindings::Action;
use crate::services::SyntaxService;

pub(crate) type SideSpans = Rc<[Rc<Vec<Vec<Span>>>; 2]>;

pub fn empty_spans() -> SideSpans {
    Rc::new([Rc::new(Vec::new()), Rc::new(Vec::new())])
}

/// Streams syntax chunks for `content` via [`SyntaxService::highlight`].
pub fn use_syntax_colours(
    scope: &mut Scope,
    syntax: Option<&Rc<SyntaxService>>,
    content: Option<&Arc<DiffContent>>,
) -> SideSpans {
    let content_key = content.map(|c| Arc::as_ptr(c) as usize);
    let (state, set_state) = use_state(scope, || (None::<usize>, empty_spans()));

    let syntax_for_effect = syntax.map(Rc::clone);
    let content_for_effect = content.map(Arc::clone);
    use_effect(scope, content_key, move || {
        let (Some(syntax), Some(content), Some(key)) =
            (syntax_for_effect, content_for_effect, content_key)
        else {
            set_state.set((None, empty_spans()));
            return;
        };
        set_state.update(|current| {
            if current.0 != Some(key) {
                *current = (Some(key), empty_spans());
            }
        });
        let (observer, chunks) = observable();
        chunks.subscribe(move |(side, lines)| {
            set_state.update(|(active_key, spans)| {
                let mut sides = if *active_key == Some(key) {
                    (**spans).clone()
                } else {
                    [Rc::new(Vec::new()), Rc::new(Vec::new())]
                };
                Rc::make_mut(&mut sides[side as usize]).extend(lines);
                *active_key = Some(key);
                *spans = Rc::new(sides);
            });
        });
        syntax.highlight(content, observer);
    });

    if state.0 == content_key && content_key.is_some() {
        Rc::clone(&state.1)
    } else {
        empty_spans()
    }
}

/// The semantic screen position shared by a file's layouts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScrollPosition {
    pub(crate) first_terminal_line: Option<TerminalLine>,
    pub first_cell: u32,
}

#[derive(Clone)]
enum SelectedLoad {
    Loading,
    Ready(Arc<DiffContent>),
    Error(String),
}

impl PartialEq for SelectedLoad {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Loading, Self::Loading) => true,
            (Self::Ready(a), Self::Ready(b)) => Arc::ptr_eq(a, b),
            (Self::Error(a), Self::Error(b)) => a == b,
            _ => false,
        }
    }
}

type PathAndRevs = (file_types::RepoPath, file_types::Revs);

/// Loads the selected file and refreshes it in place when disk state changes.
fn use_selected_file(scope: &mut Scope, ctx: &Context) -> Option<SelectedLoad> {
    let selected = if ctx.directory.is_some() {
        None
    } else {
        ctx.file.clone()
    };

    let selected_file = use_ref(scope, || None::<Rc<File>>);
    selected_file.current().clone_from(&selected);

    let path_and_revs: Option<PathAndRevs> = selected
        .as_deref()
        .map(|file| (file.path().clone(), file.revs()));
    let (loaded, set_loaded) = use_state(scope, || None::<(PathAndRevs, SelectedLoad)>);
    let (refreshes, set_refreshes) = use_state(scope, || 0u32);

    let watcher = ctx.watcher.clone();
    use_effect(scope, path_and_revs.clone(), move || {
        let Some(watcher) = watcher else {
            return;
        };
        watcher.subscribe(move |refresh| {
            let Some(current_file) = selected_file.current().clone() else {
                return;
            };
            if refresh_affects_file(refresh, &current_file) {
                set_refreshes.update(|n| *n += 1);
            }
        });
    });

    let current_content = match (&loaded, &path_and_revs) {
        (Some((loaded_key, SelectedLoad::Ready(current))), Some(key)) if loaded_key == key => {
            Some(Arc::clone(current))
        }
        _ => None,
    };

    let diff = ctx.diff.clone();
    let key_for_effect = path_and_revs.clone();
    use_effect(scope, (key_for_effect.clone(), refreshes), move || {
        let (Some(key), Some(file), Some(diff)) = (key_for_effect, selected, diff) else {
            set_loaded.set(None);
            return;
        };
        let (resolver, reply) = promise();
        reply.then(move |result| {
            let next_state = match result {
                Ok(content) => SelectedLoad::Ready(content),
                Err(err) => SelectedLoad::Error(err),
            };
            set_loaded.set(Some((key, next_state)));
        });
        match current_content {
            Some(current) => diff.refresh((*file).clone(), current, resolver),
            None => diff.compute((*file).clone(), resolver),
        }
    });

    let key = path_and_revs?;
    match &loaded {
        Some((loaded_key, state)) if *loaded_key == key => Some(state.clone()),
        _ => Some(SelectedLoad::Loading),
    }
}

#[derive(Clone)]
enum CardEntry {
    Ready(Arc<DiffContent>),
    Error(String),
}

impl PartialEq for CardEntry {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ready(a), Self::Ready(b)) => Arc::ptr_eq(a, b),
            (Self::Error(a), Self::Error(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Clone, PartialEq)]
struct DirectoryLoad {
    key: String,
    entries: Vec<CardEntry>,
    in_flight: Option<usize>,
}

type DirectoryCardsModel = (
    String,
    Rc<Vec<Result<Arc<DiffContent>, String>>>,
    bool,
    Rc<dyn Fn()>,
);

fn use_directory_cards(scope: &mut Scope, ctx: &Context) -> Option<DirectoryCardsModel> {
    let dir = ctx.directory.clone();
    let dir_id = dir
        .as_ref()
        .map(|d| (directory_key(&d.path, &d.revs), Rc::clone(&d.files)));
    let (state, set_state) = use_state(scope, || None::<DirectoryLoad>);

    // Reset state when leaving directory mode or switching to a different directory key.
    let current_key = dir_id.as_ref().map(|(k, _)| k.clone());
    let active_in_flight = match (&state, &current_key) {
        (Some(s), Some(k)) if &s.key == k => s.in_flight,
        _ => None,
    };

    let diff_for_effect = ctx.diff.clone();
    let dir_for_effect = dir_id.clone();
    use_effect(scope, (current_key.clone(), active_in_flight), move || {
        let (Some((key, files)), Some(index), Some(diff)) =
            (dir_for_effect, active_in_flight, diff_for_effect)
        else {
            return;
        };
        let Some(file) = files.get(index).cloned() else {
            return;
        };
        let (resolver, reply) = promise();
        reply.then(move |result| {
            set_state.update(|slot| {
                let Some(load) = slot else {
                    return;
                };
                if load.key != key || load.in_flight != Some(index) {
                    return;
                }
                load.in_flight = None;
                if load.entries.len() == index {
                    load.entries.push(match result {
                        Ok(content) => CardEntry::Ready(content),
                        Err(err) => CardEntry::Error(err),
                    });
                }
            });
        });
        diff.compute(file, resolver);
    });

    let (key, files) = dir_id?;
    let (entries, in_flight) = match &state {
        Some(s) if s.key == key => (s.entries.clone(), s.in_flight),
        _ => (Vec::new(), None),
    };
    let total = files.len();
    let more_files = in_flight.is_some() || entries.len() < total;
    let rendered: Rc<Vec<Result<Arc<DiffContent>, String>>> = Rc::new(
        entries
            .into_iter()
            .map(|entry| match entry {
                CardEntry::Ready(c) => Ok(c),
                CardEntry::Error(e) => Err(e),
            })
            .collect(),
    );
    let key_for_open = key.clone();
    let open_next = Rc::new(move || {
        set_state.update(|slot| {
            let load = match slot {
                Some(existing) if existing.key == key_for_open => existing,
                _ => {
                    *slot = Some(DirectoryLoad {
                        key: key_for_open.clone(),
                        entries: Vec::new(),
                        in_flight: None,
                    });
                    slot.as_mut().unwrap()
                }
            };
            if load.in_flight.is_none() && load.entries.len() < total {
                load.in_flight = Some(load.entries.len());
            }
        });
    }) as Rc<dyn Fn()>;

    Some((key, rendered, more_files, open_next))
}

fn sync_active_scroll_position(
    positions: Ref<HashMap<String, ScrollPosition>>,
    active_position: Ref<ScrollPosition>,
    active_key: Ref<Option<String>>,
    content: Option<&DiffContent>,
) {
    let current_key = match content {
        Some(DiffContent::Diff(diff)) => Some(diff.file.path().as_str().to_owned()),
        _ => None,
    };
    let previous_key = active_key.current().clone();
    if previous_key.as_ref() == current_key.as_ref() {
        return;
    }

    if let Some(previous_key) = previous_key {
        let position = active_position.current().clone();
        positions.current().insert(previous_key, position);
    }
    let position = current_key
        .as_deref()
        .and_then(|key| positions.current().get(key).cloned())
        .unwrap_or_default();
    *active_position.current() = position;
    *active_key.current() = current_key;
}

fn viewer_mode_listener(
    scope: &mut Scope,
    is_diff: bool,
    menu_open: bool,
    set_menu_open: SetState<bool>,
    set_viewer_mode: SetState<ViewerMode>,
    set_wrap: SetState<bool>,
) -> Listeners {
    let keybindings = use_context::<Ui>(scope).keybindings;
    Listeners::new().on_key(move |key| {
        if menu_open && key == loom::crokey::key!(esc) {
            set_menu_open.set(false);
            Bubble::Stop
        } else if is_diff && keybindings.matches(Action::ToggleViewerMode, key) {
            set_viewer_mode(&|viewer_mode| viewer_mode.other());
            Bubble::Stop
        } else if keybindings.matches(Action::ToggleWrap, key) {
            set_wrap(&|wrap| !wrap);
            Bubble::Stop
        } else {
            Bubble::Continue
        }
    })
}

#[component]
pub fn DiffViewer(scope: &mut Scope) -> Node {
    let ctx = use_context::<Ui>(scope);
    let loaded = use_selected_file(scope, &ctx);
    let content = match &loaded {
        Some(SelectedLoad::Ready(content)) => Some(Arc::clone(content)),
        _ => None,
    };
    let colours = use_syntax_colours(scope, ctx.syntax.as_ref(), content.as_ref());
    let directory_cards = use_directory_cards(scope, &ctx);
    let (viewer_mode, set_viewer_mode) = use_state(scope, || match ctx.config.ui.viewer_mode {
        config::ViewerMode::SideBySide => ViewerMode::SideBySide,
        config::ViewerMode::Inline => ViewerMode::Inline,
    });
    let (wrap, set_wrap) = use_state(scope, || ctx.config.ui.wrap);
    let (menu_open, set_menu_open) = use_state(scope, || false);
    let has_selection = ctx.directory.is_some() || ctx.file.is_some();
    if !has_selection && menu_open {
        set_menu_open.set(false);
    }
    let scroll_positions = use_ref(scope, HashMap::<String, ScrollPosition>::new);
    let active_scroll_position = use_ref(scope, ScrollPosition::default);
    let active_file_key = use_ref(scope, || None::<String>);
    sync_active_scroll_position(
        scroll_positions,
        active_scroll_position,
        active_file_key,
        content.as_deref(),
    );

    let is_diff =
        ctx.directory.is_some() || matches!(content.as_deref(), Some(DiffContent::Diff(_)));
    let menu_visible = has_selection && menu_open;
    let toggle = viewer_mode_listener(
        scope,
        is_diff,
        menu_visible,
        set_menu_open,
        set_viewer_mode,
        set_wrap,
    );

    let theme = *ctx.theme;
    let message = |text: String| {
        rsx! {
            Text {
                layout: Layout { grow: 1, fill: Some(theme.normal), ..Default::default() },
                text: text.into(),
                style: theme.normal,
                ..
            }
        }
    };
    let view = if let (Some((dir_key, files, more_files, open_next)), true) =
        (directory_cards, ctx.diff.is_some())
    {
        rsx! {
            DiffCards {
                // The same directory listed again keeps its cards.
                key: dir_key,
                files,
                more_files,
                open_next,
                viewer_mode,
                wrap,
            }
        }
    } else if content.is_none()
        && let Some(loaded) = loaded
    {
        match loaded {
            SelectedLoad::Error(error) => message(error),
            SelectedLoad::Loading | SelectedLoad::Ready(_) => message("Loading file…".to_owned()),
        }
    } else {
        rsx! {
            DiffViewerContainer {
                content,
                colours,
                viewer_mode,
                scroll_position: active_scroll_position,
                wrap,
                compact: false,
                auto_focus: true,
            }
        }
    };

    let menu = if menu_visible {
        rsx! {
            DiffViewMenu {
                viewer_mode,
                set_viewer_mode,
                wrap,
                set_wrap,
                set_menu_open,
            }
        }
    } else {
        Node::Empty
    };

    rsx! {
        Stack {
            listeners: toggle,
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Column {
                key: 0u32,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                DiffHeader {
                    menu_open: menu_visible,
                    set_menu_open,
                }
                { view }
            }
            { menu }
        }
    }
}

fn refresh_affects_file(refresh: watcher::Refresh, file: &File) -> bool {
    [DiffVersion::Original, DiffVersion::Modified]
        .into_iter()
        .any(|version| {
            file.path_of_version(version).is_some()
                && match file.rev(version) {
                    Rev::Worktree => refresh.worktree,
                    Rev::Index | Rev::Conflict(_) => refresh.index,
                    Rev::Commit(_) => false,
                }
        })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use file_types::{CommitHash, RepoPath, Revs};

    use super::*;

    fn file(revs: Revs) -> File {
        File::unchanged_path(RepoPath::new("selected.rs", Path::new("/repo")), revs)
    }

    #[test]
    fn only_changes_to_a_present_mutable_side_refresh() {
        let worktree = file(Revs::worktree_against(CommitHash::new("abc")));
        let staged = file(Revs::new(Rev::Commit(CommitHash::new("abc")), Rev::Index));
        let deleted = File::deleted(
            RepoPath::new("selected.rs", Path::new("/repo")),
            Revs::worktree_against(CommitHash::new("abc")),
        );

        assert!(refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &worktree
        ));
        assert!(refresh_affects_file(
            watcher::Refresh {
                index: true,
                ..watcher::Refresh::default()
            },
            &staged
        ));
        assert!(!refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &staged
        ));
        assert!(!refresh_affects_file(
            watcher::Refresh {
                worktree: true,
                ..watcher::Refresh::default()
            },
            &deleted
        ));
    }
}
