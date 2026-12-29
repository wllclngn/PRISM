//! Where a thread runs.

use std::io;
use std::marker::PhantomData;

use crate::{log, sys};

/// The calling thread held to a set of CPUs until this drops, when it may run
/// where it could before. It is the thread's own, so it stays on it.
pub struct Pinned {
    was: Vec<u32>,
    _thread: PhantomData<*const ()>,
}

impl Pinned {
    /// Hold the calling thread to `cpus`, and what it starts after with it.
    pub fn to(cpus: &[u32]) -> io::Result<Pinned> {
        let was = sys::thread_cpus()?;
        sys::pin_thread(cpus)?;
        Ok(Pinned { was, _thread: PhantomData })
    }
}

impl Drop for Pinned {
    fn drop(&mut self) {
        // The kernel names a thread's CPUs among those online alone, and a
        // thread held to that list stays off every CPU that comes online
        // after. So the thread is given every CPU, and held again only where
        // that is not what it had: Where it was held to some before this.
        if let Err(e) = sys::free_thread() {
            log::warn(format!("PRISM stays on the CPUs it was held to: {e}"));
            return;
        }
        if sys::thread_cpus().is_ok_and(|every| every == self.was) {
            return;
        }
        if let Err(e) = sys::pin_thread(&self.was) {
            log::warn(format!("PRISM may run on every CPU, where it was held to some: {e}"));
        }
    }
}

/// The CPUs the calling thread may run on, in order.
pub fn own_cpus() -> io::Result<Vec<u32>> {
    sys::thread_cpus()
}

/// Hold the thread `tid`, of this process or of another the caller may
/// signal, to the one CPU `cpu`.
pub fn hold(tid: u32, cpu: u32) -> io::Result<()> {
    sys::pin_task(tid, cpu)
}
