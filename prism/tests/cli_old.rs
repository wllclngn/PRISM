//! prism old as a user types it: A project's one old tree made, shown,
//! built in and replaced, each under a PATH that holds git alone.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;

use common::{PRISM, as_a_user, git, on_its_own, path_dir, prism, prism_on, text};

/// A PATH of `case`'s own for prism old: The box's own git and nothing
/// beside it.
fn old_path(case: &str) -> PathBuf {
    let dir = path_dir(&format!("{case}-path"));
    let git = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join("git")).find(|p| p.is_file()).expect("git is on PATH");
    let link = dir.join("git");
    let _ = fs::remove_file(&link);
    symlink(git, &link).expect("git");
    dir
}

/// A project of a case's own, named for the case's process so its old tree
/// and its kept builds are no one else's: Its folder, where its old tree
/// stands and where its builds are kept. All three go with the case.
struct Project {
    folder: PathBuf,
    at: PathBuf,
    kept: PathBuf,
}

impl Project {
    /// One file committed, one new since and one git ignores.
    fn new(case: &str) -> Project {
        let name = format!("prism-cli-{case}-{}", std::process::id());
        let folder = path_dir(case).join(&name);
        let home = PathBuf::from(std::env::var_os("HOME").expect("the suite's user has a home"));
        let project = Project { folder, at: PathBuf::from(format!("/tmp/{name}-old")), kept: home.join(".cache/prism/old").join(&name) };
        project.clear();
        fs::create_dir_all(project.folder.join("src")).unwrap();
        fs::write(project.folder.join(".gitignore"), "target/\nlocked.lock\n").unwrap();
        fs::write(project.folder.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::write(project.folder.join("locked.lock"), "locked\n").unwrap();
        git(&project.folder, &["init", "-q"]);
        git(&project.folder, &["add", "-A"]);
        git(&project.folder, &["commit", "-q", "-m", "first"]);
        fs::write(project.folder.join("notes.txt"), "not committed\n").unwrap();
        project
    }

    fn clear(&self) {
        for dir in [&self.folder, &self.at, &self.kept] {
            let _ = fs::remove_dir_all(dir);
        }
    }

    fn folder(&self) -> &str {
        self.folder.to_str().unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        self.clear();
    }
}

/// The digest on the TREE line of what a make logged.
fn tree_of(log: &str) -> String {
    let line = log.lines().find_map(|l| l.split_once("TREE: ")).expect("a TREE line").1;
    line.split(' ').next().unwrap_or_default().to_string()
}

#[test]
fn old_makes_a_projects_one_old_tree_and_shows_it() {
    as_a_user();
    let path = old_path("old-make");
    let p = Project::new("old-make");
    let out = prism_on(&path, &["old", "make", "--with", "locked.lock", p.folder()]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert!(out.stdout.is_empty());
    assert!(log.contains(&format!("[INFO]   OLD: {}", p.at.display())), "{log}");
    let tree = tree_of(&log);
    assert!(tree.len() == 64 && log.contains(&format!("TREE: {tree} (4 files)")), "{log}");
    // The folder as it stands, its work not committed with it, and of what
    // git ignores only the file that was named.
    assert_eq!(fs::read_to_string(p.at.join("src/main.rs")).unwrap(), "fn main() {}\n");
    assert_eq!(fs::read_to_string(p.at.join("notes.txt")).unwrap(), "not committed\n");
    assert_eq!(fs::read_to_string(p.at.join("locked.lock")).unwrap(), "locked\n");
    // One a project: A second is refused, and the first stands as it was.
    let out = prism_on(&path, &["old", "make", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  {} stands already: One old tree a project, and --replace puts this folder in its place", p.at.display())), "{}", text(&out.stderr));
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let commit = git(&p.folder, &["rev-parse", "HEAD"]);
    let shown = text(&out.stdout);
    let lines: Vec<&str> = shown.lines().collect();
    let name = p.folder.file_name().unwrap().to_str().unwrap();
    assert_eq!(lines.len(), 7, "{shown}");
    assert_eq!(lines[0].split_whitespace().collect::<Vec<_>>(), ["PROJECT:", name]);
    assert_eq!(lines[1].split_whitespace().collect::<Vec<_>>(), ["OLD", "TREE:", p.at.to_str().unwrap()]);
    assert_eq!(lines[2].split_whitespace().collect::<Vec<_>>(), ["TREE:", tree.as_str()]);
    assert_eq!(lines[3].split_whitespace().collect::<Vec<_>>(), ["FROM:", fs::canonicalize(&p.folder).unwrap().to_str().unwrap()]);
    assert!(lines[4].starts_with("MADE:") && lines[4].contains(" 20"), "{shown}");
    assert_eq!(lines[5].split_once(&commit[..12]).map(|(head, rest)| (head.trim(), rest)), Some(("COMMIT:", ", with work not committed")), "{shown}");
    assert!(lines[6].ends_with("4, each as it was copied"), "{shown}");
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert_eq!(doc.lines().count(), 1, "one document: {doc}");
    assert!(doc.starts_with(&format!(r#"{{"project":"{name}","old":{{"at":"{}","tree":"{tree}","from":""#, p.at.display())), "{doc}");
    assert!(doc.trim_end().ends_with(&format!(r#""commit":"{commit}","dirty":true,"files":4,"changed":[]}},"kept":[]}}"#)), "{doc}");
    // A project with no old tree says so, and a folder that is no
    // repository has none.
    let none = Project::new("old-none");
    let out = prism_on(&path, &["old", "show", none.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).ends_with(&format!("none stands at {}\n", none.at.display())), "{}", text(&out.stdout));
    fs::remove_dir_all(none.folder.join(".git")).unwrap();
    let out = prism_on(&path, &["old", "make", none.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  git ls-files exited 128: "), "{}", text(&out.stderr));
    assert!(!none.at.exists());
}

#[test]
fn old_builds_a_tree_in_it_replaces_one_only_as_it_was_copied_and_keeps_its_build_by_its_digest() {
    as_a_user();
    let path = old_path("old-replace");
    let p = Project::new("old-replace");
    // The command after -- runs in the tree, and its end is the form's.
    let builds = "/usr/bin/pwd > where.txt; /usr/bin/mkdir -p target/release; /usr/bin/cp src/main.rs target/release/prog";
    let out = prism_on(&path, &["old", "make", p.folder(), "--", "/bin/sh", "-c", builds]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    let first = tree_of(&log);
    assert_eq!(fs::read_to_string(p.at.join("where.txt")).unwrap().trim(), p.at.to_str().unwrap());
    assert!(p.at.join("target/release/prog").exists());
    // What a build left beside the files is the build's, and a file that
    // was copied is no one's to change: The tree is not removed over it.
    fs::write(p.at.join("src/main.rs"), "fn main() { loop {} }\n").unwrap();
    let out = prism_on(&path, &["old", "make", "--replace", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    let said = format!("[ERROR]  {} no longer holds src/main.rs as copied: Nobody edits an old tree, and PRISM removes none that was edited", p.at.display());
    assert!(text(&out.stderr).contains(&said), "{}", text(&out.stderr));
    assert!(p.at.join("where.txt").exists(), "it stands");
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert!(text(&out.stdout).trim_end().ends_with("3, 1 no longer as copied: src/main.rs"), "{}", text(&out.stdout));
    fs::write(p.at.join("src/main.rs"), "fn main() {}\n").unwrap();
    // Another folder of the project's name does not take its place.
    let other = path_dir("old-replace").join("elsewhere").join(p.folder.file_name().unwrap());
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("theirs.txt"), "theirs\n").unwrap();
    git(&other, &["init", "-q"]);
    let out = prism_on(&path, &["old", "make", "--replace", other.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(2));
    let said = format!("is the old tree of {}, not of {}", fs::canonicalize(&p.folder).unwrap().display(), fs::canonicalize(&other).unwrap().display());
    assert!(text(&out.stderr).contains(&said), "{}", text(&out.stderr));
    // A build that fails is the form's failure, with the tree made.
    fs::write(p.folder.join("notes.txt"), "later\n").unwrap();
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder(), "--", "/bin/sh", "-c", "exit 3"]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{log}");
    let second = tree_of(&log);
    assert_ne!(first, second, "the folder changed");
    assert!(log.contains(&format!("[INFO]   KEPT: {}", p.kept.join(&first).display())), "{log}");
    assert!(log.contains("[INFO]   removed the old tree of 20") && log.contains(&format!(", tree {}", &first[..12])), "{log}");
    assert!(!p.at.join("where.txt").exists(), "the tree that stood went whole");
    assert_eq!(fs::read_to_string(p.at.join("notes.txt")).unwrap(), "later\n");
    assert_eq!(fs::read_to_string(p.kept.join(&first).join("prog")).unwrap(), "fn main() {}\n");
    // The build kept is shown under the tree it came from.
    let out = prism_on(&path, &["old", "show", p.folder()]);
    let shown = text(&out.stdout);
    let kept: Vec<&str> = shown.lines().skip_while(|l| !l.is_empty()).collect();
    assert_eq!(kept.len(), 5, "{shown}");
    assert_eq!(kept[1].split_whitespace().collect::<Vec<_>>(), ["KEPT:", first.as_str()]);
    assert_eq!(kept[4].split_whitespace().collect::<Vec<_>>(), ["PROGRAM:", p.kept.join(&first).join("prog").to_str().unwrap()]);
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert!(text(&out.stdout).contains(&format!(r#""programs":["{}"]"#, p.kept.join(&first).join("prog").display())), "{}", text(&out.stdout));
    // Nothing is kept of a tree that holds no such program, and it stands.
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  --keep target/release/prog: no file of {}, by its path from there", p.at.display())), "{}", text(&out.stderr));
    assert!(p.at.join("notes.txt").exists());
    // A tree with no record of PRISM's is one PRISM did not make: Shown as
    // that with the builds kept beside it, and no make takes its place.
    let record = fs::read(p.at.join(".prism-old")).unwrap();
    fs::remove_file(p.at.join(".prism-old")).unwrap();
    let out = prism_on(&path, &["old", "show", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    let lines: Vec<&str> = shown.lines().collect();
    assert_eq!(lines[1].split_once(':').map(|(label, said)| (label, said.trim())), Some(("OLD TREE", format!("{}, which PRISM did not make", p.at.display()).as_str())), "{shown}");
    assert!(lines[2].is_empty() && lines[3].starts_with("KEPT:") && lines.len() == 7, "{shown}");
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!(r#""old":{{"at":"{}","tree":null}},"kept":[{{"at":""#, p.at.display())), "{}", text(&out.stdout));
    let refused = format!("[ERROR]  {} stands already and PRISM did not make it: PRISM removes only a tree it made", p.at.display());
    for words in [&["old", "make"][..], &["old", "make", "--replace"], &["old", "make", "--replace", "--keep", "target/release/prog"]] {
        let out = prism_on(&path, &[words, &[p.folder()]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&refused), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("notes.txt").exists(), "{words:?}");
    }
    // A record that does not read as one is named beside it.
    fs::write(p.at.join(".prism-old"), "something else\n").unwrap();
    let out = prism_on(&path, &["old", "show", p.folder()]);
    let said = format!("{}, which PRISM did not make: {} is no record of an old tree\n", p.at.display(), p.at.join(".prism-old").display());
    assert!(text(&out.stdout).contains(&said), "{}", text(&out.stdout));
    fs::write(p.at.join(".prism-old"), record).unwrap();
    // A kept build goes by its digest, or by as much of it as names one.
    let out = prism_on(&path, &["old", "drop", "zz", p.folder()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  no build is kept under a digest that starts with zz in {}", p.kept.display())), "{}", text(&out.stderr));
    let out = prism_on(&path, &["old", "drop", &first[..8], p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains(&format!("[INFO]   dropped the build kept of tree {}", &first[..12])), "{}", text(&out.stderr));
    assert!(!p.kept.exists(), "and the folder its builds stood in, once it holds none");
}

#[test]
fn old_makes_a_tree_of_a_commit_and_refuses_one_it_cannot_make_while_the_tree_that_stands_still_does() {
    as_a_user();
    let path = old_path("old-commit");
    let p = Project::new("old-commit");
    let commit = git(&p.folder, &["rev-parse", "HEAD"]);
    // The folder as the commit holds it, built where it stands: The work
    // since is not in it, nor a file git ignores that was not named.
    let builds = "/usr/bin/mkdir -p target/release; /usr/bin/cp src/main.rs target/release/prog";
    let out = prism_on(&path, &["old", "make", "--commit", "HEAD", p.folder(), "--", "/bin/sh", "-c", builds]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    let tree = tree_of(&log);
    assert!(log.contains(&format!("TREE: {tree} (2 files)")) && log.contains(&format!("[INFO]   COMMIT: {commit}, and nothing the folder holds since\n")), "{log}");
    assert!(p.at.join("target/release/prog").exists() && !p.at.join("notes.txt").exists() && !p.at.join("locked.lock").exists());
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    let doc = text(&out.stdout);
    assert!(doc.trim_end().ends_with(&format!(r#""commit":"{commit}","dirty":false,"files":2,"changed":[]}},"kept":[]}}"#)), "{doc}");

    // A tree that cannot be made is refused while the one that stands
    // still does: A name that is no commit's, and a file that is not there.
    let folder = fs::canonicalize(&p.folder).unwrap();
    let cases = [
        (["--commit", "nosuch"], format!("--commit nosuch: no commit of the repository {} stands in", folder.display())),
        (["--with", "nosuch.lock"], format!("--with nosuch.lock: no file of {}, by its path from there", folder.display())),
    ];
    for (words, says) in cases {
        let out = prism_on(&path, &["old", "make", "--replace", words[0], words[1], p.folder()]);
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&format!("[ERROR]  {says}\n")), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("target/release/prog").exists(), "{words:?}: it stands");
    }
    // The folder as it stands takes its place, and the commit's build is
    // kept under the commit's tree.
    let out = prism_on(&path, &["old", "make", "--replace", "--keep", "target/release/prog", p.folder()]);
    let log = text(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert_ne!(tree_of(&log), tree);
    assert_eq!(fs::read_to_string(p.kept.join(&tree).join("prog")).unwrap(), "fn main() {}\n");
    assert!(p.at.join("notes.txt").exists() && !log.contains("COMMIT: "), "{log}");
}

/// An old tree stands in /tmp, where anyone may make a folder: It is
/// PRISM's only while its folder is the user's own and closed to everyone
/// else. One that others can write to is shown as none of PRISM's with
/// why, and no make takes its place. A tree made under a mask that closes
/// nothing is closed to everyone else all the same, so it stands as
/// PRISM's.
#[test]
fn old_reads_a_tree_whose_folder_others_can_write_as_none_of_its_own() {
    as_a_user();
    let path = old_path("old-held");
    let p = Project::new("old-held");
    let shown = |p: &Project| {
        let out = prism_on(&path, &["old", "show", p.folder()]);
        assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
        let shown = text(&out.stdout);
        shown.lines().nth(1).and_then(|line| line.split_once(':')).map(|(label, said)| (label.to_string(), said.trim().to_string())).unwrap_or_else(|| panic!("no second line: {shown}"))
    };
    let its_own = ("OLD TREE".to_string(), p.at.display().to_string());
    let out = prism_on(&path, &["old", "make", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(shown(&p), its_own);
    // Open to others, its record is anyone's to have written.
    fs::set_permissions(&p.at, fs::Permissions::from_mode(0o777)).unwrap();
    let why = format!("{} can be written by its group or by others", p.at.display());
    assert_eq!(shown(&p), ("OLD TREE".to_string(), format!("{}, which PRISM did not make: {why}", p.at.display())));
    let out = prism_on(&path, &["old", "show", "--json", p.folder()]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!(r#""old":{{"at":"{}","tree":null}},"kept":[]"#, p.at.display())), "{}", text(&out.stdout));
    let refused = format!("[ERROR]  {} stands already and PRISM did not make it ({why}): PRISM removes only a tree it made", p.at.display());
    for words in [&["old", "make"][..], &["old", "make", "--replace"], &["old", "make", "--replace", "--commit", "HEAD"]] {
        let out = prism_on(&path, &[words, &[p.folder()]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}");
        assert!(text(&out.stderr).contains(&refused), "{words:?}: {}", text(&out.stderr));
        assert!(p.at.join("notes.txt").exists(), "{words:?}");
    }
    // Closed again it is the tree it was, and one made in its place under
    // a mask that closes nothing is closed all the same.
    fs::set_permissions(&p.at, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(shown(&p), its_own);
    let out = on_its_own(Command::new("/bin/sh").args(["-c", "umask 000; exec \"$@\"", "sh", PRISM, "old", "make", "--replace", p.folder()]).env("PATH", &path)).output().expect("sh runs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(fs::metadata(&p.at).unwrap().mode() & 0o7777, 0o755);
    assert_eq!(shown(&p), its_own);
}

#[test]
fn old_refuses_a_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 14] = [
        (&["old"], "no form given: make, test, show or drop"),
        (&["old", "frob"], "no form frob: make, test, show or drop"),
        (&["old", "drop"], "drop takes the digest of the kept build it removes"),
        (&["old", "make", "a", "b"], "unexpected argument b"),
        (&["old", "show", "--replace"], "--replace goes with make, not show"),
        (&["old", "drop", "ab", "--with", "x"], "--with goes with make, not drop"),
        (&["old", "show", "--", "true"], "a command after -- goes with make and test, not show"),
        (&["old", "make", "--"], "-- takes a command: What builds the tree, or a test"),
        (&["old", "make", "--keep", "x"], "--keep goes with --replace: It keeps what the tree it removes built"),
        (&["old", "make", "--json"], "--json goes with show and test, not make"),
        (&["old", "make", "--with"], "--with takes a value"),
        (&["old", "make", "--commit"], "--commit takes a value"),
        (&["old", "show", "--commit", "HEAD"], "--commit goes with make, not show"),
        (&["old", "make", "--nope"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism old: {says}\n\nusage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["old", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("usage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]"), "{}", text(&out.stdout));
    let out = prism(&["--json", "old", "show"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: old comes first and its options after it, as in prism old make --replace"), "{}", text(&out.stderr));
}
