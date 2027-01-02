//! The old tree's side of a run: The old code under the folder's tests,
//! builds of its own that stand from run to run, and what of the folder's
//! own a command of it reads.
#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{fixture, git};
use prism_arms::old::{self, Old};
use prism_arms::side::{Outside, Side};
use prism_core::child::{Laid, Spawn};
use prism_core::tree::{self, Frozen};
use prism_core::user::User;

fn me() -> User {
    User::invoking().expect("the user the suite runs as")
}

fn write(at: impl AsRef<Path>, text: &str) {
    fs::create_dir_all(at.as_ref().parent().unwrap()).unwrap();
    fs::write(at, text).unwrap();
}

/// A project in `dir` with its old tree made, then changed: Its code, a test
/// of it and one more, a file of its code gone, a test dropped, one that was
/// a file now a folder of them and one the other way about. It builds in its
/// tree and in a folder of its name outside it, and holds tools and notes git
/// ignores.
struct Case {
    dir: PathBuf,
    folder: PathBuf,
    old: Old,
}

impl Case {
    fn new(name: &str) -> Case {
        let dir = fixture(&format!("side-{name}"));
        let folder = dir.join("Own");
        for (file, text) in [(".gitignore", "build/\ntools/\n*.log\n"), ("src/code", "old\n"), ("src/gone", "gone\n"), ("tests/one", "old test\n"), ("tests/dropped", "a test since dropped\n"), ("tests/parted", "one file\n"), ("tests/joined/one", "one of them\n")] {
            write(folder.join(file), text);
        }
        git(&folder, &["init", "-q"]);
        git(&folder, &["add", "-A"]);
        git(&folder, &["commit", "-q", "-m", "first"]);
        let (old, _) = old::make(&folder, &dir.join("own-old"), &[], &me()).unwrap();
        for (file, text) in [("src/code", "new\n"), ("src/more", "more\n"), ("tests/one", "new test\n"), ("lanes/x/tests/two", "one more\n"), ("build/made", "the folder's\n"), ("tools/run", "a tool\n"), ("last.log", "a log\n")] {
            write(folder.join(file), text);
        }
        fs::remove_file(folder.join("src/gone")).unwrap();
        for gone in ["tests/dropped", "tests/parted", "tests/joined/one"] {
            fs::remove_file(folder.join(gone)).unwrap();
        }
        fs::remove_dir(folder.join("tests/joined")).unwrap();
        write(folder.join("tests/parted/one"), "one of them\n");
        write(folder.join("tests/joined"), "one file\n");
        write(dir.join("built/own-build/made"), "the folder's\n");
        write(dir.join("built/own-buildings/made"), "the folder's\n");
        write(dir.join("built/owner-build/made"), "another's\n");
        Case { dir, folder: fs::canonicalize(folder).unwrap(), old }
    }

    /// The side of a run sent now, the `nth` of the case.
    fn side(&self, nth: usize) -> Side {
        self.side_of(nth, &[]).unwrap()
    }

    /// The same with the tests at `without` left off the old tree.
    fn side_of(&self, nth: usize, without: &[PathBuf]) -> Result<Side, String> {
        let sent = self.dir.join(format!("sent-{nth}"));
        fs::create_dir(&sent).unwrap();
        let new = Frozen::take(&self.folder, sent.join("0"), &me()).unwrap();
        let outside = Outside { roots: vec![self.dir.join("built"), self.dir.join("none")], names: vec!["own".into()], ..Outside::default() };
        Side::take(&self.old, &new, without, sent.join("old"), &self.dir.join("kept"), outside, &me())
    }

    /// The folder the side keeps under, as a run of it reads it from outside.
    fn kept(&self) -> PathBuf {
        self.dir.join("kept").join(&self.old.made.tree[..12])
    }

    fn built(&self, name: &str) -> PathBuf {
        self.dir.join("built").join(name)
    }
}

/// What a command under `laid` prints, started in the folder.
fn sees(what: &str, at: &Path, laid: &[Laid]) -> String {
    let out = Spawn::new(["sh", "-c", what]).cwd(at).laid(laid).output().unwrap();
    String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
}

#[test]
fn the_old_trees_side_is_the_old_tree_under_the_folders_tests_at_the_folders_own_path() {
    let c = Case::new("tree");
    let laid = c.side(1).laid(&[], &me()).unwrap();
    assert_eq!(sees("pwd; find . -type f -not -path './.git/*' | LC_ALL=C sort; cat src/code tests/one", &c.folder, &laid), format!("{}\n./.gitignore\n./lanes/x/tests/two\n./src/code\n./src/gone\n./tests/dropped\n./tests/joined\n./tests/one\n./tests/parted/one\nold\nnew test\n", c.folder.display()));
    // The old tree is read for it and never written.
    assert!(c.old.changed().is_empty());
    assert_eq!(sees("cat src/code", &c.folder, &[]), "new\n", "the folder is as it was for everything else");
}

