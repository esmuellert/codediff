//! Cross-thread addresses a worker delivers into.

use std::marker::PhantomData;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::runtime::{Runtime, RuntimeSender};
use crate::scope::ScopeId;

/// The address a reply is delivered to: which scope, which effect slot, and
/// which run of that effect.
#[derive(Clone, Copy)]
struct Address {
    scope: ScopeId,
    slot: u16,
    generation: u64,
}

impl Address {
    /// Whether the effect that opened this address is still the current one.
    fn matches(self, rt: &Runtime) -> bool {
        let Some(hooks) = rt.hooks.get(&self.scope) else {
            return false;
        };
        match hooks.slots.get(self.slot as usize) {
            Some(crate::hook::Slot::Effect(e) | crate::hook::Slot::LayoutEffect(e)) => {
                e.generation == self.generation
            }
            _ => false,
        }
    }
}

/// The reply to one request, arriving later.
#[must_use = "a promise with no `then` throws its reply away"]
pub struct Promise<T: Send + 'static> {
    receiver_id: u64,
    _marker: PhantomData<fn(T)>,
}

impl<T: Send + 'static> Promise<T> {
    /// Runs `take` on the UI thread when the reply arrives.
    pub fn then(self, take: impl FnOnce(T) + 'static) {
        let callback: Box<dyn FnOnce(T)> = Box::new(take);
        crate::current::with_mut(|rt| {
            rt.receivers.insert(self.receiver_id, Box::new(callback));
        });
    }
}

/// The delivering end of a [`Promise`], safe to move across threads.
///
/// Carries the effect generation and an atomic liveness flag so stale replies
/// are ignored and worker threads can abort early.
pub struct Resolver<T: Send + 'static> {
    address: Address,
    effect_active: Arc<AtomicBool>,
    sender: RuntimeSender,
    receiver_id: u64,
    _marker: PhantomData<fn(T)>,
}

impl<T: Send + 'static> Resolver<T> {
    /// Delivers `value` to the UI thread and wakes `loom::run`.
    pub fn resolve(self, value: T) -> bool {
        if !self.is_wanted() {
            return false;
        }
        let address = self.address;
        let receiver_id = self.receiver_id;
        let effect_active = Arc::clone(&self.effect_active);
        let mut value = Some(value);
        self.sender.send(Box::new(move || {
            let taken = crate::current::with_mut(|rt| {
                let boxed = rt.receivers.remove(&receiver_id)?;
                (effect_active.load(Ordering::Acquire) && address.matches(rt)).then_some(boxed)
            })
            .flatten();
            if let Some(boxed) = taken
                && let Ok(take) = boxed.downcast::<Box<dyn FnOnce(T)>>()
                && let Some(value) = value.take()
            {
                take(value);
            }
        }))
    }

    pub fn is_wanted(&self) -> bool {
        self.effect_active.load(Ordering::Acquire)
    }
}

/// Replies that keep coming, for a worker or watcher that delivers in pieces.
#[must_use = "an observable with no `subscribe` throws its replies away"]
pub struct Observable<T: Send + 'static> {
    receiver_id: u64,
    _marker: PhantomData<fn(T)>,
}

impl<T: Send + 'static> Observable<T> {
    /// Runs `take` on the UI thread for every delivered piece.
    pub fn subscribe(self, take: impl FnMut(T) + 'static) {
        let callback: Box<dyn FnMut(T)> = Box::new(take);
        crate::current::with_mut(|rt| {
            rt.receivers.insert(self.receiver_id, Box::new(callback));
        });
    }
}

/// The delivering end of an [`Observable`], safe to clone and share across threads.
pub struct Observer<T: Send + 'static> {
    address: Address,
    effect_active: Arc<AtomicBool>,
    open: Arc<AtomicBool>,
    sender: RuntimeSender,
    receiver_id: u64,
    _marker: PhantomData<fn(T)>,
}

