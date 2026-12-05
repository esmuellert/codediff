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

fn viewer_mode_listener(menu_open: bool, set_menu_open: SetState<bool>) -> Listeners {
    Listeners::new().on_key(move |key| {
        if menu_open && key == loom::crokey::key!(esc) {
            set_menu_open.set(false);
            Bubble::Stop
        } else {
            Bubble::Continue
        }
    })
}

#[component]
pub fn DiffViewer(
    scope: &mut Scope,
    viewer_mode: ViewerMode,
    set_viewer_mode: SetState<ViewerMode>,
    wrap: bool,
    set_wrap: SetState<bool>,
) -> Node {
    let ctx = use_context::<Ui>(scope);
    let viewer_mode = *viewer_mode;
    let set_viewer_mode = *set_viewer_mode;
    let wrap = *wrap;
    let set_wrap = *set_wrap;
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

    let menu_visible = has_selection && menu_open;
    let toggle = viewer_mode_listener(menu_visible, set_menu_open);
    let content_ref = use_ref(scope, || None::<loom::NodeHandle>);
    let focus_container: Rc<dyn Fn()> = Rc::new(move || {
        if let Some(handle) = content_ref.current().as_ref() {
            handle.focus_tab_stop();
        }
    });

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
                ref: Some(content_ref),
                layout: Layout { grow: 1, ..Default::default() },
                ..,
                DiffHeader {
                    menu_open: menu_visible,
                    set_menu_open,
                    on_focus: Some(Rc::clone(&focus_container)),
                }
                { view }
            }
            { menu }
        }
    }
}
