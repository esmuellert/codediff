//! Cross-thread `Resolver` and `Observer` delivery, cancellation, and wakeup coalescing.

use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex, mpsc};
use std::thread;

use loom::testing::Harness;
use loom::{
    Column, ColumnProps, Node, Observer, Resolver, Scope, Text, TextProps, Tree, component,
    observable, promise, rsx, use_effect, use_state,
};
use ratatui::buffer::Buffer as Cells;
use ratatui::layout::Rect;

#[component]
fn Sibling(scope: &mut Scope) -> Node {
    let _ = scope;
    rsx! { Text { text: "sibling".into(), .. } }
}

#[component]
fn PromiseChild(
    scope: &mut Scope,
    query: u32,
    resolvers: Arc<Mutex<Vec<Resolver<String>>>>,
) -> Node {
    let query = *query;
    let (text, set_text) = use_state(scope, || "loading".to_owned());
    let resolvers = Arc::clone(resolvers);
    use_effect(scope, query, move || {
        let (resolver, reply) = promise();
        reply.then(move |next| set_text.set(next));
        resolvers.lock().unwrap().push(resolver);
    });
    rsx! { Text { text: text.into(), .. } }
}

#[component]
fn PromiseRoot(
    scope: &mut Scope,
    mounted: bool,
    query: u32,
    resolvers: Arc<Mutex<Vec<Resolver<String>>>>,
) -> Node {
    let _ = scope;
    let child = if *mounted {
        rsx! { PromiseChild { query: *query, resolvers: Arc::clone(resolvers) } }
    } else {
        Node::Empty
    };
    rsx! {
        Column {
            Sibling {}
            { child }
        }
    }
}

#[test]
fn cross_thread_resolver_updates_only_target_scope_without_rerendering_sibling() {
    let resolvers = Arc::new(Mutex::new(Vec::new()));
    let mut h = Harness::new::<PromiseRoot>(
        PromiseRootProps {
            mounted: true,
            query: 1,
            resolvers: Arc::clone(&resolvers),
        },
        20,
        2,
    );
    assert_eq!(h.screen(), vec!["sibling", "loading"]);
    assert!(!h.needs_draw());
    let sibling_renders = h.render_count_of("Sibling");
    let root_renders = h.render_count_of("PromiseRoot");

    let resolver = resolvers
        .lock()
        .unwrap()
        .pop()
        .expect("resolver registered");
    thread::spawn(move || {
        assert!(resolver.is_wanted());
        assert!(resolver.resolve("resolved-1".to_owned()));
    })
    .join()
    .unwrap();

    assert!(h.needs_draw());
    assert_eq!(h.screen(), vec!["sibling", "resolved-1"]);
    assert_eq!(
        h.render_count_of("Sibling"),
        sibling_renders,
        "clean sibling scope must not re-render when a child promise resolves"
    );
    assert_eq!(
        h.render_count_of("PromiseRoot"),
        root_renders,
        "clean ancestor scope reuses its fiber while reconciling a dirty descendant"
    );
    assert!(!h.needs_draw());
}

#[test]
fn resolver_is_cancelled_immediately_when_effect_reruns_or_scope_unmounts() {
    let resolvers = Arc::new(Mutex::new(Vec::new()));
    let mut h = Harness::new::<PromiseRoot>(
        PromiseRootProps {
            mounted: true,
            query: 1,
            resolvers: Arc::clone(&resolvers),
        },
        20,
        2,
    );
    h.draw();
    let first = resolvers.lock().unwrap().remove(0);
    assert!(first.is_wanted());

    // Changing `query` queues a new effect run and immediately invalidates `first`.
    h.set_props::<PromiseRoot>(PromiseRootProps {
        mounted: true,
        query: 2,
        resolvers: Arc::clone(&resolvers),
    });
    h.draw();
    assert!(
        !first.is_wanted(),
        "stale effect generation must flip is_wanted() to false"
    );
    assert!(
        !first.resolve("stale".to_owned()),
        "stale resolver must refuse delivery"
    );

    let second = resolvers.lock().unwrap().remove(0);
    assert!(second.is_wanted());

    // Unmounting `PromiseChild` immediately invalidates `second` across threads.
    let (checked_tx, checked_rx) = mpsc::channel();
    h.set_props::<PromiseRoot>(PromiseRootProps {
        mounted: false,
        query: 2,
        resolvers: Arc::clone(&resolvers),
    });
    h.draw();

    thread::spawn(move || {
        checked_tx
            .send((
                second.is_wanted(),
                second.resolve("after-unmount".to_owned()),
            ))
            .unwrap();
    })
    .join()
    .unwrap();

    assert_eq!(checked_rx.recv().unwrap(), (false, false));
    assert_eq!(h.screen(), vec!["sibling", ""]);
}

