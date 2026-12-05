//! Builds frames without holding runtime borrows across callbacks.

use std::collections::HashMap;

use ratatui::buffer::Buffer as Cells;
use ratatui::layout::Rect;

use crate::event::Listeners;
use crate::layout::{Axis, Basis, Item, assign};
use crate::node::NodeHandle;
use crate::paint::Paint;
use crate::reconcile::{Fiber, HostDesc, RuntimeRef};
use crate::runtime::Runtime;
use crate::scope::ScopeId;

/// A laid-out host in paint order.
#[derive(Clone)]
pub(crate) struct FrameNode {
    pub scope: ScopeId,
    /// Which host within that scope, in paint order.
    pub nth: u32,
    pub parent: Option<usize>,
    pub area: Rect,
    pub clip: Rect,
    /// The rectangle before scroll transforms.
    pub content: Rect,
    /// The content-space origin after every scroll transform.
    pub origin: (i64, i64),
    pub host_desc: std::rc::Rc<HostDesc>,
    pub listeners: Listeners,
    pub focusable: bool,
    pub tab_stop: bool,
    pub auto_focus: bool,
    pub sticky_scroll: Option<usize>,
}

/// Maximum redraw rounds caused by layout effects.
const ROUNDS: usize = 4;

/// Drains cross-thread deliveries queued onto `held` inside the current runtime.
pub(crate) fn flush_inbox(held: &RuntimeRef) {
    loop {
        let deliveries = held.borrow().inbox.take();
        if deliveries.is_empty() {
            break;
        }
        for deliver in deliveries {
            deliver();
        }
    }
}

/// Reconcile, lay out, run layout effects, paint, run effects.
pub(crate) fn draw(held: &RuntimeRef, cells: &mut Cells, area: Rect) {
    flush_inbox(held);
    let Some(root) = held.borrow().root else {
        return;
    };
    held.borrow_mut().renders = 0;

    let mut rounds = 0;
    loop {
        rounds += 1;
        flush_inbox(held);
        {
            let mut rt = held.borrow_mut();
            commit_state(&mut rt);
            rt.dirty.clear();
        }

        let tree = crate::reconcile::frame(held, root);

        let mut state = LayoutState {
            placed: Vec::new(),
            nth: HashMap::new(),
            metrics_scopes: Vec::new(),
            scroll_stack: Vec::new(),
            active_sticky_scroll: None,
        };
        for node in &tree {
            lay_out(node, area, area, None, Transform::ZERO, &mut state);
        }
        let metrics_scopes = state.metrics_scopes;
        let previous_placed = std::mem::replace(&mut held.borrow_mut().placed, state.placed);
        if !metrics_scopes.is_empty() {
            let mut rt = held.borrow_mut();
            for scope in metrics_scopes {
                rt.mark(scope);
            }
        }

        // Refs are written before layout effects run.
        write_refs(held);
        reconcile_focus(held, &previous_placed);
        auto_focus(held);
        run_effects(held, true);
        flush_inbox(held);

        // State writes from layout effects trigger another round.
        if !held.borrow().needs_draw() || rounds >= ROUNDS {
            break;
        }
    }

    held.borrow_mut().rounds = rounds;

    let count = held.borrow().placed.len();
    for at in 0..count {
        paint_one(held, at, cells);
    }

    // Post-frame effects schedule the next draw.
    run_effects(held, false);
    flush_inbox(held);
}

/// Moves every pending state value into its slot, so the next render reads it.
fn commit_state(rt: &mut Runtime) {
    for hooks in rt.hooks.values_mut() {
        for slot in &mut hooks.slots {
            if let crate::hook::Slot::State(state) = slot {
                state.commit();
            }
        }
    }
}

/// A signed translation from content coordinates into screen coordinates.
#[derive(Clone, Copy, Debug, Default)]
struct Transform {
    x: i64,
    y: i64,
}

impl Transform {
    const ZERO: Self = Self { x: 0, y: 0 };

