use std::fs;
use std::io;
use std::path::PathBuf;

use prism_core::guard::{self, Cleanup, Replay, Stage, Undo};
use prism_core::log;

use crate::cpus::ROOT;

/// The cpufreq governors of the CPUs under a root.
#[derive(Clone, Debug)]
pub struct Governors {
    root: PathBuf,
}

impl Governors {
    pub fn system() -> Governors {
        Governors::at(ROOT)
    }

    pub fn at(root: impl Into<PathBuf>) -> Governors {
        Governors { root: root.into() }
    }

    /// Each CPU's scaling_governor file, by CPU number.
    fn files(&self) -> Vec<(u32, PathBuf)> {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut files: Vec<(u32, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name();
                let cpu = name.to_str()?.strip_prefix("cpu")?.parse().ok()?;
                let file = entry.path().join("cpufreq/scaling_governor");
                file.exists().then_some((cpu, file))
            })
            .collect();
        files.sort_unstable_by_key(|(cpu, _)| *cpu);
        files
    }

    /// The governors the first CPU offers.
    pub fn available(&self) -> Vec<String> {
        let Some((_, file)) = self.files().into_iter().next() else {
            return Vec::new();
        };
        fs::read_to_string(file.with_file_name("scaling_available_governors"))
            .map(|text| text.split_whitespace().map(String::from).collect())
            .unwrap_or_default()
    }

    /// Each CPU's governor now.
    pub fn current(&self) -> Vec<(u32, String)> {
        self.files()
            .into_iter()
            .filter_map(|(cpu, file)| Some((cpu, fs::read_to_string(file).ok()?.trim().to_string())))
            .collect()
    }

    /// Set every CPU's governor to `gov`, each one's own put back when the
    /// change is restored or dropped and on every way out: The journal holds
    /// each one's own before any is set. None, said in one warning, when the
    /// box has no cpufreq or does not offer `gov`: The governors stay as
    /// they are.
    pub fn set_all(&self, gov: &str) -> io::Result<Option<GovernorChange>> {
        let files = self.files();
        if files.is_empty() {
            log::warn("no cpufreq governor in sysfs; the governor is unchanged");
            return Ok(None);
        }
        let available = self.available();
        if !available.is_empty() && !available.iter().any(|g| g == gov) {
            log::warn(format!(
                "governor '{gov}' is not offered (have: {}); the governor is unchanged",
                available.join(" ")
            ));
            return Ok(None);
        }
        let label = format!("governor {gov}");
        let refused = |cpu: u32, e: io::Error| io::Error::new(e.kind(), format!("cpu{cpu} did not take governor {gov}: {e}"));
        let mut found: Vec<(u32, PathBuf, String)> = Vec::new();
        for (cpu, file) in files {
            let old = fs::read_to_string(&file).map_err(|e| refused(cpu, e))?;
            found.push((cpu, file, old.trim().to_string()));
        }
        let replay: Vec<Replay> =
            found.iter().map(|(_, file, old)| Replay::Write { path: file.clone(), value: old.clone() }).collect();
        let (cpus, cleanup) = guard::hold_with(Stage::Host, &label, &replay, || {
            let mut saved: Vec<(PathBuf, String)> = Vec::new();
            for (cpu, file, old) in found {
                if let Err(e) = fs::write(&file, gov) {
                    put_back(&saved);
                    return Err(refused(cpu, e));
                }
                saved.push((file, old));
            }
            let count = saved.len();
            let undo: Undo = Box::new(move || put_back(&saved));
            Ok((count, undo))
        })?;
        log::info(format!("governor set to {gov} ({cpus} CPUs)"));
        Ok(Some(GovernorChange { cpus, cleanup: Some(cleanup) }))
    }
}

fn put_back(saved: &[(PathBuf, String)]) {
    for (file, old) in saved {
        if let Err(e) = fs::write(file, old) {
            log::warn(format!("{} did not take back {old}: {e}", file.display()));
        }
    }
}

/// A governor change, put back when it is restored or dropped.
pub struct GovernorChange {
    cpus: usize,
    cleanup: Option<Cleanup>,
}

impl GovernorChange {
    pub fn cpus(&self) -> usize {
        self.cpus
    }

    pub fn restore(mut self) {
        self.put_back();
    }

    fn put_back(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            guard::run(cleanup);
            log::info("governor restored");
        }
    }
}

impl Drop for GovernorChange {
    fn drop(&mut self) {
        self.put_back();
    }
}