/// What a build of the side's put in its tree for a folder, a link out of it,
/// goes, and nothing is written or removed where it leads: Not for a file that
/// changed, not for one the run before had alone. Nor is a path in the list of
/// that run's files that leads out of the tree.
#[test]
fn a_side_reaches_nothing_through_a_link_in_its_tree() {
    let c = Case::new("linked");
    write(c.folder.join("tests/once"), "a test of one run\n");
    drop(c.side(1).laid(&[], &me()).unwrap());
    let (tree, away) = (c.kept().join("tree"), c.dir.join("away"));
    for file in ["one", "once", "listed"] {
        write(away.join(file), "another's\n");
    }
    fs::remove_dir_all(tree.join("tests")).unwrap();
    symlink(&away, tree.join("tests")).unwrap();
    let list = c.kept().join("files");
    let listed = fs::read(&list).unwrap();
    fs::write(&list, [listed.as_slice(), b"\0../../../away/listed"].concat()).unwrap();

    write(c.folder.join("tests/one"), "a newer test\n");
    fs::remove_file(c.folder.join("tests/once")).unwrap();
    let laid = c.side(2).laid(&[], &me()).unwrap();
    assert_eq!(sees("cat tests/one; ls tests", &c.folder, &laid), "a newer test\ndropped\njoined\none\nparted\n");
    for file in ["one", "once", "listed"] {
        assert_eq!(fs::read_to_string(away.join(file)).ok().as_deref(), Some("another's\n"), "{file}");
    }
}

/// A test of the folder's that does not build on the old tree is left off it,
/// where the old tree's own stays as it was. One it has none of is lacking
/// where a command names it, and what is no test is never left off.
#[test]
fn a_test_named_is_left_off_the_old_tree() {
    let c = Case::new("without");
    let side = c.side_of(1, &["lanes/x/tests/".into(), "tests/joined".into(), "tests/one".into()]).unwrap();
    let laid = side.laid(&[], &me()).unwrap();
    assert_eq!(sees("find . -type f -not -path './.git/*' | LC_ALL=C sort; cat src/code tests/one", &c.folder, &laid), "./.gitignore\n./src/code\n./src/gone\n./tests/dropped\n./tests/joined/one\n./tests/one\n./tests/parted/one\nold\nold test\n");
    assert_eq!(side.lacks(&[], "tests/one failed, and there is no 'lanes/x/tests/two'"), [PathBuf::from("lanes/x/tests/two")]);
    for (nth, none) in ["", "tests/none", "src/code", "tests/dropped", "/etc/passwd"].into_iter().enumerate() {
        assert_eq!(c.side_of(nth + 2, &["tests/one".into(), none.into()]).err(), Some(format!("{none}: no test of {}'s, by its path from there", c.folder.display())));
    }
}

/// A build by time would take the folder's for its own, being the newer one:
/// The side finds none of the folder's, neither in the tree nor outside it,
/// and what it builds stands for its next run, which finds its files as they
/// were where they did not change.
#[test]
fn what_the_side_builds_is_its_own_and_stands_from_run_to_run() {
    let c = Case::new("builds");
    let (near, far) = (c.built("own-build"), c.built("own-buildings"));
    let read = format!("cat build/made {0}/made {1}/made; cat {2}/made", near.display(), far.display(), c.built("owner-build").display());
    let first = c.side(1);
    let laid = first.laid(&[], &me()).unwrap();
    assert_eq!(sees(&format!("{{ {read}; }} 2>/dev/null"), &c.folder, &laid).lines().last(), Some("another's"), "another project's build is no business of the side's");
    let said = format!("no build/made, no last.log, no tools/run, no {} and none of '{}/made'", near.display(), far.display());
    assert_eq!(first.lacks(&[], &said), [PathBuf::from("build"), "last.log".into(), "tools".into(), near.clone(), far.clone()]);
    let build = format!("mkdir -p build; echo \"the old tree's\" | tee build/made {}/made > {}/made; cp -p src/code build/code", near.display(), far.display());
    assert_eq!(sees(&build, &c.folder, &laid), "");
    assert_eq!(first.lacks(&[], &said), [PathBuf::from("last.log"), "tools".into()]);
    for built in [c.folder.join("build/made"), near.join("made"), far.join("made")] {
        assert_eq!(fs::read_to_string(&built).unwrap(), "the folder's\n", "{}", built.display());
    }

    // The next run, its test changed, one dropped and one new. The one that
    // changed is older than what was built of the one before it, and the side
    // has it as of now.
    write(c.folder.join("tests/one"), "newer test\n");
    fs::File::open(c.folder.join("tests/one")).unwrap().set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
    fs::remove_file(c.folder.join("lanes/x/tests/two")).unwrap();
    write(c.folder.join("tests/three"), "a third\n");
    let when = |name: &str| fs::metadata(c.kept().join("tree").join(name)).unwrap();
    let (code, built) = (when("src/code").modified().unwrap(), when("build/made").modified().unwrap());
    let inode = std::os::unix::fs::MetadataExt::ino(&when("src/code"));
    let laid = c.side(2).laid(&[], &me()).unwrap();
    assert_eq!(sees(&read, &c.folder, &laid), "the old tree's\nthe old tree's\nthe old tree's\nanother's\n");
    assert_eq!(sees("cat tests/one tests/three; ls lanes/x/tests", &c.folder, &laid), "newer test\na third\n");
    assert_eq!((when("src/code").modified().unwrap(), std::os::unix::fs::MetadataExt::ino(&when("src/code"))), (code, inode), "a file that did not change stays");
    assert_eq!(when("build/made").modified().unwrap(), built);
    let put = when("tests/one").modified().unwrap();
    assert!(put >= built, "a build by time takes what it built of the other for this one's");
    c.side(4).laid(&[], &me()).unwrap();
    assert_eq!(when("tests/one").modified().unwrap(), put, "and it stays as it was put there");
}

