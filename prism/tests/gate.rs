//! The gate on what only the tests read: No public function or constant of
//! a library crate stands in the source for its tests alone. montauk's
//! static lane reads the tree, montauk's queries find each crate's
//! declarations that a test names and no source able to read the crate
//! names again, and sublimation joins them with the lines that declare a
//! public function or constant. Nothing is searched or joined here. The
//! join is by name, so the name of a crate's own function or constant is
//! no other crate's, which the gate holds too. A name its readers' source
//! still spells for another thing, a method or a re-export, hides its item.

mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use common::{fixture, text};

/// The montauk whose static lane reads every form the workspace writes: An
/// older one misreads a function with an array in its signature, and a name
/// inside an attribute or a format string.
const READS_THE_FORMS: [u32; 3] = [9, 2, 0];

/// A line that declares a public function or constant, as sublimation
/// searches for one.
const PUBLIC: &str = "^ *pub (const |async |unsafe )*fn [a-z_]|^ *pub (const|static) [A-Z_]";
/// One that declares a crate's own, a method or a type's constant left out.
const OWN: &str = "^pub (const |async |unsafe )*fn [a-z_]|^pub (const|static) [A-Z_]";
/// Such a line as its name and its crate, a tab between, as sublimation
/// rewrites one.
const NAMED: &str = "^(core|lanes/[a-z_0-9]+)/src/[^:]+:[0-9]+:pub (const |async |unsafe )*(fn|const|static) ([A-Za-z_0-9]+).*$";

fn said(path: &Path) -> &str {
    path.to_str().expect("a UTF-8 path")
}

/// `program` run in `root` over `words`, what it writes in the file `to`.
/// sublimation answers 1 where it has no line to write, which is an answer.
fn asked(root: &Path, program: &str, words: &[&str], to: &Path) {
    let out = Command::new(program)
        .current_dir(root)
        .args(words)
        .stdin(Stdio::null())
        .stdout(File::create(to).expect("the answer's file"))
        .stderr(Stdio::piped())
        .output()
        .unwrap_or_else(|e| panic!("{program} is not on PATH: {e}"));
    let answered = out.status.code() == Some(0) || (program == "sublimation" && out.status.code() == Some(1));
    assert!(answered, "{program} {}: {}: {}", words.join(" "), out.status, text(&out.stderr));
}

/// What montauk answers one query of the artifact `art` with, a line a row
/// and a tab between its columns, in `to`.
fn rows(root: &Path, art: &Path, query: &[&str], to: &Path) {
    let answer = to.with_extension("json");
    asked(root, "montauk", &[&["--analyze", said(art)], query, &["--json"]].concat(), &answer);
    asked(root, "sublimation", &["json", "--rows", "/rows", "--delim", "\t", said(&answer)], to);
}

/// The lines of `of` held against `other` by one of sublimation's set
/// verbs, in `of` again.
fn set(root: &Path, verb: &str, other: &Path, of: &Path) {
    let to = of.with_extension("next");
    asked(root, "sublimation", &[verb, said(other), said(of)], &to);
    fs::rename(&to, of).expect("the lines kept");
}

/// montauk on PATH reads the forms, or the gate says which montauk it
/// needs.
fn montauk_reads_the_forms() {
    let out = Command::new("montauk").arg("--version").output().unwrap_or_else(|e| panic!("montauk is not on PATH: {e}"));
    let printed = text(&out.stdout);
    let version: Vec<u32> = printed.split(|c: char| !c.is_ascii_digit()).filter_map(|part| part.parse().ok()).take(3).collect();
    let needs = READS_THE_FORMS.map(|part| part.to_string()).join(".");
    assert!(version.as_slice() >= &READS_THE_FORMS[..], "the gate reads the static lane of montauk {needs} or later, and montauk on PATH is {}", printed.trim());
}

/// The tree the gate runs in: cargo starts a package's tests in the
/// package's own folder, which the workspace holds.
fn workspace() -> PathBuf {
    let package = std::env::current_dir().expect("the folder the gate runs in");
    let root = package.parent().expect("the workspace").to_path_buf();
    assert!(root.join("core/src").is_dir() && root.join("lanes").is_dir(), "{} is no workspace of PRISM's: The gate runs in its binary's folder", root.display());
    root
}

/// The library crates under `root`, the core first.
fn crates(root: &Path) -> Vec<String> {
    let mut lanes: Vec<String> = fs::read_dir(root.join("lanes"))
        .expect("the lanes")
        .flatten()
        .filter(|entry| entry.path().join("src").is_dir())
        .map(|entry| format!("lanes/{}", entry.file_name().to_string_lossy()))
        .collect();
    lanes.sort();
    lanes.insert(0, "core".into());
    lanes
}

