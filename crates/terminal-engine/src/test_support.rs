//! Fault injection for app-core tests, which compile this crate as a dependency.

use super::{Engine, LifecycleUpdate, Session, pty::CheckCollection};
use std::{io, thread};

pub(super) type SpawnSupervisor =
    fn(thread::Builder, Box<dyn FnOnce() + Send>) -> io::Result<thread::JoinHandle<()>>;

/// Injects a thread-creation failure through the normal start path.
pub fn fail_supervisor_spawn(engine: &mut Engine) {
    engine.spawn_supervisor = |_, _| Err(io::Error::other("injected supervisor spawn failure"));
}

/// Substitutes the status check used when a killed child must be collected.
pub fn check_child_collection(engine: &mut Engine, check: CheckCollection) {
    engine.check_collection = check;
}

/// Runs a callback inside a normal snapshot's entry lock.
pub fn collect_while_locked(update: &LifecycleUpdate, callback: impl Fn()) -> Vec<Session> {
    update.collect_sessions(callback)
}
