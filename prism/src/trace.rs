//! prism suite trace: Each step under a montauk recording of the files its
//! tree opens, renames and removes, and what that shows that no project's
//! file says. The step starts through a link to env(1) under a name no other
//! process has, so montauk follows its tree and nothing else on the box.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use prism_capture::files::{self, Files};
use prism_capture::{Recorder, Recording};
use prism_core::{log, paths};
use prism_core::tools::{self, SUBLIMATION};
use prism_core::user::User;
use prism_suite::graph::Suite;
use prism_suite::run::Ran;
use prism_suite::trace::{self, Finding, Shared};

use crate::json::Json;

/// How often montauk writes a snapshot beside a step's recording, which
/// nobody reads here.
const SNAPSHOT_MS: u32 = 10_000;

/// The recordings of one traced run.
pub struct Tracer {
    montauk: OsString,
    env: PathBuf,
    /// The run's own folder: Each recording lies in it while it is read.
    folder: PathBuf,
    me: User,
    seen: Mutex<BTreeMap<usize, Result<Files, String>>>,
}

impl Tracer {
    /// What a trace needs is asked for ahead of the first step.
    pub fn new(folder: &Path, me: &User) -> Result<Tracer, String> {
        let on_path = |program: &str| tools::on_path(program).ok_or_else(|| format!("prism suite trace takes {program}, which is not on PATH"));
        let (montauk, env) = (tools::montauk("prism suite trace records each step with it")?, on_path("env")?);
        on_path(SUBLIMATION)?;
        Ok(Tracer { montauk: montauk.into_os_string(), env, folder: folder.to_path_buf(), me: me.clone(), seen: Mutex::new(BTreeMap::new()) })
    }

    fn seen(&self) -> MutexGuard<'_, BTreeMap<usize, Result<Files, String>>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Run the step at `at`, which starts in `root`, by `run`, handed what to
    /// start it through. What it writes under `goes` goes with it, and is no
    /// file another step finds. A step montauk could not record runs all the
    /// same, and is said to be untraced.
    pub fn over(&self, at: usize, root: &Path, goes: &[PathBuf], run: impl FnOnce(Option<&Path>) -> Ran) -> Ran {
        // As long as a process's name can be, and no other's.
        let name = format!("ps{}x{at}", std::process::id());
        let (link, dir) = (self.folder.join(&name), self.folder.join(format!("{name}.recording")));
        let mut spec = Recorder::new(&self.montauk, &name);
        spec.classes = Some(files::CLASSES.into());
        spec.syscalls = Some(files::CALLS.into());
        spec.path_bytes = Some(files::PATH_BYTES);
        spec.interval_ms = SNAPSHOT_MS;
        let recording = symlink(&self.env, &link).and_then(|()| Recording::start(&spec, &dir, Some(&self.me)));
        let (ran, seen) = match recording {
            Err(e) => (run(None), Err(format!("not recorded: {e}"))),
            Ok(recording) => {
                let events = recording.events.clone();
                let ran = run(Some(&link));
                let ended = recording.stop(Duration::ZERO);
                // What it could not write out it says by its exit alone.
                let stays = |file: &String| !goes.iter().any(|folder| Path::new(file).starts_with(folder));
                let seen = match ended.code {
                    Some(0) => files::touched(&self.montauk, &events, &root.to_string_lossy()).map(|mut files| {
                        files.written.retain(stays);
                        files.removed.retain(stays);
                        files
                    }),
                    _ => Err(format!("montauk {ended} on its stop, so its recording is not whole")),
                };
                (ran, seen)
            }
        };
        let _ = fs::remove_file(&link);
        let _ = fs::remove_dir_all(&dir);
        self.seen().insert(at, seen);
        ran
    }