/// What git ignores and a step says it needs comes from the folder, to read
/// and not to write, unless the side built its own. What is not needed is
/// lacking where a command names it, so a test that fails for want of it is
/// read for that.
#[test]
fn a_step_reads_what_it_needs_of_the_folders_own_where_the_side_made_none() {
    let c = Case::new("needs");
    let side = c.side(1);
    let needs = [c.folder.join("tools/run"), c.folder.join("build/made"), c.folder.clone(), "/usr/bin/true".into()];
    let first = side.laid(&needs[..1], &me()).unwrap();
    assert_eq!(sees("cat tools/run; echo more >> tools/run", &c.folder, &first), "a tool\nsh: line 1: tools/run: Read-only file system\n");
    assert_eq!((side.given(), side.lacks(&needs[..1], "tools/run: No such file")), (vec!["tools".into()], vec![]));
    assert_eq!(side.lacks(&[], "tools/run: No such file"), [PathBuf::from("tools")], "a step that does not say so finds none, whoever was given it before");
    assert_eq!(sees("mkdir -p build && echo \"the old tree's\" > build/made", &c.folder, &side.laid(&[], &me()).unwrap()), "");
    assert_eq!(sees("cat build/made tools/run; ls last.log 2>&1 | wc -l", &c.folder, &side.laid(&needs, &me()).unwrap()), "the old tree's\na tool\n1\n");
    assert_eq!(side.given(), [PathBuf::from("tools")], "a build of its own stands where the folder has one");

    // Found again by the next run, which is given it anew.
    let side = c.side(2);
    assert_eq!(sees("cat tools/run", &c.folder, &side.laid(&needs, &me()).unwrap()), "a tool\n");
    // A folder that a step needs brings what git ignores in it.
    write(c.folder.join("tests/data/big.log"), "a model\n");
    let side = c.side(3);
    assert_eq!(sees("cat tests/data/big.log", &c.folder, &side.laid(&[c.folder.join("tests/data")], &me()).unwrap()), "a model\n");
}

/// A name is a path where it is written as one, from the folder or whole: A
/// folder called as a plain word is, or as the end of another's, names none
/// of the folder's.
#[test]
fn what_a_command_lacks_it_names_as_a_path() {
    let c = Case::new("named");
    let side = c.side(1);
    side.laid(&[], &me()).unwrap();
    let (folder, near) = (c.folder.display(), c.built("own-build"));
    let lacks = |said: &str| side.lacks(&[], said);
    for said in ["build/made is not there", "'./build/made'", &format!("{folder}/build"), &format!("at {folder}/build/made:3")] {
        assert_eq!(lacks(said), [PathBuf::from("build")], "{said}");
    }
    for said in ["last.log", "no last.log.", &format!("\"{folder}/last.log\"")] {
        assert_eq!(lacks(said), [PathBuf::from("last.log")], "{said}");
    }
    for said in ["the build stopped", "build: failed", "src/build/made", "../build/made", "/elsewhere/build/made", "a-build/made", "last.log.1", "not-last.log", &format!("{}-asan/made", near.display()), &format!("/mnt{}", near.display())] {
        assert!(lacks(said).is_empty(), "{said}");
    }
    assert_eq!(lacks(&format!("{}/bin/μEd is not built", near.display())), [near]);
}

/// What the old tree built where the folder had nothing is the folder's to
/// find, and is said.
#[test]
fn a_build_outside_the_tree_that_only_the_side_made_is_named() {
    let c = Case::new("strays");
    let side = c.side(1);
    let laid = side.laid(&[], &me()).unwrap();
    assert!(side.strays().is_empty());
    let stray = c.built("own-build-asan");
    assert_eq!(sees(&format!("mkdir {}", stray.display()), &c.folder, &laid), "");
    assert_eq!(side.strays(), [stray]);
    tree::remove(&c.kept()).unwrap();
}
