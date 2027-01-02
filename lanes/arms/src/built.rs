//! What a program was built from, where PRISM ran its build: The folder's
//! files as git sees them, read as the build starts and again once it ended,
//! or the copy of them the build ran on. What is set down of it stands under
//! the program's own digest, so a program names its tree wherever it is run
//! from. One that stands in an old tree needs none of this.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use prism_core::log::reason;
use prism_core::sha256;
use prism_core::tree::{self, Entry, Frozen, Stands, stands};
use prism_core::user::{self, User};

use crate::old::{self, Made, NOT_UTF8, tree_digest};

/// What a build's record calls itself.
const KIND: &str = "built";

/// A folder's files as a build finds them.
pub struct Found {
    /// What an old tree made of them says of itself.
    pub made: Made,
    files: Vec<Entry>,
}

impl Found {
    /// `folder` as it stands now.
    pub fn now(folder: &Path, me: &User) -> Result<Found, String> {
        Found::read(folder, folder, &tree::seen(folder, me)?, me)
    }

    /// The folder `copy` was taken of, as it stood then.
    pub fn sent(copy: &Frozen, me: &User) -> Result<Found, String> {
        Found::read(&copy.folder, &copy.at, &copy.names, me)
    }

    /// `names` of `folder` as they read at `at`.
    fn read(folder: &Path, at: &Path, names: &[PathBuf], me: &User) -> Result<Found, String> {
        let mut files = Vec::with_capacity(names.len());
        for name in names {
            let name = name.to_str().ok_or_else(|| format!("git ls-files: {NOT_UTF8}"))?;
            if let Stands::File(file) = stands(at, name).map_err(|e| format!("{}: {}", at.join(name).display(), reason(&e)))? {
                files.push(file);
            }
        }
        let (commit, dirty) = old::repository(folder, me)?;
        let when = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Ok(Found { made: Made { from: folder.to_path_buf(), when, commit, dirty, tree: tree_digest(&files) }, files })
    }

    /// Each file that reads otherwise in `later`, or stands in one of the
    /// two alone.
    pub fn changed(&self, later: &Found) -> Vec<String> {
        let by_path = |found: &Found| found.files.iter().map(|file| (file.path.clone(), file.clone())).collect::<BTreeMap<String, Entry>>();
        let (these, mut those) = (by_path(self), by_path(later));
        let mut changed: Vec<String> = these.into_iter().filter(|(path, file)| those.remove(path).as_ref() != Some(file)).map(|(path, _)| path).collect();
        changed.extend(those.into_keys());
        changed.sort();
        changed
    }
}

/// Set down in `dir` that the program at `path` is what a build made of
/// `made`: The program's digest.
pub fn set_down(path: &Path, made: &Made, dir: &Path, me: &User) -> Result<String, String> {
    let digest = sha256::hex_of_file(path).map_err(|e| format!("{}: {}", path.display(), reason(&e)))?;
    let at = dir.join(&digest);
    let written = || -> io::Result<()> {
        user::make_dirs(dir, Some(me))?;
        fs::remove_file(&at).or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })?;
        user::new_file(&at, Some(me))?.write_all(old::head(KIND, made).as_bytes())
    };
    written().map_err(|e| format!("{}: {}", at.display(), reason(&e)))?;
    Ok(digest)
}

/// What the program of `digest` was built from, as `dir` holds it: None
/// where PRISM ran no build of it, and why where what stands there is not to
/// go by.
pub(crate) fn of_digest(digest: &str, dir: &Path, me: &User) -> Result<Option<Made>, String> {
    let at = dir.join(digest);
    let Ok(text) = fs::read_to_string(&at) else { return Ok(None) };
    if let Some(why) = user::not_held(dir, Some(me)) {
        return Err(why);
    }
    match old::opened(&text) {
        Some((KIND, made, _)) => Ok(Some(made)),
        _ => Err(format!("{} is no record of a build", at.display())),
    }
}
