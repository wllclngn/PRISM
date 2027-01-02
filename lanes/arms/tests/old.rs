#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use common::{fixture, git, program};
use prism_arms::built::{Found, set_down};
use prism_arms::old::{self, Old, RECORD, Standing};
use prism_core::sha256;
use prism_core::tree::Frozen;
use prism_core::user::User;

fn me() -> User {
    User::invoking().expect("the user the suite runs as")
}

/// A project's folder in `dir`: Two files committed, one of them a program,
/// a link, a file committed and since removed, one changed since, one new,
/// and a build git ignores with a lock file beside it.
fn project(dir: &Path) -> PathBuf {
    let folder = dir.join("Project");
    fs::create_dir_all(folder.join("src")).unwrap();
    fs::create_dir_all(folder.join("target")).unwrap();
    fs::write(folder.join(".gitignore"), "target/\nCargo.lock\n").unwrap();
    fs::write(folder.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(folder.join("gone.txt"), "gone\n").unwrap();
    fs::write(folder.join("notes with spaces.txt"), "first\n").unwrap();
    program(&folder.join("run.py"), "#!/usr/bin/python3\n");
    symlink("src/main.rs", folder.join("entry")).unwrap();
    fs::write(folder.join("target/built.o"), "object\n").unwrap();
    fs::write(folder.join("Cargo.lock"), "locked\n").unwrap();
    git(&folder, &["init", "-q"]);
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "first"]);
    fs::remove_file(folder.join("gone.txt")).unwrap();
    fs::write(folder.join("notes with spaces.txt"), "second\n").unwrap();
    fs::write(folder.join("new.txt"), "new\n").unwrap();
    folder
}

