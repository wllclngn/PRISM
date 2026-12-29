//! What every part of a ticket's rig shares: Where its builds are kept and
//! made, the key a kept thing sits under, and a build's steps, each a child
//! of PRISM's whose output is the build's own log.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prism_core::child::{Captured, Output, Spawn};
use prism_core::guard;
pub(crate) use prism_core::tools::git;
use prism_core::user::{self, User};
use serde_json::{Map, Value};

use crate::boot::{self, Fault};
use crate::{reason, sha256};

/// How long a fetch gets, and a clone.
pub(crate) const FETCH: Duration = Duration::from_secs(3600);
/// How long one step of a build gets.
pub(crate) const BUILD: Duration = Duration::from_secs(4 * 3600);
/// How long a small command gets.
pub(crate) const SMALL: Duration = Duration::from_secs(120);

/// Where the rig keeps and makes what a ticket's cells boot.
#[derive(Clone, Debug)]
pub struct Rig {
    /// What is kept, each thing under a key of what went into it: Kernels,
    /// schedulers, images, tools, repositories and every ticket's runs.
    pub cache: PathBuf,
    /// What a build works in and leaves: Large, and remade when gone.
    pub build: PathBuf,
    /// Each build's own log.
    pub logs: PathBuf,
    /// Programs of the box's every cell's image carries in its bin, each
    /// under its file's name and as it stands: The lane has none of its
    /// own, and whoever makes the rig names them.
    pub programs: Vec<PathBuf>,
}

impl Rig {
    /// The rig of the user whose home is `home`.
    pub fn of(home: &Path) -> Rig {
        Rig { cache: home.join(".cache/prism/vm-matrix"), build: "/tmp/PRISM-build/vm-matrix".into(), logs: "/tmp/prism/vm-matrix".into(), programs: Vec::new() }
    }

    pub fn kernels(&self) -> PathBuf {
        self.cache.join("kernels")
    }

    pub fn schedulers(&self) -> PathBuf {
        self.cache.join("schedulers")
    }

    pub fn images(&self) -> PathBuf {
        self.cache.join("images")
    }

    pub fn tools(&self) -> PathBuf {
        self.cache.join("tools")
    }

    /// Bare clones pinned scheduler commits are fetched into, by remote.
    pub fn repos(&self) -> PathBuf {
        self.cache.join("repos")
    }

    pub fn tickets(&self) -> PathBuf {
        self.cache.join("tickets")
    }

    /// The one repository every kernel's commit is fetched into.
    pub fn linux(&self) -> PathBuf {
        self.build.join("linux")
    }

    /// Where a kernel is built while `build` has no room for one: Beside
    /// what is kept, on its disk.
    pub fn aside(&self) -> PathBuf {
        self.cache.join("build")
    }
}

/// A short key over named inputs, whatever order they are given in.
pub fn digest(parts: &[(&str, &str)]) -> String {
    let mut parts = parts.to_vec();
    parts.sort_unstable();
    let blob: Vec<String> = parts.iter().map(|(name, value)| format!("{name}={value}")).collect();
    sha256::hex(blob.join("\n").as_bytes())[..16].to_string()
}

/// `YYYYMMDD-HHMMSSZ` at UTC: A run's folder sorts by its name, and a local
/// time repeats an hour a year.
pub fn stamp(at: SystemTime) -> String {
    let secs = at.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
    let (days, rest) = (secs / 86_400, secs % 86_400);
    // The civil date of a count of days, by the calendar's 400-year turn
    // counted from a 1 March.
    let z = days + 719_468;
    let (era, day_of_era) = (z / 146_097, z % 146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let turned = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * turned + 2) / 5 + 1;
    let month = if turned < 10 { turned + 3 } else { turned - 9 };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// The object a kept thing's record holds: Empty where there is none to
/// read.
pub fn read_json(path: &Path) -> Map<String, Value> {
    let read = fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok());
    match read {
        Some(Value::Object(held)) => held,
        _ => Map::new(),
    }
}

/// The object `value` is: Empty where it is none.
pub(crate) fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(held) => held,
        _ => Map::new(),
    }
}

/// Write `value` at `path` whole or not at all, its keys in order.
pub fn write_json(path: &Path, value: &Value, me: &User) -> io::Result<()> {
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    write_whole(path, format!("{text}\n").as_bytes(), me)
}

/// Write `bytes` at `path` whole or not at all, the file `me`'s.
pub fn write_whole(path: &Path, bytes: &[u8], me: &User) -> io::Result<()> {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{}: no file's path", path.display())));
    };
    user::make_dirs(dir, Some(me))?;
    let tmp = dir.join(format!(".{}.tmp", name.to_string_lossy()));
    fs::write(&tmp, bytes)?;
    user::give(&tmp, Some(me))?;
    fs::rename(&tmp, path)
}

/// A folder of the rig's, made with what is above it.
pub(crate) fn folder(dir: &Path, me: &User) -> Result<(), Fault> {
    user::make_dirs(dir, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", dir.display(), reason(&e))))
}

/// A file's hash, as a fault where it cannot be read.
pub(crate) fn hashed(path: &Path) -> Result<String, Fault> {
    sha256::hex_of_file(path).map_err(|e| Fault::Setup(format!("{}: {}", path.display(), reason(&e))))
}

/// What a small command prints and how it ended.
pub(crate) fn captured(spawn: Spawn, what: &str) -> Result<Captured, Fault> {
    spawn.answer().map_err(|e| boot::unstarted(what, &e))
}

/// What a small command prints, trimmed, where it exits 0.
pub(crate) fn said(spawn: Spawn) -> Option<String> {
    let out = captured(spawn, "").ok()?;
    (out.ended.code == Some(0)).then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Whether a small command exits 0.
pub(crate) fn holds(spawn: Spawn) -> bool {
    captured(spawn, "").is_ok_and(|out| out.ended.code == Some(0))
}

/// One step of a build run to its end or to `bound`, what it prints going
/// to `log`: Why it did not hold, or nothing where it exited 0 in time. An
/// error is a step that never started.
pub(crate) fn stepped(spawn: Spawn, log: &Path, bound: Duration, what: &str) -> Result<Option<String>, Fault> {
    let out = || Output::Path(log.to_path_buf());
    let mut child = spawn.stdout(out()).stderr(out()).start().map_err(|e| boot::unstarted(what, &e))?;
    let timed_out = !child.ended_within(bound);
    let ended = if timed_out { child.stop() } else { child.wait().map_err(|e| Fault::Failed(format!("{what}: {e}")))? };
    guard::halt_if_exiting();
    Ok(match ended.code {
        Some(0) if !timed_out => None,
        _ if timed_out => Some(format!("ran past {} s and was stopped", bound.as_secs())),
        _ => Some(ended.to_string()),
    })
}

/// One step of a build: An error unless it exits 0 within `bound`.
pub(crate) fn step(spawn: Spawn, log: &Path, bound: Duration, what: &str) -> Result<(), Fault> {
    match stepped(spawn, log, bound, what)? {
        None => Ok(()),
        Some(why) => Err(Fault::Failed(format!("{what} {why}, see {}", log.display()))),
    }
}
