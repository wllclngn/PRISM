//! The old tree's side of a run of old against new: What a command of it
//! finds at the folder's own path: The old tree with the folder's tests laid
//! over its own, as the run was sent. What it builds is its own, in its tree
//! and in the folders outside it that the project builds in, and stays with
//! the old tree for the next run to go on from. The folder's own builds are
//! out of its sight: Each is newer than the old tree's code, and a build that
//! goes by time would take it for its own.

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::SystemTime;

use prism_core::child::{Laid, Writes};
use prism_core::log::reason;
use prism_core::tree::{self, Frozen, copied, covers, placed};
use prism_core::user::{self, User};

use crate::old::{Old, inside};

/// What a folder of tests is called, wherever it stands in a project.
const TESTS: &str = "tests";
/// What opens the name of a folder a project builds in outside its tree,
/// after the project's own.
const BUILD: &str = "-build";
/// The folder Python keeps what it compiled in, which it makes again itself.
const COMPILED: &str = "__pycache__";

/// Whether the file at `name` is a test's or something its tests read.
fn of_tests(name: &Path) -> bool {
    name.parent().is_some_and(|dir| dir.iter().any(|part| part == TESTS))
}

/// Where a project builds outside its tree: In `roots`, each folder whose
/// name one of `names` and "-build" open, and in its guests, on the disks that
/// stand in `disks`.
#[derive(Clone, Debug, Default)]
pub struct Outside {
    pub roots: Vec<PathBuf>,
    pub names: Vec<String>,
    pub disks: PathBuf,
    /// Where the project's old trees have such disks of their own: Each is as
    /// large as what it holds, and the folder of a side may be memory.
    pub old_disks: PathBuf,
}

/// What a side found as its first command started.
#[derive(Clone, Debug)]
struct Found {
    /// What git ignores in the folder, each a path from there.
    ignored: Vec<PathBuf>,
    /// The folders outside it that the folder's own builds stand in.
    builds: Vec<PathBuf>,
}

pub struct Side {
    /// The folder whose place it takes.
    pub folder: PathBuf,
    /// Its files as the run was sent, in order, and the copy of them.
    names: Vec<PathBuf>,
    sent: PathBuf,
    /// The folders in it that are repositories of their own.
    nested: Vec<PathBuf>,
    /// The tests of the folder's that were left off it and that it has no
    /// older one of.
    without: Vec<PathBuf>,
    /// Where it stands from run to run.
    own: PathBuf,
    outside: Outside,
    found: OnceLock<Result<Found, String>>,
    /// What its commands were given of the folder's own.
    given: Mutex<BTreeSet<PathBuf>>,
}

impl Side {
    /// The side of `old` in a run of the folder `new` was taken of: Its files
    /// copied to `sent`, which goes with the run, and what it builds kept
    /// under `root` for as long as the tree is the project's old one. A test
    /// of the folder's at or under one of `without` is left off it.
    pub fn take(old: &Old, new: &Frozen, without: &[PathBuf], sent: PathBuf, root: &Path, outside: Outside, me: &User) -> Result<Side, String> {
        let left = |name: &Path| without.iter().any(|path| name.starts_with(path));
        let (off, over): (BTreeSet<&Path>, BTreeSet<&Path>) = new.names.iter().map(PathBuf::as_path).filter(|name| of_tests(name)).partition(|name| left(name));
        if let Some(none) = without.iter().find(|path| path.as_os_str().is_empty() || !off.iter().any(|name| name.starts_with(path))) {
            return Err(format!("{}: no test of {}'s, by its path from there", none.display(), new.folder.display()));
        }
        // A test the folder no longer holds stays, since what builds the old
        // tree may name it: One goes where a test of the folder's, or a
        // folder of them, takes its place.
        let stays = |name: &Path| !name.ancestors().any(|at| over.contains(at)) && !over.range(name..).next().is_some_and(|next| next.starts_with(name));
        let own = old.files.iter().map(|e| Path::new(&e.path)).filter(|name| stays(name)).map(|name| (&old.at, name));
        let mut names = Vec::with_capacity(old.files.len());
        for (at, name) in own.chain(over.iter().map(|name| (&new.at, *name))) {
            copied(&at.join(name), &sent.join(name)).map_err(|e| format!("{}: {}", at.join(name).display(), reason(&e)))?;
            names.push(name.to_path_buf());
        }
        names.sort();
        let without = off.iter().filter(|name| names.binary_search_by(|held| held.as_path().cmp(name)).is_err()).map(|name| name.to_path_buf()).collect();
        let own = root.join(&old.made.tree[..old.made.tree.len().min(12)]);
        user::give_tree(&sent, Some(me)).map_err(|e| format!("{}: {}", sent.display(), reason(&e)))?;
        Ok(Side { folder: new.folder.clone(), names, sent, nested: new.nested.clone(), without, own, outside, found: OnceLock::new(), given: Mutex::default() })
    }