fn paths(old: &Old) -> Vec<&str> {
    old.files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn a_project_is_called_by_its_suites_name_or_its_folders_in_lowercase() {
    let dir = fixture("old-name");
    let folder = project(&dir);
    assert_eq!(old::project(&folder, None), Ok("project".into()));
    assert_eq!(old::place(Path::new("/tmp"), "project"), Path::new("/tmp/project-old"));
    assert_eq!(old::kept_under(Path::new("/home/tester"), "project"), Path::new("/home/tester/.cache/prism/old/project"));
    let other = dir.join("μEd");
    fs::create_dir_all(&other).unwrap();
    assert!(old::project(&other, None).unwrap_err().contains("and \"μed\" is the project's name: project = \"NAME\" in its tests/suite.toml gives it one"));
    assert_eq!(old::project(&other, Some("uEd")), Ok("ued".into()));
    assert!(old::project(&dir.join("none"), None).is_err());
}

#[test]
fn an_old_tree_is_the_folder_as_git_sees_it_with_its_work_not_committed() {
    let dir = fixture("old-make");
    let folder = project(&dir);
    let at = dir.join("project-old");
    let (made, folders) = old::make(&folder, &at, &[], &me()).unwrap();
    assert!(folders.is_empty());
    // What git ignores and what the folder no longer holds stay out, and
    // what is new or changed goes in as it stands.
    assert_eq!(paths(&made), [".gitignore", "entry", "new.txt", "notes with spaces.txt", "run.py", "src/main.rs"]);
    assert!(!at.join("target").exists() && !at.join("Cargo.lock").exists() && !at.join("gone.txt").exists());
    assert_eq!(fs::read_to_string(at.join("notes with spaces.txt")).unwrap(), "second\n");
    assert_eq!(fs::read_link(at.join("entry")).unwrap(), Path::new("src/main.rs"));
    assert_eq!(fs::metadata(at.join("run.py")).unwrap().permissions().mode() & 0o777, fs::metadata(folder.join("run.py")).unwrap().permissions().mode() & 0o777);
    assert_eq!(fs::metadata(at.join("src/main.rs")).unwrap().modified().unwrap(), fs::metadata(folder.join("src/main.rs")).unwrap().modified().unwrap());
    let modes: Vec<&str> = made.files.iter().map(|f| f.mode.as_str()).collect();
    assert_eq!(modes, ["644", "link", "644", "644", "755", "644"]);
    assert_eq!(made.files[5].digest, sha256::hex(b"fn main() {}\n"));
    assert_eq!(made.files[1].digest, sha256::hex(b"src/main.rs"));
    // Its record says where it came from and what it stood on, and reads
    // back as it was made.
    assert_eq!(made.made.from, fs::canonicalize(&folder).unwrap());
    assert_eq!(made.made.commit, git(&folder, &["rev-parse", "HEAD"]));
    assert!(made.made.dirty && !made.kept);
    assert_eq!(made.made.tree, old::tree_digest(&made.files));
    assert_eq!(made.made.tree.len(), 64);
    assert_eq!(old::read_record(&at).unwrap(), made);
    assert!(made.changed().is_empty());
}

#[test]
fn an_old_tree_of_a_commit_is_the_folder_as_the_commit_holds_it_and_the_repository_is_left_as_it_is() {
    let dir = fixture("old-commit");
    let folder = project(&dir);
    let at = dir.join("project-old");
    let first = git(&folder, &["rev-parse", "HEAD"]);
    // A second commit and work since, so the first is one behind where the
    // folder stands, with a repository of its own among its folders.
    let inner = folder.join("vendored");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("theirs.txt"), "theirs\n").unwrap();
    for (at, said) in [(&inner, "theirs"), (&folder, "second")] {
        git(at, &["init", "-q"]);
        git(at, &["add", "-A"]);
        git(at, &["commit", "-q", "-m", said]);
    }
    fs::write(folder.join("later.txt"), "not committed\n").unwrap();
    let was = (fs::read(folder.join(".git/index")).unwrap(), git(&folder, &["status", "--porcelain"]));

    let (made, folders) = old::make_of(&folder, "HEAD~1", &at, &[], &me()).unwrap();
    assert!(folders.is_empty());
    // The commit's files, each as the commit holds it: What was removed
    // since is there, and what came since is not.
    assert_eq!(paths(&made), [".gitignore", "entry", "gone.txt", "notes with spaces.txt", "run.py", "src/main.rs"]);
    assert_eq!((fs::read_to_string(at.join("notes with spaces.txt")).unwrap(), fs::read_to_string(at.join("gone.txt")).unwrap()), ("first\n".to_string(), "gone\n".to_string()));
    assert_eq!(fs::read_link(at.join("entry")).unwrap(), Path::new("src/main.rs"));
    let modes: Vec<&str> = made.files.iter().map(|f| f.mode.as_str()).collect();
    assert_eq!(modes, ["644", "link", "644", "644", "755", "644"]);
    assert_eq!(made.files[5].digest, sha256::hex(b"fn main() {}\n"));
    // Nothing else stands in it, the index it was written out from least
    // of all, and its record names the commit by its hash with no work
    // beside it.
    let mut stands: Vec<String> = fs::read_dir(&at).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    stands.sort();
    assert_eq!(stands, [".gitignore", RECORD, "entry", "gone.txt", "notes with spaces.txt", "run.py", "src"]);
    assert_eq!((made.made.commit.as_str(), made.made.dirty, made.made.from.as_path()), (first.as_str(), false, fs::canonicalize(&folder).unwrap().as_path()));
    assert_eq!(old::standing(&at, &me()), Standing::Tree(made.clone()));
    assert!(made.changed().is_empty());
    // The repository is as it was: Its index byte for byte, and what git
    // says of the folder.
    assert_eq!((fs::read(folder.join(".git/index")).unwrap(), git(&folder, &["status", "--porcelain"])), was);

    // One tree stands. A commit by another of its names is the same tree,
    // and the folder as it stands is another.
    let why = old::make_of(&folder, "HEAD", &at, &[], &me()).unwrap_err();
    assert_eq!(why, format!("{} stands already: One old tree a project, and --replace puts this folder in its place", at.display()));
    let (again, _) = old::make_of(&folder, &first, &dir.join("again"), &[], &me()).unwrap();
    assert_eq!(again.made.tree, made.made.tree);
    let (stood, _) = old::make(&folder, &dir.join("stood"), &[], &me()).unwrap();
    assert_ne!(stood.made.tree, made.made.tree);
    // The commit after it holds the nested repository as a folder no copy
    // follows, and a file git ignores comes from the folder where named.
    let (second, folders) = old::make_of(&folder, "HEAD", &dir.join("second"), &["Cargo.lock".to_string()], &me()).unwrap();
    assert_eq!(folders, ["vendored"]);
    assert_eq!(paths(&second), [".gitignore", "Cargo.lock", "entry", "new.txt", "notes with spaces.txt", "run.py", "src/main.rs"]);
    assert_eq!(fs::read_to_string(dir.join("second/notes with spaces.txt")).unwrap(), "second\n");

    // A project that is a folder of a larger repository takes its own
    // files of the commit, by their paths from it.
    let mono = dir.join("mono");
    let inside = mono.join("Deep Folder/proj");
    fs::create_dir_all(inside.join("src")).unwrap();
    fs::write(mono.join("top.txt"), "top\n").unwrap();
    fs::write(inside.join("src/lib.rs"), "one\n").unwrap();
    git(&mono, &["init", "-q"]);
    git(&mono, &["add", "-A"]);
    git(&mono, &["commit", "-q", "-m", "whole"]);
    fs::write(inside.join("src/lib.rs"), "two\n").unwrap();
    fs::create_dir_all(mono.join("Deep Folder/newer")).unwrap();
    let (part, _) = old::make_of(&inside, "HEAD", &dir.join("proj-old"), &[], &me()).unwrap();
    assert_eq!((paths(&part), fs::read_to_string(dir.join("proj-old/src/lib.rs")).unwrap()), (vec!["src/lib.rs"], "one\n".to_string()));
    assert!(!dir.join("proj-old/top.txt").exists());

    // What names no commit, or a folder the commit does not hold, makes no
    // tree and leaves nothing.
    let none = |named: &str| old::make_of(&folder, named, &dir.join("none-old"), &[], &me()).unwrap_err();
    for named in ["nosuch", "", "--help", "HEAD~9"] {
        assert_eq!(none(named), format!("--commit {named}: no commit of the repository {} stands in", fs::canonicalize(&folder).unwrap().display()));
    }
    let newer = fs::canonicalize(mono.join("Deep Folder/newer")).unwrap();
    assert_eq!(old::make_of(&newer, "HEAD", &dir.join("none-old"), &[], &me()).unwrap_err(), format!("--commit HEAD: {} is no folder of that commit", newer.display()));
    assert!(!dir.join("none-old").exists());
}

