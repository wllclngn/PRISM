//! The files a recorded tree touched, read out of calls written here as
//! montauk answers them, over files that stand in the case's own folder.

#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use common::{fixture, program};
use prism_capture::files::{Did, Event, Files, Meets, meets, replayed, touched};

const CWD: u64 = 4_294_967_196;
const READ: u64 = 0o2_000_000;
const MADE: u64 = 0o1 | 0o100 | 0o1000;

fn call(pid: u32, name: &str, args: [u64; 3], result: i64, path: &str, path2: &str) -> (u32, Did) {
    (pid, Did::Call { name: name.into(), args, result, path: path.into(), path2: path2.into() })
}

/// A successful openat of `path` against `folder` for `flags`.
fn openat(pid: u32, folder: u64, path: &str, flags: u64, fd: i64) -> (u32, Did) {
    call(pid, "openat", [folder, 0, flags], fd, path, "")
}

/// The files the calls touched, in the order they are given.
fn files(start: &Path, did: Vec<(u32, Did)>) -> Files {
    let events: Vec<Event> = did.into_iter().enumerate().map(|(at, (pid, did))| Event { at: at as u64, pid, did }).collect();
    replayed(&events, start.to_str().unwrap())
}

/// A case's folder with a file for each of `names`, its path whole and with
/// no link in it.
fn tree(name: &str, names: &[&str]) -> PathBuf {
    let dir = fs::canonicalize(fixture(&format!("files-{name}"))).unwrap();
    for name in names {
        let file = dir.join(name);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, "").unwrap();
    }
    dir
}

/// Each of `names` under `dir`, as a set of what was touched holds them.
fn under(dir: &Path, names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| dir.join(name).to_str().unwrap().to_string()).collect()
}

#[test]
fn a_path_is_read_against_the_folder_it_was_handed_over_with() {
    let dir = tree("placed", &["a", "sub/b", "sub/deep/c", "sub/d", "e", "f"]);
    let whole = dir.join("a").to_str().unwrap().to_string();
    let found = files(
        &dir,
        vec![
            openat(7, CWD, &whole, READ, 3),
            // The step's own folder, then a descriptor open on one below it,
            // and a copy of that descriptor.
            openat(7, CWD, "sub", 0o200_000, 4),
            openat(7, 4, "b", READ, 5),
            call(7, "fcntl", [4, 1030, 0], 9, "", ""),
            openat(7, 9, "deep/c", READ, 5),
            // Another folder of its own, by its path and by a descriptor.
            call(7, "chdir", [0; 3], 0, "sub/deep", ""),
            openat(7, CWD, "../d", READ, 5),
            call(7, "dup2", [4, 12, 0], 12, "", ""),
            call(7, "fchdir", [12, 0, 0], 0, "", ""),
            openat(7, CWD, "../e", READ, 5),
            call(7, "open", [0, READ, 0], 5, "../f", ""),
        ],
    );
    assert_eq!(found, Files { read: under(&dir, &["a", "sub/b", "sub/deep/c", "sub/d", "e", "f"]), ..Files::default() });
}

/// A process goes on with what the one that started it had, and what it
/// changes is its own. One the recording saw nothing of before has no folder.
#[test]
fn a_child_starts_with_its_parents_folder_and_a_stranger_with_none() {
    let dir = tree("forked", &["sub/a", "sub/b", "c"]);
    let found = files(
        &dir,
        vec![
            openat(7, CWD, "sub", 0o200_000, 4),
            call(7, "chdir", [0; 3], 0, "sub", ""),
            (7, Did::Forks(8)),
            call(7, "chdir", [0; 3], 0, "/", ""),
            openat(8, CWD, "a", READ, 5),
            openat(8, 4, "b", READ, 5),
            (8, Did::Runs("../c".into())),
            openat(99, CWD, "lost", READ, 5),
            openat(8, 77, "nowhere", READ, 5),
            // One that failed touched nothing, placed or not.
            openat(99, CWD, "failed", READ, -2),
        ],
    );
    assert_eq!(found.read, under(&dir, &["sub/a", "sub/b", "c"]));
    assert_eq!(found.unplaced, ["lost", "nowhere"].map(String::from).into());
}

/// What was made and went again is no file of the tree's, and what it removed
/// that it had not made is. A file made under one name and moved to another
/// is that other's.
#[test]
fn what_stands_when_the_tree_has_ended_is_what_it_wrote() {
    let dir = tree("wrote", &["out", "log", "both", "cut", "linked", "hard", "soft"]);
    let found = files(
        &dir,
        vec![
            openat(7, CWD, "out.tmp", MADE, 3),
            call(7, "rename", [0; 3], 0, "out.tmp", "out"),
            openat(7, CWD, "gone", MADE, 3),
            call(7, "unlink", [0; 3], 0, "gone", ""),
            call(7, "creat", [0; 3], 3, "log", ""),
            openat(7, CWD, "both", 0o2, 3),
            call(7, "truncate", [0; 3], 0, "cut", ""),
            call(7, "unlinkat", [CWD, 0, 0], 0, "theirs", ""),
            call(7, "renameat2", [CWD, 0, CWD], 0, "moved", "linked"),
            call(7, "linkat", [CWD, 0, CWD], 0, "out", "hard"),
            call(7, "symlinkat", [0, CWD, 0], 0, "out", "soft"),
            openat(7, CWD, "both", READ, 4),
        ],
    );
    assert_eq!(found.written, under(&dir, &["out", "log", "both", "cut", "linked", "hard", "soft"]));
    assert_eq!(found.removed, under(&dir, &["theirs", "moved"]));
    assert_eq!(found.read, under(&dir, &["both"]));
}

