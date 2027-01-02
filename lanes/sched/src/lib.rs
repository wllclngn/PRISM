//! The scheduler-arm lane: sched_ext's state as the kernel shows it, a
//! scheduler loaded under the exit guard and taken down again, the unit that
//! runs the box's own scheduler set aside for either, the kernel log
//! watched for an ejection, and a loaded scheduler's BPF maps read from
//! outside it. No scheduler is named here: An arm is the scheduler the
//! kernel names, and eevdf when none is loaded.
#![forbid(unsafe_code)]

pub mod btf;
mod kmsg;
mod load;
pub mod maps;
mod sysfs;
pub mod unit;

pub use kmsg::{DEVICE as KMSG, KernelLog, Watch, ejected_marker};
pub use load::{Eevdf, LoadError, LoadSpec, Loaded, Record, Unloaded, eevdf, load, program_refusal, unload};
pub use sysfs::{SYSFS_ROOT, SchedExt};