    fn subtract(self, offset: crate::scroll::ScrollOffset) -> Self {
        Self {
            x: self.x.saturating_sub(i64::from(offset.x)),
            y: self.y.saturating_sub(i64::from(offset.y)),
        }
    }

    fn add(self, offset: crate::scroll::ScrollOffset) -> Self {
        Self {
            x: self.x.saturating_add(i64::from(offset.x)),
            y: self.y.saturating_add(i64::from(offset.y)),
        }
    }
}

#[derive(Clone, Copy)]
struct ScrollFrame {
    node: usize,
    pinned_bottom: i64,
}

struct LayoutState {
    placed: Vec<FrameNode>,
    nth: HashMap<ScopeId, u32>,
    metrics_scopes: Vec<crate::scope::ScopeId>,
    scroll_stack: Vec<ScrollFrame>,
    active_sticky_scroll: Option<usize>,
}

impl LayoutState {
    /// Pins a `sticky` child against the enclosing scroll viewport's current
    /// `pinned_bottom`, bounded by `parent_screen_bottom`, and advances
    /// `pinned_bottom` while this child is actively pinned.
    fn place_child_sticky(
        &mut self,
        sticky: bool,
        child_area: Rect,
        transform: Transform,
        parent_screen_bottom: i64,
    ) -> (Transform, Option<usize>) {
        if !sticky {
            return (transform, self.active_sticky_scroll);
        }
        let Some(scroll) = self.scroll_stack.last_mut() else {
            return (transform, self.active_sticky_scroll);
        };
        let scroll_node = scroll.node;
        let height = i64::from(child_area.height);
        let natural_top = i64::from(child_area.y).saturating_add(transform.y);
        let pin_top = scroll.pinned_bottom;
        let max_top = parent_screen_bottom.saturating_sub(height);
        let target_top = natural_top.max(pin_top.min(max_top));
        if natural_top <= pin_top {
            scroll.pinned_bottom = scroll.pinned_bottom.max(target_top.saturating_add(height));
        }
        let delta_y = target_top.saturating_sub(natural_top);
        (
            Transform {
                x: transform.x,
                y: transform.y.saturating_add(delta_y),
            },
            self.active_sticky_scroll.or(Some(scroll_node)),
        )
    }
}

