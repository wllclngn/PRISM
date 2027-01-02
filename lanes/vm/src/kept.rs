//! What a guest's runs keep: A disk of PRISM's own, made for the guest at
//! the first run that keeps anything. On it are the folders a run names,
//! such as a build's, and every folder a run pushes, so a push sends what
//! changed since the one before it. A run finds what it pushed as it pushed
//! it, whatever the one before it did there.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prism_core::tools::{quote, single_quoted};
use prism_core::user::{self, User};
use prism_core::{log, sha256};

use crate::boot::{self, Fault, Kind, Places, Tree, Up};
use crate::guest::{self, ADMIN, Guest};
use crate::reason;

/// What the guest finds its file system by.
const LABEL: &str = "prism-kept";
/// What it grows to at the most: Its file takes up what is on it alone.
const SIZE: &str = "16G";
/// Where the guest has it.
const AT: &str = "/var/lib/prism";
/// Longer than a guest's kernel waits to put what a file was given on its
/// disk.
const SETTLED: Duration = Duration::from_secs(60);

/// A path in a tree, its bytes as they are.
type Name = Vec<u8>;

/// What a push puts at a path.
struct Entry {
    /// Its kind as find names it, its mode and, but for a folder, its size:
    /// What the guest says of it where it stands.
    stands: String,
    /// What the list of a push holds of it: The same, with a file's time or
    /// where a link leads.
    listed: Vec<u8>,
    /// A file's time.
    time: Option<SystemTime>,
    size: u64,
}

impl Entry {
    /// What is at `at`: None for what no archive carries.
    fn of(at: &Path) -> io::Result<Option<Entry>> {
        let meta = fs::symlink_metadata(at)?;
        let (is, mode) = (meta.file_type(), meta.mode() & 0o7777);
        if is.is_dir() {
            let stands = format!("d{mode:o}");
            return Ok(Some(Entry { listed: stands.clone().into_bytes(), stands, time: None, size: 0 }));
        }
        let kind = match is {
            _ if is.is_file() => 'f',
            _ if is.is_symlink() => 'l',
            _ if is.is_fifo() => 'p',
            _ => return Ok(None),
        };
        let stands = format!("{kind}{mode:o} {}", meta.len());
        let (listed, time) = match is.is_symlink() {
            true => ([stands.as_bytes(), b" ", fs::read_link(at)?.as_os_str().as_bytes()].concat(), None),
            false => (format!("{stands} {}.{:09}", meta.mtime(), meta.mtime_nsec()).into_bytes(), Some(meta.modified()?)),
        };
        Ok(Some(Entry { stands, listed, time, size: meta.len() }))
    }

    fn folder(&self) -> bool {
        self.stands.starts_with('d')
    }
}

/// What `tree` puts in the guest, each by its path in the tree with every
/// folder on the way among them, and the folder on the host it is packed
/// from.
fn wanted(tree: &Tree) -> io::Result<(&Path, BTreeMap<Name, Entry>)> {
    let mut entries = BTreeMap::new();
    if let Kind::Git(copy) = &tree.kind {
        for name in copy.names.iter().flat_map(|name| name.ancestors()).filter(|name| !name.as_os_str().is_empty()) {
            let key = name.as_os_str().as_bytes();
            if !entries.contains_key(key) {
                entries.extend(Entry::of(&copy.at.join(name))?.map(|entry| (key.to_vec(), entry)));
            }
        }
        return Ok((&copy.at, entries));
    }
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        for held in fs::read_dir(tree.source.join(&folder))? {
            let name = folder.join(held?.file_name());
            let Some(entry) = Entry::of(&tree.source.join(&name))? else { continue };
            if entry.folder() {
                folders.push(name.clone());
            }
            entries.insert(name.into_os_string().into_encoded_bytes(), entry);
        }
    }
    Ok((&tree.source, entries))
}

/// What the guest answered of a tree: What stands there, each with whether it
/// changed since the push before this one was done, and that push's list.
#[derive(Default)]
struct Held {
    stands: BTreeMap<Name, (bool, String)>,
    listed: BTreeMap<Name, Vec<u8>>,
}

impl Held {
    /// Each thing is two strings that end in a zero, what it is and its path,
    /// and two empty ones stand between what is there and the list.
    fn read(said: &[u8]) -> Held {
        let (mut held, mut words, mut listed) = (Held::default(), said.split(|byte| *byte == 0), false);
        while let (Some(is), Some(path)) = (words.next(), words.next()) {
            match is.split_first() {
                None => listed = true,
                Some(_) if listed => drop(held.listed.insert(path.to_vec(), is.to_vec())),
                Some((changed, is)) => drop(held.stands.insert(path.to_vec(), (*changed == b'n', String::from_utf8_lossy(is).into_owned()))),
            }
        }
        held
    }

    /// Whether what stands at `path` is `entry`, as the push before this one
    /// put it there.
    fn has(&self, path: &Name, entry: &Entry) -> bool {
        self.stands.get(path).is_some_and(|(changed, stands)| !changed && *stands == entry.stands) && self.listed.get(path) == Some(&entry.listed)
    }
}

