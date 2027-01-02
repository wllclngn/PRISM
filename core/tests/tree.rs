//! A folder as git sees it, copied as it stands and laid over itself for a
//! child: What the child reads and where what it writes lands.

mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use common::{as_helper, fixture, git, role, through};
use prism_core::child::{Captured, Laid, Spawn, Writes};
use prism_core::{guard, journal};
use prism_core::tree::{self, Frozen};
use prism_core::user::User;

fn me() -> User {
    User::invoking().unwrap()
}

/// A repository in the case's own folder: A file committed and since
/// changed, one in a folder, a program, a link, one committed and since
/// gone, one git does not know yet and a folder it ignores with a build in
/// it.
fn folder(name: &str) -> PathBuf {
    let at = fixture(name).join("the project");
    fs::create_dir_all(at.join("src")).unwrap();
    fs::create_dir_all(at.join("build")).unwrap();
    fs::write(at.join(".gitignore"), "build/\n*.log\n").unwrap();
    fs::write(at.join("a.c"), "committed\n").unwrap();
    fs::write(at.join("src/b.c"), "b\n").unwrap();
    fs::write(at.join("run.sh"), "#!/bin/sh\n").unwrap();
    fs::set_permissions(at.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("src/b.c", at.join("link")).unwrap();
    fs::write(at.join("gone.c"), "gone\n").unwrap();
    git(&at, &["init", "-q"]);
    git(&at, &["add", "-A"]);
    git(&at, &["commit", "-q", "-m", "first"]);
    fs::remove_file(at.join("gone.c")).unwrap();
    fs::write(at.join("a.c"), "as sent\n").unwrap();
    fs::write(at.join("new.c"), "new\n").unwrap();
    fs::write(at.join("build/out.o"), "an object\n").unwrap();
    fs::write(at.join("last.log"), "a log\n").unwrap();
    at
}

/// Every file under `at`, by its path from there, in order.
fn files(at: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![at.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap().flatten() {
            match entry.file_type().unwrap().is_dir() {
                true => folders.push(entry.path()),
                false => found.push(entry.path().strip_prefix(at).unwrap().display().to_string()),
            }
        }
    }
    found.sort();
    found
}

/// What `script` prints in sh, `laid` laid for it, started in `at`.
fn sees(script: &str, at: &Path, laid: &[Laid]) -> String {
    let Captured { ended, stdout, stderr, .. } = Spawn::new(["sh", "-c", script]).cwd(at).laid(laid).output().unwrap();
    assert_eq!(ended.code, Some(0), "{}", String::from_utf8_lossy(&stderr));
    String::from_utf8_lossy(&stdout).into_owned()
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").unwrap_or_default());
    match role.as_str() {
        "bare" => {
            let out = Spawn::new(["env"]).as_user(&me()).bare().env("MINE", "yes").output().unwrap();
            String::from_utf8_lossy(&out.stdout).lines().for_each(|line| println!("HOLDS {line}"));
        }
        // As root of a user namespace, where PRISM makes the mounts as root
        // does, with no user namespace of the child's.
        "root" => {
            let (from, at) = (dir.join("from"), dir.join("at"));
            print!("SEES {}", sees("cat f", &at, &[Laid { from, at: at.clone(), writes: Writes::There }]));
            println!("OWN {}", fs::read_to_string(at.join("f")).unwrap().trim());
        }
        "mounted" => match tree::remove(&dir.join("copy")) {
            Ok(()) => println!("REMOVED"),
            Err(e) => println!("KEPT {e}"),
        },
        "passing" => {
            let guard = guard::install();
            let (made, cleanup) = tree::passing(&dir.join("held"), &me()).unwrap();
            fs::create_dir_all(made.join("a/b")).unwrap();
            println!("MADE {}", made.display());
            let second = tree::passing(&dir.join("held"), &me()).unwrap_err();
            println!("SECOND {second}");
            println!("STANDS {}", made.join("a/b").is_dir());
            if std::env::var_os("PRISM_TEST_ENDS").is_some() {
                guard::undo_now(cleanup);
                println!("STANDS {}", made.exists());
            }
            drop(guard);
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_copy_holds_every_file_git_sees_as_it_stands_with_its_mode_and_its_time() {
    let at = folder("frozen");
    let then = SystemTime::now() - Duration::from_secs(3600);
    fs::File::options().write(true).open(at.join("src/b.c")).unwrap().set_modified(then).unwrap();
    fs::set_permissions(at.join("src/b.c"), fs::Permissions::from_mode(0o444)).unwrap();
    // A file git tracks that is a folder since, and a folder that is a file.
    for (dir, file) in [("parted", "joined/one"), ("joined", "parted/one")] {
        let was = if dir == "parted" { "parted" } else { "joined/one" };
        fs::create_dir_all(at.join(was).parent().unwrap()).unwrap();
        fs::write(at.join(was), file).unwrap();
    }
    git(&at, &["add", "-A"]);
    fs::remove_file(at.join("parted")).unwrap();
    fs::remove_dir_all(at.join("joined")).unwrap();
    fs::create_dir(at.join("parted")).unwrap();
    fs::write(at.join("parted/one"), "in a folder\n").unwrap();
    fs::write(at.join("joined"), "one file\n").unwrap();
    let copy = Frozen::take(&at, at.with_extension("copy"), &me()).unwrap();
    assert_eq!(files(&copy.at), [".gitignore", "a.c", "joined", "link", "new.c", "parted/one", "run.sh", "src/b.c"]);
    assert_eq!(copy.names.len(), 8);
    assert_eq!(fs::metadata(copy.at.join("src/b.c")).unwrap().permissions().mode() & 0o777, 0o444);
    assert_eq!(fs::read_to_string(copy.at.join("a.c")).unwrap(), "as sent\n", "work not committed is in it");
    assert_eq!(fs::read_link(copy.at.join("link")).unwrap(), Path::new("src/b.c"));
    assert_eq!(fs::metadata(copy.at.join("run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
    assert_eq!(fs::metadata(copy.at.join("src/b.c")).unwrap().modified().unwrap(), fs::metadata(at.join("src/b.c")).unwrap().modified().unwrap());
    let why = Frozen::take(&fixture("frozen-none").join("none"), at.with_extension("none"), &me()).unwrap_err();
    assert!(why.ends_with("none: No such file or directory"), "{why}");
}

/// A child finds the copy at the folder's own path while the folder is worked
/// on, and what git does not see there is the folder's own: A build goes on
/// from where the last one ended and what it writes stays.
#[test]
fn a_child_finds_the_copy_in_the_folders_place_and_what_git_does_not_see_there_live() {
    let at = folder("laid");
    fs::create_dir_all(at.join("other")).unwrap();
    git(&at.join("other"), &["init", "-q"]);
    fs::write(at.join("other/x"), "a repository of its own\n").unwrap();
    let copy = Frozen::take(&at, at.with_extension("copy"), &me()).unwrap();
    let laid = copy.laid(&me()).unwrap();

    fs::write(at.join("a.c"), "changed since\n").unwrap();
    fs::remove_file(at.join("new.c")).unwrap();
    fs::write(at.join("build/out.o"), "a newer object\n").unwrap();
    let said = sees(
        "pwd; cat a.c new.c link build/out.o last.log other/x; git status --porcelain; \
         echo by the child > a.c; echo made > made.c; echo built > build/two.o; echo more >> last.log",
        &at,
        &laid,
    );
    let status = " M a.c\n D gone.c\n?? new.c\n?? other/\n";
    assert_eq!(said, format!("{}\nas sent\nnew\nb\na newer object\na log\na repository of its own\n{status}", at.display()));

    // The folder has what was written where git does not look, and nothing
    // of the rest.
    assert_eq!(fs::read_to_string(at.join("a.c")).unwrap(), "changed since\n");
    assert!(!at.join("made.c").exists() && !at.join("new.c").exists());
    assert_eq!(fs::read_to_string(at.join("build/two.o")).unwrap(), "built\n");
    assert_eq!(fs::read_to_string(at.join("last.log")).unwrap(), "a log\nmore\n");
    assert_eq!(fs::read_to_string(copy.at.join("a.c")).unwrap(), "by the child\n");

    // The copy goes and everything of the folder's stays: Nothing is mounted
    // in it but for the child.
    tree::remove(&copy.at).unwrap();
    assert!(!copy.at.exists());
    assert_eq!(fs::read_to_string(at.join("build/out.o")).unwrap(), "a newer object\n");
    assert_eq!(fs::read_to_string(at.join("other/x")).unwrap(), "a repository of its own\n");
}

/// What git ignores as the child starts is laid live only where the copy
/// holds nothing: A file the folder lost since, and one git was told to
/// ignore since, are there as they were taken. A folder's time is its own,
/// so a build that reads it finds nothing newer, and a second child finds
/// what the first wrote.
#[test]
fn a_child_finds_every_file_of_the_copy_whatever_git_ignores_by_then() {
    let at = folder("since");
    fs::create_dir(at.join("mixed")).unwrap();
    fs::create_dir(at.join("logs")).unwrap();
    for (name, text) in [("mixed/x.c", "x\n"), ("mixed/y.log", "y\n"), ("logs/a.log", "a\n"), ("logs/b.log", "b\n")] {
        fs::write(at.join(name), text).unwrap();
    }
    symlink("a.c", at.join("latest.log")).unwrap();
    let then = SystemTime::now() - Duration::from_secs(7200);
    let copy = Frozen::take(&at, at.with_extension("copy"), &me()).unwrap();
    fs::remove_file(at.join("mixed/x.c")).unwrap();
    fs::write(at.join(".gitignore"), "build/\n*.log\nnew.c\n").unwrap();
    fs::write(at.join("new.c"), "changed since\n").unwrap();
    for name in ["src", "build", ""] {
        fs::File::open(at.join(name)).unwrap().set_modified(then).unwrap();
    }

    let first = sees("cat mixed/x.c mixed/y.log logs/a.log logs/b.log new.c latest.log; stat -c %Y . src build; rm logs/b.log; echo more > more.c", &at, &copy.laid(&me()).unwrap());
    let when = then.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(first, format!("x\ny\na\nb\nnew\nas sent\n{when}\n{when}\n{when}\n"));
    assert!(!at.join("logs/b.log").exists() && !at.join("more.c").exists());
    assert_eq!(sees("ls logs; cat more.c mixed/x.c latest.log", &at, &copy.laid(&me()).unwrap()), "a.log\nmore\nx\nas sent\n");
}

/// A child that is given no folder to start in starts in PRISM's own, by its
/// path, so it stands in what is laid there.
#[test]
fn a_child_with_something_laid_goes_to_its_folder_by_the_path() {
    let dir = fixture("laid-over");
    let here = std::env::current_dir().unwrap();
    fs::write(dir.join("only-here"), "").unwrap();
    let out = Spawn::new(["ls"]).laid(&[Laid { from: dir.clone(), at: here, writes: Writes::There }]).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "only-here\n");
}

/// A child reads what is sealed for it and writes nothing there, in a folder
/// laid inside another too. Beside it the rest is the child's to write.
#[test]
fn a_child_reads_what_is_sealed_for_it_and_writes_nothing_there() {
    let dir = fixture("laid-sealed");
    for name in ["from/held", "kept", "at"] {
        fs::create_dir_all(dir.join(name)).unwrap();
    }
    fs::write(dir.join("kept/f"), "kept\n").unwrap();
    let laid = [Laid { from: dir.join("kept"), at: dir.join("from/held"), writes: Writes::Nowhere }, Laid { from: dir.join("from"), at: dir.join("at"), writes: Writes::There }];
    let said = sees("cat held/f; echo more > held/f || echo refused; echo mine > own", &dir.join("at"), &laid);
    assert_eq!(said, "kept\nrefused\n");
    assert_eq!(fs::read_to_string(dir.join("kept/f")).unwrap(), "kept\n");
    assert_eq!(fs::read_to_string(dir.join("from/own")).unwrap(), "mine\n");
}

/// What a child writes aside is found by what shares its view alone: The
/// folder it is laid for, whatever its name holds, has every file as it was,
/// one changed, one removed, one renamed over and one made among them. A
/// file readied for it stands there from the start, and a folder's mode and
/// time are its own.
#[test]
fn what_a_child_writes_aside_leaves_the_folder_as_it_is() {
    let dir = fixture("laid-aside");
    let (at, own) = (dir.join("a, b:c\\d"), dir.join("own, too:\\"));
    fs::create_dir_all(at.join("sub/deep")).unwrap();
    for (name, text) in [("changed", "was\n"), ("removed", "was\n"), ("over", "was\n"), ("sub/deep/f", "was\n")] {
        fs::write(at.join(name), text).unwrap();
    }
    fs::write(dir.join("readied"), "readied\n").unwrap();
    let then = SystemTime::now() - Duration::from_secs(7200);
    fs::set_permissions(at.join("sub"), fs::Permissions::from_mode(0o750)).unwrap();
    for name in ["sub/deep", "sub", ""] {
        fs::File::open(at.join(name)).unwrap().set_modified(then).unwrap();
    }
    tree::aside(&own, &at, &[("sub/new".into(), &dir.join("readied"))]).unwrap();

    let laid = [Laid { from: at.clone(), at: at.clone(), writes: Writes::Aside(own.clone()) }];
    let script = "stat -c '%a %Y' . sub; cat sub/new; echo is > changed; rm removed; echo is > made; mv made over; rm -r sub/deep; mkdir sub/deep; echo is > sub/new; cat changed over sub/new; ls . sub/deep";
    let when = then.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    let mode = fs::metadata(&at).unwrap().permissions().mode() & 0o777;
    assert_eq!(sees(script, &at, &laid), format!("{mode:o} {when}\n750 {when}\nreadied\nis\nis\nis\n.:\nchanged\nover\nsub\n\nsub/deep:\n"));
    assert_eq!(files(&at), ["changed", "over", "removed", "sub/deep/f"]);
    for name in files(&at) {
        assert_eq!(fs::read_to_string(at.join(&name)).unwrap(), "was\n", "{name}");
    }
    assert_eq!(fs::read_to_string(dir.join("readied")).unwrap(), "readied\n");
    assert_eq!(sees("cat changed over; ls sub/deep", &at, &laid), "is\nis\n", "a second child finds what the first wrote");

    // An overlay leaves a folder no one may enter where it worked.
    tree::remove(&own).unwrap();
    assert!(!own.exists());
}

/// A child started bare has nothing of the session it was started in, and
/// what a program needs to run at all.
#[test]
fn a_child_started_bare_keeps_nothing_of_its_callers_session() {
    let mut helper = as_helper("bare");
    helper.env("WAYLAND_DISPLAY", "wayland-9").env("XDG_CONFIG_HOME", "/nowhere").env("LC_TIME", "C").env("TERM", "dumb").env("LANG", "C");
    let out = helper.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let held: Vec<&str> = said.lines().filter_map(|line| line.strip_prefix("HOLDS ")).collect();
    for one in ["LANG=C", "LC_TIME=C", "TERM=dumb", "MINE=yes"] {
        assert!(held.contains(&one), "{one}: {held:?}");
    }
    let known = ["PATH", "HOME", "USER", "LOGNAME", "SHELL", "TERM", "TZ", "LANG", "LANGUAGE", "MINE", "XDG_RUNTIME_DIR"];
    let other = |one: &&&str| one.split_once('=').is_none_or(|(name, _)| !known.contains(&name) && !name.starts_with("LC_") && !name.starts_with("PRISM_"));
    assert_eq!(held.iter().find(other), None, "{held:?}");
}

#[test]
fn what_cannot_be_laid_starts_nothing_and_is_named() {
    let dir = fixture("unlaid");
    let (from, at) = (dir.join("none"), dir.join("at"));
    fs::create_dir(&at).unwrap();
    let first = Laid { from: at.clone(), at: at.clone(), writes: Writes::There };
    let started = Spawn::new(["true"]).laid(&[first, Laid { from: from.clone(), at: at.clone(), writes: Writes::There }]).output();
    let why = format!("{} was not laid over {}: No such file or directory (os error 2)", from.display(), at.display());
    assert_eq!(started.unwrap_err().to_string(), why);
}

/// Under root the mounts take no user namespace, so sudo and a program's own
/// capabilities still give what they give.
#[test]
fn root_lays_for_a_child_in_a_mount_namespace_alone() {
    let dir = fixture("laid-root");
    for (name, text) in [("from", "laid\n"), ("at", "its own\n")] {
        fs::create_dir(dir.join(name)).unwrap();
        fs::write(dir.join(name).join("f"), text).unwrap();
    }
    let mut unshare = Command::new("unshare");
    unshare.args(["-Ur", "--"]);
    let mut helper = as_helper("root");
    helper.env("PRISM_TEST_DIR", &dir);
    let out = through(unshare, &helper).output().expect("unshare, of util-linux");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("SEES laid\nOWN its own\n"), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

/// What is mounted in a folder is not that folder's, and no removal reaches
/// it.
#[test]
fn a_folder_something_is_mounted_in_is_not_removed() {
    let dir = fixture("mounted");
    for folder in ["copy/build it", "live"] {
        fs::create_dir_all(dir.join(folder)).unwrap();
    }
    fs::write(dir.join("live/kept"), "kept\n").unwrap();
    let mut helper = as_helper("mounted");
    helper.env("PRISM_TEST_DIR", &dir);
    let mut unshare = Command::new("unshare");
    unshare.args(["-Urm", "sh", "-c", "mount --bind \"$0/live\" \"$0/copy/build it\" && exec \"$@\""]).arg(&dir);
    let out = through(unshare, &helper).output().expect("unshare, of util-linux");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.contains("KEPT something is mounted in it\n"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(fs::read_to_string(dir.join("live/kept")).unwrap(), "kept\n");
    assert!(dir.join("copy/build it").is_dir());
    tree::remove(&dir.join("copy")).unwrap();
    assert!(!dir.join("copy").exists() && dir.join("live/kept").exists());
}

#[test]
fn a_folder_that_passes_goes_with_its_run_and_leaves_one_that_stood_there() {
    for (case, ends) in [("passing-ended", true), ("passing-exited", false)] {
        let dir = fixture(case);
        let mut helper = as_helper("passing");
        helper.env("PRISM_TEST_DIR", &dir);
        if ends {
            helper.env("PRISM_TEST_ENDS", "1");
        }
        let out = helper.output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout).into_owned();
        let made = said.lines().find_map(|line| line.strip_prefix("MADE ")).unwrap_or_else(|| panic!("{said}"));
        assert!(made.starts_with(&dir.join("held").display().to_string()), "{made}");
        // Its watcher's process prints between its lines.
        let told: Vec<&str> = said.lines().filter(|line| line.starts_with("SECOND ") || line.starts_with("STANDS ")).collect();
        let second = format!("SECOND {made}: File exists (os error 17)");
        assert_eq!(told, [&[second.as_str(), "STANDS true"][..], if ends { &["STANDS false"] } else { &[] }].concat(), "{said}");
        assert!(!Path::new(made).exists(), "{case}");
    }
}

/// What paths take on disk is what du(1) says of them: A file under two names
/// once, a link as itself, a folder's own blocks with it and nothing for a
/// path that is not there or is left out.
#[test]
fn what_paths_take_is_what_du_says_of_them() {
    let dir = fixture("tree-takes");
    let (one, two) = (dir.join("one"), dir.join("two"));
    fs::create_dir_all(one.join("in/deep")).unwrap();
    fs::create_dir(&two).unwrap();
    fs::write(one.join("whole"), vec![1; 3_000_000]).unwrap();
    fs::write(one.join("in/deep/some"), vec![1; 70_000]).unwrap();
    fs::hard_link(one.join("whole"), two.join("again")).unwrap();
    symlink(one.join("whole"), two.join("link")).unwrap();
    let du = |paths: &[&Path]| {
        let out = Command::new("du").args(["-sc", "-B1"]).args(paths).output().expect("du");
        let said = String::from_utf8(out.stdout).unwrap();
        said.lines().last().and_then(|line| line.split('\t').next()).unwrap().parse::<u64>().unwrap()
    };
    let takes = |paths: &[&Path], but: &[PathBuf]| tree::takes(paths.iter().map(|path| path.to_path_buf()).collect(), but);
    let both = takes(&[&one, &two], &[]);
    assert!((3_070_000..6_000_000).contains(&both), "the file under two names is counted once: {both}");
    assert_eq!(both, du(&[&one, &two]));
    assert_eq!(takes(&[&one.join("whole")], &[]), du(&[&one.join("whole")]));
    assert_eq!(takes(&[&one, &dir.join("gone")], &[one.join("in"), one.join("whole")]), du(&[&one]) - du(&[&one.join("in"), &one.join("whole")]));
}