/// Lays one host out, then its children, appending to `placed`.
///
/// Returns whether this node cannot fit its children. A container uses its
/// `too_small` node or passes the condition to its parent.
fn lay_out(
    node: &Fiber,
    area: Rect,
    clip: Rect,
    parent: Option<usize>,
    transform: Transform,
    state: &mut LayoutState,
) -> bool {
    let layout = node.host_desc.layout;
    if layout.hidden {
        return false;
    }

    let visible_area = translate(area, transform);
    let visible_clip = clip.intersection(visible_area);
    let host_nth = state.nth.entry(node.scope).or_insert(0);
    let host_nth_value = *host_nth;
    *host_nth = host_nth.saturating_add(1);
    let here = state.placed.len();
    state.placed.push(FrameNode {
        scope: node.scope,
        nth: host_nth_value,
        parent,
        area: visible_area,
        clip: visible_clip,
        content: area,
        origin: (
            i64::from(area.x).saturating_add(transform.x),
            i64::from(area.y).saturating_add(transform.y),
        ),
        host_desc: std::rc::Rc::clone(&node.host_desc),
        listeners: node.host_desc.listeners.clone(),
        focusable: node.host_desc.focusable,
        tab_stop: node.host_desc.tab_stop,
        auto_focus: node.host_desc.auto_focus,
        sticky_scroll: state.active_sticky_scroll,
    });

    // Remove padding before laying out children. Layout itself stays in
    // content coordinates; only placed rectangles receive the transform.
    let inner = inset(area, layout.pad);
    if node.host_desc.scroll.is_some() {
        lay_out_scroll(node, inner, visible_clip, here, transform, state);
        return false;
    }

    // Clip children to the parent's inner area.
    let visible_inner = translate(inner, transform);
    let inner_clip = if layout.clip {
        visible_clip.intersection(visible_inner)
    } else {
        visible_clip
    };

    let items: Vec<Item> = node
        .children
        .iter()
        .map(|child| Item {
            layout: child.host_desc.layout,
            measured: measure(child, node.host_desc.axis, inner, node.host_desc.axis),
        })
        .collect();

    let out = assign(node.host_desc.axis, inner, layout.gap, &items);

    // Everything below this node, so it can be taken back if the subtree
    // turns out not to fit.
    let below = state.placed.len();
    let saved_pinned_bottom = state.scroll_stack.last().map(|s| s.pinned_bottom);
    let parent_screen_bottom = i64::from(inner.y)
        .saturating_add(i64::from(inner.height))
        .saturating_add(transform.y);

    let mut short = out.too_small;
    if !short {
        for (child, child_area) in node.children.iter().zip(out.areas) {
            // Child rectangles stay inside the parent.
            let child_area = child_area.intersection(inner);
            let saved_sticky = state.active_sticky_scroll;
            let (child_transform, next_sticky) = state.place_child_sticky(
                child.host_desc.layout.sticky,
                child_area,
                transform,
                parent_screen_bottom,
            );
            state.active_sticky_scroll = next_sticky;
            let visible_child = translate(child_area, child_transform);
            short |= lay_out(
                child,
                child_area,
                inner_clip.intersection(visible_child),
                Some(here),
                child_transform,
                state,
            );
            state.active_sticky_scroll = saved_sticky;
        }
    }

    if !short {
        return false;
    }

    // Replace children with the `too_small` fallback when they do not fit.
    state.placed.truncate(below);
    if let (Some(scroll), Some(saved)) = (state.scroll_stack.last_mut(), saved_pinned_bottom) {
        scroll.pinned_bottom = saved;
    }
    let Some(message) = &node.too_small else {
        return true;
    };
    for child in message.iter() {
        lay_out(child, inner, inner_clip, Some(here), transform, state);
    }
    false
}

/// Lays the content of a Scroll host in natural content coordinates.
fn lay_out_scroll(
    node: &Fiber,
    inner: Rect,
    viewport_clip: Rect,
    parent: usize,
    transform: Transform,
    state: &mut LayoutState,
) {
    let natural_width = node
        .children
        .iter()
        .map(|child| u32::from(measure(child, Axis::Across, inner, node.host_desc.axis)))
        .max()
        .unwrap_or(0);
    let natural_height = node
        .children
        .iter()
        .map(|child| u32::from(measure(child, Axis::Down, inner, node.host_desc.axis)))
        .fold(0u32, |height, child| height.saturating_add(child))
        .saturating_add(
            u32::from(node.host_desc.layout.gap)
                .saturating_mul(node.children.len().saturating_sub(1) as u32),
        );
    let metrics = crate::scroll::ScrollMetrics {
        content_width: if node.host_desc.scroll_axes.0 {
            node.host_desc
                .scroll_content_width
                .unwrap_or(natural_width)
                .max(u32::from(inner.width))
        } else {
            u32::from(inner.width)
        },
        content_height: if node.host_desc.scroll_axes.1 {
            node.host_desc
                .scroll_content_height
                .unwrap_or(natural_height)
                .max(u32::from(inner.height))
        } else {
            u32::from(inner.height)
        },
        viewport_width: u32::from(inner.width),
        viewport_height: u32::from(inner.height),
    };
    if let Some(view) = &node.host_desc.scroll {
        if node.host_desc.scroll_write_metrics && view.state.replace(metrics) != metrics {
            state.metrics_scopes.push(node.scope);
        }
        let content_transform = transform
            .subtract(view.requested.clamp(metrics))
            .add(node.host_desc.scroll_content_offset);
        let content_width = node
            .host_desc
            .scroll_content_area_width
            .unwrap_or(metrics.content_width)
            .min(u32::from(u16::MAX)) as u16;
        let content_height = metrics.content_height.min(u32::from(u16::MAX)) as u16;
        let content_area = Rect {
            x: inner.x,
            y: inner.y,
            width: content_width,
            height: content_height,
        };
        let items: Vec<Item> = node
            .children
            .iter()
            .map(|child| Item {
                layout: child.host_desc.layout,
                measured: measure(child, Axis::Down, content_area, node.host_desc.axis),
            })
            .collect();
        let assigned = assign(Axis::Down, content_area, node.host_desc.layout.gap, &items);
        let start = state.placed.len();
        let content_screen_bottom = i64::from(content_area.y)
            .saturating_add(i64::from(content_area.height))
            .saturating_add(content_transform.y);
        state.scroll_stack.push(ScrollFrame {
            node: parent,
            pinned_bottom: i64::from(viewport_clip.y),
        });
        for (child, child_area) in node.children.iter().zip(assigned.areas) {
            let saved_sticky = state.active_sticky_scroll;
            let (child_transform, next_sticky) = state.place_child_sticky(
                child.host_desc.layout.sticky,
                child_area,
                content_transform,
                content_screen_bottom,
            );
            state.active_sticky_scroll = next_sticky;
            let visible_child = translate(child_area, child_transform);
            lay_out(
                child,
                child_area,
                viewport_clip.intersection(visible_child),
                Some(parent),
                child_transform,
                state,
            );
            state.active_sticky_scroll = saved_sticky;
        }
        state.scroll_stack.pop();
        elevate_scroll_sticky(&mut state.placed, start, parent);
    }
}

