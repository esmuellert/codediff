# loom

Terminal UI framework with components, hooks, flexbox layout, and cell painting.

## Runtime and cross-thread wakeup

`loom::Tree` owns the component scope slab, hook storage, focus, layout rectangles, and a cross-thread delivery inbox. Components and hooks run on the UI thread inside `current::enter`.

Inside `use_effect` or `use_layout_effect`, components open typed cross-thread addresses:

- `promise() -> (Resolver<T>, Promise<T>)` for one-shot replies.
- `observable() -> (Observer<T>, Observable<T>)` for multi-chunk streams and long-lived subscriptions.

`Resolver<T: Send + 'static>` is `Send + Sync` and `Observer<T: Send + 'static>` is `Send + Sync + Clone`. Background threads call `resolver.resolve(value)` or `observer.next(chunk)` directly:

1. Each effect run owns an atomic liveness flag (`Arc<AtomicBool>`). Re-running the effect or unmounting its scope flips the flag to `false` immediately so worker threads checking `is_wanted()` abort lock-free without wasting work.
2. Accepted deliveries queue onto `Runtime`'s inbox and coalesce wakeups via an atomic `Wake` flag so bursts of background results between two frames wake `loom::run` once.
3. On the next frame, `loom` drains the inbox on the UI thread inside `current::enter`, runs the registered `Promise::then` or `Observable::subscribe` handler, and marks only the affected `ScopeId` dirty (`child_dirty` along clean ancestors) so clean siblings and parents do not re-render.

`loom::run` owns terminal input reading, Unix termination signal restoration (`SIGTERM`/`SIGHUP`/`SIGQUIT`), and `Tree` wakeup wiring internally; callers that also drive custom external events use `loom::run_with` with `loom::channel()`.
