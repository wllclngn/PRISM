//! What a guest's runs keep, as a user runs it: The binary itself over a
//! guest that runs what it is told in a root of its own. Each boot makes that
//! root afresh, so what a later run finds there is what PRISM kept for it.
mod common;

use std::fs::{self, File};
use std::os::unix::fs::{FileExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::booted::rooted;
use common::{git, kept, text, vm};
use prism_core::user::User;

/// A build that goes by time, of the tree's first file.
const BUILD: &str = r#"mkdir -p "$B"; if [ -e "$B/out" ] && [ ! a -nt "$B/out" ]; then echo "| built before"; else cp a "$B/out"; echo "| built"; fi; echo "| $(cat "$B/out")""#;

/// What its guest's file says of its runs: The folder it builds in is kept.
const BUILDS: &str = "root = true\nenv = { B = \"/var/tmp/build\" }\nkeep = [\"/var/tmp/build\"]";

/// Everything the folder a command starts in holds, its modes among it.
const ALL: &str = r#"find . -mindepth 1 -printf '%y%m %P %l\n' | sort | while read -r line; do echo "| $line"; done; cat a sub/* | while read -r line; do echo "| $line"; done"#;

fn write(at: PathBuf, text: &str) {
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(at, text).unwrap();
}

/// A case of a guest whose file says `run` of its runs, built, with a
/// checkout of three files to push.
fn built(name: &str, run: &str) -> PathBuf {
    let dir = rooted(
        &format!("kept-{name}"),
        &format!("name = \"case\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\ninto = \"/opt\"\nbound = 60\npush = [\"tree\"]\n{run}\n"),
    );
    for (file, text) in [("a", "one\n"), ("sub/b", "two\n"), ("sub/c", "three\n")] {
        write(dir.join("tree").join(file), text);
    }
    git(&dir.join("tree"), &["init", "-q"]);
    let out = vm(&dir, &["build", &file(&dir)]);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    dir
}

fn file(dir: &Path) -> String {
    dir.join("guest.toml").display().to_string()
}

/// The file of the disk the case's runs keep things on.
fn disk(dir: &Path) -> PathBuf {
    dir.join("cache/vm/disks/case.ext4")
}

/// A run of `script` in the guest, `options` ahead of its file: What the
/// script printed past a bar, and what PRISM said of each folder it pushed.
fn ran(dir: &Path, options: &[&str], script: &str) -> (Vec<String>, Vec<String>) {
    let out = vm(dir, &[&["run"], options, &[&file(dir), "sh", "-c", script]].concat());
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    let after = |mark: &str| said.lines().filter_map(|line| line.split_once(mark)).map(|(_, rest)| rest.trim_end().to_string()).collect();
    (after("| "), after("INFO]   pushing "))
}

/// A second run sends nothing of a tree that did not change and builds
/// nothing of it. Then what changed goes in alone, what is gone goes, and the
/// build goes on from where it stood.
#[test]
fn a_run_sends_what_changed_since_the_one_before_it_and_finds_its_build_standing() {
    let dir = built("changed", BUILDS);
    let tree = dir.join("tree");
    write(tree.join("with a space\nand a line"), "odd\n");
    let at = format!("{} to /opt/tree: ", tree.display());
    assert!(!disk(&dir).exists());
    assert_eq!(ran(&dir, &[], BUILD), (vec!["built".into(), "one".into()], vec![format!("{at}4 of 4 files, 0.0 MiB")]));
    assert!(disk(&dir).is_file());
    assert_eq!(ran(&dir, &[], BUILD), (vec!["built before".into(), "one".into()], vec![format!("{at}0 of 4 files, 0.0 MiB")]));

    write(tree.join("a"), "ONE\n");
    write(tree.join("new/d"), "four\n");
    fs::remove_dir_all(tree.join("sub")).unwrap();
    write(tree.join("sub"), "a file in the folder's place\n");
    assert_eq!(ran(&dir, &[], BUILD), (vec!["built".into(), "ONE".into()], vec![format!("{at}3 of 4 files, 0.0 MiB; 2 gone")]));
    let (held, sent) = ran(&dir, &[], "find . -type f -print0 | sort -z | while IFS= read -r -d '' f; do printf '| %s\\n' \"$f\" | tr '\\n' ' '; cat \"$f\"; done");
    assert_eq!(held, ["./a ONE", "./new/d four", "./sub a file in the folder's place", "./with a space and a line odd"]);
    assert_eq!(sent, [format!("{at}0 of 4 files, 0.0 MiB")]);
}

/// A run finds its trees as they were pushed, whatever the one before it did
/// to them: What it wrote is gone, and what it changed, its size and its time
/// put back among it, took away or put in another's place is there again.
#[test]
fn a_run_finds_its_trees_as_they_were_pushed_whatever_the_one_before_it_did() {
    let dir = built("clean", BUILDS);
    symlink("sub/b", dir.join("tree/link")).unwrap();
    fs::set_permissions(dir.join("tree/sub/b"), PermissionsExt::from_mode(0o755)).unwrap();
    let as_pushed = ["d755 sub", "f644 a", "f644 sub/c", "f755 sub/b", "l777 link sub/b", "one", "two", "three"];
    assert_eq!(ran(&dir, &[], ALL).0, as_pushed);
    let harm = "touch -r a t && echo ONE > a && touch -r t a && rm link sub/b && mkdir sub/b && echo x > sub/b/x && chmod 600 sub/c && chmod 700 sub && mkdir -p out/deep && echo y > out/deep/y";
    assert!(ran(&dir, &[], harm).1[0].ends_with(": 0 of 4 files, 0.0 MiB"));
    let (held, sent) = ran(&dir, &[], ALL);
    assert_eq!(held, as_pushed);
    assert_eq!(sent, [format!("{} to /opt/tree: 4 of 4 files, 0.0 MiB; 3 gone", dir.join("tree").display())]);
}

/// A file that comes back older than what was built of the one before it is
/// newer than that build in the guest, so a build that goes by time makes it
/// again, and once.
#[test]
fn a_file_older_than_what_was_built_has_the_time_it_is_put_there() {
    let dir = built("older", BUILDS);
    let hour = Duration::from_secs(3600);
    let older = |text: &str, by: Duration| {
        write(dir.join("tree/a"), text);
        File::open(dir.join("tree/a")).unwrap().set_modified(SystemTime::now() - by).unwrap();
    };
    older("one\n", hour);
    let time = "stat -c '| %Y' a";
    let (held, _) = ran(&dir, &[], &format!("{BUILD}; {time}"));
    let first: u64 = held[2].parse().unwrap();
    assert!(SystemTime::UNIX_EPOCH + Duration::from_secs(first) < SystemTime::now() - hour / 2, "its own time where nothing was built before it: {first}");
    older("ONE\n", 2 * hour);
    assert_eq!(ran(&dir, &[], BUILD).0, ["built", "ONE"]);
    assert_eq!(ran(&dir, &[], BUILD), (vec!["built before".into(), "ONE".into()], vec![format!("{} to /opt/tree: 0 of 3 files, 0.0 MiB", dir.join("tree").display())]));
}

/// A run that takes another project's guest as it is keeps a folder of its
/// own by --keep, beside what the guest's file keeps, and a folder within a
/// tree is kept like any other.
#[test]
fn a_run_that_takes_another_s_guest_keeps_folders_of_its_own() {
    let dir = built("borrowed", "root = true");
    let said = |script: &str, options: &[&str]| ran(&dir, options, script).0;
    let each = "for f in /opt/tree/own /var/tmp/more; do [ -e $f/x ] && echo \"| $f stood\"; mkdir -p $f; echo x > $f/x; done; true";
    assert!(said(each, &[]).is_empty());
    assert!(said(each, &[]).is_empty() && !disk(&dir).exists(), "a guest that keeps nothing has no disk");
    let keep = ["--keep", "/opt/tree/own/", "--keep", "/var/tmp/more"];
    assert!(said(each, &keep).is_empty());
    assert_eq!(said(each, &keep), ["/opt/tree/own stood", "/var/tmp/more stood"]);
    assert_eq!(said(each, &keep[2..]), ["/var/tmp/more stood"], "a run has what it asks for alone");
    assert_eq!(said(each, &keep), ["/opt/tree/own stood", "/var/tmp/more stood"]);
}

/// A folder git does not know, such as a build's, goes in by what changed
/// too, its empty folders and its modes with it, and a file alone goes in
/// whole.
#[test]
fn a_folder_git_does_not_know_goes_in_by_what_changed() {
    let dir = built("whole", "keep = [\"/opt/plain\"]");
    let plain = dir.join("plain");
    for (file, text) in [("a", "one\n"), ("sub/b", "two\n"), ("sub/c", "three\n")] {
        write(plain.join(file), text);
    }
    fs::create_dir_all(plain.join("empty")).unwrap();
    fs::set_permissions(plain.join("empty"), PermissionsExt::from_mode(0o700)).unwrap();
    write(dir.join("lone.conf"), "lone\n");
    let (at, lone) = (plain.display().to_string(), dir.join("lone.conf").display().to_string());
    let push = ["--push", &at, "--push", &lone];
    let all = format!("[ \"$(cat /opt/lone.conf)\" = lone ] && cd /opt/plain || exit 1; {ALL}");
    let as_pushed = ["d700 empty", "d755 sub", "f644 a", "f644 sub/b", "f644 sub/c", "one", "two", "three"];
    let (held, sent) = ran(&dir, &push, &all);
    assert_eq!(held, as_pushed);
    assert_eq!(sent[1..], [format!("{at} to /opt/plain: 3 of 3 files, 0.0 MiB"), format!("{lone} to /opt/lone.conf")]);
    write(plain.join("sub/b"), "TWO\n");
    let (held, sent) = ran(&dir, &push, &all);
    assert_eq!(held[6], "TWO");
    assert_eq!(sent[1..], [format!("{at} to /opt/plain: 1 of 3 files, 0.0 MiB"), format!("{lone} to /opt/lone.conf")]);
}

/// The disk is the box's user's to remove, and the next run begins from
/// nothing. One the guest does not take is named with that.
#[test]
fn a_disk_that_is_gone_is_made_again_and_one_the_guest_refuses_is_named() {
    let dir = built("gone", BUILDS);
    assert_eq!(ran(&dir, &[], BUILD).0, ["built", "one"]);
    fs::remove_file(disk(&dir)).unwrap();
    let (held, sent) = ran(&dir, &[], BUILD);
    assert_eq!(held, ["built", "one"]);
    assert!(sent[0].ends_with(": 3 of 3 files, 0.0 MiB"), "{sent:?}");
    let made = kept(&dir, "mkfs.log");
    assert_eq!(made.len(), 2, "{made:#?}");
    assert!(made[0].starts_with("mkfs.ext4 -F -q ") && made[0].contains(" -L prism-kept "), "{made:#?}");

    write(dir.join("state/disk-refuses"), "");
    let out = vm(&dir, &["run", &file(&dir), "true"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    let refused = format!("the guest does not mount {}", User::invoking().unwrap().home.join(".cache/prism/vm/disks/case.ext4").display());
    assert!(said.contains(&refused) && said.contains("bad superblock") && said.contains("removed, the next run makes it again"), "{said}");
}

/// What a guest wrote in the minute before it was cut short may be there in
/// part: That goes, so it is pushed and built again, and the rest stays.
#[test]
fn what_a_guest_wrote_just_before_it_was_cut_short_is_made_again() {
    let dir = built("cut", BUILDS);
    assert_eq!(ran(&dir, &[], BUILD).0, ["built", "one"]);
    // What ext4 says in its superblock for as long as it is mounted, its disk
    // last written to this many seconds after the run.
    let cut = |after: u64| {
        let file = File::options().write(true).open(disk(&dir)).unwrap();
        file.write_all_at(&4u32.to_le_bytes(), 1024 + 0x60).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(after)).unwrap();
    };
    cut(90);
    let (held, sent) = ran(&dir, &[], BUILD);
    assert_eq!(held, ["built before", "one"]);
    assert!(sent[0].ends_with(": 0 of 3 files, 0.0 MiB"), "{sent:?}");
    cut(0);
    let (held, sent) = ran(&dir, &[], BUILD);
    assert_eq!(held, ["built", "one"]);
    assert!(sent[0].ends_with(": 3 of 3 files, 0.0 MiB"), "{sent:?}");
}
