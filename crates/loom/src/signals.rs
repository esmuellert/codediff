//! Forwards Unix termination signals into [`crate::run_with`] so the terminal
//! is always restored before the process exits.

#[cfg(unix)]
use std::sync::mpsc::Sender;
#[cfg(unix)]
use std::thread;

#[cfg(unix)]
use crate::run::LoopEvent;

#[cfg(unix)]
pub(crate) fn spawn<E: Send + 'static>(tx: Sender<LoopEvent<E>>) {
    use signal_hook::consts::{SIGHUP, SIGQUIT, SIGTERM};
    use signal_hook::iterator::Signals;

    let mut signals = Signals::new([SIGTERM, SIGHUP, SIGQUIT]).expect("signal handlers install");
    thread::Builder::new()
        .name("signals".to_owned())
        .spawn(move || {
            for signal in signals.forever() {
                if tx.send(LoopEvent::Signal(signal)).is_err() {
                    break;
                }
            }
        })
        .expect("the signal thread starts");
}
