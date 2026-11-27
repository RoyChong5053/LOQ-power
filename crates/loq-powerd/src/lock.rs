//! Poison-tolerant access to the daemon's shared state.
//!
//! A panic while holding a std `RwLock` poisons it, and every later
//! `.expect("state lock poisoned")` would then panic too — turning one
//! misbehaving task into a total state-access outage across the daemon.
//! `recover` unwraps the error and keeps the guard, so a single poisoned
//! access cannot cascade.

use std::sync::PoisonError;

/// Unwrap a lock guard's result, recovering its contents if the lock was poisoned.
///
/// Passed to [`LockResult::unwrap_or_else`](std::sync::LockResult::unwrap_or_else)
/// at every call site so the recovery lives in one place.
pub(crate) fn recover<T>(error: PoisonError<T>) -> T {
    tracing::warn!("state RwLock was poisoned; recovering its contents");
    error.into_inner()
}