#[component]
fn StreamView(scope: &mut Scope, observers: Arc<Mutex<Vec<Observer<u32>>>>) -> Node {
    let (items, set_items) = use_state(scope, Vec::<u32>::new);
    let observers = Arc::clone(observers);
    use_effect(scope, (), move || {
        let (observer, stream) = observable();
        stream.subscribe(move |piece| {
            set_items.update(|list| list.push(piece));
        });
        observers.lock().unwrap().push(observer);
    });
    let text: Rc<str> = items
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",")
        .into();
    rsx! { Text { text, .. } }
}

#[test]
fn cross_thread_observer_delivers_chunks_in_order_and_stops_after_complete() {
    let observers = Arc::new(Mutex::new(Vec::new()));
    let mut h = Harness::new::<StreamView>(
        StreamViewProps {
            observers: Arc::clone(&observers),
        },
        24,
        1,
    );
    h.draw();
    let observer = observers
        .lock()
        .unwrap()
        .pop()
        .expect("observer registered");
    let observer_clone = observer.clone();

    let ready = Arc::new(Barrier::new(2));
    let proceed = Arc::new(Barrier::new(2));
    let r2 = Arc::clone(&ready);
    let p2 = Arc::clone(&proceed);
    let handle = thread::spawn(move || {
        assert!(observer.next(1));
        assert!(observer.next(2));
        r2.wait();
        p2.wait();
        observer.complete();
        assert!(!observer_clone.is_wanted());
        assert!(!observer_clone.next(99));
    });

    ready.wait();
    assert_eq!(h.screen_line(0), "1,2");
    proceed.wait();
    handle.join().unwrap();
    h.draw();
    assert_eq!(h.screen_line(0), "1,2");
}

#[test]
fn rapid_background_deliveries_coalesce_wakeups_until_next_frame() {
    let observers = Arc::new(Mutex::new(Vec::new()));
    let mut tree = Tree::new::<StreamView>(StreamViewProps {
        observers: Arc::clone(&observers),
    });
    let area = Rect::new(0, 0, 80, 1);
    let mut cells = Cells::empty(area);
    tree.draw(&mut cells, area);

    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_for_cb = Arc::clone(&wakes);
    tree.on_wake(move || {
        wakes_for_cb.fetch_add(1, Ordering::SeqCst);
    });

    let observer = observers
        .lock()
        .unwrap()
        .pop()
        .expect("observer registered");
    let worker_obs = observer.clone();
    thread::spawn(move || {
        for i in 0..50 {
            assert!(worker_obs.next(i));
        }
    })
    .join()
    .unwrap();

    assert_eq!(
        wakes.load(Ordering::SeqCst),
        1,
        "50 deliveries before a frame must coalesce into a single wakeup"
    );

    tree.draw(&mut cells, area);
    assert!(!tree.needs_draw());

    // After draining the frame, the next background delivery wakes again once.
    thread::spawn(move || {
        for i in 50..60 {
            assert!(observer.next(i));
        }
    })
    .join()
    .unwrap();

    assert_eq!(
        wakes.load(Ordering::SeqCst),
        2,
        "deliveries after a frame must trigger a fresh coalesced wakeup"
    );
}