#[test]
fn a_tree_is_named_by_its_files_and_by_nothing_else() {
    let dir = fixture("old-digest");
    let folder = project(&dir);
    let (first, _) = old::make(&folder, &dir.join("first"), &[], &me()).unwrap();
    let (again, _) = old::make(&folder, &dir.join("again"), &[], &me()).unwrap();
    assert_eq!(first.made.tree, again.made.tree, "one folder, copied twice");
    fs::write(folder.join("new.txt"), "newer\n").unwrap();
    let (changed, _) = old::make(&folder, &dir.join("changed"), &[], &me()).unwrap();
    assert_ne!(first.made.tree, changed.made.tree, "a file's content");
    fs::set_permissions(folder.join("new.txt"), fs::Permissions::from_mode(0o755)).unwrap();
    let (runs, _) = old::make(&folder, &dir.join("runs"), &[], &me()).unwrap();
    assert_ne!(changed.made.tree, runs.made.tree, "a file's mode");
    // A folder all committed is not dirty, and one with no commit has none.
    git(&folder, &["add", "-A"]);
    git(&folder, &["commit", "-q", "-m", "second"]);
    let (clean, _) = old::make(&folder, &dir.join("clean"), &[], &me()).unwrap();
    assert!(!clean.made.dirty);
    assert_eq!(clean.made.tree, runs.made.tree, "a commit changes no file");
    let bare = dir.join("bare");
    fs::create_dir_all(&bare).unwrap();
    fs::write(bare.join("only.txt"), "only\n").unwrap();
    git(&bare, &["init", "-q"]);
    let (uncommitted, _) = old::make(&bare, &dir.join("bare-old"), &[], &me()).unwrap();
    assert!(uncommitted.made.commit.is_empty() && uncommitted.made.dirty);
    assert_eq!(paths(&uncommitted), ["only.txt"]);
}