/// Stable-partitions `placed[start..]` so nodes stuck to `scroll_parent` paint
/// and hit-test above non-sticky siblings inside that `Scroll`, without ever
/// rising above overlays placed after `Scroll` in an outer `Stack`.
fn elevate_scroll_sticky(placed: &mut [FrameNode], start: usize, scroll_parent: usize) {
    let slice = &placed[start..];
    if !slice.iter().any(|n| n.sticky_scroll == Some(scroll_parent)) {
        return;
    }
    let len = slice.len();
    let mut remap = vec![0usize; len];
    let mut reordered = Vec::with_capacity(len);
    for is_sticky in [false, true] {
        for (offset, node) in slice.iter().enumerate() {
            if (node.sticky_scroll == Some(scroll_parent)) == is_sticky {
                remap[offset] = start + reordered.len();
                reordered.push(node.clone());
            }
        }
    }
    for node in &mut reordered {
        if let Some(p) = &mut node.parent
            && *p >= start
        {
            *p = remap[*p - start];
        }
    }
    placed[start..].clone_from_slice(&reordered);
}

fn translate(area: Rect, transform: Transform) -> Rect {
    let left = i64::from(area.x).saturating_add(transform.x);
    let top = i64::from(area.y).saturating_add(transform.y);
    let right = left.saturating_add(i64::from(area.width));
    let bottom = top.saturating_add(i64::from(area.height));
    let visible_left = left.max(0).min(i64::from(u16::MAX));
    let visible_top = top.max(0).min(i64::from(u16::MAX));
    let visible_right = right.max(0).min(i64::from(u16::MAX));
    let visible_bottom = bottom.max(0).min(i64::from(u16::MAX));
    if visible_right <= visible_left || visible_bottom <= visible_top {
        return Rect::ZERO;
    }
    Rect {
        x: visible_left as u16,
        y: visible_top as u16,
        width: (visible_right - visible_left) as u16,
        height: (visible_bottom - visible_top) as u16,
    }
}

