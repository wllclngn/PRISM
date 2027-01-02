//! A pass of an arm unread: What each cell's draws and timed runs left, as
//! the folder they wrote under keeps it, so the machine that reads a pass
//! need not be the one that ran it. A guest runs a bench file's cells and
//! the box takes their readings. Every path is kept from the pass's folder
//! and read under whatever folder holds it now, and none steps outside it.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use prism_core::child::Left;
use serde::{Deserialize, Serialize};

use crate::engine::Run;
use crate::results::Mapped;

/// The file a pass is kept in, at its folder's root.
pub const PASS: &str = "pass.json";

/// The machine a pass ran on, as its kernel showed it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Machine {
    /// The kernel's release.
    pub release: String,
    /// The CPUs online.
    pub cpus: usize,
    /// The most threads one core has.
    pub threads: usize,
    /// The level of the caches below, the highest the kernel showed.
    pub level: u32,
    /// Each cache of that level by the CPUs that share it, as the kernel
    /// lists them.
    pub caches: Vec<String>,
    /// The NUMA nodes.
    pub nodes: usize,
}

impl Machine {
    /// The machine in a line of a report or a log.
    pub fn said(&self) -> String {
        let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let caches = match self.caches.len() {
            0 => "no cache shown".to_string(),
            n => format!("{} ({})", plural(n, &format!("L{}", self.level), &format!("L{}s", self.level)), self.caches.join(" and ")),
        };
        format!(
            "Linux {}, {}, {} a core, {caches}, {}",
            self.release,
            plural(self.cpus, "CPU", "CPUs"),
            plural(self.threads, "thread", "threads"),
            plural(self.nodes, "NUMA node", "NUMA nodes")
        )
    }
}

/// One arm's pass over a bench's cells, with no reading taken.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unread {
    /// The machine it ran on.
    pub machine: Machine,
    /// The scheduler its kernel named as the pass began, eevdf for none.
    pub scheduler: String,
    /// Each cell it came to, in the order they ran.
    pub cells: Vec<UnreadCell>,
    /// Why its arm stopped holding, where it did: No cell ran after.
    pub ejected: Option<String>,
}

/// One cell of a pass.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadCell {
    pub cell: String,
    /// Why it did not run.
    pub skipped: Option<String>,
    pub draws: Vec<UnreadDraw>,
    /// Its timed runs, in order.
    pub iterations: Vec<Kept>,
}

/// One recorded draw of a cell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadDraw {
    /// How many CPUs its load ran on.
    pub load: usize,
    /// The CPU montauk had alone.
    pub drain: Option<u32>,
    /// The CPU montauk was pinned to, the draw's affinity its own.
    pub pinned: Option<u32>,
    /// Why montauk recorded nothing: None once it attached.
    pub not_recorded: Option<String>,
    /// The threads that ran beside PRISM as the draw began, none of them of
    /// the load it went on to start.
    pub beside: Vec<u32>,
    /// Which of the ports the pass was given its capture left the machine
    /// by, from 0, where it was kept in no file of the draw's folder.
    pub stream: Option<usize>,
    /// How montauk ended at its stop, where that was not an exit of 0.
    pub montauk: Option<String>,
    pub ran: Kept,
}

/// One run of a cell as its folder keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    /// Its folder, from the pass's.
    pub dir: String,
    /// Each series by name, as the files its processes printed into.
    pub series: BTreeMap<String, Vec<String>>,
    pub failures: Vec<String>,
    /// Each series by name, as the pids of the processes that printed it.
    pub pids: BTreeMap<String, Vec<u32>>,
    pub outputs: Vec<String>,
    pub statuses: BTreeMap<String, Vec<i64>>,
    /// What its processes left running outside their groups, each by its
    /// pid and its name.
    pub left: Vec<(u32, String)>,
    /// Why its arm stopped holding while it ran, where it did.
    pub gone: Option<String>,
    /// What it read of each field of its scheduler's maps, in the order the
    /// run names them.
    #[serde(default)]
    pub mapped: Vec<KeptMap>,
    /// How many milliseconds it took, from its rest to its end.
    #[serde(default)]
    pub took_ms: Option<u64>,
}