/// Where the folder of the guest at `path` stands on the disk, among `all` of
/// its kind.
fn own(all: &str, path: &str) -> String {
    format!("{AT}/{all}/{}", &sha256::hex(path.as_bytes())[..16])
}

/// A list of paths as what reads one in the guest or here takes it.
fn list<'a>(paths: impl IntoIterator<Item = &'a Name>) -> Vec<u8> {
    paths.into_iter().flat_map(|path| path.iter().copied().chain([0])).collect()
}

/// `line` of a shell's, for the guest to run as root.
fn as_root(line: &str) -> String {
    format!("sudo sh -c {}", single_quoted(line))
}

/// Whether the guest that had the disk at `file` last never put it down, by
/// ext4's own word: Its superblock says for as long as it is mounted that
/// its journal is to be gone through.
fn cut_short(file: &Path) -> bool {
    const INCOMPATIBLE: u64 = 1024 + 0x60;
    const RECOVER: u32 = 4;
    let mut word = [0u8; 4];
    File::open(file).and_then(|file| file.read_exact_at(&mut word, INCOMPATIBLE)).is_ok_and(|()| u32::from_le_bytes(word) & RECOVER != 0)
}

/// The disk a run has.
pub(crate) struct Kept {
    /// Its file.
    pub(crate) file: PathBuf,
    /// A time later than what any run built on it and earlier than what this
    /// one will: Half way from the last write to it to now, so a guest's
    /// clock that is a second off the host's changes neither. None for a new
    /// one.
    between: Option<SystemTime>,
    /// What the guest that had it last wrote since this may be there in part:
    /// It was cut short.
    unsettled: Option<SystemTime>,
}

impl Kept {
    /// The disk for a run of `g`, made where there is none: None for a run
    /// that keeps nothing. Its file system is the host's work, so a guest
    /// needs no tool for it.
    pub(crate) fn of(g: &Guest, places: &Places, me: &User) -> Result<Option<Kept>, Fault> {
        if g.run.keep.is_empty() {
            return Ok(None);
        }
        let (file, folder) = (places.disk(g), places.disks());
        let failed = |path: &Path, e: &io::Error| Fault::Setup(format!("{}: {}", path.display(), reason(e)));
        if let Ok(meta) = fs::metadata(&file) {
            let last = meta.modified().map_err(|e| failed(&file, &e))?;
            let between = last + SystemTime::now().duration_since(last).unwrap_or_default() / 2;
            let unsettled = cut_short(&file).then(|| last - SETTLED);
            let less = if unsettled.is_some() { ", less what was written in the last minute of a guest that was cut short" } else { "" };
            log::info(format!("KEPT: {} MiB, in {}{less}", (meta.blocks() * 512) >> 20, file.display()));
            return Ok(Some(Kept { file, between: Some(between), unsettled }));
        }
        user::make_dirs(&folder, Some(me)).map_err(|e| failed(&folder, &e))?;
        // One that was cut short in the making is none.
        let part = file.with_extension("part");
        let _ = fs::remove_file(&part);
        let create: [&OsStr; 7] = ["qemu-img".as_ref(), "create".as_ref(), "-q".as_ref(), "-f".as_ref(), "raw".as_ref(), part.as_os_str(), SIZE.as_ref()];
        boot::host(&create, me)?;
        let mkfs = [guest::EXT4.tool].into_iter().chain(guest::EXT4.words.iter().copied()).chain(["-m", "0", "-L", LABEL]);
        boot::host(&mkfs.map(OsStr::new).chain([part.as_os_str()]).collect::<Vec<_>>(), me)?;
        boot::moved(&part, &file)?;
        log::info(format!("KEPT: nothing yet, in {}", file.display()));
        Ok(Some(Kept { file, between: None, unsettled: None }))
    }

    /// Put the disk, the folders the run keeps and `trees` in their places in
    /// the guest. Each tree is brought up to date where it stands on the
    /// disk, ahead of anything being mounted over another.
    pub(crate) fn stand(&self, up: &mut Up, g: &Guest, trees: &[&Tree]) -> Result<(), Fault> {
        let mut mount = format!("mkdir -p {AT} && mount -t ext4 -o discard LABEL={LABEL} {AT} && mount --make-private {AT} && mkdir -p {AT}/trees {AT}/folders");
        if let Some(since) = self.unsettled.and_then(|time| time.duration_since(UNIX_EPOCH).ok()) {
            mount.push_str(&format!(" && find {AT}/trees {AT}/folders ! -type d -newerct @{} -delete", since.as_secs()));
        }
        up.ask(&as_root(&mount)).map_err(|why| {
            Fault::Failed(format!("the guest does not mount {}, and once that is removed, the next run makes it again: {why}", self.file.display()))
        })?;
        let who = if g.run.root { "root" } else { ADMIN };
        let (mut line, mut places) = (String::from("set -e"), BTreeMap::new());
        for tree in trees {
            let own = own("trees", &tree.lands);
            line.push_str(&format!("; chmod 755 {own}; chown {who}: {own}"));
            places.insert(tree.lands.as_str(), own);
        }
        for folder in &g.run.keep {
            let own = own("folders", folder);
            if !places.contains_key(folder.as_str()) {
                line.push_str(&format!("; test -d {own} || {{ mkdir {own}; chown {who}: {own}; }}"));
                places.insert(folder, own);
            }
        }
        for tree in trees {
            let inside: Vec<&str> = places.keys().filter_map(|at| at.strip_prefix(tree.lands.as_str())?.strip_prefix('/')).collect();
            self.push(up, who, tree, &inside).map_err(|why| Fault::Failed(format!("{}: {why}", tree.source.display())))?;
        }
        // A path comes after every folder it is in.
        for (at, own) in &places {
            line.push_str(&format!("; mkdir -p {0}; mount --bind {own} {0}", quote(at)));
        }
        up.ask(&as_root(&line)).map(drop)
    }

