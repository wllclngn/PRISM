//! A run that waits for the box tests what it was sent with: In a guest, in
//! an arm and in a suite, whatever is written to its folders meanwhile, and
//! its copies of them go with it.
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use common::booted::staged;
use common::{PRISM, apart, fixture, git, kept, on_its_own, sent, text, vm, wait_for};
use prism_core::sha256;
use prism_core::user::User;

/// A project `name` in the repository the case's folder is: A file committed
/// and since changed, one in a folder and a build git ignores.
fn project(dir: &Path, name: &str) -> PathBuf {
    let tree = dir.join(name);
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::create_dir_all(tree.join("build")).unwrap();
    for (file, text) in [(".gitignore", "build/\n"), ("a.txt", "committed\n"), ("sub/b.txt", "b\n"), ("build/out.o", "an object\n")] {
        fs::write(tree.join(file), text).unwrap();
    }
    git(dir, &["init", "-q"]);
    git(&tree, &["add", "-A", "."]);
    git(&tree, &["commit", "-q", "-m", "first"]);
    fs::write(tree.join("a.txt"), "as sent\n").unwrap();
    tree
}

/// What is done to a project while its run waits: A file changed, one made
/// and a folder removed, all of it committed.
fn worked_on(tree: &Path) {
    for name in ["a.txt", "later.txt"] {
        fs::write(tree.join(name), "written since\n").unwrap();
    }
    fs::remove_dir_all(tree.join("sub")).unwrap();
    git(tree, &["add", "-A", "."]);
    git(tree, &["commit", "-q", "-m", "second"]);
}

fn read(path: PathBuf) -> String {
    fs::read_to_string(&path).unwrap_or_else(|e| format!("{}: {e}", path.display()))
}

/// How many runs have their copies yet.
fn copies(dir: &Path) -> usize {
    fs::read_dir(dir.join("tmp/sent")).unwrap().count()
}

/// Each folder goes in as git saw it and each file as it was. A folder git
/// does not see, such as a build's, may be of any size, so it goes as it
/// stands once the box is the run's, and the run says so.
#[test]
fn a_guest_gets_its_trees_as_they_stood_when_its_run_was_sent() {
    let guest = "name = \"stub-guest\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\nbound = 20\ninto = \"/opt\"\npush = [\"tree\"]\n";
    let dir = staged("sent-guest", guest);
    let file = dir.join("guest.toml").display().to_string();
    assert!(vm(&dir, &["build", &file]).status.success());
    let tree = project(&dir, "tree");
    let commit = git(&tree, &["rev-parse", "--short", "HEAD"]);
    let (built, lone) = (tree.join("build"), dir.join("lone.conf"));
    fs::write(&lone, "as sent\n").unwrap();

    let run = apart(&dir, &["vm", "run", "--push", built.to_str().unwrap(), "--push", lone.to_str().unwrap(), &file, "true"]);
    let (said, code) = sent(&dir, run, || {
        worked_on(&tree);
        for file in [built.join("out.o"), lone.clone()] {
            fs::write(file, "written since\n").unwrap();
        }
    });
    assert_eq!(code, Some(0), "{said}");
    let went = |nth: usize, name: &str| {
        let into = dir.join(format!("went.{nth}"));
        fs::create_dir_all(&into).unwrap();
        let tar = Command::new("tar").arg("-xf").arg(dir.join(format!("state/pushed.{nth}.tar"))).arg("-C").arg(&into).status().expect("tar is on PATH");
        assert!(tar.success(), "no archive {nth}:\n{said}");
        fs::read_to_string(into.join(name)).ok()
    };
    assert_eq!(went(0, "a.txt").as_deref(), Some("as sent\n"));
    assert_eq!(went(0, "sub/b.txt").as_deref(), Some("b\n"), "a file removed since");
    assert_eq!(went(0, "later.txt"), None, "a file made since");
    assert_eq!(went(1, "out.o").as_deref(), Some("written since\n"));
    assert_eq!(went(2, "lone.conf").as_deref(), Some("as sent\n"));
    assert!(kept(&dir, "ssh.log").iter().any(|step| step.contains(&format!("PRISM_VM_GIT={commit}-dirty "))), "{:#?}", kept(&dir, "ssh.log"));

    let line = |line: String| said.lines().any(|said| said.ends_with(&line));
    assert!(line(format!("TAKEN: {} as it stands now, 3 files", tree.display())), "{said}");
    assert!(line(format!("TAKEN: {} as it stands now", lone.display())), "{said}");
    assert!(line(format!("{} goes in as it stands when the box is this run's: git sees no folder there", built.display())), "{said}");
    assert_eq!(copies(&dir), 0, "the copies are gone");
}