    /// What the steps seen did that no file says, each in a line, and
    /// whether every one of them was seen whole with nothing missing.
    pub fn told(&self, suite: &Suite) -> Result<(Json, bool), String> {
        let seen = self.seen();
        let mut whole = true;
        let mut partial = Vec::new();
        for (at, files) in seen.iter() {
            let name = suite.name(*at);
            let short = match files {
                Err(why) => Some(why.clone()),
                Ok(files) if files.dropped > 0 => Some(format!("montauk dropped {} events, so a file can be missing from what is said of it", files.dropped)),
                Ok(_) => None,
            };
            if let Some(why) = short {
                log::warn(format!("PARTIAL: {name}: {why}"));
                partial.push(Json::obj([("step", Json::str(&name)), ("why", Json::str(&why))]));
                whole = false;
            }
        }
        let steps: Vec<(usize, &Files)> = seen.iter().filter_map(|(at, files)| Some((*at, files.as_ref().ok()?))).collect();
        let touches: Vec<BTreeSet<String>> = steps.iter().map(|(_, files)| files.read.union(&files.opened).cloned().collect()).collect();
        let writes: Vec<BTreeSet<String>> = steps.iter().map(|(_, files)| files.written.union(&files.removed).cloned().collect()).collect();
        let (touched, wrote): (Vec<&BTreeSet<String>>, Vec<&BTreeSet<String>>) = (touches.iter().collect(), writes.iter().collect());
        let shared = |of: &[&BTreeSet<String>]| -> Result<Vec<Shared>, String> {
            let met = files::meets(&self.folder, of, &wrote)?;
            Ok(met.into_iter().map(|m| Shared { by: steps[m.by].0, wrote: steps[m.wrote].0, file: m.file }).collect())
        };
        let (reads, both) = (shared(&touched)?, shared(&wrote)?);
        let traced: BTreeMap<usize, &BTreeSet<String>> = steps.iter().zip(&touches).map(|((at, _), files)| (*at, files)).collect();
        let mut found = trace::findings(suite, &traced, &reads, &both);
        let (roots, own) = (paths::build_roots(&self.me.home), [paths::cache(&self.me.home), PathBuf::from(paths::TMP)]);
        found.extend(steps.iter().flat_map(|(at, files)| trace::undeclared(suite, *at, &files.written, &roots, &own)));
        for finding in &found {
            match finding.missing() {
                true => log::warn(finding.said(suite)),
                false => log::info(finding.said(suite)),
            }
        }
        for (at, files) in steps.iter().filter(|(_, files)| !files.unplaced.is_empty()) {
            let example = files.unplaced.iter().next().map(String::as_str).unwrap_or_default();
            log::info(format!("UNPLACED: {}: {} paths were handed over against a folder the recording does not say, one of them {example}", suite.name(*at), files.unplaced.len()));
        }
        let missing = found.iter().any(Finding::missing);
        match (whole, missing) {
            (true, false) => log::info(format!("SAID: {} steps did nothing with a file that no project's file says", steps.len())),
            (false, false) => log::warn("PARTIAL: nothing unsaid was seen, and not every step was seen whole"),
            _ => {}
        }
        let doc = Json::obj([
            ("steps", Json::Int(i64::try_from(steps.len()).unwrap_or(i64::MAX))),
            ("partial", Json::Arr(partial)),
            ("findings", Json::Arr(found.iter().map(|finding| told(finding, suite)).collect())),
        ]);
        Ok((doc, whole && !missing))
    }
}

/// One finding as the document has it.
fn told(finding: &Finding, suite: &Suite) -> Json {
    let list = |files: &[String]| Json::Arr(files.iter().map(Json::str).collect());
    match finding {
        Finding::Unsaid { step, wrote, files } => {
            Json::obj([("kind", Json::str("unsaid")), ("step", Json::str(suite.name(*step))), ("wrote", Json::str(suite.name(*wrote))), ("files", list(files))])
        }
        Finding::Beside { step, whose, files } => {
            Json::obj([("kind", Json::str("beside")), ("step", Json::str(suite.name(*step))), ("whose", Json::str(whose)), ("files", list(files))])
        }
        Finding::Both { steps, folder, files } => Json::obj([
            ("kind", Json::str("both")),
            ("steps", Json::Arr(steps.iter().map(|step| Json::str(suite.name(*step))).collect())),
            ("folder", Json::str(folder)),
            ("files", list(files)),
        ]),
        Finding::Undeclared { step, at, files } => {
            Json::obj([("kind", Json::str("undeclared")), ("step", Json::str(suite.name(*step))), ("at", Json::str(at)), ("files", list(files))])
        }
        Finding::Unused { step, lean } => Json::obj([("kind", Json::str("unused")), ("step", Json::str(suite.name(*step))), ("after", Json::str(suite.name(*lean)))]),
    }
}
