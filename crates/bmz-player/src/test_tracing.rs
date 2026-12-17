use std::sync::OnceLock;
use tracing::{Dispatch, Subscriber, subscriber::NoSubscriber};

/// Runs `run` with `subscriber` as this thread's default, so its events can be captured
/// even while other tests run in parallel and hit the same `tracing` callsites.
///
/// `tracing-core` caches each callsite's interest process-wide. While at most one
/// dispatcher is alive it recomputes that interest from the *calling thread's* default
/// dispatcher only. A parallel test without a subscriber that reaches a callsite first
/// therefore caches "never" for every thread, and a thread-local capture then silently
/// loses the event. Keeping two dispatchers alive for the whole process makes every
/// computation consult all live dispatchers, so the callsite is cached as "sometimes" and
/// each event is still filtered by the current thread's own subscriber.
pub(crate) fn with_subscriber<T>(
    subscriber: impl Subscriber + Send + Sync + 'static,
    run: impl FnOnce() -> T,
) -> T {
    static KEEP_INTEREST_PER_THREAD: OnceLock<[Dispatch; 2]> = OnceLock::new();
    KEEP_INTEREST_PER_THREAD.get_or_init(|| {
        [Dispatch::new(NoSubscriber::default()), Dispatch::new(NoSubscriber::default())]
    });
    tracing::subscriber::with_default(subscriber, run)
}
