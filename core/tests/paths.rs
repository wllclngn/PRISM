//! The paths module against the source, which spells each root in it alone,
//! and against the guide, whose table of what a run leaves lists the folders
//! the module names.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use prism_core::{paths, user};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("the core stands in the workspace").to_path_buf()
}

/// Every Rust file under `dir`.
fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a folder of the workspace").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "rs") {
            found.push(path);
        }
    }
}

/// The source of every crate: The core's, each lane's and the binary's.
fn sources() -> Vec<PathBuf> {
    let root = workspace();
    let mut crates = vec![root.join("core"), root.join("prism")];
    crates.extend(fs::read_dir(root.join("lanes")).expect("the lanes").flatten().map(|lane| lane.path()));
    let mut found = Vec::new();
    for krate in crates {
        rust_files(&krate.join("src"), &mut found);
    }
    found.sort();
    found
}

#[test]
fn each_root_is_spelled_in_the_paths_module_alone() {
    let own = format!("{}:", workspace().join("core/src/paths.rs").display());
    // A path begins with its root, so a root is spelled where a literal
    // opens with it. A usage text names one in the middle of a line.
    for root in ["\"/tmp/prism", "\"/run/prism", "\"/run/user", "\".cache", "\"/tmp\""] {
        let mut spelled = Vec::new();
        for file in sources() {
            let text = fs::read_to_string(&file).expect("a source file");
            spelled.extend(text.lines().enumerate().filter(|(_, line)| line.contains(root)).map(|(n, _)| format!("{}:{}", file.display(), n + 1)));
        }
        assert!(spelled.len() == 1 && spelled[0].starts_with(&own), "{root} is spelled once, in the paths module: {spelled:?}");
    }
}

/// The paths the guide's table of what a run leaves lists, a row each.
fn listed(guide: &str) -> BTreeSet<String> {
    let table = guide.split_once("## What a Run Leaves").expect("the guide says what a run leaves").1;
    let rows = table.lines().skip_while(|line| !line.starts_with('|')).take_while(|line| line.starts_with('|')).skip(2);
    rows.map(|row| row.split('`').nth(1).expect("a row opens with its path").to_string()).collect()
}

#[test]
fn the_guide_lists_the_folders_the_module_names() {
    let guide = fs::read_to_string(workspace().join("GUIDE.md")).expect("the guide");
    let home = Path::new("~");
    let shown = |path: PathBuf| path.display().to_string().replace("1000", "UID");
    let folders = [
        shown(paths::cache(home)),
        shown(paths::old_kept(home)),
        shown(paths::vm_kept(home)),
        paths::TMP.to_string(),
        shown(paths::vm_tmp()),
        format!("{}/NAME-old", paths::OLD_TREES),
        paths::RUN.to_string(),
        shown(paths::user_run(1000).join("prism")),
    ];
    let rows: BTreeSet<String> = folders.iter().map(|folder| format!("{folder}/")).chain(["/usr/local/bin/prism".to_string()]).collect();
    assert_eq!(listed(&guide), rows, "a row for each folder the module names, and one for PRISM itself");

    // What else the module names stands in one of those folders.
    for file in [paths::box_lock(home), paths::montauk_clone(), paths::loaded(), paths::scheduler_lock(), paths::carried(1000)] {
        let file = shown(file);
        assert!(folders.iter().any(|folder| file.starts_with(&format!("{folder}/"))), "{file} stands in a folder the guide lists");
    }

    // The folder of a run is root's own, the session's or, in a session
    // that names none, the one the guide tells of beneath its table.
    let (run, uid) = (paths::runtime(), user::euid());
    let named = [PathBuf::from(paths::RUN), paths::user_run(uid).join("prism"), std::env::temp_dir().join(format!("prism-{uid}"))];
    let session = std::env::var_os("XDG_RUNTIME_DIR").map(|dir| PathBuf::from(dir).join("prism"));
    assert!(named.contains(&run) || session.as_ref() == Some(&run), "{}", run.display());
    assert!(guide.contains("`/tmp/prism-UID`"), "the guide names the folder of a session with no runtime directory");
    assert_eq!((paths::journals(), paths::workloads()), (run.join("runs"), run.join("bin")));

    // Every name the module gives is read here, so a folder it gains is one
    // the guide gains.
    let source = fs::read_to_string(workspace().join("core/src/paths.rs")).expect("the module");
    let names: BTreeSet<&str> = source
        .lines()
        .filter_map(|line| line.strip_prefix("pub fn ").or_else(|| line.strip_prefix("pub const ")))
        .map(|rest| rest.split(['(', ':']).next().expect("a name"))
        .collect();
    let read = [
        "TMP", "RUN", "OLD_TREES", "build_roots", "cache", "box_lock", "old_kept", "vm_kept", "vm_tmp", "montauk_clone", "loaded", "scheduler_lock", "user_run", "carried",
        "runtime", "journals", "workloads",
    ];
    assert_eq!(names, read.into_iter().collect::<BTreeSet<_>>());
}