    /// Bring `tree` up to date on the disk, all of it `who`'s. `inside` is
    /// where something else is mounted in it, and the folders for that stay.
    fn push(&self, up: &mut Up, who: &str, tree: &Tree, inside: &[&str]) -> Result<(), Fault> {
        let (from, wanted) = wanted(tree).map_err(|e| Fault::Failed(reason(&e)))?;
        let own = own("trees", &tree.lands);
        // Whatever changed a file, its status is newer than the list then, and
        // a folder's is for what a run does in it. Where no push was done,
        // nothing that stands is taken for one's.
        let asked = format!(
            "if test -e {own}.list; then \
             find {own} -mindepth 1 \\( ! -user {who} -printf n -o ! -type d -cnewer {own}.list -printf n -o -printf o \\) \
             \\( -type d -printf 'd%m\\0' -o -printf '%y%m %s\\0' \\) -printf '%P\\0' && printf '\\0\\0' && cat {own}.list; \
             else rm -rf {own} && mkdir {own}; fi"
        );
        let held = Held::read(&up.answer(&as_root(&asked), None)?);
        let stays = |path: &Name| inside.iter().any(|at| at.as_bytes().strip_prefix(path.as_slice()).is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/")));
        let folder = |path: &Name| held.stands[path].1.starts_with('d');
        let gone = |path: &&Name| match wanted.get(*path) {
            Some(entry) => entry.stands.as_bytes().first() != held.stands[*path].1.as_bytes().first(),
            None => !(folder(path) && stays(path)),
        };
        let gone: Vec<&Name> = held.stands.keys().filter(gone).collect();
        let sent: Vec<(&Name, &Entry)> = wanted.iter().filter(|(path, entry)| !held.has(path, entry)).collect();

        let files = |folder: bool| usize::from(!folder);
        let went: usize = gone.iter().map(|path| files(folder(path))).sum();
        log::info(format!(
            "pushing {} to {}: {} of {} files, {:.1} MiB{}",
            tree.source.display(),
            tree.lands,
            sent.iter().map(|(_, entry)| files(entry.folder())).sum::<usize>(),
            wanted.values().map(|entry| files(entry.folder())).sum::<usize>(),
            sent.iter().map(|(_, entry)| entry.size).sum::<u64>() as f64 / (1 << 20) as f64,
            if went == 0 { String::new() } else { format!("; {went} gone") }
        ));
        if gone.is_empty() && sent.is_empty() {
            return Ok(());
        }
        if !gone.is_empty() {
            up.answer(&as_root(&format!("cd {own} && xargs -0 rm -rf --")), Some(&list(gone)))?;
        }
        // What was built on the disk may be newer than a file that changed
        // since, and a build that goes by time would take it for made of
        // that: No file goes in older than what was built before this run.
        let early = |entry: &Entry| entry.time.zip(self.between).is_some_and(|(time, between)| time < between);
        let (early, as_it_is): (Vec<_>, Vec<_>) = sent.into_iter().partition(|(_, entry)| early(entry));
        for (entries, time) in [(as_it_is, None), (early, self.between)] {
            if entries.is_empty() {
                continue;
            }
            let mut argv: Vec<OsString> = vec!["tar".into(), "-C".into(), from.into(), "--format=posix".into()];
            argv.extend(time.and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|time| format!("--mtime=@{}.{:09}", time.as_secs(), time.subsec_nanos()).into()));
            argv.extend(["--no-recursion", "--null", "-T", "-", "-cf", "-"].map(OsString::from));
            up.carry_in(&argv, &list(entries.into_iter().map(|(name, _)| name)), &format!("sudo tar --no-same-owner -xf - -C {own}"))?;
        }
        // The list is the last of a push, and a push without one never was.
        let listed: Vec<u8> = wanted.iter().flat_map(|(path, entry)| [entry.listed.as_slice(), &[0], path, &[0]].concat()).collect();
        up.answer(&as_root(&format!("chown -R {who}: {own} && cat > {own}.list")), Some(&listed)).map(drop)
    }
}
