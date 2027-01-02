//! prism old: A project's old tree made, replaced and shown, a test of a
//! change run against it, and the builds kept of the ones before it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use prism_arms::old::{self, Old, Standing};
use prism_arms::split;
use prism_bench::report::head;
use prism_core::line::Asks;
use prism_core::log::{self, Level};
use prism_core::user::User;
use prism_core::{guard, paths, tree};
use prism_records::Layout;
use prism_suite::file::{self, Found};
use prism_vm::boot::Places;

use crate::json::Json;
use crate::words::{self, Flag, Forms};
use crate::{Ends, against, print_json, print_out, setup_error};

/// How many files an answer names of those a tree no longer holds as copied.
const NAMED: usize = 5;

/// How much of a digest names a tree in a line.
const SHORT: usize = 12;

const USAGE_HEAD: &str = "usage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]

  a project's folder as it stood before a change, kept to run the change against: FOLDER, this
  one unless given, copied as git sees it, uncommitted work included, to /tmp/PROJECT-old,
  PROJECT the name its tests/suite.toml gives it or else the folder's own, in lowercase. One a
  project. Nobody edits it, the next change's replaces it and a boot clears it. A program it
  built is an arm by its path, as in --arm 'old=/tmp/PROJECT-old/target/release/NAME', and a
  run's files then say which tree that arm was built from.

forms:
  make [FOLDER] [-- CMD...]   copy the folder as it stands now; refused where the project's
                              old tree stands already. CMD then runs in the copy as prism arm
                              runs it, in its turn in the line: The tree's build. With
                              --commit the tree is a commit's, for a release before
  test [FOLDER] [-- CMD...]   run CMD, a test of the change, on the folder and then on its old
                              tree, and say which of four it is: Failed on old and passed on
                              new, a test that counts, passed on both, which proves nothing,
                              failed on both or failed on new. CMD's exit code is its answer.
                              It runs as the step of the project's suite that opens most as it
                              does, so each side is built first, and is refused where none does.
                              Either side is found at the folder's own path, as it stood when
                              the run was sent, the folder's tests laid over the old tree's:
                              Every folder called tests. The old tree's builds are its own and
                              stand from run to run: It finds nothing git ignores in the folder
                              but what the step needs, and its own PROJECT-build... in /tmp,
                              /var/tmp and ~/.cache. A CMD that is a prism vm run boots a guest
                              for each side
  show [FOLDER]               the project's old tree and the builds kept of the ones before it
  drop TREE [FOLDER]          remove the build kept under the digest TREE, or under the one
                              digest that starts with it

options:";

const USAGE_TAIL: &str = "
exit status: 0 when the form held, 2 for a usage or setup error, and under make with a CMD
what prism arm ends with for it. Under test 0 is every test failed on old and passed on new, 78
the folder passed each and one proves nothing or gave no answer on the old tree, 1 the folder
failed one, and 77 what the run was to go after did not pass.";

#[derive(Default)]
struct Opts {
    form: String,
    folder: PathBuf,
    tree: Option<String>,
    replace: bool,
    keep: Vec<String>,
    with: Vec<String>,
    /// The commit the tree is made of, in the folder's place as it stands.
    commit: Option<String>,
    json: bool,
    /// The command after --: What builds the tree made, or a test. Empty for
    /// none.
    command: Vec<OsString>,
    /// The tests given each as one word, and the step they all are.
    tests: Vec<Vec<String>>,
    step: Option<String>,
    /// The tests of the folder's that are left off the old tree.
    without: Vec<PathBuf>,
    limit: Option<Duration>,
    line: Asks,
    floor: Level,
}

const MAKE: Forms = &["make"];
const TEST: Forms = &["test"];

