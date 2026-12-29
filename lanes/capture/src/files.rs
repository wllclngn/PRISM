//! The files a recorded tree touched. montauk records each call of the tree
//! that opens, renames, removes or links a file, with the path the call was
//! handed, and each fork and exec beside them. A relative path means nothing
//! without the folder it was given, so the calls are gone through in the
//! order they ended, with each process's own folder and the folders its
//! descriptors are open on. A path that neither places is listed as it was
//! handed over, and never guessed at.

use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Component, Path, PathBuf};

use prism_core::tools::{self, SUBLIMATION};
use serde::Deserialize;
use serde_json::Value;

/// The calls a recording for this keeps: Those that touch a file, and those
/// that say what a relative path is read against.
pub const CALLS: &str = "open,creat,openat,openat2,truncate,rename,renameat,renameat2,unlink,unlinkat,link,linkat,symlink,symlinkat,chdir,fchdir,dup,dup2,dup3,fcntl";
/// The event classes it keeps.
pub const CLASSES: &str = "syscall,fork,exec";
/// The longest path montauk keeps.
pub const PATH_BYTES: u32 = 4095;

/// A descriptor argument that stands for the process's own folder.
const AT_FDCWD: i32 = -100;
const O_ACCMODE: u64 = 0o3;
const O_CREAT: u64 = 0o100;
const O_TRUNC: u64 = 0o1000;
const O_DIRECTORY: u64 = 0o200_000;
const O_PATH: u64 = 0o10_000_000;
/// fcntl's two commands that copy a descriptor.
const F_DUPFD: [u64; 2] = [0, 1030];
/// The folders whose files are no files of anyone's.
const NOBODYS: [&str; 3] = ["/dev", "/proc", "/sys"];

/// One thing a process of the tree did, at the instant it ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub at: u64,
    pub pid: u32,
    pub did: Did,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Did {
    /// A call by its name, its first three arguments, what it returned and
    /// the paths it was handed.
    Call { name: String, args: [u64; 3], result: i64, path: String, path2: String },
    /// It started the process named.
    Forks(u32),
    /// It became the program at a path.
    Runs(String),
}

/// What a tree did to the files it touched, each by its whole path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Files {
    pub read: BTreeSet<String>,
    /// Made or written, and there once the tree had ended.
    pub written: BTreeSet<String>,
    /// Removed, and not of the tree's own making.
    pub removed: BTreeSet<String>,
    /// Opened by a call that does not say what for.
    pub opened: BTreeSet<String>,
    /// Handed over against a folder the recording does not say, as they were
    /// handed over.
    pub unplaced: BTreeSet<String>,
    /// The events montauk dropped: Past none, any of these can lack a file.
    pub dropped: u64,
}

/// A process as the replay has it: Its folder, and the folder or file each of
/// its descriptors is open on.
#[derive(Clone, Default)]
struct Process {
    folder: Option<String>,
    open: HashMap<i32, String>,
}

impl Process {
    /// `path` as this process handed it over with `against`, the descriptor
    /// it is read against: None where the recording does not say what that
    /// is open on.
    fn placed(&self, against: i32, path: &str) -> Option<String> {
        if path.starts_with('/') {
            return Some(path.to_string());
        }
        let base = if against == AT_FDCWD { self.folder.as_ref() } else { self.open.get(&against) }?;
        Some(if path.is_empty() { base.clone() } else { format!("{base}/{path}") })
    }
}

/// A descriptor as a call's register holds it: Its low half, whatever stands
/// above.
#[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
fn descriptor(arg: u64) -> i32 {
    arg as u32 as i32
}

/// `path` with each . and .. taken out by its own words.
fn plain(path: &str) -> String {
    let mut out = PathBuf::from("/");
    for part in Path::new(path).components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::Normal(name) => out.push(name),
            _ => {}
        }
    }
    out.to_string_lossy().into_owned()
}

/// Paths as the file system has them now, each folder asked once.
#[derive(Default)]
struct Real {
    folders: HashMap<PathBuf, Option<PathBuf>>,
}

impl Real {
    /// The path of the name itself, its folder's links followed: For what is
    /// removed or made, a link among them.
    fn name(&mut self, path: &str) -> String {
        let (Some(folder), Some(name)) = (Path::new(path).parent(), Path::new(path).file_name()) else { return plain(path) };
        let real = self.folders.entry(folder.to_path_buf()).or_insert_with(|| fs::canonicalize(folder).ok());
        real.as_ref().map_or_else(|| plain(path), |folder| folder.join(name).to_string_lossy().into_owned())
    }

    /// The path of the file it names, a link followed to it: For what is
    /// read or written.
    fn file(&mut self, path: &str) -> String {
        let name = self.name(path);
        match fs::symlink_metadata(&name).is_ok_and(|meta| meta.is_symlink()) {
            true => fs::canonicalize(&name).map_or(name, |file| file.to_string_lossy().into_owned()),
            false => name,
        }
    }
}