#[test]
fn a_tree_takes_a_file_git_ignores_only_where_it_is_named() {
    let dir = fixture("old-with");
    let folder = project(&dir);
    let (made, _) = old::make(&folder, &dir.join("with"), &["Cargo.lock".into()], &me()).unwrap();
    assert!(paths(&made).contains(&"Cargo.lock"));
    assert_eq!(fs::read_to_string(dir.join("with/Cargo.lock")).unwrap(), "locked\n");
    // A name is a file of the folder by its path from there: Nothing above
    // it, nothing by a path from the root, and no folder.
    let outside = dir.join("outside.txt");
    fs::write(&outside, "outside\n").unwrap();
    for bad in ["../outside.txt", outside.to_str().unwrap(), "target", "none.txt", ""] {
        let at = dir.join("refused");
        let why = old::make(&folder, &at, &[bad.to_string()], &me()).unwrap_err();
        assert!(why.starts_with(&format!("--with {bad}: no file of ")), "{why}");
        assert!(!at.exists(), "a refused copy leaves nothing: {bad}");
    }
    assert_eq!(fs::read_to_string(&outside).unwrap(), "outside\n");
}

#[test]
fn one_old_tree_stands_and_a_folder_with_a_repository_of_its_own_is_not_followed() {
    let dir = fixture("old-one");
    let folder = project(&dir);
    let at = dir.join("project-old");
    old::make(&folder, &at, &[], &me()).unwrap();
    let why = old::make(&folder, &at, &[], &me()).unwrap_err();
    assert_eq!(why, format!("{} stands already: One old tree a project, and --replace puts this folder in its place", at.display()));
    let inner = folder.join("vendored");
    fs::create_dir_all(&inner).unwrap();
    fs::write(inner.join("theirs.txt"), "theirs\n").unwrap();
    git(&inner, &["init", "-q"]);
    git(&inner, &["add", "-A"]);
    git(&inner, &["commit", "-q", "-m", "theirs"]);
    let (made, folders) = old::make(&folder, &dir.join("beside"), &[], &me()).unwrap();
    assert_eq!(folders, ["vendored/"]);
    assert!(!paths(&made).iter().any(|p| p.starts_with("vendored")));
    // A folder that is no repository has no tree.
    let plain = dir.join("plain");
    fs::create_dir_all(&plain).unwrap();
    let why = old::make(&plain, &dir.join("plain-old"), &[], &me()).unwrap_err();
    assert!(why.starts_with("git ls-files exited 128: "), "{why}");
    assert!(!dir.join("plain-old").exists());
}

