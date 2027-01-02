use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use prism_core::changes::{self, Changes};

pub const SYSFS_ROOT: &str = "/sys/kernel/sched_ext";
/// The file that names the loaded scheduler, which comes and goes with it.
const OPS: &str = "root/ops";

/// sched_ext under a root: /sys/kernel/sched_ext on the box.
#[derive(Clone, Debug)]
pub struct SchedExt {
    root: PathBuf,
}

impl SchedExt {
    pub fn system() -> SchedExt {
        SchedExt::at(SYSFS_ROOT)
    }

    pub fn at(root: impl Into<PathBuf>) -> SchedExt {
        SchedExt { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn read(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.root.join(rel)).ok().map(|s| s.trim().to_string())
    }

    /// The loaded scheduler's ops name: None when sched_ext holds none.
    pub fn ops(&self) -> Option<String> {
        self.read(OPS).filter(|s| !s.is_empty())
    }

    /// The file that names the loaded scheduler.
    pub fn ops_file(&self) -> PathBuf {
        self.root.join(OPS)
    }

    /// sched_ext's own word that what it runs may have changed: The uevent
    /// the kernel sends as a scheduler is added or removed, and under a root
    /// that stands in for the kernel's, a write there.
    pub fn changes(&self) -> Changes {
        Changes::to(&self.ops_file())
    }

    /// enabled, disabled, enabling or disabling: None without sched_ext.
    pub fn state(&self) -> Option<String> {
        self.read("state").filter(|s| !s.is_empty())
    }

    /// The arm the kernel names: The loaded scheduler, eevdf with none.
    pub fn arm(&self) -> String {
        self.ops().unwrap_or_else(|| "eevdf".into())
    }

    /// The kernel's event counters for the loaded scheduler, SCX_EV_ dropped
    /// from each name: What the core counted that no scheduler's own counters
    /// see. They go when the scheduler unloads, so a stop reads them first.
    pub fn events(&self) -> Vec<(String, u64)> {
        let Some(text) = self.read("root/events") else {
            return Vec::new();
        };
        text.lines()
            .filter_map(|line| {
                let (name, value) = line.trim().split_once(char::is_whitespace)?;
                let value = value.trim().parse().ok()?;
                Some((name.strip_prefix("SCX_EV_").unwrap_or(name).to_string(), value))
            })
            .collect()
    }

    /// Whether sched_ext let its scheduler go within `timeout`. This wait
    /// and the two below look as sched_ext itself tells of a change, and
    /// ask no clock.
    pub fn wait_unloaded(&self, timeout: Duration) -> bool {
        changes::wait(&self.ops_file(), timeout, |now| now.is_none())
    }

    /// Whether sched_ext names `ops` within `timeout`.
    pub fn wait_loaded(&self, ops: &str, timeout: Duration) -> bool {
        changes::wait(&self.ops_file(), timeout, |now| now == Some(ops))
    }

    /// Whether sched_ext let `ops` go within `timeout`, for another
    /// scheduler or for none.
    pub fn wait_left(&self, ops: &str, timeout: Duration) -> bool {
        changes::wait(&self.ops_file(), timeout, |now| now != Some(ops))
    }
}