/// Every public function or constant of a library crate under `root` that
/// tests alone name, each as its file and line, its kind and its name with
/// a tab between, in order: What montauk and sublimation find, their
/// answers kept in `at`.
fn tests_alone_name(root: &Path, at: &Path) -> Vec<String> {
    fs::create_dir_all(at).expect("the answers' folder");
    let art = at.join("tree.guards");
    asked(root, "montauk", &["--static", "core", "lanes", "prism", "--lang", "rust", "-o", said(&art)], &at.join("static.log"));
    let lanes = crates(root).split_off(1);
    // Who can name a crate's items: Every crate's source and tests can name
    // the core's, and a lane's are named by its own and by the binary's.
    let mut crates = vec![("core".to_string(), vec!["/tests/".to_string()], vec!["/src/".to_string()])];
    crates.extend(lanes.iter().map(|lane| (lane.clone(), vec![format!("{lane}/tests/"), "prism/tests/".into()], vec![format!("{lane}/src/"), "prism/src/".into()])));
    let found = at.join("found.tsv");
    File::create(&found).expect("the findings' file");
    for (nth, (name, tests, readers)) in crates.iter().enumerate() {
        let declared = format!("file~{name}/src/");
        // Its declarations a test names.
        let named = at.join(format!("{nth}-named.tsv"));
        File::create(&named).expect("the named ones' file");
        for (i, tests) in tests.iter().enumerate() {
            let by = at.join(format!("{nth}-named-by-{i}.tsv"));
            let names = format!("file~{tests}");
            rows(root, &art, &["--select", "declared", "--where", &declared, "--intersect", "reference", "--on", "name=name", "--on-where", &names], &by);
            set(root, "union", &by, &named);
        }
        // Of them, those no source that reads the crate names again.
        for (i, reader) in readers.iter().enumerate() {
            let unnamed = at.join(format!("{nth}-unnamed-by-{i}.tsv"));
            let names = format!("file~{reader}");
            rows(root, &art, &["--select", "declared", "--where", &declared, "--subtract", "reference", "--on", "name=name", "--on-where", &names], &unnamed);
            set(root, "intersect", &unnamed, &named);
        }
        set(root, "union", &named, &found);
    }
    // The lines that declare a public function or constant, each as its
    // file and line. montauk declares something at every one of them, or it
    // misread a form and the gate is blind there.
    let public = at.join("public.txt");
    let sources: Vec<String> = crates.iter().map(|(name, ..)| format!("{name}/src")).collect();
    asked(root, "sublimation", &[&["search", "-rn", "-e", PUBLIC][..], &sources.iter().map(String::as_str).collect::<Vec<_>>()].concat(), &public);
    let keys = at.join("public-keys.txt");
    asked(root, "sublimation", &["replace", "-e", "^([^:]+:[0-9]+):.*$", "\\1", said(&public)], &keys);
    let declared = at.join("declared.tsv");
    rows(root, &art, &["--select", "declared"], &declared);
    let declared_keys = at.join("declared-keys.txt");
    asked(root, "sublimation", &["replace", "-e", "^([^\t]+)\t([0-9]+)\t.*$", "\\1:\\2", said(&declared)], &declared_keys);
    let unread = at.join("unread.txt");
    asked(root, "sublimation", &["subtract", said(&declared_keys), said(&keys)], &unread);
    let unread = fs::read_to_string(&unread).expect("the lines montauk declares nothing at");
    assert!(unread.is_empty(), "montauk's static lane declares nothing at these, each a public function or constant:\n{unread}");
    // What the tests alone name, held to those lines and put in order.
    let keyed = at.join("found-keyed.tsv");
    asked(root, "sublimation", &["replace", "-e", "^([^\t]+)\t([0-9]+)\t", "\\1:\\2\t", said(&found)], &keyed);
    let gate = at.join("gate.tsv");
    asked(root, "sublimation", &["join", "1", said(&keys), said(&keyed), "--delim", "\t", "--then", "sort"], &gate);
    fs::read_to_string(&gate).expect("the gate's findings").lines().map(String::from).collect()
}

/// Every name that two library crates or more under `root` each give a
/// public function or constant of their own, as the name and each crate
/// that holds it with a tab between, in order: What sublimation finds, its
/// answers kept in `at`.
fn named_by_two_crates(root: &Path, at: &Path) -> Vec<String> {
    fs::create_dir_all(at).expect("the answers' folder");
    let sources: Vec<String> = crates(root).iter().map(|name| format!("{name}/src")).collect();
    let own = at.join("own.txt");
    asked(root, "sublimation", &[&["search", "-rn", "-e", OWN][..], &sources.iter().map(String::as_str).collect::<Vec<_>>()].concat(), &own);
    let names = at.join("own-names.tsv");
    asked(root, "sublimation", &["replace", "-e", NAMED, "\\4\t\\1", said(&own), "--then", "distinct"], &names);
    let shared = at.join("shared.tsv");
    asked(root, "sublimation", &["group", "1", "count", said(&names), "--delim", "\t", "--then", "where", "2 >= 2", "--delim", "\t"], &shared);
    let held = at.join("shared-held.tsv");
    asked(root, "sublimation", &["join", "1", said(&shared), said(&names), "--delim", "\t", "--then", "field", "1,2", "--delim", "\t", "--then", "sort"], &held);
    fs::read_to_string(&held).expect("the shared names").lines().map(String::from).collect()
}