/// Measures auto-sized children and text.
fn measure(node: &Fiber, axis: Axis, room: Rect, parent_axis: Axis) -> u16 {
    let layout = node.host_desc.layout;
    if node.host_desc.scroll.is_some() {
        return if parent_axis == axis {
            match layout.basis {
                Basis::Length(n) => n,
                Basis::Percent(_) | Basis::Auto => 0,
            }
        } else {
            0
        };
    }
    if parent_axis == axis {
        match layout.basis {
            // Fixed-size children measure as their size.
            Basis::Length(n) => return n,
            // What a percentage is a share of is not known until the flex pass.
            Basis::Percent(_) => return 0,
            Basis::Auto => {}
        }
    }
    if let Some(measure) = node.host_desc.measure {
        let (across, down) = measure(&node.host_desc, room.width);
        return if axis == Axis::Down { down } else { across };
    }

    // Containers measure from their children, gaps, and padding.
    if node.children.is_empty() {
        return 0;
    }

    let pad = if axis == Axis::Down {
        layout.pad.down()
    } else {
        layout.pad.across()
    };
    let gaps = layout
        .gap
        .saturating_mul(node.children.len().saturating_sub(1) as u16);

    if node.host_desc.axis == axis {
        let sum: u32 = node
            .children
            .iter()
            .map(|c| u32::from(measure(c, axis, room, node.host_desc.axis)))
            .sum();
        (sum.min(u32::from(u16::MAX)) as u16)
            .saturating_add(gaps)
            .saturating_add(pad)
    } else {
        let largest = node
            .children
            .iter()
            .map(|c| measure(c, axis, room, node.host_desc.axis))
            .max()
            .unwrap_or(0);
        largest.saturating_add(pad)
    }
}

/// Writes refs before layout effects run.
fn write_refs(held: &RuntimeRef) {
    let writes: Vec<(crate::hook::Ref<Option<NodeHandle>>, NodeHandle)> = held
        .borrow()
        .placed
        .iter()
        .filter_map(|p| {
            p.host_desc.node_ref.map(|slot| {
                (
                    slot,
                    NodeHandle {
                        scope: p.scope,
                        nth: p.nth,
                    },
                )
            })
        })
        .collect();
    for (slot, node) in writes {
        *slot.current() = Some(node);
    }
}

/// Runs queued effects and installs their cleanups.
fn run_effects(held: &RuntimeRef, before_paint: bool) {
    let queued = {
        let mut rt = held.borrow_mut();
        if before_paint {
            std::mem::take(&mut rt.layout_effects)
        } else {
            std::mem::take(&mut rt.effects)
        }
    };

    for effect in queued {
        // Ignore replies from previous effect generations.
        let undo = {
            let mut rt = held.borrow_mut();
            let current = generation_of(&rt, effect.scope, effect.slot);
            if current != Some(effect.generation) {
                continue;
            }
            let mut stale_receivers = Vec::new();
            let undo = rt
                .hooks
                .get_mut(&effect.scope)
                .and_then(|h| h.slots.get_mut(effect.slot as usize))
                .and_then(|s| match s {
                    crate::hook::Slot::Effect(e) | crate::hook::Slot::LayoutEffect(e) => {
                        stale_receivers = std::mem::take(&mut e.receivers);
                        e.cleanup.take()
                    }
                    _ => None,
                });
            for receiver_id in stale_receivers {
                rt.receivers.remove(&receiver_id);
            }
            undo
        };
        if let Some(undo) = undo {
            undo();
        }

        held.borrow_mut().running_effect =
            Some((effect.scope, effect.slot, effect.generation, effect.active));
        let cleanup = (effect.run)();
        held.borrow_mut().running_effect = None;

        let mut rt = held.borrow_mut();
        if let Some(crate::hook::Slot::Effect(slot) | crate::hook::Slot::LayoutEffect(slot)) = rt
            .hooks
            .get_mut(&effect.scope)
            .and_then(|hooks| hooks.slots.get_mut(effect.slot as usize))
        {
            slot.cleanup = cleanup;
        }
    }
}

fn generation_of(rt: &Runtime, scope: ScopeId, slot: u16) -> Option<u64> {
    rt.hooks
        .get(&scope)
        .and_then(|h| h.slots.get(slot as usize))
        .and_then(|s| match s {
            crate::hook::Slot::Effect(e) | crate::hook::Slot::LayoutEffect(e) => Some(e.generation),
            _ => None,
        })
}

