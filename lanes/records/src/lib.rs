//! The run-records lane: Where a run's output goes. Reports are light and
//! sit under the invoking user's ~/.cache/prism; montauk's recordings are
//! heavy and go to /tmp/prism, which boot clears. Beneath either, an arm's
//! output takes the scheduler the kernel named, eevdf for none, and the arm's
//! mode beneath that. A run's recordings stay where its report names them,
//! and go with a run that wrote none.
#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::log;
use prism_core::user::User;

pub const TMP: &str = "/tmp/prism";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Reports: ~/.cache/prism of the invoking user.
    pub cache: PathBuf,
    /// Recordings and logs: /tmp/prism.
    pub tmp: PathBuf,
}

impl Layout {
    pub fn for_user(user: &User) -> Layout {
        Layout { cache: user.home.join(".cache").join("prism"), tmp: PathBuf::from(TMP) }
    }

    /// An arm's folder beneath either root: The scheduler the kernel named,
    /// eevdf for none, and the arm's mode beneath it.
    pub fn subject(ops: Option<&str>, mode: Option<&str>) -> PathBuf {
        let mut folder = PathBuf::from(ops.filter(|o| !o.is_empty()).map_or("eevdf".into(), file_safe));
        if let Some(mode) = mode.filter(|m| !m.is_empty()) {
            folder.push(file_safe(&mode.to_lowercase()));
        }
        folder
    }

    /// One arm's folder for one run: ROOT/<subject>/RUN.
    pub fn arm_dir(root: &Path, ops: Option<&str>, mode: Option<&str>, run: &str) -> PathBuf {
        root.join(Layout::subject(ops, mode)).join(run)
    }
}

/// The folders a run's recordings go to, each held to be removed should the
/// run end with no report, since nothing reads a recording no report names:
/// By the exit guard on any exit of PRISM's, and by the watcher after a
/// kill.
#[derive(Debug, Default)]
pub struct Unreported {
    held: RefCell<Vec<(PathBuf, Cleanup)>>,
}

impl Unreported {
    /// Hold `folder`, once however often it is named. Its removal is owed
    /// from here on, so it is held before anything is written there.
    pub fn hold(&self, folder: &Path) -> io::Result<()> {
        let mut held = self.held.borrow_mut();
        if held.iter().any(|(path, _)| path == folder) {
            return Ok(());
        }
        let gone = folder.to_path_buf();
        let cleanup = guard::register_with(Stage::Final, "recordings", &[Replay::Remove { path: gone.clone() }], move || match fs::remove_dir_all(&gone) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => log::warn(format!("the recordings in {} were not removed: {e}", gone.display())),
        })?;
        held.push((folder.to_path_buf(), cleanup));
        Ok(())
    }

    /// The run wrote its report: Its recordings stay where the report names
    /// them.
    pub fn reported(&self) {
        for (_, cleanup) in self.held.take() {
            drop(guard::take(cleanup));
        }
    }
}

/// A name made safe for one path component: Letters, digits, `-`, `_` and
/// `.` stay and anything else becomes `_`.
pub fn file_safe(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '_' })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." { "_".into() } else { safe }
}
