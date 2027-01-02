//! prism old: A project's old tree made, replaced and shown, and the builds
//! kept of the ones before it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use prism_arms::old::{self, Old, Standing};
use prism_bench::report::head;
use prism_core::user::User;
use prism_core::{guard, log, paths};

use crate::json::Json;
use crate::words::{self, Flag, Forms};
use crate::{Ends, print_json, print_out, setup_error};

/// How many files an answer names of those a tree no longer holds as copied.
const NAMED: usize = 5;

/// How much of a digest names a tree in a line.
const SHORT: usize = 12;

const USAGE_HEAD: &str = "usage: prism old FORM [OPTIONS] [FOLDER] [-- CMD...]

  a project's folder as it stood before a change, kept to run the change against: FOLDER, this
  one unless given, copied as git sees it, uncommitted work included, to /tmp/PROJECT-old,
  PROJECT the folder's own name in lowercase. One a project. Nobody edits it, the next
  change's replaces it and a boot clears it. A program it built is an arm by its path, as in
  --arm 'old=/tmp/PROJECT-old/target/release/NAME', and a run's files then say which tree
  that arm was built from.

forms:
  make [FOLDER] [-- CMD...]   copy the folder as it stands now; refused where the project's
                              old tree stands already. CMD then runs in the copy as prism arm
                              runs it, in its turn in the line: The tree's build. With
                              --commit the tree is a commit's, for a release before
  show [FOLDER]               the project's old tree and the builds kept of the ones before it
  drop TREE [FOLDER]          remove the build kept under the digest TREE, or under the one
                              digest that starts with it

options:";

const USAGE_TAIL: &str = "
exit status: 0 when the form held, 2 for a usage or setup error, and under make with a CMD
what prism arm ends with for it.";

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
    /// The command that builds the tree made: Empty for none.
    build: Vec<OsString>,
}

const MAKE: Forms = &["make"];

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
    Flag::alone(&["--json"], &["show"], |o| o.json = true, "      --json                  show: one JSON document on stdout"),
    Flag::help(&["-h", "--help"], &[], "  -h, --help                  this text"),
];

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TAIL}", words::lines(FLAGS))
}

fn parse(args: &[OsString]) -> Result<Option<Opts>, String> {
    let mut o = Opts { folder: PathBuf::from("."), ..Opts::default() };
    let mut given = Vec::new();
    let mut named: Vec<String> = Vec::new();
    let mut rest = args.iter();
    let mut built = false;
    while let Some(arg) = rest.next() {
        if arg == "--" {
            built = true;
            o.build = rest.by_ref().cloned().collect();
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
        "make" | "show" => {}
        "drop" => o.tree = Some(named.next().ok_or("drop takes the digest of the kept build it removes")?),
        "" => return Err("no form given: make, show or drop".into()),
        other => return Err(format!("no form {other}: make, show or drop")),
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
    if built && o.form != "make" {
        return Err(format!("a command after -- goes with make, not {}", o.form));
    }
    if built && o.build.is_empty() {
        return Err("-- takes the command that builds the tree".into());
    }
    if !o.keep.is_empty() && !o.replace {
        return Err("--keep goes with --replace: It keeps what the tree it removes built".into());
    }
    Ok(Some(o))
}

pub fn run(args: &[OsString]) -> Ends {
    let o = words::asked("prism old", &usage(), parse(args))?;
    let _guard = crate::open(true, None, None);
    let me = crate::invoking()?;
    let project = old::project(&o.folder).map_err(setup_error)?;
    let at = old::place(Path::new(paths::OLD_TREES), &project);
    let kept = old::kept_under(&me.home, &project);
    match o.form.as_str() {
        "make" => make(&o, &at, &kept, &me),
        "show" => Ok(show(&o, &project, &at, &kept, &me)),
        _ => drop_kept(o.tree.as_deref().unwrap_or_default(), &kept),
    }
}

fn short(digest: &str) -> &str {
    &digest[..digest.len().min(SHORT)]
}

fn made_at(old: &Old) -> String {
    log::date_time(UNIX_EPOCH + Duration::from_secs(old.made.when))
}

/// Some of `names`, and how many more there are.
fn some_of(names: &[String]) -> String {
    let more = if names.len() > NAMED { format!(" and {} more", names.len() - NAMED) } else { String::new() };
    format!("{}{more}", names.iter().take(NAMED).cloned().collect::<Vec<_>>().join(", "))
}

/// Take the tree that stands out of the way of `folder`'s new one: Refused
/// where it is another folder's or where a file of it is no longer as it
/// was copied.
fn replaced(o: &Opts, standing: Old, kept: &Path, me: &User) -> Result<(), String> {
    let at = &standing.at;
    let folder = std::fs::canonicalize(&o.folder).map_err(|e| format!("{}: {e}", o.folder.display()))?;
    if standing.made.from != folder {
        return Err(format!("{} is the old tree of {}, not of {}", at.display(), standing.made.from.display(), folder.display()));
    }
    let changed = standing.changed();
    if !changed.is_empty() {
        return Err(format!("{} no longer holds {} as copied: Nobody edits an old tree, and PRISM removes none that was edited", at.display(), some_of(&changed)));
    }
    if !o.keep.is_empty() {
        let to = standing.keep(&o.keep, kept, me)?;
        log::info(format!("KEPT: {}", to.display()));
    }
    log::info(format!("removed the old tree of {}, tree {}", made_at(&standing), short(&standing.made.tree)));
    standing.remove()
}

fn make(o: &Opts, at: &Path, kept: &Path, me: &User) -> Ends {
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
    if !folders.is_empty() {
        log::warn(format!("not copied, each a folder with a repository of its own: {}", some_of(&folders)));
    }
    log::info(format!("OLD: {}", at.display()));
    log::info(format!("TREE: {} ({} files)", made.made.tree, made.files.len()));
    if o.commit.is_some() {
        log::info(format!("COMMIT: {}, and nothing the folder holds since", made.made.commit));
    }
    if o.build.is_empty() {
        return Ok(0);
    }
    let exe = std::env::current_exe().map_err(|e| setup_error(format!("PRISM cannot name its own binary: {e}")))?;
    let err = guard::exec(Command::new(exe).args(["arm", "--job", "build"]).args(&o.build).current_dir(at));
    Err(setup_error(format!("the build did not start: {err}")))
}

/// What a tree stood on, in a word.
fn stood_on(old: &Old) -> String {
    let commit = if old.made.commit.is_empty() { "no commit".to_string() } else { short(&old.made.commit).to_string() };
    if old.made.dirty { format!("{commit}, with work not committed") } else { commit }
}

fn tree_json(old: &Old) -> Vec<(String, Json)> {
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