/// Paints fill first, then the node's own content.
fn paint_one(held: &RuntimeRef, at: usize, cells: &mut Cells) {
    let (desc, area, clip, content, origin, focused, in_sticky) = {
        let rt = held.borrow();
        let node = &rt.placed[at];
        let clip = node.area.intersection(node.clip);
        (
            std::rc::Rc::clone(&node.host_desc),
            node.area,
            clip,
            node.content,
            node.origin,
            rt.focused
                == Some(NodeHandle {
                    scope: node.scope,
                    nth: node.nth,
                }),
            node.sticky_scroll.is_some(),
        )
    };

    if clip.width == 0 || clip.height == 0 {
        return;
    }

    if let Some(fill) = desc.layout.fill {
        for y in clip.top()..clip.bottom() {
            for x in clip.left()..clip.right() {
                if let Some(cell) = cells.cell_mut((x, y)) {
                    if in_sticky {
                        cell.set_symbol(" ");
                    }
                    cell.set_style(fill);
                }
            }
        }
    }

    if let Some(text) = &desc.text {
        paint_text(cells, clip, origin, text, desc.style);
    }

    // Painters can read refs and stores while writing cells.
    if let Some(paint) = &desc.paint {
        let mut brush = Paint::new(cells, area, clip, content, origin, focused);
        paint(&mut brush);
    }
}

fn paint_text(
    cells: &mut Cells,
    clip: Rect,
    origin: (i64, i64),
    text: &str,
    style: ratatui::style::Style,
) {
    let y = origin.1;
    if y < i64::from(clip.y) || y >= i64::from(clip.bottom()) {
        return;
    }
    let y = y as u16;
    let mut x = origin.0;
    for (at, ch) in text.char_indices() {
        let grapheme = &text[at..at + ch.len_utf8()];
        let width = ratatui::text::Span::raw(grapheme).width() as i64;
        if width == 0 {
            continue;
        }
        for offset in 0..width {
            let cell_x = x.saturating_add(offset);
            if cell_x < i64::from(clip.x) || cell_x >= i64::from(clip.right()) {
                continue;
            }
            let Some(cell) = cells.cell_mut((cell_x as u16, y)) else {
                continue;
            };
            cell.set_symbol(if offset == 0 { grapheme } else { "" });
            cell.set_style(style);
        }
        x = x.saturating_add(width);
    }
}

fn inset(area: Rect, pad: crate::layout::Edges) -> Rect {
    Rect {
        x: area.x.saturating_add(pad.left),
        y: area.y.saturating_add(pad.top),
        width: area.width.saturating_sub(pad.across()),
        height: area.height.saturating_sub(pad.down()),
    }
}

/// Preserves focus across frames, falling back to a surviving focusable
/// ancestor if the focused node unmounted (for example, a virtualized card).
fn reconcile_focus(held: &RuntimeRef, previous_placed: &[FrameNode]) {
    let Some(focused) = held.borrow().focused else {
        return;
    };
    let still_placed = {
        let rt = held.borrow();
        crate::event::focusable(&rt, focused)
    };
    if still_placed {
        return;
    }
    let ancestor = {
        let rt = held.borrow();
        crate::event::surviving_focus_ancestor(previous_placed, &rt.placed, focused)
    };
    crate::event::move_focus(held, ancestor);
}

/// Focuses the first eligible auto-focus node once.
fn auto_focus(held: &RuntimeRef) {
    if held.borrow().focused.is_some() {
        return;
    }
    let target = {
        let rt = held.borrow();
        rt.placed
            .iter()
            .enumerate()
            .find(|(_, p)| p.auto_focus && p.focusable)
            .map(|(i, p)| {
                (
                    i,
                    NodeHandle {
                        scope: p.scope,
                        nth: p.nth,
                    },
                )
            })
    };
    if let Some((_index, node)) = target {
        crate::event::move_focus(held, Some(node));
    }
}
