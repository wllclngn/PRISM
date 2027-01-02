//! The host-state lane: CPU hotplug for a run's width and the cpufreq
//! governor. Each change registers its undo with the exit guard's host
//! stage, so every way out puts back exactly what the run changed, before a
//! scheduler the run loaded is taken down.
#![forbid(unsafe_code)]

mod cpus;
mod governor;

pub use cpus::{CPU_ROOT, Cpus, Shape, Width, core_counts, model as cpu_model, parse_list};
pub use governor::{GovernorChange, Governors};