/// The files the processes of `events` touched, in the order those ended,
/// the first of them started in `start`. What stands is asked of the file
/// system as it is now, so this is for right after the tree has ended.
pub fn replayed(events: &[Event], start: &str) -> Files {
    let mut processes: HashMap<u32, Process> = HashMap::new();
    if let Some(first) = events.first() {
        processes.insert(first.pid, Process { folder: Some(start.to_string()), open: HashMap::new() });
    }
    let (mut read, mut written, mut made, mut removed, mut opened) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut unplaced = BTreeSet::new();
    for event in events {
        let process = processes.entry(event.pid).or_default();
        let (name, args, result, path, path2) = match &event.did {
            Did::Forks(child) => {
                let child_of = process.clone();
                processes.insert(*child, child_of);
                continue;
            }
            Did::Runs(path) => {
                match process.placed(AT_FDCWD, path) {
                    Some(path) => drop(read.insert(path)),
                    None => drop(unplaced.insert(path.clone())),
                }
                continue;
            }
            Did::Call { name, args, result, path, path2 } => (name.as_str(), args, *result, path, path2),
        };
        if result < 0 {
            continue;
        }
        let mut place = |process: &Process, against: i32, path: &str| {
            let placed = process.placed(against, path);
            if placed.is_none() {
                unplaced.insert(path.to_string());
            }
            placed
        };
        let own = AT_FDCWD;
        match name {
            "open" | "creat" | "openat" | "openat2" => {
                let (against, flags) = match name {
                    "open" => (own, Some(args[1])),
                    "creat" => (own, Some(O_CREAT | O_TRUNC | 1)),
                    "openat" => (descriptor(args[0]), Some(args[2])),
                    // Its flags are behind a pointer, which no record
                    // follows.
                    _ => (descriptor(args[0]), None),
                };
                let Some(path) = place(process, against, path) else { continue };
                if let Ok(fd) = i32::try_from(result) {
                    process.open.insert(fd, path.clone());
                }
                match flags {
                    None => drop(opened.insert(path)),
                    Some(flags) if flags & (O_PATH | O_DIRECTORY) != 0 => {}
                    Some(flags) => {
                        if flags & O_CREAT != 0 {
                            made.insert(path.clone());
                        }
                        let writes = flags & O_ACCMODE != 0 || flags & (O_CREAT | O_TRUNC) != 0;
                        if writes { written.insert(path) } else { read.insert(path) };
                    }
                }
            }
            "truncate" => drop(place(process, own, path).map(|path| written.insert(path))),
            "rename" | "renameat" | "renameat2" => {
                let (from, to) = if name == "rename" { (own, own) } else { (descriptor(args[0]), descriptor(args[2])) };
                removed.extend(place(process, from, path));
                if let Some(path) = place(process, to, path2) {
                    made.insert(path.clone());
                    written.insert(path);
                }
            }
            "unlink" | "unlinkat" => {
                let against = if name == "unlink" { own } else { descriptor(args[0]) };
                removed.extend(place(process, against, path));
            }
            "link" | "linkat" | "symlink" | "symlinkat" => {
                let against = match name {
                    "linkat" => descriptor(args[2]),
                    "symlinkat" => descriptor(args[1]),
                    _ => own,
                };
                if let Some(path) = place(process, against, path2) {
                    made.insert(path.clone());
                    written.insert(path);
                }
            }
            "chdir" => process.folder = place(process, own, path),
            "fchdir" => process.folder = process.open.get(&descriptor(args[0])).cloned(),
            "dup" | "dup2" | "dup3" | "fcntl" if name != "fcntl" || F_DUPFD.contains(&args[1]) => {
                if let (Some(path), Ok(fd)) = (process.open.get(&descriptor(args[0])).cloned(), i32::try_from(result)) {
                    process.open.insert(fd, path);
                }
            }
            _ => {}
        }
    }
    let mut real = Real::default();
    let theirs = |path: &String| !NOBODYS.iter().any(|folder| Path::new(path).starts_with(folder));
    let mut files = |paths: BTreeSet<String>| -> BTreeSet<String> { paths.into_iter().map(|path| real.file(&path)).filter(theirs).filter(|path| !Path::new(path).is_dir()).collect() };
    let (read, opened) = (files(read), files(opened));
    let written = files(written).into_iter().filter(|path| fs::symlink_metadata(path).is_ok()).collect();
    let mut names = |paths: BTreeSet<String>| -> BTreeSet<String> { paths.into_iter().map(|path| real.name(&path)).filter(theirs).collect() };
    let made = names(made);
    let removed = names(removed).into_iter().filter(|path| !made.contains(path)).collect();
    Files { read, written, removed, opened, unplaced, dropped: 0 }
}

