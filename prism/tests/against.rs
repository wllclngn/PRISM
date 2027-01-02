//! prism old test as a user types it: A test of a change run on the folder
//! and on its old tree, each at the folder's own path with builds of its own,
//! and which of four it is.
mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use common::booted::{rooted, staged};
use common::{PRISM, apart, fixture, git, program, sent, text, vm};

/// A build: Each output made again where the value is newer than it.
const MAKE: &str = r#"for out in build "$OUT"; do
    mkdir -p "$out"
    [ -e "$out/value" ] && [ ! value -nt "$out/value" ] && continue
    cp value "$out/value" && echo made >> "$out/made"
done
"#;

const CHECK: &str = r#"[ "$(cat "$1")" = "$2" ] || { echo "$1 holds $(cat "$1") and not $2"; exit 1; }
"#;

/// A project two folders into its repository, its name its suite file's: The
/// folder's own holds a letter no old tree is named by. What it builds goes
/// to a folder git ignores and to one of its name under /tmp, and its tests
/// run through a program git ignores, which their step names as a need.
struct Project {
    dir: PathBuf,
    folder: PathBuf,
    name: String,
    /// Where its old tree stands, and where it builds outside its tree.
    old: PathBuf,
    built: PathBuf,
}

impl Project {
    fn new(case: &str) -> Project {
        Project::at(fixture(&format!("against-{case}")), case)
    }

    fn at(dir: PathBuf, case: &str) -> Project {
        let name = format!("prism-against-{case}-{}", std::process::id());
        let (old, built) = (PathBuf::from(format!("/tmp/{name}-old")), PathBuf::from(format!("/tmp/{name}-build")));
        let p = Project { folder: dir.join("group/μEd"), dir, name, old, built };
        common::sweep(Path::new("/tmp"), "prism-against-", 1);
        let suite = format!(
            "project = \"{0}\"\nenv = {{ OUT = \"{1}\" }}\n\
             [[step]]\nname = \"build\"\nrun = [\"sh\", \"make\"]\nlimit = \"1m\"\n\
             [[step]]\nname = \"check\"\nrun = [\".venv/python\", \"tests/check\"]\nafter = [\"{0}:build\"]\nlimit = \"1m\"\nneeds = {{ paths = [\".venv/python\"] }}\n",
            p.name,
            p.built.display()
        );
        for (file, text) in [(".gitignore", "build/\n.venv/\n"), ("value", "old\n"), ("make", MAKE), ("tests/suite.toml", &suite), ("tests/check", "exit 3\n")] {
            p.write(file, text);
        }
        program(&p.folder.join(".venv/python"), "#!/bin/sh\nexec sh \"$@\"\n");
        git(&p.dir, &["init", "-q"]);
        git(&p.folder, &["add", "-A", "."]);
        git(&p.folder, &["commit", "-q", "-m", "first"]);
        p
    }

    fn write(&self, file: &str, text: &str) {
        let at = self.folder.join(file);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(at, text).unwrap();
    }

    /// prism old for the case, run to its end: What it answered on stdout,
    /// all it said and its exit.
    fn old(&self, words: &[&str]) -> (String, String, Option<i32>) {
        let out = apart(&self.dir, &[&["old"], words].concat()).output().expect("unshare, of util-linux");
        (text(&out.stdout), text(&out.stdout) + &text(&out.stderr), out.status.code())
    }

    fn folder(&self) -> &str {
        self.folder.to_str().unwrap()
    }

    /// The folder its old tree's own runs keep what they build in.
    fn side(&self) -> PathBuf {
        let under = self.dir.join("tmp/old").join(&self.name);
        let mut found: Vec<PathBuf> = fs::read_dir(&under).unwrap().flatten().map(|entry| entry.path()).collect();
        assert_eq!(found.len(), 1, "one old tree, one side: {found:?}");
        found.remove(0)
    }

