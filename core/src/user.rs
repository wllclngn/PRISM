//! The user a run is for: The one who invoked sudo, or the caller outside it,
//! read from the passwd database and never from HOME. The child lifecycle
//! takes one to run a command as that user, and files PRISM makes under root
//! in that user's tree are handed to them.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, fchown, lchown};
use std::path::{Component, Path, PathBuf};

use crate::sys;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub name: String,
    pub uid: u32,
    pub gid: u32,
    pub home: PathBuf,
}

impl User {
    /// SUDO_USER's passwd entry when sudo set one, else the real uid's.
    pub fn invoking() -> io::Result<User> {
        let found = match std::env::var("SUDO_USER") {
            Ok(name) if !name.is_empty() => Self::by_name(&name)?,
            _ => Self::by_uid(sys::uid())?,
        };
        found.ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "the invoking user has no passwd entry")
        })
    }

    pub fn by_name(name: &str) -> io::Result<Option<User>> {
        Ok(sys::account_by_name(name)?.map(User::from))
    }

    pub fn by_uid(uid: u32) -> io::Result<Option<User>> {
        Ok(sys::account_by_uid(uid)?.map(User::from))
    }

    pub fn groups(&self) -> io::Result<Vec<u32>> {
        sys::group_list(&self.name, self.gid)
    }

    /// Whether this user opens the file at `path` to read and write, as its
    /// mode and its owners say, and None where it is not there: Its owner by
    /// the owner's bits alone, a member of its group by the group's and
    /// anyone else by the rest's. It is not opened, since a device can act on
    /// that.
    pub fn opens(&self, path: &Path) -> Option<bool> {
        let meta = fs::metadata(path).ok()?;
        let in_group = || meta.gid() == self.gid || self.groups().is_ok_and(|groups| groups.contains(&meta.gid()));
        let bits = match meta.uid() == self.uid {
            true => meta.mode() >> 6,
            false if in_group() => meta.mode() >> 3,
            false => meta.mode(),
        };
        Some(self.uid == 0 || bits & 0o6 == 0o6)
    }

    /// HOME, USER, LOGNAME and, when the user's runtime directory exists,
    /// XDG_RUNTIME_DIR: What a command run as this user takes as its own.
    pub fn env(&self) -> Vec<(&'static str, OsString)> {
        let mut env = vec![
            ("HOME", self.home.clone().into_os_string()),
            ("USER", OsString::from(&self.name)),
            ("LOGNAME", OsString::from(&self.name)),
        ];
        let run = PathBuf::from(format!("/run/user/{}", self.uid));
        if run.is_dir() {
            env.push(("XDG_RUNTIME_DIR", run.into_os_string()));
        }
        env
    }

    /// The bytes this user may still take under `path` by its quota there:
    /// None where the file system keeps none. A /tmp of systemd's has one, a
    /// fifth below its size, and no reading of what is free says so.
    pub fn quota_left(&self, path: &Path) -> Option<u64> {
        sys::quota_left(File::open(path).ok()?.as_fd(), self.uid)
    }

    /// `text` with this user's home written as ~ wherever a path begins with
    /// it, so a file the user sends names no account: The home whole, never
    /// inside another path or ahead of more of a name.
    pub fn tilde(&self, text: &str) -> String {
        let home = self.home.to_string_lossy();
        let home = home.trim_end_matches('/');
        if home.is_empty() {
            return text.to_string();
        }
        let named = |c: char| c.is_alphanumeric() || "-_./".contains(c);
        let mut out = String::with_capacity(text.len());
        let mut from = 0;
        for (at, _) in text.match_indices(home) {
            let before = text[..at].chars().next_back();
            let after = text[at + home.len()..].chars().next();
            if before.is_some_and(named) || after.is_some_and(|c| c != '/' && named(c)) {
                continue;
            }
            out.push_str(&text[from..at]);
            out.push('~');
            from = at + home.len();
        }
        out.push_str(&text[from..]);
        out
    }
}

