//! A project's folder as git sees it: Every file git tracks there or does not
//! know yet and none it ignores, so work not committed is in it. A run that is
//! sent now and starts later gets a copy taken as it is sent, in a folder that
//! goes with the run, while the folder itself is worked on.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs::{self, DirBuilder, File, Permissions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use crate::child::{self, Laid, Writes};
use crate::guard::{self, Cleanup, Stage};
use crate::journal::Replay;
use crate::log::{self, reason};
use crate::user::{self, User};
use crate::{sha256, tools};

/// The paths git answers `words` with in `folder`, each from there, in order
/// and once.
fn listed(folder: &Path, words: &[&str], me: &User) -> Result<Vec<PathBuf>, String> {
    let out = tools::answered(words[0], tools::git(folder, words, me).answer())?;
    let mut paths: Vec<PathBuf> = out.split(|byte| *byte == 0).filter(|name| !name.is_empty()).map(|name| PathBuf::from(OsStr::from_bytes(name))).collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// The files of `folder` as git sees them, tracked or not, without what it
/// ignores: Each a path from the folder. A folder among them holds a
/// repository of its own, and a file git still tracks may be gone.
pub fn seen(folder: &Path, me: &User) -> Result<Vec<PathBuf>, String> {
    listed(folder, &["ls-files", "-co", "--exclude-standard", "-z"], me)
}

/// What git ignores in `folder`, each a path from there: A folder it ignores
/// whole by its own name alone.
pub fn ignored(folder: &Path, me: &User) -> Result<Vec<PathBuf>, String> {
    listed(folder, &["ls-files", "-oi", "--directory", "--exclude-standard", "-z"], me)
}

/// What a child finds `from` by at `at`, where nothing stands yet: A place is
/// made there for it to be laid over. A link is followed where it is laid, so
/// one is copied there and nothing is laid.
pub fn placed(from: PathBuf, at: PathBuf) -> Result<Option<Laid>, String> {
    let meta = fs::symlink_metadata(&from).map_err(|e| format!("{}: {}", from.display(), reason(&e)))?;
    let held = match at.parent() {
        _ if meta.is_dir() => fs::create_dir_all(&at),
        _ if meta.is_symlink() => copied(&from, &at).or_else(|e| if e.kind() == io::ErrorKind::AlreadyExists { Ok(()) } else { Err(e) }),
        Some(above) => fs::create_dir_all(above).and_then(|()| File::create(&at).map(drop)),
        None => Ok(()),
    };
    held.map_err(|e| format!("{}: {}", at.display(), reason(&e)))?;
    Ok((!meta.is_symlink()).then_some(Laid { from, at, writes: Writes::There }))
}

/// Make `folder` for what a child writes to a folder laid for it, each of
/// `files`, one's path there and the file it stands for, in it from the
/// start: What the child finds there then, with the mode and the time of
/// `like`'s own folders.
pub fn aside(folder: &Path, like: &Path, files: &[(PathBuf, &Path)]) -> io::Result<()> {
    let written = folder.join(child::WRITTEN);
    fs::create_dir_all(&written)?;
    fs::create_dir(folder.join(child::WORK))?;
    for (name, from) in files {
        copied(from, &written.join(name))?;
    }
    dated(&written, like)
}

/// Give each folder of `at` the mode and the time of the one it stands for in
/// `like`, which a build may read as it does a file's.
fn dated(at: &Path, like: &Path) -> io::Result<()> {
    let mut folders = vec![PathBuf::new()];
    while let Some(name) = folders.pop() {
        let at = at.join(&name);
        for entry in fs::read_dir(&at)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(name.join(entry.file_name()));
            }
        }
        // A folder `like` holds none of is `at`'s own.
        let Ok(meta) = fs::metadata(like.join(&name)) else { continue };
        fs::set_permissions(&at, Permissions::from_mode(meta.permissions().mode() | 0o700))?;
        File::open(&at)?.set_modified(meta.modified()?)?;
    }
    Ok(())
}

/// One file of a tree: Its content's digest, or its target's where it is a
/// link, and its mode, 644, 755 or link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub digest: String,
    pub mode: String,
    pub path: String,
}

/// What stands at a path of a tree.
pub enum Stands {
    /// A file or a link, as a record lists it.
    File(Entry),
    /// A folder: Where git names one, a repository of its own.
    Folder,
    Nothing,
}

