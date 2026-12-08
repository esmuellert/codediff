//! The runtime the application owns.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use ratatui::buffer::Buffer as Cells;
use ratatui::layout::Rect;

use crate::component::Component;
use crate::node::Part;
use crate::runtime::{Inbox, Runtime};
use crate::scope::ScopeId;

/// The runtime the application owns. Single-threaded on the UI side, with a
/// cross-thread inbox that `Resolver` and `Observer` deliver into.
pub struct Tree {
    runtime: Rc<RefCell<Runtime>>,
    area: Rect,
}

impl Tree {
    pub fn new<C: Component>(props: C::Props) -> Self {
        let runtime = Rc::new(RefCell::new(Runtime::new()));
        let root = crate::current::enter(&runtime, || {
            let mut rt = runtime.borrow_mut();
            let id = rt.mount(
                Part {
                    key: None,
                    name: C::NAME,
                    type_id: std::any::TypeId::of::<C>(),
                    props: Rc::new(props),
                    render: |props, scope| {
                        let props = props
                            .downcast_ref::<C::Props>()
                            .expect("props of the declared type");
                        C::render(props, scope)
                    },
                    props_equal: None,
                },
                None,
            );
            rt.root = Some(id);
            rt.mark(id);
            id
        });
        let _: ScopeId = root;
        Self {
            runtime,
            area: Rect::ZERO,
        }
    }

    /// Replaces the root's props and redraws it.
    pub fn set_props<C: Component>(&mut self, props: C::Props) {
        crate::current::enter(&self.runtime, || {
            let mut rt = self.runtime.borrow_mut();
            let Some(root) = rt.root else { return };
            if let Some(mounted) = rt.scopes.get_mut(root) {
                mounted.props = Rc::new(props);
            }
            rt.mark(root);
        });
    }

    /// Drains pending cross-thread `Resolver` and `Observer` deliveries on the
    /// UI thread without painting a frame.
    pub fn flush(&mut self) {
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || crate::frame::flush_inbox(&runtime));
    }

    /// Reconciles, lays out, paints, and runs effects.
    pub fn draw(&mut self, cells: &mut Cells, area: Rect) {
        if area != self.area {
            self.area = area;
            self.redraw_all();
        }
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || crate::frame::draw(&runtime, cells, area));
    }

    /// Routes a key to the focused scope, then upward. Returns whether one
    /// listener stopped it.
    pub fn press(&mut self, key: crokey::KeyCombination) -> bool {
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || {
            crate::frame::flush_inbox(&runtime);
            crate::event::route_key(&runtime, key)
        })
    }

    /// Routes pasted text to the focused scope, then upward. Returns whether one
    /// listener stopped it.
    pub fn paste(&mut self, text: &str) -> bool {
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || {
            crate::frame::flush_inbox(&runtime);
            crate::event::route_paste(&runtime, text)
        })
    }

    pub fn mouse(&mut self, event: crossterm::event::MouseEvent) -> bool {
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || {
            crate::frame::flush_inbox(&runtime);
            crate::event::route_mouse(&runtime, event)
        })
    }

    /// Whether anything has been marked for redraw or queued in the inbox since
    /// the last `draw`.
    pub fn needs_draw(&self) -> bool {
        self.runtime.borrow().needs_draw()
    }

    /// How many render-and-layout rounds the last `draw` took. One, unless a
    /// layout effect wrote state.
    pub fn layout_rounds(&self) -> usize {
        self.runtime.borrow().rounds
    }

    /// Mark everything. What a terminal resize does.
    pub fn redraw_all(&mut self) {
        let runtime = Rc::clone(&self.runtime);
        crate::current::enter(&runtime, || runtime.borrow_mut().mark_all());
    }

    /// Whether a component asked to stop. Set by `use_exit`.
    pub fn exiting(&self) -> bool {
        self.runtime.borrow().exit
    }

    /// Pending text queued for the terminal clipboard, if any.
    pub fn clipboard(&self) -> Option<String> {
        self.runtime.borrow().clipboard.clone()
    }

    /// Takes pending text queued for the terminal clipboard, leaving `None`.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.runtime.borrow_mut().clipboard.take()
    }

    pub fn focused_scope(&self) -> Option<ScopeId> {
        self.runtime.borrow().focused.map(|node| node.scope)
    }

    pub(crate) fn inbox(&self) -> Arc<Inbox> {
        Arc::clone(&self.runtime.borrow().inbox)
    }

    pub(crate) fn runtime(&self) -> &Rc<RefCell<Runtime>> {
        &self.runtime
    }
}
