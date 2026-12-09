//! Fault injection for app-core tests, which compile this crate as a dependency.

use super::{Engine, LifecycleUpdate, Session, pty::CheckCollection};
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

static SUPERVISOR_GATE_CLOSED: AtomicBool = AtomicBool::new(false);

fn gated_spawn(
    builder: thread::Builder,
    work: Box<dyn FnOnce() + Send>,
) -> io::Result<thread::JoinHandle<()>> {
    builder.spawn(move || {
        // The supervisor exists but has not reached its child spawn until the gate opens.
        while SUPERVISOR_GATE_CLOSED.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(5));
        }
        work();
    })
}

/// Holds every supervisor thread before its work starts, until [`release_supervisors`].
pub fn hold_supervisors_before_work(engine: &mut Engine) {
    SUPERVISOR_GATE_CLOSED.store(true, Ordering::Release);
    engine.spawn_supervisor = gated_spawn;
}

/// Opens the gate installed by [`hold_supervisors_before_work`].
pub fn release_supervisors() {
    SUPERVISOR_GATE_CLOSED.store(false, Ordering::Release);
}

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
