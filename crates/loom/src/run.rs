//! Mounting a component onto the terminal and keeping it there.

use std::io;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

use crossterm::event::{self, Event};

use crate::runtime::Inbox;
use crate::screen::Screen;
use crate::tree::Tree;

/// What the loop does next, after the application has answered an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Draw if the tree wants it, then wait for the next event.
    Continue,
    /// Give the terminal back, stop, and take it again on resume.
    Suspend,
    /// Leave.
    Quit,
}

pub(crate) enum LoopEvent<E> {
    Wake,
    Input(Event),
    #[cfg(unix)]
    Signal(i32),
    App(E),
}

/// Sender into a [`run_with`] loop's event channel.
pub struct Sender<E> {
    tx: mpsc::Sender<LoopEvent<E>>,
}

impl<E> Clone for Sender<E> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
        }
    }
}

impl<E: Send + 'static> Sender<E> {
    /// Queues an application event onto the terminal loop.
    pub fn send(&self, event: E) -> Result<(), mpsc::SendError<E>> {
        self.tx
            .send(LoopEvent::App(event))
            .map_err(|err| match err.0 {
                LoopEvent::App(event) => mpsc::SendError(event),
                _ => unreachable!("LoopEvent::App wraps the caller event"),
            })
    }
}

/// Receiver consumed by [`run_with`].
pub struct Receiver<E> {
    rx: mpsc::Receiver<LoopEvent<E>>,
    tx: mpsc::Sender<LoopEvent<E>>,
}

/// Creates a channel pair for [`run_with`].
pub fn channel<E>() -> (Sender<E>, Receiver<E>) {
    let (tx, rx) = mpsc::channel();
    (Sender { tx: tx.clone() }, Receiver { rx, tx })
}

struct WakeGuard(Arc<Inbox>);

impl WakeGuard {
    fn attach<E: Send + 'static>(tree: &Tree, tx: &mpsc::Sender<LoopEvent<E>>) -> Self {
        let inbox = tree.inbox();
        let wake_tx = tx.clone();
        inbox.set_waker(Some(Box::new(move || {
            let _ = wake_tx.send(LoopEvent::Wake);
        })));
        Self(inbox)
    }

    fn sync<E: Send + 'static>(&mut self, tree: &Tree, tx: &mpsc::Sender<LoopEvent<E>>) {
        let current = tree.inbox();
        if !Arc::ptr_eq(&self.0, &current) {
            self.0.set_waker(None);
            *self = Self::attach(tree, tx);
        }
    }
}

impl Drop for WakeGuard {
    fn drop(&mut self) {
        self.0.set_waker(None);
    }
}

/// Takes the terminal, mounts `tree`, and draws it until a component calls
/// [`crate::use_exit`] or a termination signal arrives.
pub fn run(tree: &mut Tree) -> io::Result<()> {
    enum Never {}
    let (_tx, rx) = channel::<Never>();
    run_with(tree, rx, |never, _| match never {})
}

/// Takes the terminal, mounts `tree`, and draws it until something stops it.
///
/// Terminal input, Unix termination signals, and cross-thread `Resolver` /
/// `Observer` wakeups are routed internally; `respond` handles application
/// events sent through [`Sender`].
pub fn run_with<E: Send + 'static>(
    tree: &mut Tree,
    events: Receiver<E>,
    mut respond: impl FnMut(E, &mut Tree) -> Flow,
) -> io::Result<()> {
    let mut screen = Screen::open()?;
    let mut wake_guard = WakeGuard::attach(tree, &events.tx);

    spawn_input(events.tx.clone());
    #[cfg(unix)]
    spawn_signals(events.tx.clone());

    loop {
        screen.draw(|cells, area| tree.draw(cells, area))?;
        let mut extra = 0;
        while tree.needs_draw() && !tree.exiting() && extra < 4 {
            screen.draw(|cells, area| tree.draw(cells, area))?;
            extra += 1;
        }
        flush_clipboard(tree, &mut screen)?;
        if tree.exiting() {
            return Ok(());
        }

        let Ok(first) = events.rx.recv() else {
            return Ok(());
        };

        // Drain queued events and cross-thread deliveries before painting the next frame.
        let mut next = Some(first);
        while let Some(item) = next.take() {
            match item {
                LoopEvent::Wake => tree.flush(),
                LoopEvent::Input(input) => deliver_input(tree, &input),
                #[cfg(unix)]
                LoopEvent::Signal(signal) => {
                    crate::restore();
                    std::process::exit(128 + signal);
                }
                LoopEvent::App(event) => {
                    match respond(event, tree) {
                        Flow::Quit => {
                            flush_clipboard(tree, &mut screen)?;
                            return Ok(());
                        }
                        Flow::Suspend => {
                            flush_clipboard(tree, &mut screen)?;
                            #[cfg(unix)]
                            screen.suspend()?;
                            tree.redraw_all();
                        }
                        Flow::Continue => {}
                    }
                    wake_guard.sync(tree, &events.tx);
                }
            }
            if tree.exiting() {
                flush_clipboard(tree, &mut screen)?;
                return Ok(());
            }
            next = events.rx.try_recv().ok();
        }
    }
}

fn flush_clipboard(tree: &mut Tree, screen: &mut Screen) -> io::Result<()> {
    if let Some(text) = tree.take_clipboard() {
        screen.write_clipboard(&text)?;
    }
    Ok(())
}

fn deliver_input(tree: &mut Tree, event: &Event) {
    match event {
        Event::Key(_) => {
            if let Some(key) = press(event) {
                tree.press(key);
            }
        }
        Event::Mouse(mouse) => {
            tree.mouse(*mouse);
        }
        Event::Paste(text) => {
            tree.paste(text);
        }
        Event::Resize(..) => tree.redraw_all(),
        _ => {}
    }
}

fn spawn_thread(name: &str, f: impl FnOnce() + Send + 'static) {
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(f)
        .unwrap_or_else(|e| panic!("the {name} thread starts: {e}"));
}

fn spawn_input<E: Send + 'static>(to_events: mpsc::Sender<LoopEvent<E>>) {
    spawn_thread("input", move || {
        while let Ok(event) = event::read() {
            if to_events.send(LoopEvent::Input(event)).is_err() {
                break;
            }
        }
    });
}

fn press(event: &Event) -> Option<crokey::KeyCombination> {
    use crossterm::event::KeyEventKind;
    match event {
        Event::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            Some(crokey::KeyCombination::from(*key).normalized())
        }
        _ => None,
    }
}

#[cfg(unix)]
fn spawn_signals<E: Send + 'static>(tx: mpsc::Sender<LoopEvent<E>>) {
    use signal_hook::consts::{SIGHUP, SIGQUIT, SIGTERM};
    use signal_hook::iterator::Signals;

    let mut signals = Signals::new([SIGTERM, SIGHUP, SIGQUIT]).expect("signal handlers install");
    spawn_thread("signals", move || {
        for signal in signals.forever() {
            if tx.send(LoopEvent::Signal(signal)).is_err() {
                break;
            }
        }
    });
}
