//! Application root component.

use std::rc::Rc;

use file_types::{File, ViewerMode};
use loom::{
    Bubble, Column, ColumnProps, Layout, Listeners, Node, Scope, component, crokey::key, rsx,
    use_effect, use_exit, use_memo, use_state,
};

use super::commit_inspector::{CommitInspector, CommitInspectorProps};
use super::context::{Context, DirectorySelection, Ui, UiProps};
use super::diff_viewer::{DiffViewer, DiffViewerProps};
use super::explorer::Explorer;
use super::revision_header::RevisionHeader;
use super::revision_picker::{RevisionPicker, RevisionPickerProps};
use super::revisions::{InspectedRev, PickerTarget};
use super::split::{Split, SplitProps};
use crate::RevisionRange;
use crate::keybindings::{Action, KeyMap};
use crate::services::{DiffService, SyntaxService, VcsService, WatcherService};
use crate::theme::{Theme, cached_branch_drawing, cached_probe};

fn configured_theme(name: &str) -> Theme {
    let auto_theme = || Theme::resolve(cached_probe(), |key| std::env::var(key).ok());
    if name == "auto" {
        return auto_theme();
    }
    Theme::named(name).unwrap_or_else(auto_theme)
}

#[allow(clippy::too_many_arguments)]
#[component]
pub fn App(
    scope: &mut Scope,
    repo_name: Option<Rc<str>>,
    revision_range: RevisionRange,
    config: Rc<config::Config>,
    keybindings: Rc<KeyMap>,
    vcs: Rc<VcsService>,
    diff: Rc<DiffService>,
    syntax: Rc<SyntaxService>,
    watcher: Rc<WatcherService>,
) -> Node {
    let initial_range = revision_range.clone();
    let (revision_range, set_revision_range) = use_state(scope, || initial_range);
    let (file, set_file) = use_state(scope, || None::<Rc<File>>);
    let (directory, set_directory) = use_state(scope, || None::<Rc<DirectorySelection>>);
    let (picking, set_picking) = use_state(scope, || None::<PickerTarget>);
    let (inspected, set_inspected) = use_state(scope, || None::<InspectedRev>);
    let (viewer_mode, set_viewer_mode) = use_state(scope, || match config.ui.viewer_mode {
        config::ViewerMode::SideBySide => ViewerMode::SideBySide,
        config::ViewerMode::Inline => ViewerMode::Inline,
    });
    let (wrap, set_wrap) = use_state(scope, || config.ui.wrap);

    let theme_name = config.ui.theme.clone();
    let theme = use_memo(scope, theme_name.clone(), move || {
        configured_theme(&theme_name)
    });
    let graph_style = config.ui.graph_style;
    let branch_drawing = *use_memo(scope, graph_style, move || match graph_style {
        config::GraphStyle::Auto => cached_branch_drawing(),
        config::GraphStyle::Advanced => true,
        config::GraphStyle::Native => false,
    });
    use_effect(scope, picking.is_none(), move || {
        if picking.is_none() {
            set_inspected.set(None);
        }
    });
    let vcs_for_prefetch = Rc::clone(vcs);
    use_effect(scope, (), move || {
        vcs_for_prefetch.prefetch_commits();
    });

    let exit = use_exit(scope);
    let (explorer_width, set_explorer_width) = use_state(scope, || config.ui.explorer_width);
    let (inspector_width, set_inspector_width) = use_state(scope, || config.ui.inspector_width);
    let (sidebar_size, set_sidebar_size) = if picking.is_some() {
        (inspector_width, set_inspector_width)
    } else {
        (explorer_width, set_explorer_width)
    };
    let keybindings_for_keys = Rc::clone(keybindings);
    let revision_range_for_keys = revision_range.clone();

    let keys = Listeners::new().on_key(move |k| {
        #[cfg(debug_assertions)]
        if k == key!(f5) {
            crate::request_rebuild();
            exit();
            return Bubble::Stop;
        }
        if picking.is_some() && (k == key!(esc) || keybindings_for_keys.matches(Action::Quit, k)) {
            set_picking.set(None);
            return Bubble::Stop;
        }
        if keybindings_for_keys.matches(Action::Quit, k) {
            exit();
            return Bubble::Stop;
        }
        if keybindings_for_keys.matches(Action::SwitchFocus, k) {
            loom::focus_next();
            return Bubble::Stop;
        }
        if picking.is_none() && keybindings_for_keys.matches(Action::ToggleViewerMode, k) {
            set_viewer_mode.update(|mode| *mode = mode.other());
            return Bubble::Stop;
        }
        if picking.is_none() && keybindings_for_keys.matches(Action::ToggleWrap, k) {
            set_wrap.update(|wrapped| *wrapped = !*wrapped);
            return Bubble::Stop;
        }
        if keybindings_for_keys.matches(Action::PickLeft, k) {
            let desired = if matches!(revision_range_for_keys, RevisionRange::Commit(_)) {
                PickerTarget::Commit
            } else {
                PickerTarget::From
            };
            set_picking.update(|target| {
                *target = (*target != Some(desired)).then_some(desired);
            });
            return Bubble::Stop;
        }
        if keybindings_for_keys.matches(Action::PickRight, k) {
            let desired = if matches!(revision_range_for_keys, RevisionRange::Commit(_)) {
                PickerTarget::Commit
            } else {
                PickerTarget::To
            };
            set_picking.update(|target| {
                *target = (*target != Some(desired)).then_some(desired);
            });
            return Bubble::Stop;
        }
        Bubble::Continue
    });

    let content = match picking {
        Some(side) => {
            rsx! { RevisionPicker { key: side as u32, on_highlight: Some(set_inspected) } }
        }
        None => rsx! { DiffViewer { viewer_mode, set_viewer_mode, wrap, set_wrap } },
    };
    let sidebar = rsx! {
        Column {
            layout: Layout { grow: 1, ..Default::default() },
            ..,
            Column {
                layout: Layout {
                    grow: u16::from(picking.is_none()),
                    basis: if picking.is_none() {
                        loom::Basis::Length(0)
                    } else {
                        loom::Basis::Auto
                    },
                    hidden: picking.is_some(),
                    ..Default::default()
                },
                ..,
                Explorer {}
            }
            {
                picking.is_some().then(|| rsx! { CommitInspector { selection: inspected } })
            }
        }
    };

    rsx! {
        Ui {
            value: Context {
                config: Rc::clone(config),
                keybindings: Rc::clone(keybindings),
                theme,
                branch_drawing,
                repo_name: repo_name.clone(),
                revision_range,
                set_revision_range: Some(set_revision_range),
                picking,
                set_picking: Some(set_picking),
                file: file.as_ref().map(Rc::clone),
                set_file: Some(set_file),
                directory: directory.as_ref().map(Rc::clone),
                set_directory: Some(set_directory),
                vcs: Some(Rc::clone(vcs)),
                diff: Some(Rc::clone(diff)),
                syntax: Some(Rc::clone(syntax)),
                watcher: Some(Rc::clone(watcher)),
            },
            Column {
                listeners: keys,
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                RevisionHeader {}
                Split {
                    size: sidebar_size,
                    set_size: set_sidebar_size,
                    { sidebar }
                    { content }
                }
            }
        }
    }
}
