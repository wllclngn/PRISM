//! A step all of whose writes are scratch, as a user's suite runs it: Its
//! caller's home, session and tree are after it as they were ahead of it,
//! each written to from inside. A case's home and session are its own, laid
//! over the user's for its run alone.
mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime};

use common::{apart_over, fixture, git, sent, text, wait_for};
use prism_core::paths;
use prism_core::user::User;

/// One path with its mode, its time and what it holds.
type Stands = (PathBuf, u32, (i64, i64), Vec<u8>);

/// A project in its caller's home, which is the case's own: Files git knows,
/// one of them in a folder, a build and two logs it ignores and a repository
/// of its own beside them.
struct Case {
    dir: PathBuf,
    me: User,
    /// The project, as the case finds it.
    tree: PathBuf,
}

impl Case {
    fn new(name: &str) -> Case {
        let (dir, me) = (fixture(name), User::invoking().unwrap());
        let case = Case { tree: dir.join("home/work/the project"), me, dir };
        for (file, text) in [
            ("home/.profile", "the caller's\n"),
            ("session/bus", "the caller's\n"),
            ("home/work/the project/.gitignore", "build/\n*.log\n"),
            ("home/work/the project/a.txt", "a\n"),
            ("home/work/the project/sub/b.txt", "b\n"),
            ("home/work/the project/sub/notes.log", "notes\n"),
            ("home/work/the project/last.log", "a log\n"),
            ("home/work/the project/build/deep/out.o", "an object\n"),
            ("home/work/the project/other/x", "a repository of its own\n"),
        ] {
            let at = case.dir.join(file);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, text).unwrap();
        }
        // Where the case's own folder of PRISM's is laid.
        fs::create_dir_all(case.dir.join("home/.cache/prism")).unwrap();
        git(&case.tree.join("other"), &["init", "-q"]);
        git(&case.tree, &["init", "-q"]);
        case
    }

    /// The suite file's words, `head` of the file's own and each step a name,
    /// a script in the tree's file of that name and words of its own.
    fn suite(&self, head: &str, steps: &[(&str, &str, &str)]) {
        fs::create_dir_all(self.tree.join("tests")).unwrap();
        let mut words = format!("project = \"x\"\n{head}\n");
        for (name, script, more) in steps {
            fs::write(self.tree.join("tests").join(name), script).unwrap();
            words += &format!("[[step]]\nname = \"{name}\"\nrun = [\"sh\", \"tests/{name}\"]\nlimit = \"1m\"\n{more}\n");
        }
        fs::write(self.tree.join("tests/suite.toml"), words).unwrap();
        git(&self.tree, &["add", "-A", ".gitignore", "a.txt", "sub", "tests"]);
        git(&self.tree, &["commit", "-q", "-m", "first"]);
    }

    /// The project's folder as its caller finds it.
    fn at(&self) -> PathBuf {
        self.me.home.join("work/the project")
    }

    fn session(&self) -> Option<PathBuf> {
        Some(paths::user_run(self.me.uid)).filter(|run| run.is_dir())
    }

    /// PRISM for the case, with what a desktop leaves in an environment.
    fn prism(&self, words: &[&str]) -> Command {
        let mut over = vec![("home", self.me.home.clone())];
        over.extend(self.session().map(|run| ("session", run)));
        let mut cmd = apart_over(&self.dir, &over, words);
        // The folder the cases are built in may be in the home that is hidden.
        cmd.current_dir(&self.dir).env("WAYLAND_DISPLAY", "wayland-9").env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nowhere").env("XDG_CONFIG_HOME", "/nowhere");
        cmd
    }

    fn run(&self, form: &str) -> (String, Option<i32>) {
        let out = self.prism(&["suite", form, self.at().to_str().unwrap()]).output().expect("unshare, of util-linux");
        (text(&out.stdout) + &text(&out.stderr), out.status.code())
    }

    /// What the step `name` of the case's one run printed after its command:
    /// Nothing where it did not run.
    fn printed(&self, name: &str) -> String {
        let runs = fs::read_dir(self.dir.join("tmp/suite")).into_iter().flatten().flatten();
        let said = runs.filter_map(|run| fs::read_to_string(run.path().join(format!("x-{name}.log"))).ok()).next();
        said.and_then(|said| Some(said.split_once("\n\n")?.1.to_string())).unwrap_or_default()
    }

    /// Everything in the caller's home and session.
    fn stands(&self) -> Vec<Stands> {
        let (mut all, mut folders) = (Vec::new(), vec![self.dir.join("home"), self.dir.join("session")]);
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(&folder).unwrap().flatten() {
                let (path, meta) = (entry.path(), entry.metadata().unwrap());
                if meta.is_dir() {
                    folders.push(path.clone());
                }
                let holds = if meta.is_dir() { Vec::new() } else { fs::read(&path).unwrap() };
                all.push((path, meta.permissions().mode(), (meta.mtime(), meta.mtime_nsec()), holds));
            }
        }
        all.sort();
        all
    }

    /// The folders of the case's steps that are still there.
    fn left(&self) -> usize {
        fs::read_dir(self.dir.join("tmp/scratch")).map_or(0, |left| left.count())
    }
}