/// One row's cell by its column's name.
struct Cells<'a> {
    columns: &'a [String],
    row: &'a [Value],
}

impl Cells<'_> {
    fn of(&self, name: &str) -> Option<&Value> {
        self.row.get(self.columns.iter().position(|column| column == name)?)
    }

    fn number(&self, name: &str) -> u64 {
        self.of(name).and_then(|cell| cell.as_u64().or_else(|| cell.as_i64().map(i64::cast_unsigned))).unwrap_or(0)
    }

    fn text(&self, name: &str) -> String {
        self.of(name).and_then(Value::as_str).unwrap_or("").to_string()
    }

    fn pid(&self, name: &str) -> u32 {
        u32::try_from(self.number(name)).unwrap_or(0)
    }
}

/// Everything the recorded tree did that says what files it touched, in the
/// order it ended. A thread that finds PRISM exiting halts.
fn events(montauk: &OsStr, at: &Path) -> Result<Vec<Event>, String> {
    let mut all = Vec::new();
    let mut ask = |class: &str, by: &str, did: &dyn Fn(&Cells) -> Did| -> Result<(), String> {
        let answered = crate::rows(montauk, at, &["--select", class, "--by", by, "--count"])?;
        all.extend(answered.rows.iter().map(|row| {
            let cells = Cells { columns: &answered.columns, row };
            Event { at: cells.number("timestamp_ns"), pid: cells.pid("pid"), did: did(&cells) }
        }));
        Ok(())
    };
    ask("fork", "timestamp_ns,pid,child_pid", &|cells| Did::Forks(cells.pid("child_pid")))?;
    ask("exec", "timestamp_ns,pid,path", &|cells| Did::Runs(cells.text("path")))?;
    ask("syscall", "timestamp_ns,pid,nr,arg0,arg1,arg2,result,path,path2", &|cells| Did::Call {
        name: cells.text("nr"),
        args: ["arg0", "arg1", "arg2"].map(|arg| cells.number(arg)),
        result: cells.of("result").and_then(Value::as_i64).unwrap_or(-1),
        path: cells.text("path"),
        path2: cells.text("path2"),
    })?;
    // A fork comes ahead of what its child does in the same instant.
    all.sort_by_key(|event| event.at);
    Ok(all)
}

/// The files the tree recorded at `at` touched, which started in `start`,
/// asked right after it has ended. A thread that finds PRISM exiting halts.
pub fn touched(montauk: &OsStr, at: &Path, start: &str) -> Result<Files, String> {
    let dropped = crate::analyze(montauk, at, &[crate::HEADER_WITH], None, false)?.trace(crate::DROPPED).map_or(0, |n| n as u64);
    Ok(Files { dropped, ..replayed(&events(montauk, at)?, start) })
}

/// A file one tree touched and another wrote.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Meets {
    /// The tree that touched it and the one that wrote it, by their places in
    /// what was asked.
    pub by: usize,
    pub wrote: usize,
    pub file: String,
}

#[derive(Deserialize)]
struct Joined {
    lines: Vec<String>,
}

/// Every file of `touches` that one of `writes` holds under another place, by
/// sublimation's join of the two as lists of lines in `dir`: A writer at a
/// time, since a join answers a line with the first that matches it. A
/// thread that finds PRISM exiting halts.
pub fn meets(dir: &Path, touches: &[&BTreeSet<String>], writes: &[&BTreeSet<String>]) -> Result<Vec<Meets>, String> {
    // A name with a tab or a line's end in it is no line of a list.
    let listed = |path: &&String| !path.contains(['\t', '\n']);
    let list = |name: String, text: String| {
        let file = dir.join(name);
        fs::write(&file, text).map(|()| file.clone()).map_err(|e| format!("{}: {e}", file.display()))
    };
    let lines = touches.iter().enumerate().flat_map(|(by, paths)| paths.iter().filter(listed).map(move |path| format!("{path}\t{by}\n"))).collect();
    let touched = list("touched.lines".into(), lines)?;
    let mut met = Vec::new();
    for (wrote, paths) in writes.iter().enumerate().filter(|(_, paths)| !paths.is_empty()) {
        let theirs = list(format!("written-{wrote}.lines"), paths.iter().filter(listed).map(|path| format!("{path}\n")).collect())?;
        let words: [&OsStr; 6] = ["join".as_ref(), "1".as_ref(), theirs.as_os_str(), "--delim".as_ref(), "\t".as_ref(), touched.as_os_str()];
        let answer = tools::sublimation(words, None, "join")?;
        let joined: Joined = serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} join: its answer did not read: {e}"))?;
        let row = |line: &String| line.rsplit_once('\t').and_then(|(file, by)| Some(Meets { by: by.parse().ok()?, wrote, file: file.to_string() }));
        met.extend(joined.lines.iter().filter_map(row).filter(|meets| meets.by != wrote));
    }
    met.sort();
    Ok(met)
}
