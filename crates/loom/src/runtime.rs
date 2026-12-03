//! What survives a frame: the scope tree, the hook slots, focus, and where
//! every node landed.

use std::any::TypeId;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use ratatui::layout::Rect;

use crate::event::Listeners;
use crate::frame::FrameNode;
use crate::hook::{EffectRun, Hooks};
use crate::node::{NodeHandle, Part};
use crate::scope::{Mounted, ScopeId, Scopes};

pub(crate) type Delivery = Box<dyn FnOnce() + Send>;

type WakeFn = Box<dyn Fn() + Send + Sync>;

/// Coalesces cross-thread wakeups so rapid background deliveries between two
/// frames wake the terminal loop at most once.
pub(crate) struct Wake {
    pending: AtomicBool,
    callback: Mutex<Option<WakeFn>>,
}

impl Wake {
    pub fn new() -> Self {
        Self {
            pending: AtomicBool::new(false),
            callback: Mutex::new(None),
        }
    }

    /// Signals that at least one delivery is waiting.
    pub fn signal(&self) {
        if !self.pending.swap(true, Ordering::AcqRel)
            && let Some(wake) = self.callback.lock().expect("wake mutex").as_ref()
        {
            wake();
        }
    }

    /// Resets the coalesced flag before draining queued deliveries.
    pub fn clear(&self) {
        self.pending.store(false, Ordering::Release);
    }

    pub fn set_callback(&self, callback: Option<WakeFn>) {
        *self.callback.lock().expect("wake mutex") = callback;
        if self.pending.load(Ordering::Acquire)
            && let Some(wake) = self.callback.lock().expect("wake mutex").as_ref()
        {
            wake();
        }
    }
}

/// Cross-thread handle used by `Resolver` and `Observer` to push deliveries
/// onto the owning `Runtime` and wake `loom::run`.
#[derive(Clone)]
pub(crate) struct RuntimeSender {
    queue: Arc<Mutex<Vec<Delivery>>>,
    wake: Arc<Wake>,
}

impl RuntimeSender {
    pub fn send(&self, delivery: Delivery) -> bool {
        self.queue.lock().expect("inbox mutex").push(delivery);
        self.wake.signal();
        true
    }
}

pub(crate) struct Inbox {
    queue: Arc<Mutex<Vec<Delivery>>>,
    wake: Arc<Wake>,
}

impl Inbox {
    fn new() -> (RuntimeSender, Self) {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let wake = Arc::new(Wake::new());
        (
            RuntimeSender {
                queue: Arc::clone(&queue),
                wake: Arc::clone(&wake),
            },
            Self { queue, wake },
        )
    }

    pub fn is_nonempty(&self) -> bool {
        !self.queue.lock().expect("inbox mutex").is_empty()
    }

    pub fn take(&self) -> Vec<Delivery> {
        self.wake.clear();
        std::mem::take(&mut *self.queue.lock().expect("inbox mutex"))
    }
}

pub(crate) struct Runtime {
    pub scopes: Scopes,
    /// Hook slots, in a slab parallel to the scope slab.
    pub hooks: HashMap<ScopeId, Hooks>,
    pub root: Option<ScopeId>,
    /// Which context values each scope offers, and the version of each.
    pub offers: HashMap<ScopeId, Vec<Offer>>,
    /// Every host that got a rectangle last frame, deepest last.
    pub placed: Vec<FrameNode>,
    pub focused: Option<NodeHandle>,
    pub captured: Option<NodeHandle>,
    /// The node whose listener is running, so `capture_pointer` knows what to
    /// capture.
    pub handling: Option<NodeHandle>,
    /// Set by a state write, a store notification, or a resize.
    pub dirty: Vec<ScopeId>,
    /// Effects waiting for the paint to finish.
    pub effects: Vec<EffectRun>,
    /// Effects waiting for layout to finish, run before paint.
    pub layout_effects: Vec<EffectRun>,
    /// Which effect slot is open, so `promise` and `observable` know their
    /// address and liveness flag. `None` outside an effect body.
    pub running_effect: Option<(ScopeId, u16, u64, Arc<AtomicBool>)>,
    /// Cross-thread sender and inbox for `Resolver` and `Observer` deliveries.
    pub sender: RuntimeSender,
    pub inbox: Inbox,
    /// Registered worker reply callbacks owned by active effect runs.
    pub receivers: HashMap<u64, Box<dyn std::any::Any>>,
    pub next_receiver_id: u64,
    /// How many component functions ran during the last frame.
    pub renders: usize,
    /// How many times a component of each name has run, for tests.
    pub renders_by_name: HashMap<&'static str, usize>,
    pub rounds: usize,
    /// Bumped whenever any context value changes, so a memoised reader that
    /// read one knows to run again.
    pub context_version: u64,
    /// Set by `use_exit`'s closure. The loop reads it and stops.
    pub exit: bool,
}