impl From<sys::Account> for User {
    fn from(a: sys::Account) -> User {
        User { name: a.name, uid: a.uid, gid: a.gid, home: a.home }
    }
}

pub fn is_root() -> bool {
    sys::euid() == 0
}

/// PRISM's own folder for what lasts no longer than the boot, as the user it
/// acts as: Under /run for root and in the session's runtime directory for
/// anyone else, or in the temporary one where the session names none.
pub fn runtime() -> PathBuf {
    if is_root() {
        return PathBuf::from("/run/prism");
    }
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|d| d.is_absolute() && d.is_dir()) {
        Some(run) => run.join("prism"),
        None => std::env::temp_dir().join(format!("prism-{}", euid())),
    }
}

/// The uid PRISM acts as.
pub fn euid() -> u32 {
    sys::euid()
}

/// What is wrong with what `meta` describes as a folder of PRISM's in a
/// place anyone may make names in: None where it is a real folder, root's,
/// `owner`'s, PRISM's own or that of the user who ran PRISM, that its group
/// and others cannot write to. One of root's that is such a place itself,
/// as /tmp is under a first root the kernel left open to all, is taken as
/// it stands: A name in it is its maker's to keep, and `unheld` asks the
/// one under it next.
fn not_ours(meta: &fs::Metadata, owner: Option<&User>) -> Option<String> {
    let whose = meta.uid();
    if meta.file_type().is_symlink() {
        return Some("is a link".into());
    }
    if !meta.is_dir() {
        return Some("is no folder".into());
    }
    // A PRISM that runs as root runs for the user who started it, whoever
    // one file of the run is made for: What it starts as root writes its
    // log under that user's folder too, with no owner named for it.
    let ran_by = |uid: u32| User::invoking().is_ok_and(|by| by.uid == uid);
    if whose != 0 && whose != euid() && owner.is_none_or(|owner| owner.uid != whose) && !ran_by(whose) {
        return Some(format!("is {}'s", holder(whose)));
    }
    let place = whose == 0 && meta.mode() & 0o1002 == 0o1002;
    (!place && meta.mode() & 0o022 != 0).then(|| "can be written by its group or by others".to_string())
}

/// The account `uid` is, by its name, or by its number where it has none.
fn holder(uid: u32) -> String {
    User::by_uid(uid).ok().flatten().map_or_else(|| format!("uid {uid}"), |holder| holder.name)
}

/// The names of `path` still to walk, the last first, so the next one comes
/// off the end: A step up is kept as one, and the root and a step in place
/// are none.
fn names(path: &Path) -> Vec<OsString> {
    let name = |part: Component<'_>| match part {
        Component::Normal(name) => Some(name.to_os_string()),
        Component::ParentDir => Some(OsString::from("..")),
        _ => None,
    };
    path.components().rev().filter_map(name).collect()
}

