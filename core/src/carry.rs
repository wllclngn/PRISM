//! The caller's environment, carried across PRISM's own elevation. sudo hands
//! the program it starts an environment of its own, so a PRISM that runs
//! itself again under sudo would start the invoking user's commands with
//! nothing that user set: No WAYLAND_DISPLAY for a game, and no HOME a test
//! pointed at a directory of its own. The PRISM that elevates leaves its
//! environment in a file of its user's own under that user's runtime
//! directory, named by its pid and its start, which sudo keeps when it takes
//! that process's place. The PRISM sudo starts finds the file by those two,
//! read from itself and from the sudo processes above it, and the children it
//! starts as the invoking user start from that environment. Nothing it runs
//! as root takes any of it, the scheduler and the recorder among them. Under
//! a sudo the caller typed no such file is there, and nothing of the
//! caller's reaches PRISM.
//!
//! The file is its user's to write, so root reads it as it reads any file a
//! user names: Opened without following a link or waiting on a pipe, and
//! taken only where it is a regular file the invoking user owns. What root
//! reads of it that user could read already, and root removes nothing: The
//! next PRISM that elevates removes what processes that are gone left.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::boxlock;
use crate::child;
use crate::log;
use crate::sys;
use crate::user::User;

/// The most of a file that is read as an environment.
const MOST: u64 = 4 << 20;

static CARRIED: OnceLock<BTreeMap<OsString, OsString>> = OnceLock::new();

/// Where the user with `uid` leaves an environment: Under the runtime
/// directory systemd makes for that user, which a PRISM under sudo names
/// with nothing of its caller's to go by.
fn dir(uid: u32) -> PathBuf {
    PathBuf::from(format!("/run/user/{uid}/prism/env"))
}

/// The file of the process `pid`: Its pid and its start, which no later
/// process shares.
fn named(pid: u32) -> Option<String> {
    Some(format!("{pid}-{}", child::start_time(pid)?))
}

/// Leave this process's environment for the PRISM that sudo, about to take
/// this process's place, will start. An error is an environment that does
/// not cross: The commands of that PRISM then start from what the passwd
/// database gives their user.
pub fn leave() -> io::Result<()> {
    let dir = dir(sys::uid());
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    sweep(&dir);
    let name = named(std::process::id()).ok_or_else(|| io::Error::other("this process's start is not read"))?;
    let mut bytes = Vec::new();
    for (key, value) in std::env::vars_os() {
        bytes.extend_from_slice(key.as_bytes());
        bytes.push(b'=');
        bytes.extend_from_slice(value.as_bytes());
        bytes.push(0);
    }
    let path = dir.join(name);
    let _ = fs::remove_file(&path);
    OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(&bytes)
}

/// Remove what PRISMs that elevated left whose process is gone.
fn sweep(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some((pid, start)) = name.to_str().and_then(|name| name.split_once('-')) else {
            continue;
        };
        let (Ok(pid), Ok(start)) = (pid.parse::<u32>(), start.parse::<u64>()) else {
            continue;
        };
        if child::start_time(pid) != Some(start) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Take the environment a PRISM that elevated itself left for this one, at
/// this PRISM's start: The file of this process, where sudo started PRISM in
/// its own place, or of a sudo process above it. One that is there and is
/// not the invoking user's own regular file is refused with one line.
pub fn take() {
    let Ok(me) = User::invoking() else {
        return;
    };
    let dir = dir(me.uid);
    let mut pid = std::process::id();
    loop {
        if let Some(path) = named(pid).map(|name| dir.join(name)) {
            match read(&path, me.uid) {
                Ok(Some(vars)) => {
                    let _ = CARRIED.set(vars);
                    return;
                }
                Ok(None) => {}
                Err(e) => {
                    log::warn(format!("the environment left at {} is not taken: {e}", path.display()));
                    return;
                }
            }
        }
        // Between the PRISM that left a file and this one stand sudo's own
        // processes and no other.
        match boxlock::parent(pid) {
            Some(above) if boxlock::name_of(above) == "sudo" => pid = above,
            _ => return,
        }
    }
}

/// The environment the invoking user's commands start from, where one was
/// carried to this PRISM.
pub(crate) fn environment() -> Option<&'static BTreeMap<OsString, OsString>> {
    CARRIED.get()
}

/// The environment in the file at `path`: None where no file is there, and
/// an error where what is there is not a regular file `uid` owns.
fn read(path: &Path, uid: u32) -> io::Result<Option<BTreeMap<OsString, OsString>>> {
    let file = match OpenOptions::new().read(true).custom_flags(sys::O_NOFOLLOW | sys::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != uid {
        return Err(io::Error::other("it is not a file of the invoking user's own"));
    }
    if meta.len() > MOST {
        return Err(io::Error::other("it is larger than an environment is"));
    }
    let mut bytes = Vec::new();
    file.take(MOST).read_to_end(&mut bytes)?;
    Ok(Some(parsed(&bytes)))
}

/// Each NAME=value of `bytes`, which holds them as /proc holds a process's
/// environment, a NUL after each.
fn parsed(bytes: &[u8]) -> BTreeMap<OsString, OsString> {
    bytes
        .split(|&b| b == 0)
        .filter_map(|pair| {
            let at = pair.iter().position(|&b| b == b'=').filter(|&at| at > 0)?;
            Some((OsStr::from_bytes(&pair[..at]).to_os_string(), OsString::from_vec(pair[at + 1..].to_vec())))
        })
        .collect()
}
