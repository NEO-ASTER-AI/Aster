//! Shared read-only Bot id/name pairs for forms outside `Desktop` receivers.
use std::sync::{OnceLock, RwLock};

static BOT_OPTIONS: OnceLock<RwLock<Vec<(String, String)>>> = OnceLock::new();

pub(crate) fn set_bot_options(items: Vec<(String, String)>) {
    let lock = BOT_OPTIONS.get_or_init(|| RwLock::new(Vec::new()));
    if let Ok(mut guard) = lock.write() {
        *guard = items;
    }
}

pub(crate) fn bot_options() -> Vec<(String, String)> {
    BOT_OPTIONS
        .get()
        .and_then(|lock| lock.read().ok().map(|g| g.clone()))
        .unwrap_or_default()
}