/// Who beside root and the user PRISM runs for could change what runs as
/// the program at `path`, in few words: None where no one could. The file,
/// every folder on the way to it and every link followed on that way is
/// asked, as the kernel walks them. Each must be root's, `owner`'s, PRISM's
/// own or that of the user who ran PRISM, and none may be written by its
/// group or by others. A sticky folder of root's, as /tmp is, is taken as
/// it stands: A name there is its maker's to keep, and each is asked next.
pub fn changeable(path: &Path, owner: Option<&User>) -> Option<String> {
    /// The links the kernel follows on one path before it gives up.
    const LINKS: usize = 40;
    let ran_by = User::invoking().ok();
    let theirs = |uid: u32| uid == 0 || uid == euid() || [owner, ran_by.as_ref()].into_iter().flatten().any(|user| user.uid == uid);
    let wrong = |at: &Path, meta: &fs::Metadata| {
        if !theirs(meta.uid()) {
            return Some(format!("{} is {}'s", at.display(), holder(meta.uid())));
        }
        let kept = meta.is_dir() && meta.uid() == 0 && meta.mode() & 0o1000 != 0;
        (!meta.file_type().is_symlink() && !kept && meta.mode() & 0o022 != 0).then(|| format!("{} can be written by its group or by others", at.display()))
    };
    let asked = |at: &Path| fs::symlink_metadata(at).map_err(|e| format!("{} is not there to ask: {e}", at.display()));
    let whole = match std::path::absolute(path) {
        Ok(whole) => whole,
        Err(e) => return Some(format!("{} names no file: {e}", path.display())),
    };
    let mut at = PathBuf::from("/");
    let mut meta = match asked(&at) {
        Ok(meta) => meta,
        Err(why) => return Some(why),
    };
    let mut left = names(&whole);
    let mut links = 0;
    loop {
        if let Some(why) = wrong(&at, &meta) {
            return Some(why);
        }
        let Some(name) = left.pop() else {
            return (!meta.is_file()).then(|| format!("{} is no file", at.display()));
        };
        if !meta.is_dir() {
            return Some(format!("{} is no folder", at.display()));
        }
        if name == ".." {
            at.pop();
        } else {
            at.push(name);
        }
        meta = match asked(&at) {
            Ok(meta) => meta,
            Err(why) => return Some(why),
        };
        if meta.file_type().is_symlink() {
            if let Some(why) = wrong(&at, &meta) {
                return Some(why);
            }
            links += 1;
            let to = match fs::read_link(&at) {
                Ok(to) if links <= LINKS => to,
                Ok(_) => return Some(format!("{} is reached through more than {LINKS} links", path.display())),
                Err(e) => return Some(format!("{} is not there to ask: {e}", at.display())),
            };
            at.pop();
            if to.is_absolute() {
                at = PathBuf::from("/");
            }
            left.extend(names(&to));
            meta = match asked(&at) {
                Ok(meta) => meta,
                Err(why) => return Some(why),
            };
        }
    }
}

/// The folder on the way to `dir` that PRISM writes nothing under and what
/// is wrong with it, in few words and in full: None where PRISM may write
/// under `dir`. A folder anyone may make names in, as /tmp is, holds a name
/// for whoever makes it first, so a folder that stands in one is taken only
/// where `not_ours` finds nothing wrong with it. One that does not stand
/// yet is PRISM's to make.
fn unheld(dir: &Path, owner: Option<&User>) -> Option<(String, String)> {
    // A name given from the folder PRISM runs in is asked as any other is,
    // and each from the root down: The first folder named is the one the
    // rest hang under.
    let whole = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut down: Vec<&Path> = whole.ancestors().collect();
    down.reverse();
    for pair in down.windows(2) {
        let (above, at) = (pair[0], pair[1]);
        let open = fs::metadata(above).map_or(0, |above| above.mode());
        if open & 0o002 == 0 {
            continue;
        }
        // Without the sticky bit a name there is no one's to keep.
        if open & 0o1000 == 0 {
            let short = format!("{} lies where anyone may rename it", at.display());
            let full = format!("{short}: {} is open to all and lacks the sticky bit, and PRISM writes under nothing there", above.display());
            return Some((short, full));
        }
        if let Some(why) = fs::symlink_metadata(at).ok().and_then(|meta| not_ours(&meta, owner)) {
            let short = format!("{} {why}", at.display());
            let full = format!("{short}: PRISM takes a folder in {}, where anyone may make one, only as a real folder of root's or your own that no one else can write to", above.display());
            return Some((short, full));
        }
    }
    None
}

/// Why PRISM writes nothing under `dir`, for a run to end on: None where it
/// may. `owner` is the user a file is made for, whose folders are PRISM's to
/// write under as root's, its own and those of the user who ran it are.
pub fn refused(dir: &Path, owner: Option<&User>) -> Option<String> {
    unheld(dir, owner).map(|(_, full)| full)
}

