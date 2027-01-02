//! A project's suite as the project writes it: What it runs, how long each
//! step may take, what each is after and what the box has to have. The file
//! holds no logic: A word it does not know is refused, a condition, a loop,
//! an include or a pattern among them, since what needs one is the project's
//! own program. This module reads the file and names everything wrong with
//! it at once. It starts nothing.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use prism_core::log::{listed, reason};
use prism_core::paths;
use prism_core::tools::identifier;
use toml::{Table, Value};

/// Where a project's tree holds its suite.
pub const FILE: &str = "tests/suite.toml";
/// A suite apart, in a folder of its own: Taken in only where that folder is
/// handed over, never by the folder projects sit in.
const APART: &str = "suite.toml";
/// The folder a project sits in, wherever a word of its file names one.
const BESIDE: &str = "{beside}";

const TOP: [&str; 5] = ["project", "freeze", "env", "writes", "step"];
const STEP: [&str; 12] = ["name", "run", "limit", "after", "needs", "warn", "skip", "box", "scratch", "env", "bench", "held"];
const NEEDS: [&str; 6] = ["programs", "paths", "devices", "hosts", "pipewire", "guests"];
/// What PRISM sets for every child itself.
const OWN_ENV: [&str; 3] = ["PRISM_CHILD", "PRISM_FLOOR", "PRISM_LOG"];

/// One project's suite.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Project {
    /// What its steps are reported under.
    pub name: String,
    /// The folder its tree is, which every step starts in.
    pub root: PathBuf,
    /// The folders every step finds as they stood when the run was sent.
    pub freeze: Vec<PathBuf>,
    /// What every step starts with.
    pub env: Vec<(String, String)>,
    pub writes: Vec<Written>,
    pub steps: Vec<Step>,
}

/// What a project writes outside its tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// One path, or every path that opens as it does where it ends with *.
    pub path: PathBuf,
    /// The step of its file that makes it again: None where none does.
    pub by: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Step {
    /// Empty where the file gives none that can be read.
    pub name: String,
    /// The command, word by word.
    pub run: Vec<String>,
    /// Its time, past which PRISM ends it and all it started.
    pub limit: Duration,
    /// The steps that have to pass first: One of its own file by its name,
    /// one of another project's as PROJECT:STEP.
    pub after: Vec<String>,
    pub needs: Vec<Need>,
    /// The exit codes that say it passed with something to look at.
    pub warn: Vec<i32>,
    /// The exit codes that say it did not run.
    pub skip: Vec<i32>,
    pub hold: Hold,
    pub scratch: Scratch,
    pub kept: Option<Kept>,
    /// What it starts with beside its project's.
    pub env: Vec<(String, String)>,
}

/// How a step stands to the box.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hold {
    /// It is light, and runs whoever holds the box.
    #[default]
    None,
    /// PRISM holds the box for it.
    Hold,
    /// Its command takes the box itself, and what it waits for it is no
    /// part of its limit.
    Wait,
}

/// What a step writes that goes with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scratch {
    #[default]
    None,
    /// Its TMPDIR.
    Tmp,
    /// All of it: It has a home of its own and nothing of its caller's
    /// session, and what it writes in its project's folder goes too.
    All,
}

/// Why a step runs only where it is named.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kept {
    /// It loads the box, so its command and its time are the user's to
    /// approve first.
    Bench(String),
    Held(String),
}

impl Kept {
    pub fn why(&self) -> &str {
        match self {
            Kept::Bench(why) | Kept::Held(why) => why,
        }
    }

    /// The word of the file it stands under.
    pub fn word(&self) -> &'static str {
        match self {
            Kept::Bench(_) => "bench",
            Kept::Held(_) => "held",
        }
    }
}

/// Something the box has to have for a step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// A program on PATH, or the project's own by its path.
    Program(String),
    Path(PathBuf),
    /// A device the user reads and writes.
    Device(PathBuf),
    /// A host whose name resolves.
    Host(String),
    /// The user's PipeWire session.
    PipeWire,
    /// A guest's file or a ticket, as the words prism vm check takes for
    /// it: Its options, where a ticket has any, and the file last.
    Guest(Vec<String>),
}

/// A project's file as it was read, with everything wrong with it.
#[derive(Clone, Debug, Default)]
pub struct Read {
    /// What could be read: A step with a fault is among the steps, with
    /// what of it held.
    pub project: Project,
    pub faults: Vec<String>,
    /// Whether the file is TOML at all, so its steps are known.
    pub parsed: bool,
}