/// The command and a load beside it find the folder they stand in as it was,
/// at its own path. The build there is the folder's, and what the command
/// writes to the files is nobody else's.
#[test]
fn an_arms_command_finds_its_folder_as_it_stood_when_the_arm_was_sent() {
    let dir = fixture("sent-arm");
    let tree = project(&dir, "the project");
    let script = "(cat a.txt sub/b.txt build/out.o build/load; ls; pwd; git rev-parse --show-prefix) > build/seen; echo by the arm > a.txt; echo made > made.txt";
    let load = "sh -c 'cat a.txt > build/load.tmp; mv build/load.tmp build/load; exec sleep 60'";
    let command = format!("until [ -s build/load ]; do sleep 0.02; done; {script}");
    let mut arm = apart(&dir, &["arm", "--freeze", ".", "--background", load, "sh", "-c", &command]);
    arm.current_dir(&tree);
    let (said, code) = sent(&dir, arm, || worked_on(&tree));
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(read(tree.join("build/seen")), format!("as sent\nb\nan object\nas sent\na.txt\nbuild\nsub\n{}\nthe project/\n", tree.display()));
    assert_eq!(read(tree.join("a.txt")), "written since\n");
    assert!(!tree.join("made.txt").exists() && !tree.join("sub").exists());
    assert_eq!(copies(&dir), 0, "the copy is gone");

    // After a kill the watcher ends the command and removes the copy, and
    // nothing of the folder's own.
    let mut arm = apart(&dir, &["arm", "--freeze", tree.to_str().unwrap(), "sh", "-c", &format!("echo up > '{}'; exec sleep 30", tree.join("build/up").display())]).spawn().unwrap();
    assert!(wait_for(Duration::from_secs(20), Duration::from_millis(10), || tree.join("build/up").exists()));
    assert_eq!(copies(&dir), 1);
    arm.kill().unwrap();
    arm.wait().unwrap();
    assert!(wait_for(Duration::from_secs(20), Duration::from_millis(20), || copies(&dir) == 0), "the watcher leaves the copy");
    assert_eq!((read(tree.join("build/up")), read(tree.join("build/out.o")), read(tree.join("a.txt"))), ("up\n".into(), "an object\n".into(), "written since\n".into()));
}

/// What a build PRISM ran made names the tree it was built from. Where its
/// folder changed while it ran, or it left no such program, it names none
/// and the arm fails: The folder as it was sent is the build's alone.
#[test]
fn a_build_names_its_tree_and_none_where_its_folder_changed_while_it_ran() {
    let dir = fixture("sent-build");
    let tree = project(&dir, "tree");
    let commit = git(&tree, &["rev-parse", "HEAD"]);
    let arm = |folder: &Path, words: &[&str]| {
        let out = apart(&dir, &[&["arm"], words].concat()).current_dir(folder).output().expect("unshare, of util-linux");
        (text(&out.stdout) + &text(&out.stderr), out.status.code())
    };
    let built = |said: &str| said.lines().filter_map(|line| line.split_once("BUILT: ")).map(|(_, what)| what.to_string()).collect::<Vec<_>>();
    let (said, code) = arm(&tree, &["--builds", "build/prog", "sh", "-c", "cat a.txt > build/prog"]);
    assert_eq!(code, Some(0), "{said}");
    let digest = sha256::hex(b"as sent\n");
    let record = read(dir.join("tmp/built").join(&digest));
    let named = record.lines().find_map(|line| line.strip_prefix("tree ")).unwrap_or_else(|| panic!("no tree in:\n{record}"));
    assert!(record.contains(&format!("\nfrom {}\n", tree.display())), "{record}");
    let want = format!("build/prog, binary {}, of the tree {} at {}, with work not committed", &digest[..12], &named[..12], &commit[..12]);
    assert_eq!(built(&said), std::slice::from_ref(&want), "{said}");

    let edits = "cat a.txt > build/prog; echo edited > a.txt; echo new > later.txt";
    let (said, code) = arm(&tree, &["--freeze", ".", "--builds", "build/prog", "sh", "-c", edits]);
    assert_eq!((code, built(&said)), (Some(0), vec![want]), "the same tree, as it was sent:\n{said}");
    let (said, code) = arm(&tree, &["--builds", "build/prog", "sh", "-c", edits]);
    assert_eq!((code, built(&said)), (Some(1), vec![]), "{said}");
    assert!(said.contains("[ERROR]  --builds: no tree is named for what it built, since these changed while it ran: a.txt, later.txt. --freeze . builds"), "{said}");

    let (said, code) = arm(&tree, &["--builds", "build/none", "true"]);
    assert_eq!((code, built(&said)), (Some(1), vec![]), "{said}");
    assert!(said.contains("[ERROR]  --builds: build/none: No such file or directory"), "{said}");
    let (said, code) = arm(&tree, &["--builds", "build/prog", "sh", "-c", "exit 3"]);
    assert_eq!((code, built(&said)), (Some(1), vec![]), "a build that failed is its own news:\n{said}");
    assert!(!said.contains("--builds:"), "{said}");
    let (said, code) = arm(Path::new("/"), &["--builds", "build/prog", "sh", "-c", "echo ran"]);
    assert_eq!(code, Some(2), "{said}");
    assert!(said.contains("--builds: git ls-files exited 128") && !said.contains("ran\n"), "{said}");
}

