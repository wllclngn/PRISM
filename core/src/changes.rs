//! The kernel's word that a file may read differently, for a wait that asks
//! no clock. A file under /sys belongs to an object of the kernel's, and the
//! kernel sends a uevent as one is added or removed; a file anywhere else is
//! told of by its directory. A wait looks, sleeps until the kernel tells and
//! looks again, so the word says when to look and never what is there: One
//! that comes for another object costs a look, and one that never comes
//! costs the wait its bound and nothing more.

use std::fs::{self, File};
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::{Duration, Instant};

use crate::child;
use crate::log;
use crate::sys;

/// Where the kernel keeps its objects' files.
const SYS: &str = "/sys";
/// How often a wait looks where the kernel's word could not be had.
const STEP: Duration = Duration::from_millis(100);

/// The kernel's word of changes to one file or one directory: Its descriptor
/// is readable once the kernel has told.
pub struct Changes {
    /// None where the kernel's word could not be had.
    told: Option<File>,
    /// The directory that holds the file, where its own watch tells of it:
    /// It comes and goes with what it stands in for, and is watched again
    /// once it has come.
    dir: Option<PathBuf>,
}

impl Changes {
    /// To the file at `path`, which may come and go with the directory that
    /// holds it, as an attribute does with its object. Under /sys the word
    /// is the kernel's uevents, of every object on the box; anywhere else it
    /// is of the file's directory and the one above.
    pub fn to(path: &Path) -> Changes {
        if path.starts_with(SYS) {
            return Changes::heard(path, sys::uevents(), None);
        }
        let dir = path.parent().unwrap_or(path);
        let told = sys::watches().and_then(|told| {
            // Either one watched is a word to wait on: The other is not
            // there yet, or there is none.
            let mut watched = Err(io::Error::from(io::ErrorKind::NotFound));
            for dir in [dir.parent(), Some(dir)].into_iter().flatten() {
                watched = watched.or(sys::watch_entries(told.as_fd(), dir));
            }
            watched.map(|()| told)
        });
        Changes::heard(path, told, Some(dir.to_path_buf()))
    }

    /// In the directory at `dir`, one that is there: What is made there,
    /// removed, moved in or out, or written.
    pub fn within(dir: &Path) -> Changes {
        let told = sys::watches().and_then(|told| sys::watch_entries(told.as_fd(), dir).map(|()| told));
        Changes::heard(dir, told, None)
    }

    fn heard(of: &Path, told: io::Result<OwnedFd>, dir: Option<PathBuf>) -> Changes {
        static SAID: Once = Once::new();
        let told = match told {
            Ok(told) => Some(File::from(told)),
            Err(e) => {
                SAID.call_once(|| {
                    log::warn(format!(
                        "the kernel's word of changes to {} could not be had, so the wait asks every {} ms: {e}",
                        of.display(),
                        STEP.as_millis()
                    ));
                });
                None
            }
        };
        Changes { told, dir }
    }

    /// What a wait watches: Nothing where the kernel's word could not be
    /// had.
    pub fn event(&self) -> Option<BorrowedFd<'_>> {
        self.told.as_ref().map(File::as_fd)
    }

    /// How long a wait with `left` to run goes before it looks again: All
    /// of it on the kernel's word, and a step of it without.
    pub fn ask(&self, left: Duration) -> Duration {
        if self.told.is_some() { left } else { left.min(STEP) }
    }

    /// Take what the kernel has told, so the descriptor reads ready at the
    /// next change and not before. A wait takes first and looks after:
    /// Whatever changes past the take is told of again.
    pub fn take(&mut self) {
        let Some(told) = self.told.as_mut() else { return };
        let mut heard = [0u8; 4096];
        while told.read(&mut heard).is_ok_and(|n| n > 0) {}
        if let Some(dir) = &self.dir {
            let _ = sys::watch_entries(told.as_fd(), dir);
        }
    }
}

/// What the file at `path` reads, without the space around it: None where it
/// is not there or holds nothing, as a file the kernel takes away with its
/// object and one a test empties both say.
pub fn reads(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|text| text.trim().to_string()).filter(|text| !text.is_empty())
}

/// Wait until `holds` of what the file at `path` reads, looking at the
/// start, each time the kernel tells of a change and once more at the
/// bound: Whether it came to hold within `bound`. An exit of PRISM's that
/// begins during the wait costs it one more look and does not end it, so an
/// undo's wait runs its course.
pub fn wait(path: &Path, bound: Duration, mut holds: impl FnMut(Option<&str>) -> bool) -> bool {
    let mut changes = Changes::to(path);
    let deadline = Instant::now().checked_add(bound);
    loop {
        changes.take();
        if holds(reads(path).as_deref()) {
            return true;
        }
        let left = deadline.map_or(bound, |at| at.saturating_duration_since(Instant::now()));
        if left.is_zero() {
            return false;
        }
        child::wait_any([], changes.event().as_slice(), changes.ask(left));
    }
}