    /// What a command that starts now finds the side by, `needs` the paths it
    /// says it needs. What git ignores of them it gets from the folder where
    /// the side has made none of its own, to read and not to write.
    pub fn laid(&self, needs: &[PathBuf], me: &User) -> Result<Vec<Laid>, String> {
        let found = self.found.get_or_init(|| self.stand(me)).as_ref().map_err(String::clone)?;
        let (tree, git) = (self.tree(), PathBuf::from(".git"));
        let mut laid = Vec::new();
        for name in found.ignored.iter().filter(|name| self.needed(name, needs)).chain(&self.nested).chain([&git]) {
            let (from, at) = (self.folder.join(name), tree.join(name));
            if fs::symlink_metadata(&from).is_err() || covers(&self.names, name) || !empty(&at) {
                continue;
            }
            laid.extend(placed(from, at)?.map(|kept| Laid { writes: Writes::Nowhere, ..kept }));
            self.given.lock().unwrap_or_else(PoisonError::into_inner).insert(name.clone());
        }
        laid.push(Laid { from: tree, at: self.folder.clone(), writes: Writes::There });
        for build in &found.builds {
            let own = self.built(build);
            user::make_dirs(&own, Some(me)).map_err(|e| format!("{}: {}", own.display(), reason(&e)))?;
            laid.push(Laid { from: own, at: build.clone(), writes: Writes::There });
        }
        Ok(laid)
    }

    /// Whether `name`, a path from the folder, is one of `needs`, lies in one
    /// or holds one.
    fn needed(&self, name: &Path, needs: &[PathBuf]) -> bool {
        let mut inside = needs.iter().filter_map(|need| need.strip_prefix(&self.folder).ok()).filter(|need| !need.as_os_str().is_empty());
        inside.any(|need| need.starts_with(name) || name.starts_with(need))
    }

    /// What its commands were given of the folder's own, git's folder aside.
    pub fn given(&self) -> Vec<PathBuf> {
        self.given.lock().unwrap_or_else(PoisonError::into_inner).iter().filter(|name| name.as_os_str() != ".git").cloned().collect()
    }

    /// What the folder holds that a command of the side which needs `needs`
    /// found nothing of and names in `said`: Of what git ignores there, of the
    /// builds outside it and of the tests left off the side. A test that
    /// failed on the old tree for want of one of them says nothing of the
    /// change.
    pub fn lacks(&self, needs: &[PathBuf], said: &str) -> Vec<PathBuf> {
        let Some(Ok(found)) = self.found.get() else { return Vec::new() };
        let made_again = |name: &Path| name.file_name().is_some_and(|name| name == COMPILED);
        let ignored = found.ignored.iter().filter(|name| !made_again(name) && !self.needed(name, needs) && empty(&self.tree().join(name)));
        let lacks = ignored.chain(found.builds.iter().filter(|build| empty(&self.built(build)))).chain(&self.without);
        lacks.filter(|path| named(said, &path.to_string_lossy()) || named(said, self.folder.join(path).to_string_lossy().trim_end_matches('/'))).cloned().collect()
    }

    /// The folders outside its tree that the project builds in and that stand
    /// only since the side's first command started: The old tree's builds,
    /// where the folder's own had none.
    pub fn strays(&self) -> Vec<PathBuf> {
        let Some(Ok(found)) = self.found.get() else { return Vec::new() };
        self.builds().into_iter().filter(|build| !found.builds.contains(build)).collect()
    }

    fn tree(&self) -> PathBuf {
        self.own.join("tree")
    }

    /// Where the side keeps what it builds in the folder `build`.
    fn built(&self, build: &Path) -> PathBuf {
        match build == self.outside.disks {
            true => self.outside.old_disks.join(self.own.file_name().unwrap_or_default()),
            false => self.own.join("built").join(build.strip_prefix("/").unwrap_or(build)),
        }
    }

    fn builds(&self) -> Vec<PathBuf> {
        let ours = |entry: &fs::DirEntry| {
            let name = entry.file_name();
            let named = |own: &String| name.to_str().and_then(|name| name.strip_prefix(own.as_str())).is_some_and(|rest| rest.starts_with(BUILD));
            self.outside.names.iter().any(named) && entry.path().is_dir()
        };
        let disks = Some(&self.outside.disks).filter(|disks| disks.is_dir()).cloned();
        let mut found: Vec<PathBuf> = self.outside.roots.iter().flat_map(|root| fs::read_dir(root).into_iter().flatten().flatten()).filter(ours).map(|entry| entry.path()).chain(disks).collect();
        found.sort();
        found
    }

