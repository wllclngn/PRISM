//! Every folder PRISM writes on the box. Each root is spelled here and
//! nowhere else: A lane asks for a root or for what stands under one, and
//! the guide's table of what a run leaves is this file's.

use std::path::{Path, PathBuf};

use crate::user;

/// What a boot clears: Each run's log, what a suite's steps printed and
/// montauk's recordings, which are heavy.
pub const TMP: &str = "/tmp/prism";

/// Root's own for what lasts no longer than the boot, as a scheduler does.
pub const RUN: &str = "/run/prism";

/// Where a project's old tree stands, in a folder named for the project:
/// Memory on a box whose /tmp is one, and cleared by a boot.
pub const OLD_TREES: &str = "/tmp";

/// What is kept under the home of the user PRISM acts for: Each run's report
/// and what takes long to make.
pub fn cache(home: &Path) -> PathBuf {
    home.join(".cache/prism")
}

/// The folders a project builds in where it builds outside its tree: What
/// stands anywhere else is an install, a user's settings or nobody's to make
/// again.
pub fn build_roots(home: &Path) -> Vec<PathBuf> {
    let cache = cache(home);
    [Path::new(OLD_TREES), Path::new("/var/tmp")].into_iter().chain(cache.parent()).map(Path::to_path_buf).collect()
}

/// The box lock: One for every bench, guest and suite, so no two of them
/// share the box.
pub fn box_lock(home: &Path) -> PathBuf {
    cache(home).join("box.lock")
}

/// The builds kept of old trees, each project's in a folder of its name.
pub fn old_kept(home: &Path) -> PathBuf {
    cache(home).join("old")
}

/// What a guest takes long to make: The image, each guest's provision and a
/// ticket's kernels, schedulers and runs.
pub fn vm_kept(home: &Path) -> PathBuf {
    cache(home).join("vm")
}

/// What a guest's boots and a ticket's builds leave.
pub fn vm_tmp() -> PathBuf {
    Path::new(TMP).join("vm")
}

/// Where montauk's repository is cloned, afresh for each install: A folder
/// of PRISM's own, since the one before it is removed whole, and
/// /tmp/montauk is where montauk keeps its own.
pub fn montauk_clone() -> PathBuf {
    Path::new(TMP).join("montauk-clone")
}

/// The scheduler a load left for an unload.
pub fn loaded() -> PathBuf {
    Path::new(RUN).join("loaded")
}

/// The lock a run holds for as long as a scheduler it loaded is sched_ext's:
/// Root's, as every load is.
pub fn scheduler_lock() -> PathBuf {
    Path::new(RUN).join("scheduler.lock")
}

/// The runtime directory systemd makes the user `uid`.
pub fn user_run(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}"))
}

/// Where the user `uid` leaves an environment: Under that user's runtime
/// directory, which a PRISM under sudo names with nothing of its caller's
/// to go by.
pub fn carried(uid: u32) -> PathBuf {
    user_run(uid).join("prism/env")
}

/// PRISM's own folder for what lasts no longer than the boot, as the user it
/// acts as: Under /run for root and in the session's runtime directory for
/// anyone else, or in the temporary one where the session names none.
pub fn runtime() -> PathBuf {
    if user::is_root() {
        return PathBuf::from(RUN);
    }
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute() && d.is_dir()) {
        Some(run) => run.join("prism"),
        None => std::env::temp_dir().join(format!("prism-{}", user::euid())),
    }
}

/// The journals of the user PRISM acts as.
pub fn journals() -> PathBuf {
    runtime().join("runs")
}

/// Where a run stages the workloads it carries.
pub fn workloads() -> PathBuf {
    runtime().join("bin")
}