pub fn stands(at: &Path, path: &str) -> io::Result<Stands> {
    let full = at.join(path);
    let Ok(meta) = fs::symlink_metadata(&full) else { return Ok(Stands::Nothing) };
    let (digest, mode) = if meta.file_type().is_symlink() {
        (sha256::hex(fs::read_link(&full)?.as_os_str().as_encoded_bytes()), "link")
    } else if meta.is_file() {
        (sha256::hex_of_file(&full)?, if meta.permissions().mode() & 0o111 != 0 { "755" } else { "644" })
    } else if meta.is_dir() {
        return Ok(Stands::Folder);
    } else {
        return Ok(Stands::Nothing);
    };
    Ok(Stands::File(Entry { digest, mode: mode.to_string(), path: path.to_string() }))
}

/// Copy the file or link at `from` to `to`, its mode and its time kept.
pub fn copied(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    if meta.file_type().is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    fs::copy(from, to)?;
    // Its owner may set the time of a file that is closed to writing.
    File::open(to)?.set_modified(meta.modified()?)
}

/// Whether this process finds something mounted at `path` or under it.
fn mounted(path: &Path) -> io::Result<bool> {
    // The kernel writes each of these four as a backslash and its octal.
    let written = |byte: &u8| match byte {
        b' ' | b'\t' | b'\n' | b'\\' => format!("\\{byte:03o}").into_bytes(),
        _ => vec![*byte],
    };
    let path: Vec<u8> = path.as_os_str().as_bytes().iter().flat_map(written).collect();
    let mounts = fs::read("/proc/self/mountinfo")?;
    let under = |at: &[u8]| at.strip_prefix(path.as_slice()).is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/"));
    Ok(mounts.split(|byte| *byte == b'\n').filter_map(|line| line.split(|byte| *byte == b' ').nth(4)).any(under))
}

/// The bytes `paths` and all in them take on disk, as du(1) counts them: A
/// file under several names once, a link as itself and nothing for what cannot
/// be read. None of `but` is counted.
pub fn takes(paths: Vec<PathBuf>, but: &[PathBuf]) -> u64 {
    let (mut next, mut named, mut bytes) = (paths, HashSet::new(), 0);
    while let Some(path) = next.pop() {
        let Some(meta) = fs::symlink_metadata(&path).ok().filter(|_| !but.contains(&path)) else { continue };
        if !meta.is_dir() && meta.nlink() > 1 && !named.insert((meta.dev(), meta.ino())) {
            continue;
        }
        bytes += meta.blocks() * 512;
        if meta.is_dir() {
            next.extend(fs::read_dir(&path).into_iter().flatten().flatten().map(|entry| entry.path()));
        }
    }
    bytes
}

/// Remove the file at `path`, or the folder there with all it holds. One that
/// something is mounted in stays whole: What is found there is not its own.
pub fn remove(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    if mounted(path)? {
        return Err(io::Error::new(io::ErrorKind::ResourceBusy, "something is mounted in it"));
    }
    match fs::remove_dir_all(path) {
        // A test may leave a folder closed to its own user, and an overlay
        // does.
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => opened(path).and_then(|()| fs::remove_dir_all(path)),
        gone => gone,
    }
}

/// Open the folder at `path` and each in it to their owner.
fn opened(path: &Path) -> io::Result<()> {
    let mut folders = vec![path.to_path_buf()];
    while let Some(at) = folders.pop() {
        fs::set_permissions(&at, Permissions::from_mode(0o700))?;
        for entry in fs::read_dir(&at)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                folders.push(entry.path());
            }
        }
    }
    Ok(())
}

/// A fresh folder of `me`'s under `parent`, closed to everyone else, which
/// goes with all it holds as the run ends: By its holder once what uses it is
/// gone, by the exit guard on an interrupt and by the watcher after a kill.
/// The removal is owed before the folder is made.
pub fn passing(parent: &Path, me: &User) -> Result<(PathBuf, Cleanup), String> {
    let pid = std::process::id();
    let dir = parent.join(format!("{pid}-{}", child::start_time(pid).unwrap_or(0)));
    let gone = dir.clone();
    let label = parent.file_name().unwrap_or_default().to_string_lossy();
    let cleanup = guard::register_with(Stage::Final, &label, &[Replay::Remove { path: dir.clone() }], move || match remove(&gone) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => log::warn(format!("{} was not removed: {e}", gone.display())),
    })
    .map_err(|e| e.to_string())?;
    let made = user::make_dirs(parent, Some(me)).and_then(|()| DirBuilder::new().mode(0o700).create(&dir));
    if let Err(e) = made {
        // What stands at that name is not this run's to remove.
        drop(guard::take(cleanup));
        return Err(format!("{}: {e}", dir.display()));
    }
    // Handed over as a link is, never followed: The name stands under /tmp.
    if let Err(e) = user::give_tree(&dir, Some(me)) {
        guard::undo_now(cleanup);
        return Err(format!("{}: {e}", dir.display()));
    }
    Ok((dir, cleanup))
}