/// A suite's file and the folder its steps start in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub root: PathBuf,
    pub file: PathBuf,
}

impl Found {
    /// The suite of the project whose tree is `root`.
    pub fn project(root: PathBuf) -> Found {
        Found { file: root.join(FILE), root }
    }
}

/// The suites of the folders a command line hands over. A folder that holds
/// a project's file is that project, one that holds a suite.toml itself is a
/// suite apart, and any other is the folder projects sit in, each one under
/// it with a file taken in by its name and the rest passed over.
pub fn projects(folders: &[PathBuf]) -> Result<Vec<Found>, String> {
    let mut found: Vec<Found> = Vec::new();
    for folder in folders {
        let at = fs::canonicalize(folder).map_err(|e| format!("{}: {}", folder.display(), reason(&e)))?;
        if !at.is_dir() {
            return Err(format!("{} is no folder: A suite is handed over by its project's folder, which holds {FILE}", folder.display()));
        }
        let mut under = match at.parent() {
            _ if at.join(FILE).is_file() => vec![Found::project(at)],
            // The folder a project keeps its tests in is that project's.
            Some(root) if at.join(APART).is_file() && root.join(FILE).is_file() && root.join("tests") == at => vec![Found::project(root.to_path_buf())],
            _ if at.join(APART).is_file() => vec![Found { file: at.join(APART), root: at }],
            _ => inside(&at).map_err(|e| format!("{}: {}", folder.display(), reason(&e)))?,
        };
        if under.is_empty() {
            return Err(format!("{} holds no {FILE}, and neither does a folder in it", folder.display()));
        }
        under.retain(|project| !found.contains(project));
        found.extend(under);
    }
    Ok(found)
}

/// The projects in `at`, by name.
fn inside(at: &Path) -> std::io::Result<Vec<Found>> {
    let mut found: Vec<PathBuf> = fs::read_dir(at)?.flatten().map(|entry| entry.path()).filter(|path| path.join(FILE).is_file()).collect();
    found.sort_unstable();
    Ok(found.into_iter().map(Found::project).collect())
}

/// The suite `at` names, a path that opens with ~ under `home`.
pub fn suite_at(at: &Found, home: &Path) -> Read {
    let text = fs::read(&at.file).map_err(|e| reason(&e)).and_then(|bytes| String::from_utf8(bytes).map_err(|e| format!("it is not valid TOML: {e}")));
    match text {
        Ok(text) => suite_of(&text, &at.root, home),
        Err(e) => unread(&at.root, e),
    }
}

fn unread(root: &Path, fault: String) -> Read {
    Read { project: Project { name: folder(root), root: root.to_path_buf(), ..Project::default() }, faults: vec![fault], parsed: false }
}