/// Writes to everything of its caller's, each way there is to.
const WRITES: &str = r#"for at in "$CALLER/.profile" "$CALLER/made" "$CALLER/work/made"; do
    (echo by the step > "$at") 2> /dev/null && echo "wrote $at"
done
rm -f "$CALLER/.profile" 2> /dev/null && echo removed it
echo "home: $(cat "$CALLER/.profile")"
echo "session: $(ls -A "$RUN" 2> /dev/null | wc -l)"
[ ! -d "$RUN" ] || echo by the step > "$RUN/bus"
echo by the step > a.txt
rm sub/b.txt
echo by the step > build/deep/out.o
echo by the step > build/made
echo by the step > sub/notes.log
mv a.txt last.log
echo by the step > other/x
mkdir made && echo by the step > made/c.txt
git -c user.name=x -c user.email=x commit -qam second
echo "tree: $(cat last.log build/deep/out.o sub/notes.log other/x made/c.txt | sort -u)"
mkdir -p "$HOME/.config/x" "$TMPDIR/x" && echo by the step > "$HOME/.config/x/set"
chmod 0 "$HOME/.config/x" "$TMPDIR/x"
"#;

/// The step reads all of it as it stands, and finds what it wrote in its own
/// tree, with a home, a TMPDIR and a runtime folder nobody else has.
#[test]
fn a_step_whose_writes_are_scratch_leaves_its_callers_home_session_and_tree_as_they_are() {
    let case = Case::new("scratch-all");
    let run = case.session().unwrap_or_else(|| "/nowhere".into());
    let env = format!("env = {{ CALLER = \"{}\", RUN = \"{}\", WAYLAND_DEBUG = \"1\" }}", case.me.home.display(), run.display());
    let reads = "cat a.txt sub/b.txt sub/notes.log last.log build/deep/out.o other/x; git status --short; ls -A \"$HOME\" \"$TMPDIR\"; env | sort | grep -e '^HOME=' -e TMPDIR -e XDG -e WAYLAND -e DBUS\n";
    case.suite(&env, &[("first", &format!("{reads}{WRITES}"), "scratch = \"all\""), ("again", reads, "scratch = \"all\"")]);

    let before = case.stands();
    let (said, code) = case.run("run");
    assert_eq!(code, Some(0), "{said}{}", case.printed("first"));
    assert_eq!(case.stands(), before);
    assert_eq!(case.left(), 0, "a folder closed to its owner goes too: {said}");

    let (first, again) = (case.printed("first"), case.printed("again"));
    let own = first.lines().find_map(|line| line.strip_prefix("HOME=")).unwrap().strip_suffix("/home").unwrap();
    assert!(own.starts_with("/tmp/prism/scratch/"), "{own}");
    let mut finds = format!("a\nb\nnotes\na log\nan object\na repository of its own\n?? other/\n{own}/home:\n\n{own}/tmp:\nHOME={own}/home\nTMPDIR={own}/tmp\nWAYLAND_DEBUG=1\n");
    if case.session().is_some() {
        finds += &format!("XDG_RUNTIME_DIR={}\n", run.display());
    }
    assert_eq!(again, finds, "the second finds nothing of the first's");
    assert_eq!(first, format!("{finds}home: the caller's\nsession: 0\ntree: by the step\n"));
}