/// Whether `names`, a copy's files in order, hold `name` or a file under it:
/// Git may have stopped seeing one since, and what the folder holds there now
/// would hide the copy's own.
pub fn covers(names: &[PathBuf], name: &Path) -> bool {
    names.get(names.partition_point(|held| held.as_path() < name)).is_some_and(|held| held.starts_with(name))
}

/// A folder as it stood at one moment: A copy of every file git sees there.
#[derive(Clone, Debug)]
pub struct Frozen {
    /// The folder.
    pub folder: PathBuf,
    /// Its copy.
    pub at: PathBuf,
    /// The files the copy holds, each a path from there, in order.
    pub names: Vec<PathBuf>,
    /// The folders in it that are repositories of their own, which the copy
    /// holds nothing of.
    pub nested: Vec<PathBuf>,
}

impl Frozen {
    /// Copy `folder` as it stands to `at`, where nothing stands yet, each
    /// file with its mode and its time.
    pub fn take(folder: &Path, at: PathBuf, me: &User) -> Result<Frozen, String> {
        let failed = |path: &Path, e: io::Error| format!("{}: {}", path.display(), reason(&e));
        let folder = fs::canonicalize(folder).map_err(|e| failed(folder, e))?;
        let all = seen(&folder, me)?;
        fs::create_dir(&at).map_err(|e| failed(&at, e))?;
        let (mut names, mut nested) = (Vec::with_capacity(all.len()), Vec::new());
        for name in all {
            let from = folder.join(&name);
            if fs::symlink_metadata(&from).is_ok_and(|meta| meta.is_dir()) {
                nested.push(name);
                continue;
            }
            match copied(&from, &at.join(&name)) {
                Ok(()) => names.push(name),
                // One git still tracks and the folder no longer holds, a file
                // in the place of its folder among them, or one an editor
                // held for a moment.
                Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {}
                Err(e) => return Err(failed(&from, e)),
            }
        }
        if names.is_empty() {
            return Err(format!("git sees no file in {}", folder.display()));
        }
        user::give_tree(&at, Some(me)).map_err(|e| failed(&at, e))?;
        let files = if names.len() == 1 { "1 file".to_string() } else { format!("{} files", names.len()) };
        log::info(format!("TAKEN: {} as it stands now, {files}", folder.display()));
        Ok(Frozen { folder, at, names, nested })
    }

    /// The copy over the folder itself, with nothing of the folder's own in
    /// it.
    pub fn over(&self) -> Laid {
        Laid { from: self.at.clone(), at: self.folder.clone(), writes: Writes::There }
    }

    /// What a child that starts now finds the copy in the folder's place by,
    /// at the folder's own path. What git does not see there is the folder's
    /// own still, a build's files and the repository itself among it, so what
    /// the child writes there stays. What it writes to a file git sees, or
    /// makes new, is written to the copy and goes with it.
    pub fn laid(&self, me: &User) -> Result<Vec<Laid>, String> {
        let mut own = ignored(&self.folder, me)?;
        own.extend(self.nested.iter().cloned());
        own.push(PathBuf::from(".git"));
        // A folder goes ahead of what is in it.
        own.sort();
        let mut laid: Vec<Laid> = Vec::with_capacity(own.len() + 1);
        for name in own {
            let from = self.folder.join(&name);
            if fs::symlink_metadata(&from).is_err() || covers(&self.names, &name) || laid.last().is_some_and(|last| from.starts_with(&last.from)) {
                continue;
            }
            laid.extend(placed(from, self.at.join(&name))?);
        }
        dated(&self.at, &self.folder).and_then(|()| user::give_tree(&self.at, Some(me))).map_err(|e| format!("{}: {}", self.at.display(), reason(&e)))?;
        laid.push(self.over());
        Ok(laid)
    }
}