    /// Put the run's files in the side's tree, in the place of those of the
    /// run before it. A file that is the same stays, so what was built from it
    /// stays built, and one that is not has the time it was put there: What
    /// was built of the one before it may be newer than its own.
    fn stand(&self, me: &User) -> Result<Found, String> {
        let failed = |path: &Path, e: std::io::Error| format!("{}: {}", path.display(), reason(&e));
        let (tree, list) = (self.tree(), self.own.join("files"));
        user::make_dirs(&tree, Some(me)).map_err(|e| failed(&tree, e))?;
        let last = fs::read(&list).unwrap_or_default();
        for name in last.split(|byte| *byte == 0).map(|name| Path::new(OsStr::from_bytes(name))).filter(|name| inside(name)) {
            if self.names.binary_search_by(|held| held.as_path().cmp(name)).is_err() {
                let _ = way(&tree, name).and_then(|()| tree::remove(&tree.join(name)));
            }
        }
        let names: Vec<&[u8]> = self.names.iter().map(|name| name.as_os_str().as_bytes()).collect();
        fs::write(&list, names.join(&0)).map_err(|e| failed(&list, e))?;
        for name in &self.names {
            let (from, to) = (self.sent.join(name), tree.join(name));
            way(&tree, name).map_err(|e| failed(&to, e))?;
            if same(&from, &to) {
                continue;
            }
            if fs::symlink_metadata(&to).is_ok() {
                tree::remove(&to).map_err(|e| failed(&to, e))?;
            }
            copied(&from, &to).map_err(|e| failed(&to, e))?;
            if !last.is_empty() && fs::symlink_metadata(&to).is_ok_and(|meta| meta.is_file()) {
                fs::File::open(&to).and_then(|file| file.set_modified(SystemTime::now())).map_err(|e| failed(&to, e))?;
            }
        }
        user::give_tree(&self.own, Some(me)).map_err(|e| failed(&self.own, e))?;
        Ok(Found { ignored: tree::ignored(&self.folder, me)?, builds: self.builds() })
    }
}

/// Make way for the file `name` of the tree at `root`: What stands for one of
/// the folders it is in and is none goes. A build may put a link there, and
/// what that leads to is not the tree's.
fn way(root: &Path, name: &Path) -> std::io::Result<()> {
    let mut at = root.to_path_buf();
    for part in name.parent().into_iter().flatten() {
        at.push(part);
        if fs::symlink_metadata(&at).is_ok_and(|meta| !meta.is_dir()) {
            return fs::remove_file(&at);
        }
    }
    Ok(())
}

/// Whether `said` holds `path` as a path, whole or as the start of one. A
/// folder named from the one it lies in ends in its slash, by which it is no
/// plain word of `said`'s.
fn named(said: &str, path: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || "/._-+~".contains(c);
    said.match_indices(path).any(|(at, _)| {
        let before = &said[..at];
        let mut after = said[at + path.len()..].chars();
        let ends = path.ends_with('/')
            || match after.next() {
                Some('.') => !after.next().is_some_and(part),
                Some(c) => c == '/' || !part(c),
                None => true,
            };
        ends && !before.strip_suffix("./").unwrap_or(before).ends_with(part)
    })
}

/// Whether nothing is at `path`, or no more than a place for something to be
/// laid over: A folder or a file with nothing in it.
fn empty(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(_) => true,
        Ok(meta) if meta.is_dir() => fs::read_dir(path).is_ok_and(|mut held| held.next().is_none()),
        Ok(meta) => meta.is_file() && meta.len() == 0,
    }
}

/// Whether the file at `to` is the one at `from`, of its mode and its time,
/// or of what it holds where the time is another.
fn same(from: &Path, to: &Path) -> bool {
    let (Ok(theirs), Ok(ours)) = (fs::symlink_metadata(from), fs::symlink_metadata(to)) else { return false };
    match theirs.is_symlink() {
        true => ours.is_symlink() && fs::read_link(from).ok() == fs::read_link(to).ok(),
        false => {
            let alike = || fs::read(from).is_ok_and(|held| fs::read(to).is_ok_and(|ours| ours == held));
            ours.is_file() && theirs.len() == ours.len() && theirs.permissions() == ours.permissions() && (theirs.modified().ok() == ours.modified().ok() || alike())
        }
    }
}
