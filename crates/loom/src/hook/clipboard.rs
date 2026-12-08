//! Writing text to the terminal clipboard without blocking.

/// Handle for queuing terminal clipboard writes via OSC 52.
#[derive(Clone, Copy)]
pub struct Clipboard(());

impl Clipboard {
    /// Queues `text` to be written to the terminal clipboard via OSC 52.
    pub fn write(&self, text: impl Into<String>) {
        super::require_runtime();
        let text = text.into();
        crate::current::with_mut(|rt| rt.clipboard = Some(text));
    }
}

/// Returns a handle that writes text to the terminal clipboard without blocking.
pub fn use_clipboard(scope: &mut crate::scope::Scope) -> Clipboard {
    let _ = scope;
    Clipboard(())
}