#[test]
fn what_prism_did_not_make_is_named_as_that_and_no_copy_takes_its_place() {
    let dir = fixture("old-standing");
    let folder = project(&dir);
    let at = dir.join("project-old");
    assert_eq!(old::standing(&at, &me()), Standing::Nothing);
    // A tree made by hand holds no record, and neither does a file or a
    // link that leads nowhere.
    fs::create_dir_all(at.join("src")).unwrap();
    fs::write(at.join("src/main.rs"), "by hand\n").unwrap();
    assert_eq!(old::standing(&at, &me()), Standing::Other(None));
    let refused = format!("{} stands already and PRISM did not make it: PRISM removes only a tree it made", at.display());
    assert_eq!(old::not_made(&at, None), refused);
    assert_eq!(old::make(&folder, &at, &[], &me()).unwrap_err(), refused);
    assert_eq!(fs::read_to_string(at.join("src/main.rs")).unwrap(), "by hand\n", "and it stands as it was");
    let (file, link) = (dir.join("a-file-old"), dir.join("a-link-old"));
    fs::write(&file, "a file\n").unwrap();
    symlink(dir.join("nowhere"), &link).unwrap();
    for other in [&file, &link] {
        assert_eq!(old::standing(other, &me()), Standing::Other(None));
        assert!(old::make(&folder, other, &[], &me()).unwrap_err().ends_with("PRISM did not make it: PRISM removes only a tree it made"));
    }
    assert_eq!(fs::read_to_string(&file).unwrap(), "a file\n");
    // A record that reads as none is named with what stands.
    fs::write(at.join(RECORD), "not one\n").unwrap();
    let no_record = format!("{} is no record of an old tree", at.join(RECORD).display());
    assert_eq!(old::standing(&at, &me()), Standing::Other(Some(no_record.clone())));
    let refused = format!("{} stands already and PRISM did not make it ({no_record}): PRISM removes only a tree it made", at.display());
    assert_eq!(old::make(&folder, &at, &[], &me()).unwrap_err(), refused);
    // A tree PRISM made is one, and a build it kept is none.
    let made_at = dir.join("made-old");
    let (made, _) = old::make(&folder, &made_at, &[], &me()).unwrap();
    assert_eq!(old::standing(&made_at, &me()), Standing::Tree(made.clone()));
    let to = made.keep(&["run.py".into()], &dir.join("kept"), &me()).unwrap();
    assert_eq!(old::standing(&to, &me()), Standing::Other(Some(format!("{} is the record of a build PRISM kept", to.join(RECORD).display()))));
}