/// Every option, in the usage text's order, with the forms that take it:
/// None for one every form takes.
const FLAGS: &[Flag<Opts, Forms>] = &[
    Flag::alone(&["--replace"], MAKE, |o| o.replace = true, "      --replace               make: remove the old tree that stands, one PRISM made and seen
                              to hold every file as it was copied, and make this one in its
                              place"),
    Flag::valued(&["--keep"], MAKE, |o, v| words::add(&mut o.keep, v), "      --keep PATH             make --replace: a program the old tree built, by its path in the
                              tree, kept past it in ~/.cache/prism/old/PROJECT under the
                              tree's digest; repeatable"),
    Flag::valued(&["--with"], MAKE, |o, v| words::add(&mut o.with, v), "      --with PATH             make: a file git ignores that the tree needs, such as a lock
                              file, by its path in the folder; repeatable"),
    Flag::valued(&["--commit"], MAKE, |o, v| words::set(&mut o.commit, v), "      --commit NAME           make: the folder as the commit NAME holds it, a tag, a branch
                              or a hash, in the place of the folder as it stands: git writes
                              its files out and reads them back, the repository left as it is"),
    Flag::valued(&["--test"], TEST, |o, v| split(&v).map_err(|e| format!("--test: {e}")).and_then(|words| words::add(&mut o.tests, words)), "      --test CMD              test: one test more, its words split as a shell splits them;
                              repeatable"),
    Flag::valued(&["--as"], TEST, |o, v| words::set(&mut o.step, v), "      --as STEP               test: the step of the project's suite that each runs as, where
                              two open alike or none does; none for a test that takes none"),
    Flag::valued(&["--without"], TEST, |o, v| words::add(&mut o.without, Path::new(&v).strip_prefix(".").map_or_else(|_| PathBuf::from(&v), Path::to_path_buf)), "      --without PATH          test: a file or a folder of the folder's tests that is left off the
                              old tree, where it does not build there; repeatable"),
    Flag::valued(&["--limit"], TEST, |o, v| limit(&v).and_then(|limit| words::set(&mut o.limit, limit)), "      --limit TIME            test: the time each gets on a side, as in 30m: Its step's, or 10m,
                              unless given"),
    Flag::valued(&["--after"], TEST, |o, v| words::line(&mut o.line, "--after", v), "      --after LIST, --job NAME, --later
                              test: the run's place in the line for the box, as prism --help
                              says"),
    Flag::valued(&["--job"], TEST, |o, v| words::line(&mut o.line, "--job", v), ""),
    Flag::alone(&["--later"], TEST, |o| o.line.later = true, ""),
    Flag::alone(&["--json"], &["show", "test"], |o| o.json = true, "      --json                  show and test: one JSON document on stdout"),
    Flag::alone(&["-q", "--quiet"], TEST, |o| o.floor = Level::Warn, "  -q, --quiet                 test: warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], TEST, |o| o.floor = Level::Debug, "  -v, --verbose               test: debug lines too"),
    Flag::help(&["-h", "--help"], &[], "  -h, --help                  this text"),
];

fn limit(v: &str) -> Result<Duration, String> {
    file::time(v).ok_or_else(|| format!("--limit {v}: a time in h, m and s, as in 30m or 1h30m"))
}

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TAIL}", words::lines(FLAGS))
}

fn parse(args: &[OsString]) -> Result<Option<Opts>, String> {
    let mut o = Opts { folder: PathBuf::from("."), ..Opts::default() };
    let mut given = Vec::new();
    let mut named: Vec<String> = Vec::new();
    let mut rest = args.iter();
    let mut ended = false;
    while let Some(arg) = rest.next() {
        if arg == "--" {
            ended = true;
            o.command = rest.by_ref().cloned().collect();
            break;
        }
        let Some(text) = arg.to_str() else {
            return Err(format!("{} is not UTF-8", arg.to_string_lossy()));
        };
        match words::read(FLAGS, text, &mut rest, &mut o)? {
            Some(flag) if flag.helps() => return Ok(None),
            Some(flag) => given.push(flag),
            None if text.starts_with('-') => return Err(format!("unknown option {}", words::option(text).0)),
            None if o.form.is_empty() => o.form = text.to_string(),
            None => named.push(text.to_string()),
        }
    }
    let mut named = named.into_iter();
    match o.form.as_str() {
        "make" | "test" | "show" => {}
        "drop" => o.tree = Some(named.next().ok_or("drop takes the digest of the kept build it removes")?),
        "" => return Err("no form given: make, test, show or drop".into()),
        other => return Err(format!("no form {other}: make, test, show or drop")),
    }
    if let Some(folder) = named.next() {
        o.folder = PathBuf::from(folder);
    }
    if let Some(extra) = named.next() {
        return Err(format!("unexpected argument {extra}"));
    }
    if let Some(refusal) = given.iter().find_map(|flag| flag.refused(&o.form)) {
        return Err(refusal);
    }
    if ended && !["make", "test"].contains(&o.form.as_str()) {
        return Err(format!("a command after -- goes with make and test, not {}", o.form));
    }
    if ended && o.command.is_empty() {
        return Err("-- takes a command: What builds the tree, or a test".into());
    }
    if o.form == "test" {
        let words = o.command.iter().map(|word| word.to_str().map(String::from).ok_or_else(|| format!("{} is not UTF-8", word.to_string_lossy())));
        let last: Vec<String> = words.collect::<Result<_, String>>()?;
        o.tests.extend((!last.is_empty()).then_some(last));
        if o.tests.is_empty() || o.tests.iter().any(Vec::is_empty) {
            return Err("no test is named: A command after --, or --test 'CMD' for each of several".into());
        }
    }
    if !o.keep.is_empty() && !o.replace {
        return Err("--keep goes with --replace: It keeps what the tree it removes built".into());
    }
    Ok(Some(o))
}

pub fn run(args: &[OsString]) -> Ends {
    let o = words::asked("prism old", &usage(), parse(args))?;
    let tests = o.form == "test";
    let _guard = crate::open(!tests || o.json, tests.then_some(o.floor), tests.then_some(&o.line));
    let me = crate::invoking()?;
    let suite = Found::project(o.folder.clone());
    let named = suite.file.is_file().then(|| file::suite_at(&suite, &me.home).project.name);
    let project = old::project(&o.folder, named.as_deref()).map_err(setup_error)?;
    let at = old::place(Path::new(paths::OLD_TREES), &project);
    let kept = old::kept_under(&me.home, &project);
    match o.form.as_str() {
        "make" => make(&o, &project, &at, &kept, &me),
        "test" => {
            let asked = against::Asked { folder: &o.folder, tests: &o.tests, step: o.step.as_deref(), without: &o.without, limit: o.limit, json: o.json, floor: o.floor };
            against::run(&asked, &project, &at, &me)
        }
        "show" => Ok(show(&o, &project, &at, &kept, &me)),
        _ => drop_kept(o.tree.as_deref().unwrap_or_default(), &kept),
    }
}

/// The folder a project's old tree keeps what its own side of a run builds
/// in.
pub fn sides(project: &str, me: &User) -> PathBuf {
    Layout::for_user(me).tmp.join("old").join(project)
}

fn short(digest: &str) -> &str {
    &digest[..digest.len().min(SHORT)]
}

/// Why `old` is not `folder`'s tree as it was copied, where it is not.
pub fn not_its(old: &Old, folder: &Path) -> Option<String> {
    let at = old.at.display();
    if old.made.from != folder {
        return Some(format!("{at} is the old tree of {}, not of {}", old.made.from.display(), folder.display()));
    }
    let changed = old.changed();
    (!changed.is_empty()).then(|| format!("{at} no longer holds {} as copied: Nobody edits an old tree, and PRISM removes none that was edited", some_of(&changed)))
}

pub fn made_at(old: &Old) -> String {
    log::date_time(UNIX_EPOCH + Duration::from_secs(old.made.when))
}

/// Some of `names`, and how many more there are.
pub fn some_of(names: &[String]) -> String {
    let more = if names.len() > NAMED { format!(" and {} more", names.len() - NAMED) } else { String::new() };
    format!("{}{more}", names.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", "))
}

/// Take the tree that stands out of the way of `folder`'s new one: Refused
/// where it is another folder's or where a file of it is no longer as it was
/// copied.
fn replaced(o: &Opts, standing: Old, kept: &Path, me: &User) -> Result<(), String> {
    let folder = std::fs::canonicalize(&o.folder).map_err(|e| format!("{}: {e}", o.folder.display()))?;
    if let Some(why) = not_its(&standing, &folder) {
        return Err(why);
    }
    if !o.keep.is_empty() {
        let to = standing.keep(&o.keep, kept, me)?;
        log::info(format!("KEPT: {}", to.display()));
    }
    log::info(format!("removed the old tree of {}, tree {}", made_at(&standing), short(&standing.made.tree)));
    standing.remove()
}

fn make(o: &Opts, project: &str, at: &Path, kept: &Path, me: &User) -> Ends {
    // What the new tree is refused for is asked while the one that stands
    // still does.
    old::asks(&o.folder, o.commit.as_deref(), &o.with, me).map_err(setup_error)?;
    // Without --replace the copy itself refuses whatever stands.
    match old::standing(at, me) {
        Standing::Tree(standing) if o.replace => replaced(o, standing, kept, me).map_err(setup_error)?,
        Standing::Other(why) if o.replace => return Err(setup_error(old::not_made(at, why.as_deref()))),
        Standing::Nothing if !o.keep.is_empty() => return Err(setup_error(format!("--keep: no old tree stands at {} to keep a build of", at.display()))),
        _ => {}
    }
    let copied = match &o.commit {
        Some(named) => old::make_of(&o.folder, named, at, &o.with, me),
        None => old::make(&o.folder, at, &o.with, me),
    };
    let (made, folders) = copied.map_err(setup_error)?;
    // What the sides of the trees before it built, one a boot cleared among
    // them.
    for built in [sides(project, me), Places::for_home(&me.home).old_disks(project)].iter().filter(|built| built.exists()) {
        tree::remove(built).map_err(|e| setup_error(format!("{}: {e}", built.display())))?;
    }
    if !folders.is_empty() {
        log::warn(format!("not copied, each a folder with a repository of its own: {}", some_of(&folders)));
    }
    log::info(format!("OLD: {}", at.display()));
    log::info(format!("TREE: {} ({} files)", made.made.tree, made.files.len()));
    if o.commit.is_some() {
        log::info(format!("COMMIT: {}, and nothing the folder holds since", made.made.commit));
    }
    if o.command.is_empty() {
        return Ok(0);
    }
    let exe = std::env::current_exe().map_err(|e| setup_error(format!("PRISM cannot name its own binary: {e}")))?;
    let err = guard::exec(Command::new(exe).args(["arm", "--job", "build"]).args(&o.command).current_dir(at));
    Err(setup_error(format!("the build did not start: {err}")))
}

/// What a tree stood on, in a word.
pub fn stood_on(old: &Old) -> String {
    let commit = if old.made.commit.is_empty() { "no commit".to_string() } else { short(&old.made.commit).to_string() };
    if old.made.dirty { format!("{commit}, with work not committed") } else { commit }
}

pub fn tree_json(old: &Old) -> Vec<(String, Json)> {
    vec![
        ("at".into(), Json::str(old.at.to_string_lossy())),
        ("tree".into(), Json::str(&old.made.tree)),
        ("from".into(), Json::str(old.made.from.to_string_lossy())),
        ("made".into(), Json::Int(old.made.when as i64)),
        ("commit".into(), Json::str(&old.made.commit)),
        ("dirty".into(), Json::Bool(old.made.dirty)),
    ]
}

fn show(o: &Opts, project: &str, at: &Path, kept: &Path, me: &User) -> i32 {
    let standing = old::standing(at, me);
    let changed = match &standing {
        Standing::Tree(old) => old.changed(),
        _ => Vec::new(),
    };
    let builds = old::kept(kept);
    if o.json {
        let tree = match &standing {
            Standing::Nothing => Json::Null,
            Standing::Tree(old) => {
                let mut fields = tree_json(old);
                fields.push(("files".into(), Json::Int(old.files.len() as i64)));
                fields.push(("changed".into(), Json::Arr(changed.iter().map(Json::str).collect())));
                Json::Obj(fields)
            }
            // What stands with no digest of PRISM's to name it.
            Standing::Other(_) => Json::obj([("at", Json::str(at.to_string_lossy())), ("tree", Json::Null)]),
        };
        let builds = builds.iter().map(|build| {
            let mut fields = tree_json(build);
            fields.push(("programs".into(), Json::Arr(build.files.iter().map(|f| Json::str(build.at.join(&f.path).to_string_lossy())).collect())));
            Json::Obj(fields)
        });
        print_json(Json::obj([("project", Json::str(project)), ("old", tree), ("kept", Json::Arr(builds.collect()))]));
        return 0;
    }
    let mut out = vec![head("PROJECT", project)];
    match &standing {
        Standing::Tree(old) => {
            let files = match changed.len() {
                0 => format!("{}, each as it was copied", old.files.len()),
                n => format!("{}, {n} no longer as copied: {}", old.files.len(), some_of(&changed)),
            };
            out.extend([
                head("OLD TREE", &at.to_string_lossy()),
                head("TREE", &old.made.tree),
                head("FROM", &old.made.from.to_string_lossy()),
                head("MADE", &made_at(old)),
                head("COMMIT", &stood_on(old)),
                head("FILES", &files),
            ]);
        }
        Standing::Nothing => out.push(head("OLD TREE", &format!("none stands at {}", at.display()))),
        Standing::Other(why) => {
            let why = why.as_ref().map(|why| format!(": {why}")).unwrap_or_default();
            out.push(head("OLD TREE", &format!("{}, which PRISM did not make{why}", at.display())));
        }
    }
    for build in &builds {
        out.push(String::new());
        out.extend([head("KEPT", &build.made.tree), head("MADE", &made_at(build)), head("COMMIT", &stood_on(build))]);
        out.extend(build.files.iter().map(|f| head("PROGRAM", &build.at.join(&f.path).to_string_lossy())));
    }
    print_out(&out.join("\n"));
    0
}

fn drop_kept(tree: &str, kept: &Path) -> Ends {
    let mut found: Vec<Old> = old::kept(kept).into_iter().filter(|build| !tree.is_empty() && build.made.tree.starts_with(tree)).collect();
    if found.len() > 1 {
        let digests: Vec<&str> = found.iter().map(|build| short(&build.made.tree)).collect();
        return Err(setup_error(format!("{tree} starts {} digests: {}", found.len(), digests.join(", "))));
    }
    let Some(one) = found.pop() else {
        return Err(setup_error(format!("no build is kept under a digest that starts with {tree} in {}", kept.display())));
    };
    let said = format!("dropped the build kept of tree {}", short(&one.made.tree));
    one.remove().map_err(setup_error)?;
    // The folder a project's builds stand in goes with its last.
    let _ = std::fs::remove_dir(kept);
    log::info(said);
    Ok(0)
}