/// A project's name where its file gives none: Its folder's.
fn folder(root: &Path) -> String {
    root.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The suite `text` writes, as the file of the project at `root` would.
pub fn suite_of(text: &str, root: &Path, home: &Path) -> Read {
    let raw: Table = match toml::from_str(text) {
        Ok(raw) => raw,
        Err(e) => return unread(root, format!("it is not valid TOML: {}", e.to_string().trim_end())),
    };
    let beside = root.parent().unwrap_or(root).to_string_lossy().into_owned();
    let mut r = Reader { root, home, beside, faults: Vec::new() };
    let top = Words { table: &raw, at: "the file".into() };
    r.known(&top, &TOP, "a suite's");
    let name = match r.text(&top, "project") {
        Some(name) if label(&name) => name,
        Some(name) => {
            r.faults.push(format!("project = \"{name}\": {LABEL}"));
            folder(root)
        }
        None => {
            if !raw.contains_key("project") {
                r.faults.push("project is not given: project = \"NAME\" is what its steps are reported under".into());
            }
            folder(root)
        }
    };
    let freeze = r.list(&top, "freeze").iter().map(|folder| r.path(folder)).collect();
    let env = r.env(&top);
    let steps: Vec<Step> = match raw.get("step") {
        Some(Value::Array(steps)) if !steps.is_empty() => steps.iter().enumerate().filter_map(|(n, step)| r.step(step, n + 1)).collect(),
        Some(v) if !v.is_array() => {
            r.faults.push("step is a list: Each step is written under [[step]]".into());
            Vec::new()
        }
        _ => {
            r.faults.push("no [[step]] is given: A suite holds one step or more".into());
            Vec::new()
        }
    };
    for (i, step) in steps.iter().enumerate().filter(|(_, step)| !step.name.is_empty()) {
        let same = steps.iter().filter(|other| other.name == step.name).count();
        if same > 1 && !steps[..i].iter().any(|other| other.name == step.name) {
            r.faults.push(format!("{same} steps are named {}: A name stands once in the file", step.name));
        }
    }
    let writes = r.writes(&top, &steps);
    Read { project: Project { name, root: root.to_path_buf(), freeze, env, writes, steps }, faults: r.faults, parsed: true }
}

/// What a name may be, where one is not.
const LABEL: &str = "A name holds no blank, comma or colon and does not open with a dash";

/// A name of a project or a step, which the command line and another file's
/// `after` write as PROJECT:STEP.
fn label(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && !s.contains(|c: char| c == ':' || c == ',' || c.is_whitespace() || c.is_control())
}

/// A time as a file writes one: Hours, minutes and seconds in that order,
/// each a number and its letter, such as 30m or 1h30m. None for no time at
/// all.
pub fn time(s: &str) -> Option<Duration> {
    let (mut rest, mut seconds) = (s, 0u64);
    for (unit, length) in [('h', 3600), ('m', 60), ('s', 1)] {
        if let Some((count, after)) = rest.split_once(unit) {
            let count: u64 = count.parse().ok().filter(|_| count.bytes().all(|b| b.is_ascii_digit()))?;
            seconds = count.checked_mul(length)?.checked_add(seconds)?;
            rest = after;
        }
    }
    (rest.is_empty() && seconds > 0).then(|| Duration::from_secs(seconds))
}

/// A length of time as a file writes one.
pub fn timed(length: Duration) -> String {
    let seconds = length.as_secs();
    let parts = [(seconds / 3600, 'h'), (seconds % 3600 / 60, 'm'), (seconds % 60, 's')];
    parts.iter().filter(|(count, _)| *count > 0).map(|(count, unit)| format!("{count}{unit}")).collect()
}

/// The paths `path` stands for now: Itself, or where it ends with *, every
/// one that opens as it does.
pub fn matched(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (Some(opens), Some(folder)) = (name.strip_suffix('*'), path.parent()) else { return vec![path.to_path_buf()] };
    let found = fs::read_dir(folder).into_iter().flatten().flatten();
    found.filter(|entry| entry.file_name().to_string_lossy().starts_with(opens)).map(|entry| entry.path()).collect()
}

/// Whether all that `path` stands for is in what `other` does.
pub fn falls_under(path: &Path, other: &Path) -> bool {
    match other.to_string_lossy().strip_suffix('*') {
        Some(opens) => path.to_string_lossy().starts_with(opens),
        None => path.starts_with(other),
    }
}

/// One table of the file, and what a fault calls it.
struct Words<'a> {
    table: &'a Table,
    at: String,
}

/// The file being read: Where its paths sit, and what is wrong so far.
struct Reader<'a> {
    root: &'a Path,
    home: &'a Path,
    beside: String,
    faults: Vec<String>,
}

