//! Routes events without holding runtime borrows across listeners.

use crokey::KeyCombination;
use crossterm::event::{MouseEvent, MouseEventKind};
use ratatui::layout::Position;

use super::{Bubble, Focus, Listeners, Mouse, Wheel, hit};
use crate::node::NodeHandle;
use crate::reconcile::RuntimeRef;
use crate::runtime::Runtime;

/// One step of a bubble: which node, what it listens for, and where the
/// pointer was inside it.
struct Step {
    node: NodeHandle,
    listeners: Listeners,
    local: Position,
}

/// The chain from the node an event started at up to the root.
fn chain(held: &RuntimeRef, start: usize, at: Position) -> Vec<Step> {
    let rt = held.borrow();
    hit::upward(&rt, start)
        .into_iter()
        .map(|index| {
            let frame_node = &rt.placed[index];
            Step {
                node: NodeHandle {
                    scope: frame_node.scope,
                    nth: frame_node.nth,
                },
                listeners: frame_node.listeners.clone(),
                local: Position {
                    x: at.x.saturating_sub(frame_node.area.x),
                    y: at.y.saturating_sub(frame_node.area.y),
                },
            }
        })
        .collect()
}

/// Runs one listener with the runtime free, naming the node it belongs to so
/// `capture_pointer` knows what to capture.
fn fire<T>(held: &RuntimeRef, node: NodeHandle, listen: &dyn Fn(T) -> Bubble, event: T) -> Bubble {
    held.borrow_mut().handling = Some(node);
    let bubble = listen(event);
    held.borrow_mut().handling = None;
    bubble
}

/// Sends a key to the focused node, then its ancestors.
pub(crate) fn key(held: &RuntimeRef, press: KeyCombination) -> bool {
    let start = {
        let rt = held.borrow();
        let focused = rt.focused.and_then(|node| {
            rt.placed
                .iter()
                .position(|p| p.scope == node.scope && p.nth == node.nth)
        });
        // Without a placed focused node, start at the deepest node with a key listener.
        focused.or_else(|| {
            rt.placed
                .iter()
                .enumerate()
                .rev()
                .find(|(_, p)| p.listeners.key.is_some())
                .map(|(i, _)| i)
                .or((!rt.placed.is_empty()).then_some(0))
        })
    };
    let Some(start) = start else { return false };

    for step in chain(held, start, Position { x: 0, y: 0 }) {
        let Some(listen) = step.listeners.key.clone() else {
            continue;
        };
        if fire(held, step.node, &*listen, press) == Bubble::Stop {
            return true;
        }
    }
    false
}

/// Sends pasted text to the focused node, then its ancestors.
pub(crate) fn paste(held: &RuntimeRef, text: &str) -> bool {
    let start = {
        let rt = held.borrow();
        let focused = rt.focused.and_then(|node| {
            rt.placed
                .iter()
                .position(|p| p.scope == node.scope && p.nth == node.nth)
        });
        // Without a placed focused node, start at the deepest node with a paste listener.
        focused.or_else(|| {
            rt.placed
                .iter()
                .enumerate()
                .rev()
                .find(|(_, p)| p.listeners.paste.is_some())
                .map(|(i, _)| i)
                .or((!rt.placed.is_empty()).then_some(0))
        })
    };
    let Some(start) = start else { return false };

    for step in chain(held, start, Position { x: 0, y: 0 }) {
        let Some(listen) = step.listeners.paste.clone() else {
            continue;
        };
        if fire(held, step.node, &*listen, text) == Bubble::Stop {
            return true;
        }
    }
    false
}

/// Hit-tests mouse events or uses the captured node, then bubbles.
pub(crate) fn mouse(held: &RuntimeRef, event: MouseEvent) -> bool {
    let at = Position {
        x: event.column,
        y: event.row,
    };

    let start = {
        let rt = held.borrow();
        match rt.captured {
            Some(node) => rt
                .placed
                .iter()
                .position(|p| p.scope == node.scope && p.nth == node.nth),
            None => hit::at(&rt, at),
        }
    };
    let Some(start) = start else { return false };

    let captured = held.borrow().captured.is_some();

    // A click moves focus to the deepest focusable node under the point.
    // Clicking non-focusable chrome leaves the current focus intact.
    if matches!(event.kind, MouseEventKind::Down(_))
        && !captured
        && let Some(node) = {
            let rt = held.borrow();
            hit::upward(&rt, start)
                .into_iter()
                .find(|&i| rt.placed[i].focusable)
                .map(|i| NodeHandle {
                    scope: rt.placed[i].scope,
                    nth: rt.placed[i].nth,
                })
        }
        && Some(node) != held.borrow().focused
    {
        move_focus(held, Some(node));
    }

    let mut stopped = false;
    for step in chain(held, start, at) {
        let bubble = match event.kind {
            MouseEventKind::Down(button) => step.listeners.mouse_down.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Mouse {
                        button: Some(button),
                        at,
                        local: step.local,
                    },
                )
            }),
            MouseEventKind::Up(_) => step.listeners.mouse_up.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Mouse {
                        button: None,
                        at,
                        local: step.local,
                    },
                )
            }),
            MouseEventKind::Drag(button) => step.listeners.mouse_move.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Mouse {
                        button: Some(button),
                        at,
                        local: step.local,
                    },
                )
            }),
            MouseEventKind::Moved => step.listeners.mouse_move.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Mouse {
                        button: None,
                        at,
                        local: step.local,
                    },
                )
            }),
            MouseEventKind::ScrollDown => step.listeners.wheel.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Wheel {
                        horizontal: 0,
                        vertical: 1,
                    },
                )
            }),
            MouseEventKind::ScrollUp => step.listeners.wheel.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Wheel {
                        horizontal: 0,
                        vertical: -1,
                    },
                )
            }),
            MouseEventKind::ScrollLeft => step.listeners.wheel.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Wheel {
                        horizontal: -1,
                        vertical: 0,
                    },
                )
            }),
            MouseEventKind::ScrollRight => step.listeners.wheel.clone().map(|listen| {
                fire(
                    held,
                    step.node,
                    &*listen,
                    Wheel {
                        horizontal: 1,
                        vertical: 0,
                    },
                )
            }),
        };

        if bubble == Some(Bubble::Stop) {
            stopped = true;
            break;
        }
    }

    // The button coming up ends a capture, whoever answered it.
    if matches!(event.kind, MouseEventKind::Up(_)) {
        held.borrow_mut().captured = None;
    }
    stopped
}