    fn clear(&self) {
        for dir in [&self.old, &self.built] {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        self.clear();
    }
}

fn read(path: impl AsRef<Path>) -> String {
    fs::read_to_string(path.as_ref()).unwrap_or_else(|e| format!("{}: {e}", path.as_ref().display()))
}

/// The folder's tests, one of them new since, run on the old tree's code and
/// on the folder's, each side's build its own though the folder's is the newer
/// of the two: None of the folder's is written, and the old tree stays as it
/// was copied.
#[test]
fn a_test_is_run_on_the_folder_and_on_its_old_tree_and_read_as_one_of_four() {
    let p = Project::new("four");
    fs::create_dir(p.folder.join("build")).unwrap();
    let (_, said, code) = p.old(&["make", p.folder()]);
    assert_eq!(code, Some(0), "{said}");
    assert!(p.old.join("value").is_file(), "under the name its suite file gives it: {said}");
    p.write("value", "new\n");
    p.write("tests/check", CHECK);
    p.write("tests/deep/also", "[ \"$(git rev-parse --show-prefix)\" = 'group/μEd/' ] && [ \"$PWD\" = \"$1\" ]\n");
    let here = format!("sh tests/deep/also '{}'", p.folder());
    let outside = format!(".venv/python tests/check {}/value new", p.built.display());

    let (out, said, code) = p.old(&[
        "test", "--json", "--as", "check", "--test", ".venv/python tests/check build/value new", "--test", &outside, "--test", ".venv/python tests/check build/value old", "--test",
        ".venv/python tests/check build/value neither", "--test", &here, p.folder(),
    ]);
    assert_eq!(code, Some(1), "{said}");
    let at = |title: &str| said.lines().position(|line| line == title).unwrap_or_else(|| panic!("no {title} in\n{said}"));
    let under = |title: &str| said.lines().nth(at(title) + 1).unwrap().to_string();
    assert_eq!(under("FAILED ON OLD AND PASSED ON NEW"), "test 1: .venv/python tests/check build/value new");
    assert!(said.contains(&format!("test 2: {outside}\n")), "{said}");
    assert_eq!(under("FAILED ON NEW"), "test 3: .venv/python tests/check build/value old");
    assert_eq!(under("FAILED ON BOTH"), "test 4: .venv/python tests/check build/value neither");
    assert_eq!(under("PASSED ON BOTH"), format!("test 5: {here}"));
    // What a test printed as it failed on the old tree is said, so a fault
    // of another kind is seen for what it is.
    assert!(said.contains("build/value holds old and not new\n"), "{said}");
    assert!(out.contains("\"reading\":\"failed on old and passed on new\"") && out.contains("\"reading\":\"failed on new\""), "{out}");
    assert!(out.contains(&format!("\"at\":\"{}\"", p.old.display())), "{out}");

    for built in [p.folder.join("build"), p.built.clone()] {
        assert_eq!((read(built.join("value")), read(built.join("made"))), ("new\n".into(), "made\n".into()), "{}", built.display());
    }
    let (shown, _, _) = p.old(&["show", p.folder()]);
    assert!(shown.contains(", each as it was copied"), "{shown}");

    // One that counts is 0 and one that proves nothing is 78. The old
    // tree's own builds stand from run to run.
    let (_, said, code) = p.old(&["test", p.folder(), "--", ".venv/python", "tests/check", "build/value", "new"]);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(read(p.side().join("tree/build/made")), "made\n", "the second run built it again: {said}");
    let (_, said, code) = p.old(&["test", "--as", "none", "--test", &here, p.folder()]);
    assert_eq!(code, Some(78), "{said}");

    // They go with the old tree they are of.
    let (_, said, code) = p.old(&["make", "--replace", p.folder()]);
    assert_eq!(code, Some(0), "{said}");
    assert!(!p.dir.join("tmp/old").join(&p.name).exists(), "{said}");
}

/// What git ignores is the folder's alone: A test reads of it what its step
/// says it needs, and one that fails on the old tree for want of the rest is
/// said to, which is no word on the change.
#[test]
fn what_the_old_tree_lacks_of_the_folders_own_is_said_where_a_test_names_it() {
    let p = Project::new("lacks");
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write(".venv/models/one", "a model\n");
    p.write("tests/check", CHECK);
    p.write(".gitignore", "build/\n.venv/\nnotes\n");
    p.write("notes", "the folder's alone\n");
    let (out, said, code) = p.old(&["test", "--json", "--test", ".venv/python tests/check .venv/models/one 'a model'", "--test", ".venv/python tests/check notes \"the folder's alone\"", p.folder()]);
    assert_eq!(code, Some(78), "{said}");
    assert!(said.contains("\nOLD READS:   .venv of the folder's own\nOLD LACKS:   notes, named by old:test 2: The step's needs name what it gets\n"), "{said}");
    assert!(said.contains("\nPASSED ON BOTH\ntest 1: ") && said.contains("\nNO ANSWER ON OLD\ntest 2: "), "{said}");
    assert!(out.contains("\"reading\":\"no answer on old\""), "{out}");
    let (_, said, code) = p.old(&["test", p.folder(), "--", ".venv/python", "tests/check", "value", "neither"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(!said.contains("OLD LACKS"), "a failure that names none of it says nothing of it: {said}");
}

/// The other folders the project's suite file freezes are as they stood when
/// the run was sent on both sides, and one that holds the project's own
/// hides neither side's tree.
#[test]
fn both_sides_find_the_other_folders_a_suite_freezes_as_they_were() {
    let p = Project::new("beside");
    let others = [p.dir.join("group/shared"), p.dir.join("lib/words")];
    let all = |text: &str| {
        for file in &others {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
    };
    all("as sent\n");
    let suite = read(p.folder.join("tests/suite.toml"));
    p.write("tests/suite.toml", &format!("freeze = [\".\", \"..\", \"../../lib\"]\n{suite}"));
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write("value", "new\n");
    p.write("tests/check", CHECK);
    p.write("tests/shared", "cat ../shared ../../lib/words; [ \"$(cat ../shared ../../lib/words)\" = \"$(printf 'as sent\\nas sent')\" ]\n");
    let run = apart(&p.dir, &["old", "test", "--as", "check", "--test", "sh tests/shared", "--test", ".venv/python tests/check value new", p.folder()]);
    let (said, code) = sent(&p.dir, run, || {
        all("written since\n");
        p.write("value", "written since\n");
    });
    assert_eq!(code, Some(78), "{said}");
    assert!(said.contains("\nPASSED ON BOTH\ntest 1: sh tests/shared\n"), "{said}");
    assert!(said.contains("\nFAILED ON OLD AND PASSED ON NEW\ntest 2: .venv/python tests/check value new\n"), "{said}");
}

/// A test whose build fails on a side is not run there, which is no word on
/// the test: One with no answer on the old tree proves nothing, and where
/// the folder itself does not build the old tree is not run at all.
#[test]
fn a_side_that_does_not_build_runs_no_test() {
    let p = Project::new("unbuilt");
    p.write("make", "echo 'no rule to make it'; exit 2\n");
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write("make", MAKE);
    p.write("tests/check", CHECK);
    let test = ["test", p.folder(), "--", ".venv/python", "tests/check", "value", "old"];
    let (_, said, code) = p.old(&test);
    assert_eq!(code, Some(78), "{said}");
    assert!(said.contains("\nNO ANSWER ON OLD\ntest 1: .venv/python tests/check value old\n"), "{said}");
    assert!(said.contains("no rule to make it\n") && said.contains("old:test 1 it is after old:build, which failed\n"), "{said}");
    assert!(said.contains("\nFAILED\nold:build exited 2: /tmp/prism/suite/"), "{said}");

    p.write("make", "exit 2\n");
    let (_, said, code) = p.old(&test);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("\nNO ANSWER ON NEW\n") && said.contains("\nold:test 1 it is after new:build, which failed\n"), "{said}");
}

/// Where the project's build makes its tests with it, one new since may not
/// build on the old tree, and then no test runs there. Left off it, the old
/// tree builds as it did and the others run.
#[test]
fn a_test_that_does_not_build_on_the_old_tree_is_left_off_it() {
    let p = Project::new("without");
    p.write("make", &format!("for unit in tests/unit/*; do [ ! -e \"$unit\" ] || [ \"$(cat \"$unit\")\" = \"$(cat value)\" ] || {{ echo \"$unit: no such function\"; exit 2; }}; done\n{MAKE}"));
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write("value", "new\n");
    p.write("tests/unit/one", "new\n");
    p.write("tests/check", CHECK);
    let test = |without: &[&str]| p.old(&[&["test"], without, &[p.folder(), "--", ".venv/python", "tests/check", "build/value", "new"]].concat());
    let (_, said, code) = test(&[]);
    assert_eq!(code, Some(78), "{said}");
    assert!(said.contains("\nNO ANSWER ON OLD\n") && said.contains("tests/unit/one: no such function\n") && !said.contains("OLD WITHOUT"), "{said}");
    assert!(said.contains("old:build failed with the folder's tests over the old tree's: --without PATH leaves one off that does not build there\n"), "{said}");

    let (out, said, code) = test(&["--json", "--without", "./tests/unit/"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\nOLD WITHOUT: tests/unit of the folder's tests\n") && out.contains("\"without\":[\"tests/unit\"]"), "{said}");

    // A test that then wants one it was not given has no answer there, and
    // one that names it is refused, as is a path of no test.
    p.write("tests/check", &format!("[ -e tests/unit/one ] || {{ echo 'tests/unit/one is not there'; exit 1; }}\n{CHECK}"));
    let (_, said, code) = test(&["--without", "tests/unit"]);
    assert_eq!(code, Some(78), "{said}");
    assert!(said.contains("\nOLD LACKS:   tests/unit/one, named by old:test 1: ") && said.contains("\nNO ANSWER ON OLD\ntest 1: "), "{said}");
    let off = |word: &str, file: &str| format!("{word}: --without leaves {file} off the old tree, so a test of it is a run of its own");
    for (without, test, says) in [
        ("tests/check", ".venv/python tests/check value new", off("tests/check", "tests/check")),
        ("tests/unit", ".venv/python tests/check one", off("one", "tests/unit/one")),
        ("value", ".venv/python tests/check value new", format!("value: no test of {}'s, by its path from there", p.folder())),
    ] {
        let (_, said, code) = p.old(&["test", "--without", without, "--test", test, p.folder()]);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains(&says), "{said}");
    }
}

/// A test that boots a guest is one like any other: Each side's guest is
/// pushed that side's tree, found at the folder's own path, and where the
/// guest fails ahead of the test, nothing of the test ran.
#[test]
fn a_test_in_a_guest_is_run_on_each_sides_own_tree() {
    let guest = "name = \"stub-guest\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\nbound = 20\ninto = \"/opt\"\npush = [\"..\"]\n";
    let p = Project::at(staged("against", guest), "guest");
    symlink(PRISM, p.dir.join("bin/prism")).unwrap();
    assert!(vm(&p.dir, &["build", p.dir.join("guest.toml").to_str().unwrap()]).status.success());
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write("value", "new\n");
    p.write("tests/guest.toml", guest);
    p.write("tests/pushed", &format!("for last in $(ls -rt '{}'/pushed.*.tar); do :; done\n[ \"$(tar -xOf \"$last\" value)\" = \"$1\" ]\n", p.dir.join("state").display()));
    let (_, said, code) = p.old(&["test", "--as", "none", p.folder(), "--", "prism", "vm", "drive", "tests/guest.toml", "sh", "tests/pushed", "new"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\nFAILED ON OLD AND PASSED ON NEW\ntest 1: prism vm drive tests/guest.toml sh tests/pushed new\n"), "{said}");

    fs::write(p.dir.join("state/fail-step"), "mkdir").unwrap();
    let (_, said, code) = p.old(&["test", "--as", "none", p.folder(), "--", "prism", "vm", "drive", "tests/guest.toml", "sh", "tests/pushed", "new"]);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("\nNO ANSWER ON NEW\n") && said.contains("new:test 1 exited 2: "), "{said}");
}

/// A test whose writes are all scratch writes to neither side: The next one
/// finds the folder's tree and the old one's as they were.
#[test]
fn a_test_whose_writes_are_scratch_leaves_each_sides_tree_as_it_is() {
    let p = Project::new("scratch");
    let suite = read(p.folder.join("tests/suite.toml")).replace("after = [", "scratch = \"all\"\nafter = [");
    p.write("tests/suite.toml", &suite);
    p.write("tests/check", CHECK);
    let (_, said, code) = p.old(&["make", p.folder()]);
    assert_eq!(code, Some(0), "{said}");
    p.write("value", "new\n");
    p.write("tests/check", &format!("[ ! -e made ] || {{ echo made stands; exit 1; }}\necho made > made; echo by a test > build/made\n{CHECK}"));
    let test = ".venv/python tests/check build/value new";
    for run in ["first", "second"] {
        let (_, said, code) = p.old(&["test", "--test", test, "--test", &format!("{test} # again"), p.folder()]);
        assert_eq!(code, Some(0), "{run}: {said}");
        assert!(said.contains("build/value holds old and not new\n") && !said.contains("made stands"), "{run}: {said}");
    }
    assert!(!p.folder.join("made").exists() && !p.folder.join("build/made").exists());
    assert!(read(p.side().join("tree/build/made")).lines().all(|line| line == "made"));
}

/// What a guest keeps from run to run each side keeps for itself: A program
/// the folder's code built is not there for the old tree's test to pass by. It
/// goes as the next old tree is made.
#[test]
fn what_a_guest_keeps_is_each_sides_own() {
    let guest = "name = \"case\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\nroot = true\nbound = 20\ninto = \"/opt\"\npush = [\"..\"]\nkeep = [\"/var/tmp/build\"]\n";
    let p = Project::at(rooted("against-kept", guest), "kept");
    symlink(PRISM, p.dir.join("bin/prism")).unwrap();
    assert!(vm(&p.dir, &["build", p.dir.join("guest.toml").to_str().unwrap()]).status.success());
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    p.write("program", "new\n");
    p.write("tests/guest.toml", guest);
    let test = |script: &str| p.old(&["test", "--as", "none", p.folder(), "--", "prism", "vm", "run", "tests/guest.toml", "sh", "-c", script]);
    let (_, said, code) = test("cd /var/tmp/build; cp /opt/μEd/program . ; echo $(ls)=$(cat /opt/μEd/value) >> ran; [ -e program ]");
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\nFAILED ON OLD AND PASSED ON NEW\n"), "{said}");
    // Each finds at its next run what its own left at the one before, and
    // what a test that failed printed is said.
    let (_, said, code) = test("cd /var/tmp/build; echo \"| $(cat ran)\"; [ \"$(cat ran)\" = program=old ]");
    assert_eq!(code, Some(0), "{said}");
    assert!(said.contains("\n| =old\n"), "{said}");

    let disks = ["disks", &format!("old/{}", p.name)].map(|disks| p.dir.join("cache/vm").join(disks));
    assert!(disks.iter().all(|disks| disks.is_dir()));
    let (_, said, code) = p.old(&["make", "--replace", p.folder()]);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(disks.map(|disks| disks.exists()), [true, false], "the folder's own stay");
}

/// What is refused ahead of the box, with what to do about it.
#[test]
fn old_test_refuses_what_it_cannot_run() {
    let p = Project::new("refused");
    let refused = |words: &[&str], says: &str| {
        let (_, said, code) = p.old(words);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains(says), "{says:?} is not in\n{said}");
    };
    let none = format!("no old tree stands at {}: prism old make makes it ahead of a change's first edit, and prism old make --commit HEAD one of the last commit", p.old.display());
    refused(&["test", p.folder(), "--", "true"], &none);
    assert_eq!(p.old(&["make", p.folder()]).2, Some(0));
    refused(&["test", p.folder()], "no test is named: A command after --, or --test 'CMD' for each of several");
    refused(&["test", "--as", "nosuch", p.folder(), "--", "true"], &format!("--as nosuch: {} has no step of that name: build, check", p.name));
    refused(&["test", p.folder(), "--", "true"], &format!("true opens as no step of {}'s suite does, so nothing would build either side ahead of it: --as STEP names the one it runs as (build, check), and --as none a test that takes none", p.name));
    refused(&["make", "--as", "check", p.folder()], "--as goes with test, not make");

    // Another folder of the same name has no old tree of its own there.
    let other = p.dir.join("other");
    fs::create_dir_all(other.join("tests")).unwrap();
    fs::copy(p.folder.join("tests/suite.toml"), other.join("tests/suite.toml")).unwrap();
    refused(&["test", other.to_str().unwrap(), "--", "true"], &format!("{} is the old tree of {}, not of {}", p.old.display(), p.folder(), other.display()));

    fs::write(p.old.join("value"), "edited\n").unwrap();
    refused(&["test", p.folder(), "--", "true"], &format!("{} no longer holds value as copied: Nobody edits an old tree", p.old.display()));
}
