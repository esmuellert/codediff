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
use file_types::ViewerMode;
use loom::{
    Bubble, Column, ColumnProps, Layout, Listeners, Node, Ref, Scope, SetState, Stack, StackProps,
    Text, TextProps, component, rsx, use_context, use_ref, use_state,
};

use super::context::{Ui, directory_key};
use crate::keybindings::Action;
use crate::services::DiffService;

/// The semantic screen position shared by a file's layouts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScrollPosition {
    pub(crate) first_terminal_line: Option<TerminalLine>,
    pub first_cell: u32,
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
    handle_toggles_locally: bool,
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
        } else if handle_toggles_locally
            && is_diff
            && keybindings.matches(Action::ToggleViewerMode, key)
        {
            set_viewer_mode(&|viewer_mode| viewer_mode.other());
            Bubble::Stop
        } else if handle_toggles_locally && keybindings.matches(Action::ToggleWrap, key) {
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
    let loaded = DiffService::use_file_diff(
        scope,
        ctx.diff.as_ref(),
        ctx.watcher.as_ref(),
        ctx.file.as_ref().filter(|_| ctx.directory.is_none()),
    );
    let content = loaded
        .as_ref()
        .and_then(|result| result.as_ref().ok())
        .map(Arc::clone);
    let (local_viewer_mode, set_local_viewer_mode) =
        use_state(scope, || match ctx.config.ui.viewer_mode {
            config::ViewerMode::SideBySide => ViewerMode::SideBySide,
            config::ViewerMode::Inline => ViewerMode::Inline,
        });
    let (local_wrap, set_local_wrap) = use_state(scope, || ctx.config.ui.wrap);
    let handle_toggles_locally = ctx.set_viewer_mode.is_none();
    let viewer_mode = if ctx.set_viewer_mode.is_some() {
        ctx.viewer_mode
    } else {
        local_viewer_mode
    };
    let set_viewer_mode = ctx.set_viewer_mode.unwrap_or(set_local_viewer_mode);
    let wrap = if ctx.set_wrap.is_some() {
        ctx.wrap
    } else {
        local_wrap
    };
    let set_wrap = ctx.set_wrap.unwrap_or(set_local_wrap);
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
        handle_toggles_locally,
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
    let view = if let (Some(dir), true) = (ctx.directory.as_ref(), ctx.diff.is_some()) {
        rsx! {
            DiffCards {
                // The same directory listed again keeps its cards.
                key: directory_key(&dir.path, &dir.revs),
                files: Rc::clone(&dir.files),
                viewer_mode,
                wrap,
            }
        }
    } else if content.is_none() && ctx.file.is_some() {
        match loaded {
            Some(Err(error)) => message(error),
            _ => message("Loading file…".to_owned()),
        }
    } else {
        rsx! {
            DiffViewerContainer {
                content,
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