/// Sends blur before focus; both events bubble to ancestors.
pub(crate) fn move_focus(held: &RuntimeRef, to: Option<NodeHandle>) {
    let from = held.borrow().focused;
    if from == to {
        return;
    }

    for node in ancestry(held, from) {
        let listen = held
            .borrow()
            .listeners_of(node)
            .and_then(|l| l.blur.clone());
        if let Some(listen) = listen
            && fire(held, node, &*listen, Focus { related: to }) == Bubble::Stop
        {
            break;
        }
    }

    held.borrow_mut().focused = to;

    for node in ancestry(held, to) {
        let listen = held
            .borrow()
            .listeners_of(node)
            .and_then(|l| l.focus.clone());
        if let Some(listen) = listen
            && fire(held, node, &*listen, Focus { related: from }) == Bubble::Stop
        {
            break;
        }
    }

    let root = held.borrow().root;
    if let Some(root) = root {
        held.borrow_mut().mark(root);
    }
}

/// A node and every ancestor above it, nearest first.
fn ancestry(held: &RuntimeRef, node: Option<NodeHandle>) -> Vec<NodeHandle> {
    let Some(node) = node else { return Vec::new() };
    let rt = held.borrow();
    let Some(start) = rt
        .placed
        .iter()
        .position(|p| p.scope == node.scope && p.nth == node.nth)
    else {
        return Vec::new();
    };
    hit::upward(&rt, start)
        .into_iter()
        .map(|i| NodeHandle {
            scope: rt.placed[i].scope,
            nth: rt.placed[i].nth,
        })
        .collect()
}

/// Focus order is paint order among `tab_stop` nodes, and it wraps.
/// When focus is inside a `tab_stop: false` descendant, stepping advances
/// from its nearest `tab_stop` ancestor.
pub(crate) fn step_focus(held: &RuntimeRef, by: i32) {
    let order: Vec<NodeHandle> = {
        let rt = held.borrow();
        rt.placed
            .iter()
            .filter(|p| p.focusable && p.tab_stop)
            .map(|p| NodeHandle {
                scope: p.scope,
                nth: p.nth,
            })
            .collect()
    };
    if order.is_empty() {
        return;
    }

    let focused = held.borrow().focused;
    let at = ancestry(held, focused)
        .into_iter()
        .find_map(|ancestor| order.iter().position(|&n| n == ancestor));
    let next = match at {
        Some(at) => {
            let len = order.len() as i32;
            order[(at as i32 + by).rem_euclid(len) as usize]
        }
        None => order[if by >= 0 { 0 } else { order.len() - 1 }],
    };
    move_focus(held, Some(next));
}

/// Whether a node is still mounted and focusable. Used by `NodeHandle::focus`.
pub(crate) fn focusable(rt: &Runtime, node: NodeHandle) -> bool {
    rt.placed
        .iter()
        .any(|p| p.scope == node.scope && p.nth == node.nth && p.focusable)
}

/// Finds the first `focusable && tab_stop` node at or inside `root`,
/// falling back to the first `focusable` node at or inside `root`.
pub(crate) fn find_tab_stop(rt: &Runtime, root: NodeHandle) -> Option<NodeHandle> {
    let is_inside = |mut idx: usize| loop {
        let p = &rt.placed[idx];
        if p.scope == root.scope && p.nth == root.nth {
            return true;
        }
        let Some(parent) = p.parent else {
            return false;
        };
        idx = parent;
    };
    let mut fallback = None;
    for (i, p) in rt.placed.iter().enumerate() {
        if !p.focusable || !is_inside(i) {
            continue;
        }
        let handle = NodeHandle {
            scope: p.scope,
            nth: p.nth,
        };
        if p.tab_stop {
            return Some(handle);
        }
        fallback.get_or_insert(handle);
    }
    fallback
}

/// When `lost` unmounts, finds its nearest focusable ancestor in `previous`
/// that is still mounted and focusable in `current`.
pub(crate) fn surviving_focus_ancestor(
    previous: &[crate::frame::FrameNode],
    current: &[crate::frame::FrameNode],
    lost: NodeHandle,
) -> Option<NodeHandle> {
    let mut cur = previous
        .iter()
        .position(|p| p.scope == lost.scope && p.nth == lost.nth)?;
    while let Some(parent) = previous[cur].parent {
        let p = &previous[parent];
        if current
            .iter()
            .any(|c| c.scope == p.scope && c.nth == p.nth && c.focusable)
        {
            return Some(NodeHandle {
                scope: p.scope,
                nth: p.nth,
            });
        }
        cur = parent;
    }
    None
}
