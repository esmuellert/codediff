//! Non-blocking terminal clipboard writes via `use_clipboard`.

use std::sync::{Arc, Mutex};

use loom::crokey::key;
use loom::testing::Harness;
use loom::{
    Bubble, Column, ColumnProps, Listeners, Node, Resolver, Scope, Text, TextProps, component,
    promise, rsx, use_clipboard, use_effect, use_state,
};

#[component]
fn ClipboardBoard(scope: &mut Scope, resolvers: Arc<Mutex<Vec<Resolver<String>>>>) -> Node {
    let clipboard = use_clipboard(scope);
    let (status, set_status) = use_state(scope, || "idle".to_owned());
    let resolvers = Arc::clone(resolvers);

    use_effect(scope, (), move || {
        clipboard.write("from-effect");
        let (resolver, reply) = promise();
        reply.then(move |text: String| {
            clipboard.write(text.clone());
            set_status.set(text);
        });
        resolvers.lock().unwrap().push(resolver);
    });

    let listeners = Listeners::new()
        .on_key(move |pressed| {
            if pressed == key!(y) {
                clipboard.write("first");
                clipboard.write("from-key");
                Bubble::Stop
            } else {
                Bubble::Continue
            }
        })
        .on_mouse_down(move |_| {
            clipboard.write("from-mouse");
            Bubble::Stop
        });

    rsx! {
        Column {
            focusable: true,
            auto_focus: true,
            listeners,
            ..,
            Text { text: status.into(), .. }
        }
    }
}

#[test]
fn use_clipboard_writes_from_effect_key_mouse_and_promise_and_drains_cleanly() {
    let resolvers = Arc::new(Mutex::new(Vec::new()));
    let mut h = Harness::new::<ClipboardBoard>(
        ClipboardBoardProps {
            resolvers: Arc::clone(&resolvers),
        },
        24,
        1,
    );

    assert_eq!(h.clipboard(), None);
    h.draw();
    assert_eq!(h.clipboard().as_deref(), Some("from-effect"));
    assert_eq!(h.take_clipboard().as_deref(), Some("from-effect"));
    assert_eq!(h.clipboard(), None);

    // Latest write in the same frame wins.
    h.press(key!(y));
    assert_eq!(h.clipboard().as_deref(), Some("from-key"));
    assert_eq!(h.take_clipboard().as_deref(), Some("from-key"));
    assert_eq!(h.clipboard(), None);

    h.click(0, 0);
    assert_eq!(h.take_clipboard().as_deref(), Some("from-mouse"));
    assert_eq!(h.clipboard(), None);

    let resolver = resolvers
        .lock()
        .unwrap()
        .pop()
        .expect("resolver registered");
    assert!(resolver.resolve("from-promise".to_owned()));
    h.flush();
    assert_eq!(h.clipboard().as_deref(), Some("from-promise"));
    assert_eq!(h.take_clipboard().as_deref(), Some("from-promise"));
    assert_eq!(h.clipboard(), None);
    assert_eq!(h.screen_line(0), "from-promise");
}