/// One field of a scheduler's map as a run's folder keeps what was read of
/// it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptMap {
    /// The field as the run names it: MAP or MAP.FIELD.
    pub of: String,
    /// The file of its samples, where any was taken.
    pub file: Option<String>,
    /// Why it was not read, or not to the run's end.
    pub unread: Option<String>,
}

/// `path` from `root`, as a pass keeps it: An error where it lies outside.
fn from_root(path: &Path, root: &Path) -> Result<String, String> {
    let rel = path.strip_prefix(root).map_err(|_| format!("{} lies outside the pass's folder {}", path.display(), root.display()))?;
    rel.to_str().map(String::from).ok_or_else(|| format!("{} is no name a pass keeps", path.display()))
}

/// A path a pass kept, under `root`: An error for one that would step
/// outside it, which no pass PRISM kept holds.
fn under(rel: &str, root: &Path) -> Result<PathBuf, String> {
    let inside = Path::new(rel).components().all(|part| matches!(part, Component::Normal(_)));
    match inside {
        true => Ok(root.join(rel)),
        false => Err(format!("'{rel}' steps outside the pass's folder {}", root.display())),
    }
}

impl Kept {
    /// What `run` left in `dir`, a folder of the pass at `root`, with why
    /// its arm left during it.
    pub fn of(run: &Run, dir: &Path, root: &Path, gone: Option<String>) -> Result<Kept, String> {
        let each = |paths: &[PathBuf]| paths.iter().map(|path| from_root(path, root)).collect::<Result<Vec<_>, _>>();
        let mut series = BTreeMap::new();
        for (name, files) in &run.series {
            series.insert(name.clone(), each(files)?);
        }
        Ok(Kept {
            dir: from_root(dir, root)?,
            series,
            failures: run.failures.clone(),
            pids: run.pids.clone(),
            outputs: each(&run.outputs)?,
            statuses: run.statuses.clone(),
            left: run.left.iter().map(|left| (left.pid, left.name.clone())).collect(),
            gone,
            mapped: Vec::new(),
            took_ms: None,
        })
    }

    /// It with what its run read of its scheduler's maps, each field's
    /// samples a file of the pass at `root`.
    pub fn with_maps(mut self, read: &[Mapped], root: &Path) -> Result<Kept, String> {
        self.mapped = read
            .iter()
            .map(|m| Ok(KeptMap { of: m.of.clone(), file: m.file.as_deref().map(|file| from_root(file, root)).transpose()?, unread: m.unread.clone() }))
            .collect::<Result<_, String>>()?;
        Ok(self)
    }

    /// What its run read of its scheduler's maps, each field's samples
    /// under `root` with nothing yet said of them: One whose file would
    /// step outside the pass is unread.
    pub fn maps(&self, root: &Path) -> Vec<Mapped> {
        self.mapped
            .iter()
            .map(|kept| match kept.file.as_deref().map(|file| under(file, root)).transpose() {
                Ok(file) => Mapped { of: kept.of.clone(), file, said: None, unread: kept.unread.clone() },
                Err(why) => Mapped { of: kept.of.clone(), file: None, said: None, unread: Some(why) },
            })
            .collect()
    }

    /// Its folder under `root`.
    pub fn dir(&self, root: &Path) -> Result<PathBuf, String> {
        under(&self.dir, root)
    }

    /// The run it keeps, its files under `root`, where the pass lies now.
    pub fn run(&self, root: &Path) -> Result<Run, String> {
        let each = |names: &[String]| names.iter().map(|name| under(name, root)).collect::<Result<Vec<_>, _>>();
        let mut series = BTreeMap::new();
        for (name, files) in &self.series {
            series.insert(name.clone(), each(files)?);
        }
        Ok(Run {
            series,
            failures: self.failures.clone(),
            pids: self.pids.clone(),
            outputs: each(&self.outputs)?,
            statuses: self.statuses.clone(),
            left: self.left.iter().map(|(pid, name)| Left { pid: *pid, name: name.clone() }).collect(),
        })
    }
}

impl Unread {
    /// The pass whose folder is `root`.
    pub fn read(root: &Path) -> Result<Unread, String> {
        let path = root.join(PASS);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{} is no pass PRISM kept: {e}", path.display()))
    }

    /// As its file holds it.
    pub fn text(&self) -> String {
        format!("{}\n", serde_json::to_string_pretty(self).unwrap_or_default())
    }
}