/// Two names of one file are one file: A link is followed to what it stands
/// for where the file is read, and through a folder's either way.
#[test]
fn a_link_is_read_as_the_file_it_stands_for() {
    let dir = tree("linked", &["real/lib.a"]);
    symlink("real", dir.join("alias")).unwrap();
    symlink("real/lib.a", dir.join("lib")).unwrap();
    let found = files(&dir, vec![openat(7, CWD, "alias/lib.a", READ, 3), openat(7, CWD, "lib", READ, 3), call(7, "unlink", [0; 3], 0, "alias/old", "")]);
    assert_eq!(found.read, under(&dir, &["real/lib.a"]));
    assert_eq!(found.removed, under(&dir, &["real/old"]));
}

/// A folder opened to be listed or stood on, a path opened for its place
/// alone and a file of the kernel's are no files read. What openat2 opens is
/// said to be opened, its flags being nowhere in the record.
#[test]
fn only_a_file_is_a_file() {
    let dir = tree("only", &["sub/a", "place", "two"]);
    let found = files(
        &dir,
        vec![
            openat(7, CWD, "sub", READ, 3),
            openat(7, CWD, "sub", 0o200_000, 3),
            openat(7, CWD, "place", 0o10_000_000, 3),
            openat(7, CWD, "/proc/self/maps", READ, 3),
            openat(7, CWD, "/dev/null", MADE, 3),
            call(7, "openat2", [CWD, 0, 0x7fff_0000], 3, "two", ""),
            call(7, "fcntl", [3, 1, 0], 0, "", ""),
        ],
    );
    assert_eq!(found, Files { opened: under(&dir, &["two"]), ..Files::default() });
}

/// montauk's rows read back: The forks, the execs and the calls, put in the
/// order they ended, and how many events the recording lost.
#[test]
fn a_recording_is_read_by_its_forks_its_execs_and_its_calls() {
    let dir = tree("read", &["bin/tool", "in", "sub/out"]);
    let rows = |columns: &str, rows: &str| format!("printf '%s' '{{\"columns\":[{columns}],\"rows\":[{rows}]}}'");
    let body = format!(
        "case \"$*\" in\n*'--select fork --by timestamp_ns,pid,child_pid --count --json') {} ;;\n*'--select exec --by timestamp_ns,pid,path --count --json') {} ;;\n*'--select syscall --by timestamp_ns,pid,nr,arg0,arg1,arg2,result,path,path2 --count --json') {} ;;\n*--report*) printf '%s' '{{\"schema_version\":1,\"trace\":{{\"dropped_events\":3}},\"reports\":[]}}' ;;\n*) echo \"$*\" >&2; exit 2 ;;\nesac",
        rows("\"timestamp_ns\",\"pid\",\"child_pid\",\"n\"", "[20,7,8,1]"),
        rows("\"timestamp_ns\",\"pid\",\"path\",\"n\"", "[10,7,\"bin/tool\",1]"),
        rows(
            "\"timestamp_ns\",\"pid\",\"nr\",\"arg0\",\"arg1\",\"arg2\",\"result\",\"path\",\"path2\",\"n\"",
            "[30,8,\"openat\",4294967196,1,524288,3,\"in\",\"\",1],[15,7,\"chdir\",1,0,0,0,\"sub\",\"\",1],[40,7,\"openat\",18446744073709551516,1,577,3,\"out\",\"\",1],[41,7,\"openat\",4294967196,1,524288,-2,\"absent\",\"\",1]"
        ),
    );
    program(&dir.join("montauk"), &format!("#!/bin/sh\n{body}\n"));
    // The child was started after the folder changed, so both stand in it.
    fs::write(dir.join("sub/in"), "").unwrap();
    let found = touched(dir.join("montauk").as_os_str(), &dir.join("events.bin"), dir.to_str().unwrap()).unwrap();
    assert_eq!(found, Files { read: under(&dir, &["bin/tool", "sub/in"]), written: under(&dir, &["sub/out"]), dropped: 3, ..Files::default() });
}

/// Every file one tree touched that another wrote, whichever of several
/// wrote it, by sublimation's join of the lists.
#[test]
fn a_file_two_trees_touched_is_found_for_each_that_wrote_it() {
    let dir = tree("meets", &[]);
    let set = |names: &[&str]| -> BTreeSet<String> { names.iter().map(|name| name.to_string()).collect() };
    let touches = [set(&["/a", "/with space", "/own"]), set(&["/a", "/b"]), set(&["/tab\there"])];
    let writes = [set(&["/own"]), set(&["/a", "/with space"]), set(&["/a", "/tab\there"]), set(&[])];
    let meet = |by: usize, wrote: usize, file: &str| Meets { by, wrote, file: file.into() };
    let found = meets(&dir, &touches.iter().collect::<Vec<_>>(), &writes.iter().collect::<Vec<_>>()).unwrap();
    assert_eq!(found, [meet(0, 1, "/a"), meet(0, 1, "/with space"), meet(0, 2, "/a"), meet(1, 2, "/a")]);
    assert_eq!(meets(&dir, &[], &[]).unwrap(), []);
}