/// The folder on the way to `dir` that is not PRISM's to write under, and
/// what is wrong with it in few words: None where there is none.
pub fn not_held(dir: &Path, owner: Option<&User>) -> Option<String> {
    unheld(dir, owner).map(|(short, _)| short)
}

/// Create `dir` and every missing parent, each new one owned by `owner` when
/// PRISM runs as root and closed to its group and to others. Refused where
/// PRISM writes nothing under `dir`: That is asked before anything is made,
/// and again of a name that was taken while it was being made.
pub fn make_dirs(dir: &Path, owner: Option<&User>) -> io::Result<()> {
    let held = || refused(dir, owner).map_or(Ok(()), |why| Err(io::Error::new(io::ErrorKind::PermissionDenied, why)));
    held()?;
    let mut missing = Vec::new();
    let mut at = Some(dir);
    while let Some(d) = at {
        if d.as_os_str().is_empty() || d.exists() {
            break;
        }
        missing.push(d);
        at = d.parent();
    }
    for d in missing.into_iter().rev() {
        match DirBuilder::new().mode(0o755).create(d) {
            Ok(()) => give(d, owner)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => held()?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Open `path` to append, creating it and its parents owned by `owner` when
/// PRISM runs as root. A link at the name leads where its maker chose, so
/// none is followed.
pub fn append_file(path: &Path, owner: Option<&User>) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        make_dirs(parent, owner)?;
    }
    let linked = |e: io::Error| match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => io::Error::new(io::ErrorKind::InvalidInput, format!("{} is a link, and PRISM appends through none", path.display())),
        _ => e,
    };
    // The file is made here, and is `owner`'s, or it stands already and is
    // opened as it is. Asked twice, for one that goes between the two.
    let mut gone = io::Error::from(io::ErrorKind::NotFound);
    for _ in 0..2 {
        match OpenOptions::new().append(true).create_new(true).mode(0o644).open(path) {
            Ok(file) => return given(&file, owner).map(|()| file),
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            Err(_) => {}
        }
        match OpenOptions::new().append(true).custom_flags(sys::O_NOFOLLOW).open(path) {
            Ok(file) => return Ok(file),
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(linked(e)),
            Err(e) => gone = e,
        }
    }
    Err(gone)
}

/// Create `path` afresh to append to, owned by `owner`: AlreadyExists when
/// it is there.
pub fn new_file(path: &Path, owner: Option<&User>) -> io::Result<File> {
    if let Some(parent) = path.parent() {
        make_dirs(parent, owner)?;
    }
    let file = OpenOptions::new().append(true).create_new(true).mode(0o644).open(path)?;
    given(&file, owner)?;
    Ok(file)
}

/// Hand the open `file` to `owner` when PRISM runs as root: The file
/// itself, wherever its name leads by now.
fn given(file: &File, owner: Option<&User>) -> io::Result<()> {
    match owner {
        Some(u) if is_root() && u.uid != 0 => fchown(file, Some(u.uid), Some(u.gid)),
        _ => Ok(()),
    }
}

/// Hand `path` to `owner` when PRISM runs as root: The name itself, never
/// what a link at it points to.
pub fn give(path: &Path, owner: Option<&User>) -> io::Result<()> {
    match owner {
        Some(u) if is_root() && u.uid != 0 => lchown(path, Some(u.uid), Some(u.gid)),
        _ => Ok(()),
    }
}

/// Hand `path` and everything beneath it to `owner` when PRISM runs as root.
/// A link is handed over itself, never followed.
pub fn give_tree(path: &Path, owner: Option<&User>) -> io::Result<()> {
    let Some(u) = owner.filter(|u| is_root() && u.uid != 0) else {
        return Ok(());
    };
    lchown(path, Some(u.uid), Some(u.gid))?;
    if fs::symlink_metadata(path)?.is_dir() {
        for entry in fs::read_dir(path)? {
            give_tree(&entry?.path(), owner)?;
        }
    }
    Ok(())
}