/// So it is where the project's folder is found as it was sent, what git
/// ignores in it included, and a step that says nothing finds the folder's
/// own build after it.
#[test]
fn what_is_scratch_goes_in_a_folder_taken_as_it_was_sent_too() {
    let case = Case::new("scratch-sent");
    let env = format!("freeze = [\".\"]\nenv = {{ CALLER = \"{}\", RUN = \"/nowhere\" }}", case.me.home.display());
    let reads = "cat a.txt sub/b.txt sub/notes.log last.log build/deep/out.o other/x; stat -c '%a %Y' . sub build; git log --oneline | wc -l\n";
    let plain = format!("{reads}echo by a plain step > build/plain\n");
    case.suite(&env, &[("first", &format!("{reads}{WRITES}"), "scratch = \"all\"\nbox = \"hold\""), ("plain", &plain, "after = [\"first\"]")]);
    fs::write(case.tree.join("a.txt"), "as sent\n").unwrap();
    fs::set_permissions(case.tree.join("sub"), fs::Permissions::from_mode(0o710)).unwrap();
    for (name, ago) in [("sub", 300), ("build", 200), (".", 100)] {
        fs::File::open(case.tree.join(name)).unwrap().set_modified(SystemTime::now() - Duration::from_secs(ago)).unwrap();
    }
    let stat = |name: &str| {
        let meta = fs::metadata(case.tree.join(name)).unwrap();
        format!("{:o} {}\n", meta.permissions().mode() & 0o777, meta.mtime())
    };
    let finds = format!("as sent\nb\nnotes\na log\nan object\na repository of its own\n{}{}{}1\n", stat("."), stat("sub"), stat("build"));

    let before = case.stands();
    let run = case.prism(&["suite", "run", case.at().to_str().unwrap()]);
    let (said, code) = sent(&case.dir, run, || fs::write(case.tree.join("a.txt"), "written since\n").unwrap());
    assert_eq!(code, Some(0), "{said}{}", case.printed("first"));
    assert_eq!(case.printed("first"), format!("{finds}home: the caller's\nsession: 0\ntree: by the step\n"));
    assert_eq!(case.printed("plain"), finds);
    assert_eq!(case.left(), 0, "{said}");

    // All that changed is what was written beside the run, and by the step
    // that is as any other.
    let changed: Vec<PathBuf> = case.stands().into_iter().filter(|one| !before.contains(one)).map(|(path, ..)| path).collect();
    assert_eq!(changed, ["a.txt", "build", "build/plain"].map(|name| case.tree.join(name)));
}

/// What is scratch goes after a kill too, by PRISM's watcher.
#[test]
fn what_is_scratch_goes_after_a_kill() {
    let case = Case::new("scratch-killed");
    case.suite("", &[("first", "echo by the step > a.txt; echo up > /tmp/prism/up; exec sleep 30", "scratch = \"all\"")]);
    let before = case.stands();
    let mut run = case.prism(&["suite", "run", "-q", case.at().to_str().unwrap()]).spawn().unwrap();
    let up = wait_for(Duration::from_secs(20), Duration::from_millis(10), || case.dir.join("tmp/up").exists());
    let stood = case.left();
    run.kill().unwrap();
    run.wait().unwrap();
    assert!(up && stood == 1, "{stood}");
    assert!(wait_for(Duration::from_secs(20), Duration::from_millis(20), || case.left() == 0), "the watcher leaves it");
    assert_eq!(case.stands(), before);
}