/// One context value a scope offers to everything below it.
pub(crate) struct Offer {
    pub context: TypeId,
    pub value: Rc<dyn std::any::Any>,
    pub version: u64,
}

impl Runtime {
    pub fn new() -> Self {
        let (sender, inbox) = Inbox::new();
        Self {
            scopes: Scopes::new(),
            hooks: HashMap::new(),
            root: None,
            offers: HashMap::new(),
            placed: Vec::new(),
            focused: None,
            captured: None,
            handling: None,
            dirty: Vec::new(),
            effects: Vec::new(),
            layout_effects: Vec::new(),
            running_effect: None,
            sender,
            inbox,
            receivers: HashMap::new(),
            next_receiver_id: 0,
            renders: 0,
            renders_by_name: HashMap::new(),
            rounds: 0,
            context_version: 0,
            exit: false,
        }
    }

    pub fn wake(&self) -> Arc<Wake> {
        Arc::clone(&self.inbox.wake)
    }

    pub fn mount(&mut self, part: Part, parent: Option<ScopeId>) -> ScopeId {
        let id = self.scopes.insert(Mounted {
            name: part.name,
            type_id: part.type_id,
            key: part.key,
            parent,
            children: Vec::new(),
            props: part.props,
            render: part.render,
            props_equal: part.props_equal,
            produced: Rc::new(Vec::new()),
            dirty: true,
            child_dirty: false,
            renders: 0,
            reads: Vec::new(),
        });
        self.hooks.insert(id, Hooks::new());
        if let Some(parent) = parent
            && let Some(up) = self.scopes.get_mut(parent)
        {
            up.children.push(id);
        }
        id
    }

    /// Detaches all children not in `keep`, then unmounts each detached
    /// subtree without repeatedly scanning the parent's sibling list.
    pub fn unmount_children_except(&mut self, parent: ScopeId, keep: &HashSet<ScopeId>) {
        let gone = {
            let Some(mounted) = self.scopes.get_mut(parent) else {
                return;
            };
            let mut gone = Vec::new();
            mounted.children.retain(|child| {
                if keep.contains(child) {
                    true
                } else {
                    gone.push(*child);
                    false
                }
            });
            gone
        };
        for child in gone {
            self.unmount_subtree(child);
        }
    }

    fn unmount_subtree(&mut self, id: ScopeId) {
        let children = self
            .scopes
            .get(id)
            .map(|m| m.children.clone())
            .unwrap_or_default();
        for child in children {
            self.unmount_subtree(child);
        }

        let mut cleanups = Vec::new();
        let mut stale_receivers = Vec::new();
        if let Some(hooks) = self.hooks.remove(&id) {
            hooks.retire(&mut cleanups, &mut stale_receivers);
        }
        for receiver_id in stale_receivers {
            self.receivers.remove(&receiver_id);
        }
        for undo in cleanups {
            undo();
        }
        self.offers.remove(&id);
        self.dirty.retain(|&d| d != id);
        self.effects.retain(|e| e.scope != id);
        self.layout_effects.retain(|e| e.scope != id);
        if self.focused.is_some_and(|f| f.scope == id) {
            self.focused = None;
        }
        if self.captured.is_some_and(|c| c.scope == id) {
            self.captured = None;
        }
        self.scopes.remove(id);
    }