impl Reader<'_> {
    fn fault(&mut self, w: &Words, why: impl std::fmt::Display) {
        self.faults.push(format!("{}: {why}", w.at));
    }

    /// Every word of `w` that is none of `known`.
    fn known(&mut self, w: &Words, known: &[&str], whose: &str) {
        let extra: Vec<&str> = w.table.keys().map(String::as_str).filter(|word| !known.contains(word)).collect();
        if extra.is_empty() {
            return;
        }
        let are = if extra.len() == 1 { "is no word" } else { "are no words" };
        self.fault(w, format!("{} {are} of {whose}: Its words are {}", listed(&extra), listed(known)));
    }

    fn wrong(&mut self, w: &Words, key: &str, v: &Value, kind: &str) {
        self.fault(w, format!("{key} = {v}: Write it as {kind}"));
    }

    fn text(&mut self, w: &Words, key: &str) -> Option<String> {
        match w.table.get(key)? {
            Value::String(s) => Some(s.clone()),
            v => {
                self.wrong(w, key, v, "a string");
                None
            }
        }
    }

    fn flag(&mut self, w: &Words, key: &str) -> bool {
        match w.table.get(key) {
            None => false,
            Some(Value::Boolean(b)) => *b,
            Some(v) => {
                self.wrong(w, key, v, "true or false");
                false
            }
        }
    }

    /// A list of strings with none of them empty: Nothing where one is not
    /// so.
    fn list(&mut self, w: &Words, key: &str) -> Vec<String> {
        let Some(v) = w.table.get(key) else { return Vec::new() };
        let words: Option<Vec<String>> = v.as_array().and_then(|items| items.iter().map(|item| item.as_str().map(String::from)).collect());
        match words {
            Some(words) if words.iter().any(|word| word.trim().is_empty()) => {
                self.fault(w, format!("{key} holds an empty word"));
                Vec::new()
            }
            Some(words) => words,
            None => {
                self.wrong(w, key, v, "a list of strings");
                Vec::new()
            }
        }
    }

    /// A list of exit codes, none of them 0, which is a pass.
    fn codes(&mut self, w: &Words, key: &str) -> Vec<i32> {
        let Some(v) = w.table.get(key) else { return Vec::new() };
        let codes: Option<Vec<i64>> = v.as_array().and_then(|items| items.iter().map(Value::as_integer).collect());
        match codes {
            Some(codes) if codes.iter().all(|code| (1..=255).contains(code)) => codes.iter().filter_map(|code| i32::try_from(*code).ok()).collect(),
            _ => {
                self.wrong(w, key, v, "a list of exit codes from 1 to 255, such as [77]: 0 is a pass");
                Vec::new()
            }
        }
    }

    fn env(&mut self, w: &Words) -> Vec<(String, String)> {
        let Some(v) = w.table.get("env") else { return Vec::new() };
        let Some(table) = v.as_table() else {
            self.wrong(w, "env", v, "a table, such as { NAME = \"value\" }");
            return Vec::new();
        };
        let mut env = Vec::new();
        for (name, v) in table {
            match v.as_str() {
                _ if !identifier(name) => self.fault(w, format!("env holds \"{name}\", which is no variable's name")),
                _ if OWN_ENV.contains(&name.as_str()) => self.fault(w, format!("env sets {name}, which PRISM sets for every step itself")),
                Some(value) => env.push((name.clone(), self.placed(value))),
                None => self.wrong(w, &format!("env {name}"), v, "a string"),
            }
        }
        env
    }

    /// A word with the folder the project sits in put where it names it, and
    /// the user's home where it opens with ~.
    fn placed(&self, word: &str) -> String {
        let word = word.replace(BESIDE, &self.beside);
        match word.strip_prefix("~/") {
            Some(rest) => self.home.join(rest).to_string_lossy().into_owned(),
            None if word == "~" => self.home.to_string_lossy().into_owned(),
            None => word,
        }
    }

    /// A path of the file's: The project's own, unless it opens with ~ or
    /// names the folder the project sits in.
    fn path(&self, word: &str) -> PathBuf {
        self.root.join(self.placed(word))
    }

    /// What the project writes outside its tree, each path with the one of
    /// `steps` that makes it again.
    fn writes(&mut self, top: &Words, steps: &[Step]) -> Vec<Written> {
        let Some(v) = top.table.get("writes") else { return Vec::new() };
        let Some(table) = v.as_table() else {
            self.wrong(top, "writes", v, "a table of paths, such as { \"/tmp/NAME-build\" = \"build\" }");
            return Vec::new();
        };
        let w = Words { table, at: "writes".into() };
        let mut writes = Vec::new();
        for (word, v) in table {
            let path = PathBuf::from(self.placed(word));
            let by = match v {
                Value::Boolean(false) => None,
                Value::String(step) if steps.iter().any(|known| known.name == *step) => Some(step.clone()),
                v => {
                    self.wrong(&w, word, v, "the step of this file that makes it again, or false where none does");
                    continue;
                }
            };
            match self.undeclarable(&path) {
                Some(why) => self.fault(&w, format!("{word} {why}")),
                None => writes.push(Written { path, by }),
            }
        }
        writes
    }

    /// Why a project declares nothing at `path`.
    fn undeclarable(&self, path: &Path) -> Option<String> {
        let said = path.to_string_lossy();
        let opens = said.strip_suffix('*').unwrap_or(&said);
        let plain = path.components().all(|part| matches!(part, Component::RootDir | Component::Normal(_)));
        let named = |root: &PathBuf| path.starts_with(root) && opens.len() > root.as_os_str().len() + 1;
        let own = [paths::cache(self.home), PathBuf::from(paths::TMP)];
        match () {
            () if opens.contains('*') => Some("holds a * that is not its end: One at the end stands for every path that opens so".into()),
            () if !plain || !paths::build_roots(self.home).iter().any(named) => Some("is no path under /tmp, /var/tmp or ~/.cache: What a project writes anywhere else is its tree's, an install or its user's settings".into()),
            () => own.iter().find(|own| falls_under(path, own) || falls_under(own, path)).map(|own| format!("takes in {}, which is PRISM's own", own.display())),
        }
    }

    /// One step, the `n`th of the file: None where it is no table.
    fn step(&mut self, step: &Value, n: usize) -> Option<Step> {
        let Some(table) = step.as_table() else {
            self.faults.push(format!("step {n} = {step}: Each step is written under [[step]]"));
            return None;
        };
        let mut w = Words { table, at: format!("step {n}") };
        let name = match self.text(&w, "name") {
            Some(name) if label(&name) => {
                w.at = format!("step {name}");
                name
            }
            Some(name) => {
                self.fault(&w, format!("name = \"{name}\": {LABEL}"));
                String::new()
            }
            None => {
                if !table.contains_key("name") {
                    self.fault(&w, "name is not given");
                }
                String::new()
            }
        };
        self.known(&w, &STEP, "a step's");
        let step = Step {
            name,
            run: self.command(&w),
            limit: self.limit(&w),
            after: self.after(&w),
            needs: self.needs(&w),
            warn: self.codes(&w, "warn"),
            skip: self.codes(&w, "skip"),
            hold: self.hold(&w),
            scratch: self.scratch(&w),
            kept: self.kept(&w),
            env: self.env(&w),
        };
        if let Some(code) = step.warn.iter().find(|code| step.skip.contains(code)) {
            self.fault(&w, format!("exit {code} stands under warn and under skip: One code says one thing"));
        }
        let handed: &[&str] = match step.scratch {
            Scratch::None => &[],
            Scratch::Tmp => &["TMPDIR"],
            Scratch::All => &["TMPDIR", "HOME"],
        };
        for (name, _) in step.env.iter().filter(|(name, _)| handed.contains(&name.as_str())) {
            self.fault(&w, format!("env sets {name}, which scratch hands the step itself"));
        }
        if step.scratch == Scratch::All {
            let leans = [
                (step.hold == Hold::Wait, "box = \"wait\""),
                (step.needs.contains(&Need::PipeWire), "a need of pipewire"),
                (step.needs.iter().any(|need| matches!(need, Need::Guest(_))), "a need of a guest"),
            ];
            for (_, what) in leans.iter().filter(|(leans, _)| *leans) {
                self.fault(&w, format!("scratch = \"all\" closes its caller's home and session to the step, and {what} is for one that uses them"));
            }
        }
        Some(step)
    }

    fn command(&mut self, w: &Words) -> Vec<String> {
        match w.table.get("run") {
            Some(v) if v.is_str() => {
                self.wrong(w, "run", v, "a list of words and never as a shell line, such as [\"python3\", \"tests/run.py\"]");
                Vec::new()
            }
            Some(Value::Array(words)) if words.is_empty() => {
                self.fault(w, "run holds no command");
                Vec::new()
            }
            // A word of a command may be empty, but its program is named.
            Some(Value::Array(words)) if words.iter().all(Value::is_str) => {
                let words: Vec<String> = words.iter().filter_map(Value::as_str).map(|word| self.placed(word)).collect();
                if words[0].trim().is_empty() {
                    self.fault(w, "run names no program: Its first word is empty");
                    return Vec::new();
                }
                words
            }
            Some(v) => {
                self.wrong(w, "run", v, "a list of strings");
                Vec::new()
            }
            None => {
                self.fault(w, "run is not given: The command as a list of words, such as [\"python3\", \"tests/run.py\"]");
                Vec::new()
            }
        }
    }

    fn limit(&mut self, w: &Words) -> Duration {
        let written = w.table.get("limit");
        match written.map(|v| (v, v.as_str().and_then(time))) {
            Some((_, Some(limit))) => return limit,
            Some((v, None)) => self.wrong(w, "limit", v, "a time in h, m and s, such as \"30m\" or \"1h30m\""),
            None => self.fault(w, "limit is not given: The time the step gets, such as limit = \"30m\""),
        }
        Duration::ZERO
    }

    fn after(&mut self, w: &Words) -> Vec<String> {
        let mut after = Vec::new();
        for lean in self.list(w, "after") {
            let parts: Vec<&str> = lean.split(':').collect();
            if parts.len() > 2 || !parts.iter().all(|part| label(part)) {
                self.fault(w, format!("after holds \"{lean}\": It names a step of this file, or another project's as PROJECT:STEP"));
            } else if !after.contains(&lean) {
                after.push(lean);
            }
        }
        after
    }

    fn hold(&mut self, w: &Words) -> Hold {
        match w.table.get("box").map(|v| (v, v.as_str())) {
            None => Hold::None,
            Some((_, Some("hold"))) => Hold::Hold,
            Some((_, Some("wait"))) => Hold::Wait,
            Some((v, _)) => {
                self.wrong(w, "box", v, "\"hold\", where PRISM holds the box for the step, or \"wait\", where the step's command takes the box itself");
                Hold::None
            }
        }
    }

    fn scratch(&mut self, w: &Words) -> Scratch {
        match w.table.get("scratch") {
            None | Some(Value::Boolean(false)) => Scratch::None,
            Some(Value::Boolean(true)) => Scratch::Tmp,
            Some(v) if v.as_str() == Some("all") => Scratch::All,
            Some(v) => {
                self.wrong(w, "scratch", v, "true, for a TMPDIR that goes with the step, or \"all\", where all it writes does");
                Scratch::None
            }
        }
    }

    fn kept(&mut self, w: &Words) -> Option<Kept> {
        let (bench, held) = (self.why(w, "bench"), self.why(w, "held"));
        if w.table.contains_key("bench") && w.table.contains_key("held") {
            self.fault(w, "bench and held are both given: A step has one reason to wait until it is named");
        }
        bench.map(Kept::Bench).or(held.map(Kept::Held))
    }

    /// Why a step waits until it is named, which the file has to say.
    fn why(&mut self, w: &Words, key: &str) -> Option<String> {
        let why = self.text(w, key)?;
        if why.trim().is_empty() {
            self.fault(w, format!("{key} is empty: It says why the step waits until it is named"));
        }
        Some(why)
    }

    fn needs(&mut self, w: &Words) -> Vec<Need> {
        let Some(v) = w.table.get("needs") else { return Vec::new() };
        let Some(table) = v.as_table() else {
            self.wrong(w, "needs", v, "a table, such as { programs = [\"cargo\"] }");
            return Vec::new();
        };
        let n = Words { table, at: format!("{} needs", w.at) };
        self.known(&n, &NEEDS, "a step's needs");
        let mut needs = Vec::new();
        for program in self.list(&n, "programs") {
            let program = if program.contains('/') { self.path(&program).to_string_lossy().into_owned() } else { program };
            needs.push(Need::Program(program));
        }
        needs.extend(self.list(&n, "paths").iter().map(|path| Need::Path(self.path(path))));
        needs.extend(self.list(&n, "devices").iter().map(|path| Need::Device(self.path(path))));
        needs.extend(self.list(&n, "hosts").into_iter().map(Need::Host));
        if self.flag(&n, "pipewire") {
            needs.push(Need::PipeWire);
        }
        needs.extend(self.guests(&n).into_iter().map(Need::Guest));
        needs
    }

    /// The guests and tickets a step needs: Each its file alone, or the
    /// words prism vm check takes for it with the file the last of them.
    fn guests(&mut self, n: &Words) -> Vec<Vec<String>> {
        let Some(v) = n.table.get("guests") else { return Vec::new() };
        let words = |item: &Value| match item {
            Value::String(file) => Some(vec![file.clone()]),
            Value::Array(words) => words.iter().map(|word| word.as_str().map(String::from)).collect(),
            _ => None,
        };
        let guests: Option<Vec<Vec<String>>> = v.as_array().and_then(|items| items.iter().map(words).collect());
        let Some(mut guests) = guests.filter(|guests| guests.iter().all(|words| words.last().is_some_and(|file| !file.trim().is_empty() && !file.starts_with('-')))) else {
            self.wrong(n, "guests", v, "a list, each a guest's file or a ticket, or the words prism vm check takes for one, such as [\"--only-kernel\", \"host\", \"tests/ticket.toml\"]");
            return Vec::new();
        };
        for file in guests.iter_mut().filter_map(|words| words.last_mut()) {
            *file = self.path(file).to_string_lossy().into_owned();
        }
        guests
    }
}
