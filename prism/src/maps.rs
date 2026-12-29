//! A loaded scheduler's maps read over a run: The sched lane's reader of
//! them joined to the bench lane's sampling, here where the lanes meet.
//! Nothing of the scheduler's is asked for the reading: The kernel is.

use std::path::Path;
use std::time::Duration;

use prism_bench::{Mapped, Sample, Sampler, Source, VALUE};
use prism_core::log;
use prism_core::user::{self, User};
use prism_host::Cpus;
use prism_sched::SchedExt;

/// How long lies between two readings of a run's maps.
const PERIOD: Duration = Duration::from_secs(1);

/// The folder of a run's that holds its maps' samples, a file a field.
const DIR: &str = "maps";

/// A run's maps being read.
pub(crate) struct Reading {
    sampler: Option<Sampler>,
    mapped: Vec<Mapped>,
}

/// Every field unread for the one reason `why`.
fn none(mut mapped: Vec<Mapped>, why: String, title: &str) -> Reading {
    log::warn(format!("{title}: no map is read: {why}"));
    for m in &mut mapped {
        m.unread = Some(why.clone());
    }
    Reading { sampler: None, mapped }
}

/// Start reading the fields `words` name of the maps of the scheduler
/// sched_ext runs, once a period, into a file a field under `dir`, each the
/// run's user's. None where the run names no field, and under the kernel's
/// own scheduler, which has no map. A field that cannot be read is said
/// once here and kept with why: The run goes on without it.
pub(crate) fn start(words: &[String], sx: &SchedExt, dir: &Path, me: Option<&User>, title: &str) -> Option<Reading> {
    if words.is_empty() {
        return None;
    }
    sx.ops()?;
    let mut mapped: Vec<Mapped> = words.iter().map(|word| Mapped { of: word.clone(), ..Mapped::default() }).collect();
    let possible = match Cpus::system().possible() {
        Ok(possible) => possible,
        Err(e) => return Some(none(mapped, format!("the CPUs the kernel holds possible: {e}"), title)),
    };
    let (mut reader, unread) = match prism_sched::maps::open(words, &possible) {
        Ok(open) => open,
        Err(why) => return Some(none(mapped, why, title)),
    };
    for (of, why) in unread {
        log::warn(format!("{title}: {} is not read: {why}", words[of]));
        mapped[of].unread = Some(why);
    }
    // Each field that reads has a file, and the reader's place for it among
    // the run's words leads to that file.
    let mut files = Vec::new();
    let mut file_of: Vec<Option<usize>> = vec![None; words.len()];
    for (of, m) in mapped.iter_mut().enumerate().filter(|(_, m)| m.unread.is_none()) {
        let path = dir.join(DIR).join(format!("{}.txt", m.of));
        match user::new_file(&path, me) {
            Ok(file) => {
                file_of[of] = Some(files.len());
                files.push(file);
                m.file = Some(path);
            }
            Err(e) => {
                log::warn(format!("{title}: {} is not read: {}: {e}", m.of, path.display()));
                m.unread = Some(format!("{}: {e}", path.display()));
            }
        }
    }
    if files.is_empty() {
        return Some(Reading { sampler: None, mapped });
    }
    let source: Source = Box::new(move || {
        let held = reader.read().map_err(|e| format!("the kernel gave its maps no longer: {e}"))?;
        Ok(held.into_iter().filter_map(|h| Some(Sample { of: (*file_of.get(h.of)?)?, key: h.key, cpu: h.cpu, value: h.value })).collect())
    });
    match Sampler::start(source, files, PERIOD) {
        Ok(sampler) => Some(Reading { sampler: Some(sampler), mapped }),
        Err(e) => {
            for m in &mut mapped {
                m.file = None;
            }
            Some(none(mapped, format!("the thread that reads them did not start: {e}"), title))
        }
    }
}

impl Reading {
    /// The reading's last, at its run's end: What was read of each field,
    /// with nothing yet said of its samples.
    pub(crate) fn stop(self, title: &str) -> Vec<Mapped> {
        let Reading { sampler, mut mapped } = self;
        let Some(left) = sampler.map(Sampler::stop) else { return mapped };
        if let Some(why) = left.failed {
            log::warn(format!("{title}: its maps were read {} times and no more: {why}", left.asked));
            for m in mapped.iter_mut().filter(|m| m.file.is_some()) {
                m.unread = Some(why.clone());
            }
        }
        mapped
    }
}

/// sublimation's word on each field's samples, where a run took any.
pub(crate) fn said(mut mapped: Vec<Mapped>, title: &str) -> Vec<Mapped> {
    for m in &mut mapped {
        let Some(file) = &m.file else { continue };
        match prism_bench::described(std::slice::from_ref(file), VALUE) {
            Ok(Some(said)) => m.said = Some(said),
            Ok(None) => {
                m.unread.get_or_insert_with(|| "no sample of it was taken".into());
            }
            Err(e) => {
                log::warn(format!("{title}: {} is not summed up: {e}", m.of));
                m.unread.get_or_insert(e);
            }
        }
    }
    mapped
}