/// No public function or constant of PRISM's own stands in its source for
/// its tests alone.
#[test]
fn no_public_item_of_the_source_is_there_for_its_tests_alone() {
    montauk_reads_the_forms();
    let found = tests_alone_name(&workspace(), &fixture("gate"));
    assert!(found.is_empty(), "the tests alone name these, so each goes or the source comes to use it:\n{}", found.join("\n"));
}

/// The name of a crate's own public function or constant is no other
/// crate's: The gate's join is by name, and a name two crates hold hides
/// the one the tests alone name behind the other.
#[test]
fn a_public_function_or_constant_is_named_by_one_crate_alone() {
    let shared = named_by_two_crates(&workspace(), &fixture("gate-names"));
    assert!(shared.is_empty(), "two crates or more each hold a public function or constant of these names, so all but one take another:\n{}", shared.join("\n"));
}

/// The gate names such an item where a tree holds one: A function and a
/// constant of the core that a test alone names, and a lane's function
/// named by its own test or by one of the binary's. What the binary's
/// source names is used, what another lane spells for a thing of its own
/// hides nothing, and a field is no item. It names each function and
/// constant two crates hold by one name too, and no method.
#[test]
fn the_gate_names_each_public_item_that_tests_alone_name() {
    montauk_reads_the_forms();
    let dir = fixture("gate-tree");
    let root = dir.join("tree");
    let files = [
        (
            "core/src/lib.rs",
            "pub fn used() {}\npub fn for_its_tests() {}\npub const KEPT: u32 = 1;\npub const FOR_ITS_TESTS: u32 = 2;\nfn reads() -> u32 {\n    used();\n    KEPT\n}\n\
             pub const IN_TWO: u32 = 3;\npub struct Core;\nimpl Core {\n    pub fn new() -> Core {\n        Core\n    }\n}\n",
        ),
        ("core/tests/core.rs", "#[test]\nfn all() {\n    core::for_its_tests();\n    core::used();\n    assert_eq!(core::FOR_ITS_TESTS + core::KEPT, 3);\n}\n"),
        (
            "lanes/a/src/lib.rs",
            "pub fn lane_used() {}\npub fn the_binary_reads() {}\npub fn another_lane_spells() {}\npub fn a_test_of_the_binary_reads() {}\n\
             #[derive(Default)]\npub struct Kept {\n    pub read_by_its_tests: u32,\n}\nfn works() {\n    lane_used();\n}\n\
             pub fn in_two() {}\nimpl Kept {\n    pub fn new() -> Kept {\n        Kept::default()\n    }\n}\n",
        ),
        ("lanes/a/tests/a.rs", "#[test]\nfn all() {\n    a::lane_used();\n    a::another_lane_spells();\n    assert_eq!(a::Kept::default().read_by_its_tests, 0);\n}\n"),
        ("lanes/b/src/lib.rs", "fn another_lane_spells() {}\npub fn lane_b() {\n    another_lane_spells();\n}\npub const fn in_two() {}\npub const IN_TWO: u32 = 4;\n"),
        ("prism/src/main.rs", "fn main() {\n    a::lane_used();\n    a::the_binary_reads();\n    core::used();\n    b::lane_b();\n}\n"),
        ("prism/tests/cli.rs", "#[test]\nfn all() {\n    a::a_test_of_the_binary_reads();\n    a::the_binary_reads();\n}\n"),
    ];
    for (file, holds) in files {
        let path = root.join(file);
        fs::create_dir_all(path.parent().expect("the file's folder")).expect("the tree's folders");
        fs::write(&path, holds).expect("a file of the tree");
    }
    let found = tests_alone_name(&root, &dir.join("answers"));
    let want = [
        "core/src/lib.rs:2\tfunction\tfor_its_tests",
        "core/src/lib.rs:4\tvariable\tFOR_ITS_TESTS",
        "lanes/a/src/lib.rs:3\tfunction\tanother_lane_spells",
        "lanes/a/src/lib.rs:4\tfunction\ta_test_of_the_binary_reads",
    ];
    assert_eq!(found, want, "{}", found.join("\n"));
    let shared = named_by_two_crates(&root, &dir.join("names"));
    assert_eq!(shared, ["IN_TWO\tcore", "IN_TWO\tlanes/b", "in_two\tlanes/a", "in_two\tlanes/b"], "{}", shared.join("\n"));
}