/// Every step of a project finds the folders its file freezes as they stood
/// when the run was sent, and what the step before it left in them. A PRISM a
/// step starts goes under the run's hold on the box, and finds them so too. A
/// project that freezes none finds them as they stand.
#[test]
fn a_suites_steps_find_their_folders_as_they_stood_when_the_run_was_sent() {
    let dir = fixture("sent-suite");
    let (x, y) = (project(&dir, "x"), project(&dir, "y"));
    let suite = |tree: &Path, head: &str, steps: &[(&str, &str)]| {
        let steps: String = steps.iter().map(|(name, script)| format!("[[step]]\nname = \"{name}\"\nrun = [\"sh\", \"-c\", \"{script}\"]\nlimit = \"1m\"\nbox = \"hold\"\n")).collect();
        fs::create_dir_all(tree.join("tests")).unwrap();
        fs::write(tree.join("tests/suite.toml"), format!("{head}{steps}")).unwrap();
    };
    let first = ("first", "cat a.txt ../y/a.txt > build/first; echo by a step > a.txt");
    let second = format!("{PRISM} arm sh -c 'cat a.txt sub/b.txt > build/second'");
    suite(&x, "project = \"x\"\nfreeze = [\".\", \"{beside}/y\"]\n", &[first, ("second", &second)]);
    suite(&y, "project = \"y\"\n", &[("live", "cat a.txt > build/live")]);
    let run = apart(&dir, &["suite", "run", x.to_str().unwrap(), y.to_str().unwrap()]);
    let (said, code) = sent(&dir, run, || {
        worked_on(&x);
        worked_on(&y);
    });
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(read(x.join("build/first")), "as sent\nas sent\n");
    assert_eq!(read(x.join("build/second")), "by a step\nb\n");
    assert_eq!(read(y.join("build/live")), "written since\n");
    assert_eq!(read(x.join("a.txt")), "written since\n");
    assert_eq!(copies(&dir), 0, "the copies are gone");
}

/// What keeps a command from finding a folder as it was ends the run ahead
/// of its wait: A folder git sees nothing of, which a suite's check says too,
/// and a kernel that gives the command no namespace.
#[test]
fn a_folder_no_command_can_find_as_it_was_is_refused_ahead_of_the_wait() {
    let dir = fixture("sent-refused");
    let plain = dir.join("plain");
    fs::create_dir_all(plain.join("tests")).unwrap();
    fs::write(plain.join("tests/suite.toml"), "project = \"p\"\nfreeze = [\".\"]\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1m\"\n").unwrap();
    let folder = plain.to_str().unwrap();
    for (words, code, said) in [
        (vec!["arm", "--freeze", folder, "true"], 2, "--freeze: git ls-files exited 128: fatal: not a git repository"),
        (vec!["suite", "run", folder], 2, "freeze: git ls-files exited 128: fatal: not a git repository"),
        (vec!["suite", "check", folder], 1, "LACK: p:a: freeze: git ls-files exited 128: fatal: not a git repository"),
    ] {
        let out = apart(&dir, &words).output().unwrap();
        let all = text(&out.stdout) + &text(&out.stderr);
        assert_eq!(out.status.code(), Some(code), "{all}");
        assert!(all.contains(said), "{all}");
    }

    let tree = project(&dir, "tree");
    let me = User::invoking().unwrap();
    let limited = format!("echo 1 > /proc/sys/user/max_user_namespaces && exec unshare -U --map-user={} --map-group={} \"$@\"", me.uid, me.gid);
    let mut arm = Command::new("unshare");
    arm.args(["-Ur", "sh", "-c", &limited, "sh", PRISM, "arm", "--no-lock", "--freeze"]).arg(&tree).arg("true");
    let out = on_its_own(arm.env("XDG_RUNTIME_DIR", &dir)).output().unwrap();
    let all = text(&out.stdout) + &text(&out.stderr);
    common::drop_log(&out);
    assert_eq!(out.status.code(), Some(2), "{all}");
    assert!(all.contains("--freeze: no command finds a folder as it was: the kernel gave it no mount namespace of its own: "), "{all}");
}
