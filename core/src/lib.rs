//! PRISM's core: The child lifecycle and the cgroup each child runs in, the
//! exit guard with its journal and watcher, the logger, the box lock and the
//! line for it, the programs PRISM runs by name, a project's folder as git
//! sees it and the kernel's BPF objects as it tells of them.
//! Every lane stands on these and on nothing else.

pub mod affinity;
pub mod boxlock;
pub mod bpf;
pub mod carry;
pub mod changes;
pub mod child;
pub mod graph;
pub mod guard;
pub mod journal;
pub mod kmsg;
pub mod line;
pub mod log;
pub mod montauk;
pub mod paths;
pub mod sha256;
pub mod table;
pub mod tools;
pub mod tree;
pub mod user;

mod cgroup;
mod sys;

pub use cgroup::{Between, Processes, Spent, Took, threads_beside};
pub use sys::{SIGHUP, SIGINT, SIGKILL, SIGQUIT, SIGTERM, Writes};
