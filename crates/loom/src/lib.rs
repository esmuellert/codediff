#![doc = include_str!("../README.md")]

mod component;
mod current;
mod event;
mod frame;
mod hook;
mod layout;
mod node;
mod paint;
mod reconcile;
mod run;
mod runtime;
mod scope;
mod screen;
mod scroll;
pub mod testing;
mod tree;

pub use component::Component;
pub use event::{
    Bubble, Focus, Listeners, Mouse, Wheel, capture_pointer, focus_next, focus_previous,
    release_pointer,
};
/// What `context!`'s `Component::render` calls. Not API: the way to offer a
/// value is to write the provider element.
#[doc(hidden)]
pub use hook::offer;
pub use hook::use_exit;
pub use hook::{
    Always, Cleanup, Clipboard, Context, ExternalStore, Notify, Observable, Observer, Promise, Ref,
    Resolver, SetState, Size, Snapshot, Subscription, observable, promise, use_clipboard,
    use_context, use_effect, use_layout_effect, use_measure, use_memo, use_ref, use_state,
    use_sync_external_store,
};
pub use layout::{Basis, Edges, Layout};
pub use node::{Children, Element, Key, Node, NodeHandle};
pub use paint::{
    Canvas, CanvasProps, Column, ColumnProps, Divider, DividerProps, Gap, GapProps, Paint, Row,
    RowProps, Scroll, ScrollProps, Stack, StackProps, Text, TextProps,
};
pub use run::{Flow, Receiver, Sender, channel, run, run_with};
pub use scope::{Scope, ScopeId};
pub use screen::{Screen, restore};
pub use scroll::{ScrollHandle, ScrollMetrics, ScrollOffset, ScrollView, use_scroll};
pub use tree::Tree;

pub use loom_macros::{component, context, rsx};

/// Re-exported for consumers.
pub use crokey;
pub use crossterm;
pub use ratatui;