impl<T: Send + 'static> Clone for Observer<T> {
    fn clone(&self) -> Self {
        Self {
            address: self.address,
            effect_active: Arc::clone(&self.effect_active),
            open: Arc::clone(&self.open),
            sender: self.sender.clone(),
            receiver_id: self.receiver_id,
            _marker: PhantomData,
        }
    }
}

impl<T: Send + 'static> Observer<T> {
    /// Delivers `value` to the UI thread and wakes `loom::run`.
    pub fn next(&self, value: T) -> bool {
        if !self.is_wanted() {
            return false;
        }
        let address = self.address;
        let receiver_id = self.receiver_id;
        let effect_active = Arc::clone(&self.effect_active);
        let mut value = Some(value);
        self.sender.send(Box::new(move || {
            let boxed = crate::current::with_mut(|rt| {
                if !effect_active.load(Ordering::Acquire) || !address.matches(rt) {
                    rt.receivers.remove(&receiver_id);
                    return None;
                }
                rt.receivers.remove(&receiver_id)
            })
            .flatten();
            let Some(mut boxed) = boxed else {
                return;
            };
            if let Some(take) = boxed.downcast_mut::<Box<dyn FnMut(T)>>()
                && let Some(value) = value.take()
            {
                take(value);
            }
            crate::current::with_mut(|rt| {
                if effect_active.load(Ordering::Acquire) && address.matches(rt) {
                    rt.receivers.insert(receiver_id, boxed);
                }
            });
        }))
    }

    pub fn is_wanted(&self) -> bool {
        self.effect_active.load(Ordering::Acquire) && self.open.load(Ordering::Acquire)
    }

    /// Stops future deliveries for every clone of this observer.
    pub fn complete(self) {
        self.open.store(false, Ordering::Release);
        let receiver_id = self.receiver_id;
        let _ = self.sender.send(Box::new(move || {
            crate::current::with_mut(|rt| {
                rt.receivers.remove(&receiver_id);
            });
        }));
    }
}

/// Opens a one-shot cross-thread address inside the currently running effect.
pub fn promise<T: Send + 'static>() -> (Resolver<T>, Promise<T>) {
    let (address, effect_active, sender, receiver_id) = open();
    (
        Resolver {
            address,
            effect_active,
            sender,
            receiver_id,
            _marker: PhantomData,
        },
        Promise {
            receiver_id,
            _marker: PhantomData,
        },
    )
}

/// Opens a multi-shot cross-thread address inside the currently running effect.
pub fn observable<T: Send + 'static>() -> (Observer<T>, Observable<T>) {
    let (address, effect_active, sender, receiver_id) = open();
    (
        Observer {
            address,
            effect_active,
            open: Arc::new(AtomicBool::new(true)),
            sender,
            receiver_id,
            _marker: PhantomData,
        },
        Observable {
            receiver_id,
            _marker: PhantomData,
        },
    )
}

/// Allocates a receiver slot bound to the currently running effect.
fn open() -> (Address, Arc<AtomicBool>, RuntimeSender, u64) {
    crate::current::with_mut(|rt| {
        let Some((scope, slot, generation, ref effect_active)) = rt.running_effect else {
            panic!(
                "promise and observable open an address for the effect that is running, and no effect is"
            );
        };
        let effect_active = Arc::clone(effect_active);
        let receiver_id = rt.next_receiver_id;
        rt.next_receiver_id += 1;
        if let Some(hooks) = rt.hooks.get_mut(&scope)
            && let Some(crate::hook::Slot::Effect(e) | crate::hook::Slot::LayoutEffect(e)) =
                hooks.slots.get_mut(slot as usize)
        {
            e.receivers.push(receiver_id);
        }
        (
            Address {
                scope,
                slot,
                generation,
            },
            effect_active,
            rt.sender.clone(),
            receiver_id,
        )
    })
    .expect("an effect runs inside a runtime")
}
