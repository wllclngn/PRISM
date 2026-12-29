//! The workloads lane: The C processes a bench runs, built with PRISM and
//! carried in its binary. A run stages them into a directory no one else can
//! write before it starts any, since PRISM runs them as root.
#![forbid(unsafe_code)]

use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use prism_core::user;

/// Each workload a bench file names, and its binary.
pub const WORKLOADS: [(&str, &[u8]); 4] = [
    ("probe", include_bytes!(concat!(env!("OUT_DIR"), "/prism-probe"))),
    ("work", include_bytes!(concat!(env!("OUT_DIR"), "/prism-work"))),
    ("game", include_bytes!(concat!(env!("OUT_DIR"), "/prism-game"))),
    ("load", include_bytes!(concat!(env!("OUT_DIR"), "/prism-load"))),
];

/// The workloads, staged as executables in one directory.
#[derive(Clone, Debug)]
pub struct Staged {
    dir: PathBuf,
}

fn ours(meta: &fs::Metadata) -> bool {
    meta.uid() == user::euid() && meta.mode() & 0o022 == 0
}

impl Staged {
    /// Write each workload into `dir` as prism-NAME, unless the file there
    /// already holds its bytes. `dir` is created when missing and refused
    /// unless this user owns it and no one else can write it, or where a
    /// folder on the way to it lies where anyone may make one and is not
    /// PRISM's to write under: Whoever holds that one puts another `dir`
    /// in its place.
    pub fn stage(dir: &Path) -> io::Result<Staged> {
        user::make_dirs(dir, None)?;
        let meta = fs::symlink_metadata(dir)?;
        if !meta.is_dir() || !ours(&meta) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} is not a directory only this user can write", dir.display()),
            ));
        }
        for (name, bytes) in WORKLOADS {
            let path = dir.join(format!("prism-{name}"));
            let current = fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && ours(&m))
                && fs::read(&path).is_ok_and(|have| have == bytes);
            if current {
                continue;
            }
            let tmp = dir.join(format!(".prism-{name}.{}", std::process::id()));
            let _ = fs::remove_file(&tmp);
            let written = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&tmp)
                .and_then(|mut file| {
                    file.write_all(bytes)?;
                    file.sync_all()
                })
                .and_then(|()| fs::set_permissions(&tmp, Permissions::from_mode(0o755)))
                .and_then(|()| fs::rename(&tmp, &path));
            if let Err(e) = written {
                let _ = fs::remove_file(&tmp);
                return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display())));
            }
        }
        Ok(Staged { dir: dir.to_path_buf() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Every staged binary, in the workloads' order.
    pub fn all(&self) -> Vec<PathBuf> {
        WORKLOADS.iter().map(|(name, _)| self.dir.join(format!("prism-{name}"))).collect()
    }

    /// The staged binary of workload `name`.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        WORKLOADS.iter().any(|(n, _)| *n == name).then(|| self.dir.join(format!("prism-{name}")))
    }
}