    pub fn name_of(&self, id: ScopeId) -> &'static str {
        self.scopes.get(id).map_or("?", |m| m.name)
    }

    pub fn is_alive(&self, id: ScopeId) -> bool {
        self.scopes.is_alive(id)
    }

    /// Marks `id` dirty and sets `child_dirty` along its clean ancestors so
    /// reconciliation walks straight down to `id` without re-running parents or
    /// clean siblings.
    pub fn mark(&mut self, id: ScopeId) {
        let Some(target) = self.scopes.get_mut(id) else {
            return;
        };
        target.dirty = true;
        let mut at = target.parent;
        while let Some(scope) = at {
            let Some(mounted) = self.scopes.get_mut(scope) else {
                break;
            };
            if mounted.child_dirty {
                break;
            }
            mounted.child_dirty = true;
            at = mounted.parent;
        }
        if !self.dirty.contains(&id) {
            self.dirty.push(id);
        }
    }

    /// Marks all scopes for the next frame.
    pub fn mark_all(&mut self) {
        if let Some(root) = self.root {
            self.mark_subtree(root);
        }
    }

    fn mark_subtree(&mut self, id: ScopeId) {
        self.mark(id);
        let children = self
            .scopes
            .get(id)
            .map(|m| m.children.clone())
            .unwrap_or_default();
        for child in children {
            self.mark_subtree(child);
        }
    }

    pub fn needs_draw(&self) -> bool {
        !self.dirty.is_empty() || self.inbox.is_nonempty()
    }

    pub fn area_of(&self, node: NodeHandle) -> Rect {
        self.placed
            .iter()
            .find(|p| p.scope == node.scope && p.nth == node.nth)
            .map_or(Rect::ZERO, |p| p.area)
    }

    pub fn content_area_of(&self, node: NodeHandle) -> Rect {
        self.placed
            .iter()
            .find(|p| p.scope == node.scope && p.nth == node.nth)
            .map_or(Rect::ZERO, |p| p.content)
    }

    pub fn focused_node(&self) -> Option<NodeHandle> {
        self.focused
    }

    /// Whether `other` is `outer` or sits inside it, by walking the placed
    /// tree upward.
    pub fn node_contains(&self, outer: NodeHandle, other: NodeHandle) -> bool {
        if outer == other {
            return true;
        }
        let Some(start) = self
            .placed
            .iter()
            .position(|p| p.scope == other.scope && p.nth == other.nth)
        else {
            return false;
        };
        let mut at = self.placed[start].parent;
        while let Some(i) = at {
            let up = &self.placed[i];
            if up.scope == outer.scope && up.nth == outer.nth {
                return true;
            }
            at = up.parent;
        }
        false
    }

    /// The nearest offer of `context` at or above `from`, and its version.
    pub fn read_context(
        &self,
        from: ScopeId,
        context: TypeId,
    ) -> Option<(Rc<dyn std::any::Any>, u64)> {
        let mut at = Some(from);
        while let Some(id) = at {
            if let Some(offers) = self.offers.get(&id)
                && let Some(offer) = offers.iter().find(|o| o.context == context)
            {
                return Some((Rc::clone(&offer.value), offer.version));
            }
            at = self.scopes.get(id).and_then(|m| m.parent);
        }
        None
    }

    pub fn listeners_of(&self, node: NodeHandle) -> Option<&Listeners> {
        self.placed
            .iter()
            .find(|p| p.scope == node.scope && p.nth == node.nth)
            .map(|p| &p.listeners)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;

    use super::*;

    #[test]
    fn rapid_background_deliveries_coalesce_wakeups_until_next_frame() {
        let (sender, inbox) = Inbox::new();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_for_cb = Arc::clone(&wakes);
        inbox.wake.set_callback(Some(Box::new(move || {
            wakes_for_cb.fetch_add(1, Ordering::SeqCst);
        })));

        let worker = sender.clone();
        thread::spawn(move || {
            for _ in 0..50 {
                assert!(worker.send(Box::new(|| {})));
            }
        })
        .join()
        .unwrap();

        assert_eq!(
            wakes.load(Ordering::SeqCst),
            1,
            "50 deliveries before a frame must coalesce into a single wakeup"
        );
        assert!(inbox.is_nonempty());
        assert_eq!(inbox.take().len(), 50);
        assert!(!inbox.is_nonempty());

        // After draining the frame, the next background delivery wakes again once.
        thread::spawn(move || {
            for _ in 0..10 {
                assert!(sender.send(Box::new(|| {})));
            }
        })
        .join()
        .unwrap();

        assert_eq!(
            wakes.load(Ordering::SeqCst),
            2,
            "deliveries after a frame must trigger a fresh coalesced wakeup"
        );
        assert_eq!(inbox.take().len(), 10);
    }
}