/// A tree where anyone may make a folder, as in /tmp, is PRISM's only while
/// its folder is the user's own real one and closed to everyone else: One
/// that others can write to and a link to one each read as none of
/// PRISM's, record and all. No make takes their place, and no build names
/// its tree by them.
#[test]
fn a_tree_whose_folder_is_not_the_users_own_reads_as_none_of_prisms() {
    let dir = fixture("old-held");
    let folder = project(&dir);
    let open = dir.join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let at = open.join("project-old");
    let (made, _) = old::make(&folder, &at, &[], &me()).unwrap();
    assert_eq!(fs::metadata(&at).unwrap().permissions().mode() & 0o022, 0, "made closed to everyone else");
    assert_eq!(old::standing(&at, &me()), Standing::Tree(made.clone()));
    let sched = at.join("target/release/sched");
    program(&sched, "#!/bin/true\n");
    let digest = sha256::hex(b"#!/bin/true\n");
    assert_eq!(old::build_of(&sched, &dir.join("builds"), &me()).unwrap(), (digest.clone(), Ok(Some(made.made.clone()))));
    // Open to others, its record is anyone's to have written.
    fs::set_permissions(&at, fs::Permissions::from_mode(0o777)).unwrap();
    let why = format!("{} can be written by its group or by others", at.display());
    assert_eq!(old::standing(&at, &me()), Standing::Other(Some(why.clone())));
    let refused = format!("{} stands already and PRISM did not make it ({why}): PRISM removes only a tree it made", at.display());
    assert_eq!(old::make(&folder, &at, &[], &me()).unwrap_err(), refused);
    assert_eq!(old::make_of(&folder, "HEAD", &at, &[], &me()).unwrap_err(), refused);
    assert_eq!(old::build_of(&sched, &dir.join("builds"), &me()).unwrap(), (digest, Err(why)));
    assert!(at.join(RECORD).exists() && sched.exists(), "and it stands as it was");
    // Closed again it is the tree it was, and a link to it is none.
    fs::set_permissions(&at, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(old::standing(&at, &me()), Standing::Tree(made));
    let link = open.join("linked-old");
    symlink(&at, &link).unwrap();
    assert_eq!(old::standing(&link, &me()), Standing::Other(Some(format!("{} is a link", link.display()))));
    assert!(old::make(&folder, &link, &[], &me()).unwrap_err().starts_with(&format!("{} stands already and PRISM did not make it ({} is a link)", link.display(), link.display())));
}

#[test]
fn a_tree_knows_each_file_it_no_longer_holds_as_copied() {
    let dir = fixture("old-changed");
    let folder = project(&dir);
    let at = dir.join("project-old");
    let (made, _) = old::make(&folder, &at, &[], &me()).unwrap();
    // What a build leaves beside the files is the build's.
    fs::create_dir_all(at.join("target/release")).unwrap();
    program(&at.join("target/release/sched"), "#!/bin/true\n");
    assert!(made.changed().is_empty());
    assert_eq!(made.vouches(&at.join("target/release/sched")), Ok(()));
    fs::write(at.join("src/main.rs"), "fn main() { loop {} }\n").unwrap();
    fs::remove_file(at.join("new.txt")).unwrap();
    fs::set_permissions(at.join("run.py"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::remove_file(at.join("entry")).unwrap();
    symlink("run.py", at.join("entry")).unwrap();
    assert_eq!(made.changed(), ["entry", "new.txt", "run.py", "src/main.rs"]);
    assert_eq!(made.vouches(&at.join("target/release/sched")), Err(format!("{} no longer holds 4 of its files as copied", at.display())));
}

#[test]
fn a_program_is_kept_past_its_tree_under_the_trees_digest() {
    let dir = fixture("old-keep");
    let folder = project(&dir);
    let at = dir.join("project-old");
    let kept = dir.join("kept");
    let (made, _) = old::make(&folder, &at, &[], &me()).unwrap();
    program(&at.join("target/release/sched"), "#!/bin/true\n");
    program(&at.join("target/debug/sched"), "#!/bin/false\n");
    for (bad, why) in [
        ("target/release/none", "no file of"),
        ("../Project/run.py", "no file of"),
        ("target/release", "no file of"),
        (RECORD, "no file of"),
    ] {
        let said = made.keep(&[bad.to_string()], &kept, &me()).unwrap_err();
        assert!(said.starts_with(&format!("--keep {bad}: {why}")), "{said}");
    }
    let twice = made.keep(&["target/release/sched".into(), "target/debug/sched".into()], &kept, &me()).unwrap_err();
    assert_eq!(twice, "--keep target/debug/sched: two programs called sched do not keep in one folder");
    assert!(!kept.exists(), "a refused keep leaves nothing");
    let to = made.keep(&["target/release/sched".into(), "run.py".into()], &kept, &me()).unwrap();
    assert_eq!(to, kept.join(&made.made.tree));
    let build = old::read_record(&to).unwrap();
    assert!(build.kept);
    assert_eq!(build.made, made.made, "a kept build says the tree it came from");
    assert_eq!(paths(&build), ["sched", "run.py"]);
    assert_eq!(fs::read_to_string(to.join("sched")).unwrap(), "#!/bin/true\n");
    assert_eq!(fs::metadata(to.join("sched")).unwrap().permissions().mode() & 0o111, 0o111);
    assert_eq!(old::kept(&kept), std::slice::from_ref(&build));
    // The tree goes whole, and the build stays.
    made.remove().unwrap();
    assert!(!at.exists());
    assert_eq!(old::kept(&kept).len(), 1);
    // A kept build vouches for a program as it kept it and for no other.
    assert_eq!(build.vouches(&to.join("sched")), Ok(()));
    fs::write(to.join("other"), "other\n").unwrap();
    assert_eq!(build.vouches(&to.join("other")), Err(format!("{} is not as PRISM kept it", to.join("other").display())));
    fs::write(to.join("sched"), "#!/bin/false\n").unwrap();
    assert_eq!(build.vouches(&to.join("sched")), Err(format!("{} is not as PRISM kept it", to.join("sched").display())));
    // Dropped, it takes what PRISM kept and leaves what it did not.
    let why = build.clone().remove().unwrap_err();
    assert!(why.starts_with(&format!("{}: ", to.display())), "{why}");
    assert!(to.join("other").exists() && !to.join("sched").exists() && !to.join(RECORD).exists());
    assert!(old::kept(&kept).is_empty());
}

/// A build's record lists what its removal takes, so one that lists a file
/// outside its folder is no record and takes nothing.
#[test]
fn a_record_that_names_a_file_outside_its_folder_is_none() {
    let dir = fixture("old-outside");
    let folder = project(&dir);
    let (made, _) = old::make(&folder, &dir.join("project-old"), &[], &me()).unwrap();
    let kept = dir.join("kept");
    let to = made.keep(&["run.py".into()], &kept, &me()).unwrap();
    let (record, beside) = (to.join(RECORD), dir.join("theirs.txt"));
    let sound = fs::read_to_string(&record).unwrap();
    fs::write(&beside, "theirs\n").unwrap();
    for outside in ["../../theirs.txt", beside.to_str().unwrap(), ".."] {
        fs::write(&record, format!("{sound}{} 644 {outside}\n", sha256::hex(b"theirs\n"))).unwrap();
        assert_eq!(old::read_record(&to).unwrap_err(), format!("{} is no record of an old tree", record.display()), "{outside}");
        assert!(old::kept(&kept).is_empty(), "no build to drop: {outside}");
    }
    fs::write(&record, sound).unwrap();
    old::read_record(&to).unwrap().remove().unwrap();
    assert!(!to.exists() && beside.exists());
}

#[test]
fn a_program_says_the_tree_it_stands_in() {
    let dir = fixture("old-program");
    let folder = project(&dir);
    let at = dir.join("project-old");
    let (made, _) = old::make(&folder, &at, &[], &me()).unwrap();
    let sched = at.join("target/release/sched");
    program(&sched, "#!/bin/true\n");
    assert_eq!(old::of_program(&sched), Some(made.clone()));
    // By where the file is, whatever path names it.
    let link = dir.join("by-another-name");
    symlink(&sched, &link).unwrap();
    assert_eq!(old::of_program(&link), Some(made.clone()));
    let to = made.keep(&["target/release/sched".into()], &dir.join("kept"), &me()).unwrap();
    let from_kept = old::of_program(&to.join("sched")).unwrap();
    assert!(from_kept.kept);
    assert_eq!(from_kept.made, made.made);
    // A program of the folder itself stands in no tree PRISM made.
    assert_eq!(old::of_program(&folder.join("run.py")), None);
    assert_eq!(old::of_program(&dir.join("none")), None);
    // A build is the program's digest and the tree that vouches for it.
    let digest = sha256::hex(b"#!/bin/true\n");
    assert_eq!(old::build_of(&sched, &dir.join("builds"), &me()).unwrap(), (digest.clone(), Ok(Some(made.made.clone()))));
    assert_eq!(old::build_of(&to.join("sched"), &dir.join("builds"), &me()).unwrap(), (digest.clone(), Ok(Some(made.made.clone()))));
    assert_eq!(old::build_of(&folder.join("run.py"), &dir.join("builds"), &me()).unwrap(), (sha256::hex(b"#!/usr/bin/python3\n"), Ok(None)));
    assert!(old::build_of(&dir.join("none"), &dir.join("builds"), &me()).is_err());
    fs::write(at.join("new.txt"), "edited\n").unwrap();
    assert_eq!(old::build_of(&sched, &dir.join("builds"), &me()).unwrap(), (digest, Err(format!("{} no longer holds 1 of its files as copied", at.display()))));
}

/// The folder a build finds has the name an old tree made of it then would,
/// and what was set down of the build names it for the program wherever that
/// is run from, until the folder those records stand in is open to others.
#[test]
fn a_program_says_the_tree_a_build_prism_ran_made_it_of() {
    let dir = fixture("old-built");
    let (folder, open) = (fs::canonicalize(project(&dir)).unwrap(), dir.join("open"));
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let builds = open.join("builds");
    let (old, _) = old::make(&folder, &dir.join("project-old"), &[], &me()).unwrap();
    let found = Found::now(&folder, &me()).unwrap();
    assert_eq!((&found.made.from, &found.made.commit, found.made.dirty, &found.made.tree), (&folder, &old.made.commit, true, &old.made.tree));
    let copy = Frozen::take(&folder, dir.join("copy"), &me()).unwrap();
    let sched = folder.join("target/sched");
    program(&sched, "#!/bin/true\n");
    assert_eq!(old::build_of(&sched, &builds, &me()).unwrap().1, Ok(None));
    let digest = set_down(&sched, &found.made, &builds, &me()).unwrap();
    assert_eq!(digest, sha256::hex(b"#!/bin/true\n"));
    fs::copy(&sched, dir.join("installed")).unwrap();
    for at in [&sched, &dir.join("installed")] {
        assert_eq!(old::build_of(at, &builds, &me()).unwrap(), (digest.clone(), Ok(Some(found.made.clone()))));
    }

    // What changed since, and the copy as it was.
    fs::write(folder.join("src/main.rs"), "fn main() { loop {} }\n").unwrap();
    fs::remove_file(folder.join("new.txt")).unwrap();
    fs::write(folder.join("target/built.o"), "another\n").unwrap();
    fs::write(folder.join("later.txt"), "later\n").unwrap();
    let later = Found::now(&folder, &me()).unwrap();
    assert_eq!(found.changed(&later), ["later.txt", "new.txt", "src/main.rs"]);
    let sent = Found::sent(&copy, &me()).unwrap();
    assert!(sent.changed(&found).is_empty() && sent.made.tree == found.made.tree && sent.made.from == folder);
    // The same program of another tree: The last build PRISM saw of it.
    set_down(&sched, &later.made, &builds, &me()).unwrap();
    assert_eq!(old::build_of(&sched, &builds, &me()).unwrap().1, Ok(Some(later.made)));
    assert!(set_down(&folder.join("target/none"), &found.made, &builds, &me()).unwrap_err().ends_with("target/none: No such file or directory"));

    fs::write(builds.join(&digest), "prism-old 1\nkind tree\n").unwrap();
    assert_eq!(old::build_of(&sched, &builds, &me()).unwrap().1, Err(format!("{} is no record of a build", builds.join(&digest).display())));
    fs::set_permissions(&builds, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(old::build_of(&sched, &builds, &me()).unwrap().1, Err(format!("{} can be written by its group or by others", builds.display())));
}

#[test]
fn a_record_that_is_not_one_reads_as_none() {
    let dir = fixture("old-record");
    assert!(old::read_record(&dir).unwrap_err().starts_with(&format!("{}: ", dir.join(RECORD).display())));
    for text in ["", "prism-old 2\n", "prism-old 1\nkind tree\n", "prism-old 1\nkind other\nfrom /x\nwhen 1\ncommit \ndirty 0\ntree t\n", "prism-old 1\nkind tree\nfrom /x\nwhen soon\ncommit \ndirty 0\ntree t\n", "prism-old 1\nkind tree\nfrom /x\nwhen 1\ncommit \ndirty 0\ntree t\nnot-a-file-line\n"] {
        fs::write(dir.join(RECORD), text).unwrap();
        assert_eq!(old::read_record(&dir), Err(format!("{} is no record of an old tree", dir.join(RECORD).display())), "{text:?}");
    }
    fs::write(dir.join(RECORD), "prism-old 1\nkind tree\nfrom /x y\nwhen 7\ncommit \ndirty 0\ntree t\nd 644 a b c\n").unwrap();
    let read = old::read_record(&dir).unwrap();
    assert_eq!(read.made.from, Path::new("/x y"));
    assert_eq!((read.made.when, read.made.commit.as_str(), read.made.dirty), (7, "", false));
    assert_eq!(read.files[0].path, "a b c");
}
