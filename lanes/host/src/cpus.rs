use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use prism_core::guard::{self, Cleanup, Replay, Stage, Undo};
use prism_core::log;

pub const ROOT: &str = "/sys/devices/system/cpu";

/// The CPUs a kernel list such as `0-3,8,10-11` names, in its order.
pub fn parse_list(text: &str) -> Vec<u32> {
    let mut cpus = Vec::new();
    for part in text.trim().split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    cpus.extend(a..=b);
                }
            }
            None => {
                if let Ok(n) = part.parse() {
                    cpus.push(n);
                }
            }
        }
    }
    cpus
}

/// The widths a sweep runs at: Each power of two from 2 to 64 the box
/// holds, and the box's own count.
pub fn core_counts(max: usize) -> Vec<usize> {
    let mut points: Vec<usize> = [2, 4, 8, 16, 32, 64].into_iter().filter(|&n| n <= max).collect();
    if !points.contains(&max) {
        points.push(max);
    }
    points.sort_unstable();
    points
}

/// The CPUs under a root: /sys/devices/system/cpu on the box.
#[derive(Clone, Debug)]
pub struct Cpus {
    root: PathBuf,
}

/// How a machine's online CPUs lie, as its kernel shows them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// The CPUs online.
    pub cpus: usize,
    /// The most threads one core has: 1 where the kernel names no sibling.
    pub threads: usize,
    /// The level of the caches below, the highest the kernel shows: 0 where
    /// it shows none.
    pub level: u32,
    /// Each cache of that level by the CPUs that share it, as the kernel
    /// lists them, in the order of each one's first CPU.
    pub caches: Vec<String>,
    /// The NUMA nodes: 1 where the kernel shows none.
    pub nodes: usize,
}

impl Cpus {
    pub fn system() -> Cpus {
        Cpus::at(ROOT)
    }

    pub fn at(root: impl Into<PathBuf>) -> Cpus {
        Cpus { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn possible(&self) -> io::Result<Vec<u32>> {
        Ok(parse_list(&fs::read_to_string(self.root.join("possible"))?))
    }

    pub fn online(&self) -> io::Result<Vec<u32>> {
        Ok(parse_list(&fs::read_to_string(self.root.join("online"))?))
    }

    fn online_file(&self, cpu: u32) -> PathBuf {
        self.root.join(format!("cpu{cpu}/online"))
    }

    /// How the online CPUs lie: The threads a core, each cache of the
    /// highest level with the CPUs that share it, and the NUMA nodes beside
    /// the CPUs' own tree. What the kernel does not show reads as the least
    /// it can be, and only the online list's absence is an error.
    pub fn shape(&self) -> io::Result<Shape> {
        let online = self.online()?;
        let read = |cpu: u32, file: &str| fs::read_to_string(self.root.join(format!("cpu{cpu}/{file}"))).map(|text| text.trim().to_string());
        let mut shape = Shape { cpus: online.len(), threads: 1, nodes: 1, ..Shape::default() };
        // The highest level any CPU shows, and each CPU's cache of it.
        let mut shared: Vec<(u32, String)> = Vec::new();
        for &cpu in &online {
            if let Ok(siblings) = read(cpu, "topology/thread_siblings_list") {
                shape.threads = shape.threads.max(parse_list(&siblings).len());
            }
            let indexes = fs::read_dir(self.root.join(format!("cpu{cpu}/cache"))).into_iter().flatten().flatten();
            for index in indexes.map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("index")) {
                let (Ok(level), Ok(list)) = (read(cpu, &format!("cache/{index}/level")), read(cpu, &format!("cache/{index}/shared_cpu_list"))) else { continue };
                if let Ok(level) = level.parse::<u32>() {
                    shared.push((level, list));
                }
            }
        }
        shape.level = shared.iter().map(|(level, _)| *level).max().unwrap_or(0);
        for (_, list) in shared.into_iter().filter(|(level, _)| *level == shape.level) {
            if !shape.caches.contains(&list) {
                shape.caches.push(list);
            }
        }
        shape.caches.sort_by_key(|list| parse_list(list).first().copied());
        let nodes = self.root.parent().map(|above| above.join("node")).and_then(|dir| fs::read_dir(dir).ok());
        let named = |name: &str| name.strip_prefix("node").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let counted = nodes.into_iter().flatten().flatten().filter(|entry| named(&entry.file_name().to_string_lossy())).count();
        shape.nodes = counted.max(1);
        Ok(shape)
    }

    /// Whether `cpu` is online, read without privilege. A CPU with no online
    /// file cannot be taken offline, and the kernel's online list says.
    pub fn is_online(&self, cpu: u32) -> bool {
        match fs::read_to_string(self.online_file(cpu)) {
            Ok(text) => text.trim() == "1",
            Err(_) => self.online().map(|list| list.contains(&cpu)).unwrap_or(cpu == 0),
        }
    }

    /// Put `cpu` online or offline. The state is read first, so a CPU already
    /// there costs no write.
    pub fn set_online(&self, cpu: u32, online: bool) -> io::Result<()> {
        if self.is_online(cpu) == online {
            return Ok(());
        }
        fs::write(self.online_file(cpu), if online { "1" } else { "0" })
    }

    /// Keep the first `n` possible CPUs online and take the rest offline. A
    /// CPU already offline is left as found. The CPUs taken come back when
    /// the width is restored or dropped, and on every way out: The journal
    /// holds each one's return before it goes.
    pub fn width(&self, n: usize) -> io::Result<Width> {
        let possible = self.possible()?;
        let cpus = self.clone();
        let label = format!("width of {n} CPUs");
        let going: Vec<u32> = possible.iter().skip(n).copied().filter(|&cpu| cpus.is_online(cpu)).collect();
        let replay: Vec<Replay> =
            going.iter().map(|&cpu| Replay::Write { path: cpus.online_file(cpu), value: "1".to_string() }).collect();
        let (taken, cleanup) = guard::hold_with(Stage::Host, &label, &replay, || {
            let mut taken = Vec::new();
            for &cpu in &going {
                if let Err(e) = cpus.set_online(cpu, false) {
                    bring_back(&cpus, &taken);
                    return Err(io::Error::new(e.kind(), format!("cpu{cpu} did not go offline: {e}")));
                }
                taken.push(cpu);
            }
            let (back, list) = (cpus.clone(), taken.clone());
            let undo: Undo = Box::new(move || bring_back(&back, &list));
            Ok((taken, undo))
        })?;
        Ok(Width { taken, cleanup: Some(cleanup) })
    }
}

fn bring_back(cpus: &Cpus, taken: &[u32]) {
    for &cpu in taken {
        if let Err(e) = cpus.set_online(cpu, true) {
            log::warn(format!("cpu{cpu} did not come back online: {e}"));
        }
    }
}

/// A run's width: The CPUs it took offline, brought back when it is restored
/// or dropped.
pub struct Width {
    taken: Vec<u32>,
    cleanup: Option<Cleanup>,
}

impl Width {
    pub fn taken(&self) -> &[u32] {
        &self.taken
    }

    pub fn restore(mut self) {
        self.put_back();
    }

    fn put_back(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            guard::run(cleanup);
        }
    }
}

impl Drop for Width {
    fn drop(&mut self) {
        self.put_back();
    }
}
