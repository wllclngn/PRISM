//! The loads an arm holds beside its command, as a bench's cell holds its
//! background: Each up from before the command starts until after it ends,
//! or the arm fails.

use std::ffi::OsString;
use std::path::PathBuf;

use prism_bench::{engine, spec};
use prism_core::child::{Child, Ended, Laid, Output, Spawn};
use prism_core::guard;
use prism_core::log;
use prism_core::paths;
use prism_core::tools;
use prism_core::user::User;
use prism_host::Cpus;
use prism_work::{Staged, WORKLOADS};

/// The words of a load, as a bench file's run has them: The first a workload
/// PRISM carries, a path or a program on PATH, and {cpus} in any the width.
pub fn words(said: &str) -> Result<Vec<String>, String> {
    let words = prism_arms::split(said).map_err(|e| format!("--background: {e}"))?;
    if words.first().is_none_or(String::is_empty) {
        return Err("--background is empty".into());
    }
    for word in &words {
        let names = spec::placeholders(word).map_err(|e| format!("--background: {e}"))?;
        if let Some(name) = names.iter().find(|name| **name != "cpus") {
            return Err(format!("--background: '{word}' names {{{name}}}, and a load's words may name {{cpus}}, the width, alone"));
        }
    }
    Ok(words)
}

/// Whether PRISM carries a workload by this name.
pub fn carried(word: &str) -> bool {
    WORKLOADS.iter().any(|(name, _)| *name == word)
}

/// The first load whose program this box does not have.
pub fn lacks(loads: &[String]) -> Option<String> {
    let program = |said: &String| words(said).ok().map(|words| words[0].clone());
    let lacking = |p: &String| !carried(p) && !p.contains('/') && tools::on_path(p).is_none();
    loads.iter().filter_map(program).find(lacking).map(|p| {
        let workloads: Vec<&str> = WORKLOADS.iter().map(|(name, _)| *name).collect();
        format!("--background runs {p}, no workload of PRISM's ({}) and no program on PATH", workloads.join(", "))
    })
}

/// A load that is up.
pub struct Load {
    said: String,
    child: Child,
}

/// How a load ended.
pub struct Held {
    pub said: String,
    pub ended: Ended,
    /// Whether it was up until the command had ended.
    pub held: bool,
}

/// Start each load in its order, as the invoking user, with `laid` laid for
/// it: Its stdout is dropped, and its stderr is PRISM's own, where one that
/// cannot run says so.
pub fn start(loads: &[String], me: &User, laid: &[Laid]) -> Result<Vec<Load>, String> {
    let words = loads.iter().map(|said| words(said)).collect::<Result<Vec<_>, _>>()?;
    let staged = match words.iter().any(|words| carried(&words[0])) {
        true => Some(Staged::stage(&paths::workloads()).map_err(|e| format!("the workloads did not stage: {e}"))?),
        false => None,
    };
    let width = match loads.is_empty() {
        true => 0,
        false => Cpus::system().online().map_err(|e| format!("the online CPUs: {e}"))?.len(),
    };
    let mut up = Vec::with_capacity(loads.len());
    for (said, words) in loads.iter().zip(&words) {
        let mut argv: Vec<OsString> = Vec::with_capacity(words.len());
        for word in words {
            argv.push(engine::fill(word, None, width, &[])?.into());
        }
        if let Some(workload) = staged.as_ref().and_then(|staged| staged.path(&words[0])) {
            argv[0] = PathBuf::into_os_string(workload);
        }
        let child = match Spawn::new(&argv).as_user(me).laid(laid).stdout(Output::Null).start() {
            Ok(child) => child,
            Err(_) if guard::exiting() => guard::halt(),
            Err(e) => return Err(format!("--background {said} did not start: {e}")),
        };
        log::info(format!("BACKGROUND: {said}"));
        up.push(Load { said: said.clone(), child });
    }
    Ok(up)
}

/// Every process of the loads, at any depth.
pub fn members(loads: &[Load]) -> Vec<u32> {
    loads.iter().flat_map(|load| load.child.members()).collect()
}

/// End the loads together, their command over.
pub fn end(mut loads: Vec<Load>) -> Vec<Held> {
    let up: Vec<bool> = loads.iter_mut().map(|load| load.child.running()).collect();
    for load in &mut loads {
        load.child.stop_begin();
    }
    loads.into_iter().zip(up).map(|(mut load, held)| Held { ended: load.child.stop(), said: load.said, held }).collect()
}
