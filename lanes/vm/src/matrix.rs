//! A ticket's whole matrix: What this box lacks for it, everything its
//! cells boot, built once each, and every cell run, kernel by kernel with
//! each one's reps together.

use std::path::{Path, PathBuf};

use prism_core::log;
use prism_core::user::User;
use serde_json::{Map, Value};

use crate::boot::{self, Fault, GIB};
use crate::cells::{self, Cell, Inside};
use crate::rig::Rig;
use crate::{Kernel, Ticket, ci, image, kernel, kernels, report, schedulers};

/// What a kernel's build runs beside its compiler, each with Arch's
/// package.
const KERNEL_TOOLS: [(&str, &str); 7] = [("git", "git"), ("make", "make"), ("bc", "bc"), ("flex", "flex"), ("bison", "bison"), ("perl", "perl"), ("pahole", "pahole")];
/// What a scheduler's build runs.
const SCHEDULER_TOOLS: [(&str, &str); 4] = [("git", "git"), ("cargo", "rust"), ("rustc", "rust"), ("clang", "clang")];

/// Everything a ticket's cells boot.
pub struct Built {
    pub kernels: Vec<kernels::Built>,
    pub schedulers: Vec<schedulers::Built>,
    /// Each cell's image and its record, in the cells' order.
    pub initrds: Vec<(PathBuf, Map<String, Value>)>,
}

/// What this box lacks to build and run `t`, each lack with its fix, so
/// one pass says all of them: Empty where it lacks nothing.
pub fn lacks(t: &Ticket, rig: &Rig, me: &User) -> Vec<String> {
    let mut lacks = t.ci.as_ref().map(|ci| ci::lacks(ci, me)).unwrap_or_default();
    lacks.extend(crate::unbuilt(t).into_iter().map(|gone| format!("{gone}: Build it, or name the program where it stands")));
    let mut tools: Vec<(&str, &str)> = Vec::new();
    let unbuilt = unbuilt(t, rig);
    if !unbuilt.is_empty() {
        tools.extend(KERNEL_TOOLS);
        for k in &unbuilt {
            tools.extend(if k.cc == "clang" { vec![("clang", "clang"), ("ld.lld", "lld")] } else { vec![("gcc", "gcc")] });
        }
    }
    if t.schedulers.iter().any(|s| s.kind == "cargo") {
        tools.extend(SCHEDULER_TOOLS);
    }
    let mut seen = Vec::new();
    for (tool, package) in tools {
        if !seen.contains(&tool) {
            seen.push(tool);
            lacks.extend(boot::off_path(tool, package));
        }
    }
    let modules = t.kernels.iter().filter(|k| k.kind == "image" && !k.modules.is_empty()).flat_map(|k| image::module_lacks(Path::new(&k.modules), &t.run.scratch_fs));
    for found in image::lacks(rig, me).into_iter().chain(modules) {
        if !lacks.contains(&found) {
            lacks.push(found);
        }
    }
    // The machine every cell boots, ahead of a kernel or an image to boot
    // on it.
    match cells::guest(t, "".as_ref(), "".as_ref(), "cell", "".as_ref()) {
        Ok(g) => lacks.extend(kernel::lacks_unbuilt(&g, &cells::places(rig), me)),
        Err(Fault::Setup(why) | Fault::Failed(why)) => lacks.push(why),
    }
    lacks
}

/// The kernels of `t` that are built from a commit and not kept from a
/// build before.
fn unbuilt<'a>(t: &'a Ticket, rig: &Rig) -> Vec<&'a Kernel> {
    t.kernels.iter().filter(|k| k.kind == "git" && !matches!(kernels::cached(k, rig), Ok(Some(_)))).collect()
}

/// Where this box is short of room for `t`, which stops nothing: A
/// kernel's build that may run out where it works, and a cache that may.
pub fn tight(t: &Ticket, rig: &Rig, me: &User) -> Vec<String> {
    let short = |path: &Path, room: Option<u64>, least: u64, takes: &str| {
        let room = room.filter(|room| *room < least * GIB)?;
        Some(format!("{} has room for {:.1} GiB, and {takes} taken {least}", path.display(), room as f64 / GIB as f64))
    };
    let work = (!unbuilt(t, rig).is_empty()).then(|| kernels::works_in(rig, me));
    let build = work.and_then(|work| short(&work, kernels::room(&work, me), kernels::ROOM, "one kernel's build has"));
    build.into_iter().chain(short(&rig.cache, boot::free_under(&rig.cache, me), kernels::CACHE_ROOM, "a ticket's kernels, schedulers and images have")).collect()
}

/// The box held to what `t` asks of it, before anything is built or booted.
pub fn able(t: &Ticket, rig: &Rig, me: &User) -> Result<(), Fault> {
    for short in tight(t, rig, me) {
        log::warn(short);
    }
    let lacks = lacks(t, rig, me);
    match lacks.is_empty() {
        true => Ok(()),
        false => Err(Fault::Setup(format!("this box cannot build and run {}:\n{}", t.id, lacks.join("\n")))),
    }
}

/// Every kernel, scheduler and image `t`'s cells boot, each built where it
/// is not kept.
pub fn build(t: &Ticket, rig: &Rig, me: &User, keep_build: bool) -> Result<Built, Fault> {
    let mut built = Built { kernels: Vec::new(), schedulers: Vec::new(), initrds: Vec::new() };
    for k in &t.kernels {
        built.kernels.push(kernels::ensure(k, rig, me, keep_build)?);
    }
    for s in &t.schedulers {
        let made = schedulers::ensure(s, rig, me, keep_build)?;
        log::info(format!("scheduler {}: {}, {} BPF objects", s.label, made.kind, made.objects.len()));
        built.schedulers.push(made);
    }
    let base = image::base_image(rig, me)?;
    for k in &built.kernels {
        for s in &built.schedulers {
            let made = image::initramfs(&base, k, s, &t.run.scratch_fs, rig, me)?;
            log::info(format!("initramfs {} x {}: {}", k.label, s.label, made.0.display()));
            built.initrds.push(made);
        }
    }
    Ok(built)
}

/// Boot every cell of `t`, each of its reps in turn, and judge each as it
/// ends: How many could not run. One cell that cannot run does not cost
/// the matrix its report. `inside` is the ticket's bench as each guest
/// takes it, where the ticket names one, and `read` hands over each run's
/// analysis.
pub fn run(t: &Ticket, built: &Built, rig: &Rig, me: &User, inside: Option<&Inside>, read: report::Reads) -> usize {
    let mut unrun = 0;
    let pairs = built.kernels.iter().flat_map(|k| built.schedulers.iter().map(move |s| (k, s)));
    for ((k, s), (initrd, identity)) in pairs.zip(&built.initrds) {
        for rep in 0..t.run.reps {
            let name = format!("cell {} x {} rep{rep}", k.label, s.label);
            log::section(&name, "boot");
            let cell = Cell { kernel: k, scheduler: s, initrd, initrd_identity: identity, rep, inside };
            match cells::run(t, &cell, rig, me) {
                Ok(ran) => {
                    let verdict = report::evaluate(t, &ran, read).verdict;
                    let said = format!("{name}: {verdict} ({} after {:.0} s) {}", ran.reason, ran.seconds, ran.dir.display());
                    match verdict == report::MATCH {
                        true => log::info(said),
                        false => log::warn(said),
                    }
                }
                Err(e) => {
                    unrun += 1;
                    log::error(format!("{name}: could not run: {e}"));
                }
            }
        }
    }
    unrun
}
