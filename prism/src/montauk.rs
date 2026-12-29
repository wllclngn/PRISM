//! A run's montauk on a box without it, or with one behind its repo: Offered
//! for install before the run starts, from a clone of montauk's repo through
//! montauk's own installer, which runs as the invoking user and refuses root.
//! An install for the run alone goes once the run's report is written, and
//! stays, with a warning, on any other way out.

use std::ffi::OsStr;
use std::fs::{self, DirBuilder};
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use prism_capture::install::{self as mi, MONTAUK_BIN, MONTAUK_CLONE, MONTAUK_REPO, MontaukPlan, MontaukVersion};
use prism_core::child::Spawn;
use prism_core::guard::{self, Cleanup, Stage};
use prism_core::log;
use prism_core::tools;
use prism_core::user::{self, User};

/// An install made for the run alone.
pub struct ForTheRun {
    kept: Cleanup,
}

/// montauk on the box for the run, `me` the invoking user and PRISM root:
/// The install made for the run alone when one was, or the exit code of a
/// setup error once it is logged.
pub fn ensure(me: &User) -> Result<Option<ForTheRun>, i32> {
    let plan = match tools::on_path("montauk") {
        Some(montauk) => mi::montauk_plan(true, installed_version(&montauk, me), repo_version(me)),
        None => MontaukPlan::Missing,
    };
    let upgrade = match plan {
        MontaukPlan::Keep => return Ok(None),
        MontaukPlan::Behind { installed, latest } => {
            log::warn(format!("montauk {installed} is behind its repo's {latest}"));
            if !log::ask("Upgrade montauk now") {
                log::warn(format!("keeping montauk {installed}"));
                return Ok(None);
            }
            Some(installed)
        }
        MontaukPlan::Missing => {
            log::warn("montauk is not installed: It is cloned and built from its repo for this run, and can go after it");
            if !log::ask("Install montauk now") {
                return Err(crate::setup_error("the run needs montauk, and it is not installed"));
            }
            None
        }
    };
    let for_the_run = upgrade.is_none() && log::ask("Uninstall montauk afterward");
    prerequisites()?;
    clone(me)?;
    let clone = Path::new(MONTAUK_CLONE);
    let script = clone.join("install.py");
    if !script.is_file() {
        return Err(crate::setup_error(format!("montauk's installer is not at {}", script.display())));
    }
    if let Some(old) = upgrade {
        log::info(format!("removing montauk {old} before installing the repo's"));
        if let Err(e) = installer(me, &["uninstall"]) {
            log::warn(e);
        }
    }
    let installed = if for_the_run {
        installer(me, &["build", "--bpf", "--no-kernel"]).and_then(|()| {
            mi::place_montauk(&clone.join("build"), Path::new(MONTAUK_BIN))
                .map_err(|e| format!("montauk's binaries did not go into {MONTAUK_BIN}: {e}"))
        })
    } else {
        installer(me, &["--bpf", kernel_flag()])
    };
    if let Err(e) = installed {
        return Err(crate::setup_error(format!("{e}: The clone stays in {}, its build's logs in it", clone.display())));
    }
    if let Err(e) = fs::remove_dir_all(clone) {
        log::warn(format!("{}: {e}", clone.display()));
    }
    if !Path::new(MONTAUK_BIN).join("montauk").is_file() {
        return Err(crate::setup_error(format!("montauk's install left no montauk in {MONTAUK_BIN}")));
    }
    if tools::on_path("montauk").is_none() {
        return Err(crate::setup_error(format!("montauk is in {MONTAUK_BIN}, which is not on PATH")));
    }
    log::info(format!("montauk installed in {MONTAUK_BIN}"));
    if !for_the_run {
        return Ok(None);
    }
    let kept = guard::register(Stage::Final, "keep montauk", || {
        log::warn(format!(
            "no report was written, so montauk stays in {MONTAUK_BIN}: The run's recordings are intact, and reading them needs it"
        ));
    })
    .map_err(|e| crate::setup_error(format!("montauk's removal after the run: {e}")))?;
    Ok(Some(ForTheRun { kept }))
}

/// Once the run is over: An install for the run alone goes when its report
/// was written, and its warning says why it stays when none was.
pub fn after(run: ForTheRun, reported: bool) {
    if !reported {
        guard::run(run.kept);
        return;
    }
    guard::take(run.kept);
    let removal = mi::remove_montauk(Path::new(MONTAUK_BIN));
    if !removal.left.is_empty() {
        log::warn(format!("montauk's removal left {} in {MONTAUK_BIN}", removal.left.join(", ")));
    } else if removal.removed.is_empty() {
        log::info(format!("montauk removed: Nothing of it was left in {MONTAUK_BIN}"));
    } else {
        log::info(format!("montauk removed ({})", removal.removed.join(", ")));
    }
}

/// The installed montauk's version, as `me` reads it: None when it does not
/// answer.
fn installed_version(montauk: &Path, me: &User) -> Option<MontaukVersion> {
    let argv = [montauk.as_os_str(), OsStr::new("--analyze"), OsStr::new("--version"), OsStr::new("--json")];
    let out = Spawn::new(argv).as_user(me).output().ok()?;
    if out.ended.code != Some(0) {
        return None;
    }
    mi::montauk_version_of(&out.stdout)
}

/// The version montauk's repo names, read with curl as `me`: None when curl
/// or the repo cannot be reached, which keeps the installed montauk.
fn repo_version(me: &User) -> Option<MontaukVersion> {
    match Spawn::new(["curl", "-fsSL", "--max-time", "10", mi::MONTAUK_REPO_CMAKE]).as_user(me).output() {
        Ok(out) if out.ended.code == Some(0) => mi::montauk_repo_version(&String::from_utf8_lossy(&out.stdout)),
        Ok(out) => {
            log::debug(format!("montauk's repo version: curl {}", out.ended));
            None
        }
        Err(e) => {
            log::debug(format!("montauk's repo version: curl did not run: {e}"));
            None
        }
    }
}

/// git, then what montauk's build needs, each on PATH: What is missing is
/// named with each distro's command for it.
fn prerequisites() -> Result<(), i32> {
    if tools::on_path("git").is_none() {
        return Err(missing("git", &mi::GIT_HINTS));
    }
    let lacking: Vec<&str> = mi::MONTAUK_BUILD_TOOLS.into_iter().filter(|t| tools::on_path(t).is_none()).collect();
    if !lacking.is_empty() {
        log::error(format!("montauk's build needs: {}", lacking.join(", ")));
        return Err(missing("the montauk build toolchain", &mi::MONTAUK_BUILD_HINTS));
    }
    Ok(())
}

/// Each distro's command for `what`, the box's own first: The exit code of a
/// setup error.
fn missing(what: &str, hints: &[(&str, &str)]) -> i32 {
    log::error(format!("{what} is required but not installed"));
    log::info("install it with:");
    let distro = fs::read_to_string("/etc/os-release").ok().and_then(|text| mi::montauk_distro(&text));
    for line in mi::montauk_hint_lines(hints, distro) {
        log::info(line);
    }
    2
}

/// A fresh shallow clone of montauk's repo, cloned as `me` into a folder made
/// here first and `me`'s alone, so nothing another user put in /tmp is built
/// or installed as root. The folder is one of PRISM's own under its own in
/// /tmp, so the clone before it is all that is removed.
fn clone(me: &User) -> Result<(), i32> {
    let dir = Path::new(MONTAUK_CLONE);
    let above = dir.parent().map_or(Ok(()), |above| user::make_dirs(above, Some(me)));
    let made = above.and_then(|()| match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => DirBuilder::new().mode(0o700).create(dir).and_then(|()| user::give(dir, Some(me))),
    });
    if let Err(e) = made {
        return Err(crate::setup_error(format!("{}: {e}", dir.display())));
    }
    log::info(format!("cloning montauk into {}", dir.display()));
    match tools::git(dir, &["clone", "--depth", "1", MONTAUK_REPO, MONTAUK_CLONE], me).run() {
        Ok(ended) if ended.code == Some(0) => Ok(()),
        Ok(ended) => Err(crate::setup_error(format!("git clone of {MONTAUK_REPO} {ended}"))),
        Err(e) => Err(crate::setup_error(format!("git did not run: {e}"))),
    }
}

/// montauk's installer from the clone, run as `me` with the terminal, since
/// it asks for sudo where it needs it.
fn installer(me: &User, args: &[&str]) -> Result<(), String> {
    let argv: Vec<&str> = ["python3", "install.py"].into_iter().chain(args.iter().copied()).collect();
    match Spawn::new(argv).as_user(me).cwd(MONTAUK_CLONE).terminal().run() {
        Ok(ended) if ended.code == Some(0) => Ok(()),
        Ok(ended) => Err(format!("montauk's installer {} {ended}", args.join(" "))),
        Err(e) => Err(format!("montauk's installer did not run: {e}")),
    }
}

/// --kernel when the running kernel's headers are there for montauk's kernel
/// module, and --no-kernel with a warning when they are not: Without them,
/// montauk's installer stops the whole install.
fn kernel_flag() -> &'static str {
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let release = release.trim();
    if !release.is_empty() && Path::new("/lib/modules").join(release).join("build").exists() {
        return "--kernel";
    }
    log::warn(format!(
        "kernel headers for {release} are not installed, so montauk goes in without its kernel module. To add it after, install them and run montauk's installer as yourself: ./install.py --kernel"
    ));
    "--no-kernel"
}
