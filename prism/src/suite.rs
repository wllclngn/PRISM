//! prism suite: A project's tests, run as the project says to run them, and
//! several projects' in one graph.

use std::ffi::OsString;
use std::fs::DirBuilder;
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use prism_core::boxlock::{self, BoxLock};
use prism_core::child::Laid;
use prism_core::guard::{self, Stage};
use prism_core::line::{self, Asks, Own};
use prism_core::log::{self, Level};
use prism_core::paths;
use prism_core::table;
use prism_core::tree::{self, Frozen};
use prism_core::user::{self, User};
use prism_records::{Layout, file_safe};
use prism_sched::SchedExt;
use prism_suite::file::{self, Hold, Kept, Need, Project, Scratch, Step};
use prism_suite::graph::{self, Picked, Suite};
use prism_suite::{needs, scratch};
use prism_suite::report::{self, Outcome, Run};
use prism_suite::run::{self, End, Given, Stand, Verdict};

use crate::{Ends, Stop};
use crate::beside::{self, Beside, Edge};
use crate::json::Json;
use crate::left::{self, Left, Stood};
use crate::trace::Tracer;
use crate::words::{self, Flag, Forms};

const USAGE_HEAD: &str = "usage: prism suite FORM [OPTIONS] [FOLDER...]

  A project's tests, run as the project says to run them. A project describes its suite in one
  file of its own tree, tests/suite.toml, and is handed over by its folder. A folder that holds
  no such file is the one projects sit in: Each project under it with a file is taken in and the
  rest are passed over. With no FOLDER it is the current one. The steps of every project handed
  over are one graph, sorted so that each runs after what it is after, one at a time and in the
  same order every time. A folder that holds a suite.toml itself is a suite apart, such as a
  project's research: Its steps start in that folder, and it runs only where it is handed over.

forms:
  check                       every fault of the files at once, then what this box lacks for each
                              step, and each step whose limit is shorter than its guest's own
                              bound; nothing runs
  list                        the steps a run would take in their order, each with its limit, how
                              it stands to the box and its command; nothing runs
  run                         the files checked, then each step in its turn as the invoking user,
                              in its project's folder, contained as prism arm contains a command:
                              Its limit ends it and all it started, and so does any way out of
                              PRISM's own. What it prints goes to a file of its own
  trace                       run, with montauk recording the files each step opens, renames and
                              removes, then what that shows that no file says: A step that reads
                              what another writes with no order between them, one that reads
                              another project's files and names nothing of that project, steps
                              that write one file in no order, and a step that leaves files
                              outside its project's tree its file does not declare. It changes no
                              file, and what one lacks stays the project's to write

options:";

const USAGE_TAIL: &str = "
the file:
  project = \"NAME\"            what its steps are reported under
  freeze = [\"FOLDER\"]         folders every step finds as they stood when the run was sent, as
                              prism arm --freeze has it: [\".\"] for the project's own
  env = { NAME = \"value\" }    what every step starts with
  writes = { \"PATH\" = \"STEP\" }
                              what the project writes under /tmp, /var/tmp or ~/.cache, each with
                              the step that makes it again, or false where none does. A PATH that
                              ends with * is every one that opens so
  [[step]]                    one step, and a suite holds one or more
    name = \"NAME\"             once in the file
    run = [\"PROGRAM\", ...]    the command, a list of words and never a shell line
    limit = \"30m\"             its time, in h, m and s
    after = [\"STEP\"]          the steps that have to pass first: One of this file by its name,
                              one of another project's as PROJECT:STEP
    needs = { ... }           what the box has to have: programs, paths, devices and hosts, each
                              a list; pipewire = true for the user's session; and guests, a list
                              of guest files and tickets, each read as prism vm check reads it,
                              a ticket with options of its own as those words with the file last:
                              [\"--only-kernel\", \"host\", \"tests/ticket.toml\"]
    warn = [CODES]            the exit codes that say it passed with something to look at
    skip = [CODES]            the exit codes that say it did not run
    box = \"hold\"              PRISM holds the box for it, and a prism it starts goes under that
                              hold; \"wait\" where its command takes the box itself, and what it
                              waits for the box is no part of its limit
    scratch = true            a fresh TMPDIR, which goes with the step; \"all\" where all it writes
                              does: It has a fresh HOME and TMPDIR, reads its caller's home and
                              writes nothing there, has nothing of its caller's session, and what
                              it writes in the project's folder is gone with it
    env = { NAME = \"value\" }  what this step starts with beside the file's own
    bench = \"WHY\"             it loads the box, so it runs only where it is named, once the user
                              has approved its command and its time
    held = \"WHY\"              it runs only where it is named
  A path is the project's own unless it opens with ~ or names {beside}, the folder the project
  sits in. The file holds no logic: A word it does not know is refused.

verdicts, a step's exit code its whole answer, and no line of what it prints read:
  PASS                        it exited 0
  WARN                        it exited with a code under warn: What it could not run, or a
                              failure its project knows, is a warning and no pass
  SKIP                        it did not run: Its own word by a code under skip, a lack of the
                              box's, or a step it is after that did not pass
  FAIL                        it ran and said no, with any other code: The project's to read
  ERROR                       it never got to answer, its limit past, ended by a signal or not
                              started: The box's or the file's to read
  HELD                        a bench or a held step that was not named
  A step that fails stops only what is after it. Every other step still runs.

exit status: 0 when every part held: check where no file has a fault and no step a lack, run
where a step ran and none failed, and trace where besides every step was seen whole and nothing
is unsaid. 1 where one did not: A lack, a FAIL, an ERROR or a word a file lacks. 2 for a usage
error, a file with a fault, and a run no step of which ran. 77 where what the run was to go after
did not pass.";

/// How many of its last lines a step that failed is shown by.
const TAIL: usize = 15;

#[derive(Default)]
struct Opts {
    form: String,
    folders: Vec<PathBuf>,
    only: Vec<String>,
    with: Vec<String>,
    passed: Vec<String>,
    line: Asks,
    json: bool,
    floor: Level,
}

/// The forms that run steps.
const RUNS: Forms = &["run", "trace"];

/// Every option, in the usage text's order, with the forms that take it:
/// None for one every form takes.
const FLAGS: &[Flag<Opts, Forms>] = &[
    Flag::valued(&["--only"], &[], |o, v| listed("--only", &v).map(|steps| o.only.extend(steps)), "      --only LIST             these steps alone, each with everything it is after: A step as
                              PROJECT:STEP, or by its name where one project has it, and a
                              project's name for all of its own (list, run, trace)"),
    Flag::valued(&["--with"], &[], |o, v| listed("--with", &v).map(|steps| o.with.extend(steps)), "      --with LIST             these bench or held steps too, each by its own name (list, run,
                              trace)"),
    Flag::valued(&["--passed"], &[], |o, v| listed("--passed", &v).map(|steps| o.passed.extend(steps)), "      --passed LIST           these passed in a run before this one: They do not run again, and
                              what is after them goes, which the report says (list, run, trace)"),
    Flag::valued(&["--after"], RUNS, |o, v| words::line(&mut o.line, "--after", v), "      --after LIST, --job NAME, --later
                              the run's place in the line for the box, as prism --help says.
                              Another run goes after one step of this one by the step's own
                              name, as in prism arm --after PROJECT:STEP CMD (run, trace)"),
    Flag::valued(&["--job"], RUNS, |o, v| words::line(&mut o.line, "--job", v), ""),
    Flag::alone(&["--later"], RUNS, |o| o.line.later = true, ""),
    Flag::alone(&["--json"], RUNS, |o| o.json = true, "      --json                  the log on stderr, and one document on stdout: Each step's verdict,
                              and under trace what no file says (run, trace)"),
    Flag::alone(&["-q", "--quiet"], &[], |o| o.floor = Level::Warn, "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], &[], |o| o.floor = Level::Debug, "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], &[], "  -h, --help                  this text"),
];

/// The steps a list names.
fn listed(flag: &str, given: &str) -> Result<Vec<String>, String> {
    let words: Vec<String> = given.split(',').map(str::trim).filter(|word| !word.is_empty()).map(String::from).collect();
    if words.is_empty() { Err(format!("{flag} names no step")) } else { Ok(words) }
}

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TAIL}", words::lines(FLAGS))
}

fn parse(args: &[OsString]) -> Result<Option<Opts>, String> {
    let mut o = Opts::default();
    let mut given = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        // A folder's name is whatever the file system holds, and only an
        // option has to be UTF-8.
        let Some(text) = arg.to_str() else {
            o.folders.push(PathBuf::from(arg));
            continue;
        };
        match words::read(FLAGS, text, &mut args, &mut o)? {
            Some(flag) if flag.helps() => return Ok(None),
            Some(flag) => given.push(flag),
            None if text.starts_with('-') => return Err(format!("unknown option {}", words::option(text).0)),
            None if o.form.is_empty() => o.form = text.to_string(),
            None => o.folders.push(PathBuf::from(text)),
        }
    }
    match o.form.as_str() {
        "" => return Err("no form given: check, list, run or trace".into()),
        "check" | "list" | "run" | "trace" => {}
        other => return Err(format!("unknown form {other}: check, list, run or trace")),
    }
    if let Some(refusal) = given.iter().find_map(|flag| flag.refused(&o.form)) {
        return Err(refusal);
    }
    if o.form == "check" && !(o.only.is_empty() && o.with.is_empty() && o.passed.is_empty()) {
        return Err("--only, --with and --passed go with list, run and trace: check reads every step".into());
    }
    if o.folders.is_empty() {
        o.folders.push(PathBuf::from("."));
    }
    Ok(Some(o))
}

/// prism suite. Whatever it starts is a child under the exit guard, which
/// the form's own exit runs.
pub fn run(args: &[OsString]) -> Ends {
    let o = words::asked("prism suite", &usage(), parse(args))?;
    let _guard = crate::open(o.json, Some(o.floor), Some(&o.line));
    crate::end(served(&o))
}

fn served(o: &Opts) -> Ends {
    crate::intro(&format!("suite {}", o.form), None);
    let me = crate::invoking()?;
    let found = file::projects(&o.folders).map_err(crate::setup_error)?;
    // Every fault of every file is named before anything is refused for
    // one, and a run with a fault starts nothing and writes nothing.
    let read: Vec<file::Read> = found.iter().map(|at| file::suite_at(at, &me.home)).collect();
    let (suite, joined) = graph::joined(&read);
    let own = found.iter().zip(&read).flat_map(|(at, r)| r.faults.iter().map(|fault| format!("{}: {fault}", at.file.display())));
    let faults: Vec<String> = own.chain(joined).collect();
    for fault in &faults {
        log::error(format!("FAULT: {fault}"));
    }
    if !faults.is_empty() {
        return Ok(2);
    }
    let layout = Layout::for_user(&me);
    if o.form == "check" {
        return Ok(check(&suite, &me));
    }
    let picked = suite.pick(&o.only, &o.with, &o.passed).map_err(crate::setup_error)?;
    if o.form == "list" {
        return Ok(list(&suite, &picked));
    }
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return Err(crate::setup_error(why));
    }
    if let Err(e) = log::start("prism-suite", &layout.tmp, o.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    let ends = steps(o, suite, picked, &me, &layout);
    log::finish();
    ends
}

fn check(suite: &Suite, me: &User) -> i32 {
    let mut lacking = 0;
    for at in 0..suite.len() {
        let step = suite.step(at);
        // A guest's own bound brings back what it holds, and a step's limit
        // ends the guest with nothing brought back.
        let bounds = step.needs.iter().filter_map(|need| match need {
            Need::Guest(words) => crate::vm::bound(words, me),
            _ => None,
        });
        if let Some(bound) = bounds.max().filter(|bound| *bound > step.limit) {
            log::warn(format!(
                "TIGHT: {}: its limit of {} ends its guest ahead of that guest's own bound of {}, and what the guest holds is not brought back",
                suite.name(at),
                file::timed(step.limit),
                file::timed(bound)
            ));
        }
        let unseen = |folder: &PathBuf| tree::seen(folder, me).err().map(|why| format!("freeze: {why}"));
        let mut lacks: Vec<String> = suite.project(at).freeze.iter().filter_map(unseen).collect();
        lacks.extend(needs::unmet(suite.project(at), step, me, &|guest| crate::vm::lacks(guest, me)));
        lacking += usize::from(!lacks.is_empty());
        for lack in lacks {
            log::error(format!("LACK: {}: {lack}", suite.name(at)));
        }
    }
    let steps = if suite.len() == 1 { "step" } else { "steps" };
    match lacking {
        0 => log::info(format!("{} {steps} can run on this box", suite.len())),
        1 => log::info(format!("1 of {} {steps} lacks something here, and a run skips it unless a step before it mends that", suite.len())),
        _ => log::info(format!("{lacking} of {} {steps} lack something here, and a run skips each of them unless a step before it mends that", suite.len())),
    }
    i32::from(lacking > 0)
}

/// How a run takes a step: Its own reason to wait, where it was not named.
fn taken(suite: &Suite, picked: &Picked, at: usize) -> &'static str {
    match suite.step(at).kept.as_ref().filter(|_| !picked.released.contains(&at)) {
        Some(kept) => kept.word(),
        None => "yes",
    }
}

fn list(suite: &Suite, picked: &Picked) -> i32 {
    let rows: Vec<[String; 4]> = picked
        .steps
        .iter()
        .map(|&at| {
            let step = suite.step(at);
            let hold = match step.hold {
                Hold::None => "--",
                Hold::Hold => "hold",
                Hold::Wait => "wait",
            };
            [suite.name(at), taken(suite, picked, at).into(), file::timed(step.limit), hold.into()]
        })
        .collect();
    let mut out = table::report(&["STEP", "RUNS", "LIMIT", "BOX"], &rows);
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            out.extend([String::new(), title.into()]);
            out.extend(lines);
        }
    };
    section("COMMANDS", picked.steps.iter().map(|&at| format!("{}: {}", suite.name(at), run::typed(suite.project(at), suite.step(at)))).collect());
    let lean = |at: &usize| suite.name(*at) + if picked.passed.contains(at) { ", said to have passed" } else { "" };
    let leans = |at: usize| suite.after(at).iter().map(lean).chain(suite.outside(at).iter().map(|lean| format!("{lean}, which no project here holds"))).collect::<Vec<_>>();
    section("AFTER", picked.steps.iter().filter(|at| !leans(**at).is_empty()).map(|&at| format!("{}: {}", suite.name(at), leans(at).join(", "))).collect());
    let kept = |at: usize| suite.step(at).kept.as_ref().map(|kept: &Kept| format!("{}: {}, {}", suite.name(at), kept.word(), kept.why()));
    section("RUNS ONLY WHERE NAMED", picked.steps.iter().filter_map(|&at| kept(at)).collect());
    let mut writes = Vec::new();
    for project in picked.steps.iter().map(|&at| suite.project(at)) {
        for written in &project.writes {
            let again = written.by.as_ref().map_or("which no step makes again".into(), |step| format!("made again by {step}"));
            let line = format!("{}: {}, {again}", project.name, written.path.display());
            if !writes.contains(&line) {
                writes.push(line);
            }
        }
    }
    section("WRITES", writes);
    crate::print_out(&out.join("\n"));
    0
}

/// What a step finds laid over the box's files, asked as it starts.
pub type View = Box<dyn Fn(&Step) -> Result<Vec<Laid>, String> + Send + Sync>;

/// What the steps of each project find laid, by the project's name.
pub type Views = Vec<(String, View)>;

/// A run of steps as a command asks for it.
pub struct Asked {
    pub suite: Suite,
    pub picked: Picked,
    pub views: Views,
    /// The report over what ran, and the name it is kept under.
    pub text: Box<dyn Fn(&Run) -> String + Send + Sync>,
    pub kept: &'static str,
    /// The project whose steps may fail with nothing wrong: None for a run
    /// that looks for no failure.
    pub wanted: Option<&'static str>,
}

/// A run's outcomes as they come, which the exit guard reports over where
/// the run is stopped.
pub struct Course {
    pub asked: Asked,
    outcomes: Mutex<Vec<Outcome>>,
    began: Instant,
    /// How long it has waited for the box, and since when it does now.
    waits: Mutex<(Duration, Option<Instant>)>,
    /// The box as the first step to run began, one edge of what else ran
    /// beside the steps.
    edge: Mutex<Option<Edge>>,
    /// What was alive as the first step to run began, which what the steps
    /// left behind is read against.
    stood: Mutex<Option<Stood>>,
    /// Where the report goes, and whose it is.
    pub to: PathBuf,
    me: User,
}

/// A run that came to its end: What else took the CPUs beside its steps and
/// what they left behind, which its report holds, and what watched them where
/// the run was asked to.
pub struct Over {
    pub course: Arc<Course>,
    pub beside: Option<Beside>,
    pub left: Option<Left>,
    tracer: Option<Tracer>,
}

impl Course {
    pub fn outcomes(&self) -> MutexGuard<'_, Vec<Outcome>> {
        self.outcomes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn waits(&self) -> MutexGuard<'_, (Duration, Option<Instant>)> {
        self.waits.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn edge(&self) -> MutexGuard<'_, Option<Edge>> {
        self.edge.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn stood(&self) -> MutexGuard<'_, Option<Stood>> {
        self.stood.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// What `take` gives, the time it takes counted as a wait for the box.
    fn waiting<T>(&self, take: impl FnOnce() -> T) -> T {
        let since = Instant::now();
        self.waits().1 = Some(since);
        let taken = take();
        let mut waits = self.waits();
        *waits = (waits.0 + since.elapsed(), None);
        taken
    }

    /// Write the report over what ran, and print it: What else took the
    /// CPUs beside the steps and what the steps left behind, which it
    /// holds, are the answer.
    fn report(&self) -> (Option<Beside>, Option<Left>) {
        let outcomes = self.outcomes();
        let beside = self.edge().as_ref().and_then(|edge| edge.until_now("suite"));
        let left = self.stood().as_ref().and_then(|stood| stood.until_now(&paths::box_lock(&self.me.home)));
        let mut facts: Vec<(&str, String)> = beside.iter().map(|beside| ("OTHER WORK", beside.said())).collect();
        facts.extend(left.iter().flat_map(Left::facts).map(|(name, said, _)| (name, said)));
        let waited = {
            let waits = self.waits();
            waits.0 + waits.1.map_or(Duration::ZERO, |since| since.elapsed())
        };
        let text = (self.asked.text)(&Run {
            version: crate::VERSION,
            made: &log::dated(),
            suite: &self.asked.suite,
            picked: &self.asked.picked,
            outcomes: &outcomes,
            took: self.began.elapsed().saturating_sub(waited),
            waited,
            facts: &facts,
        });
        log::report(&text);
        let written = user::new_file(&self.to, Some(&self.me)).and_then(|mut file| file.write_all(text.as_bytes()));
        match written {
            Ok(()) => log::info(format!("REPORT: {}", self.to.display())),
            Err(e) => log::warn(format!("{}: {e}", self.to.display())),
        }
        (beside, left)
    }
}

/// A run's folder, which goes with the run where no step left a file in it.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// A folder of this run's own for what its steps print, under a name no
/// other run has taken.
fn own_folder(layout: &Layout, me: &User) -> io::Result<PathBuf> {
    let parent = layout.tmp.join("suite");
    user::make_dirs(&parent, Some(me))?;
    let stamp = log::stamp();
    let mut n = 1;
    loop {
        let dir = parent.join(if n == 1 { stamp.clone() } else { format!("{stamp}-{n}") });
        match DirBuilder::new().mode(0o755).create(&dir) {
            Ok(()) => return user::give(&dir, Some(me)).map(|()| dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// The run's place in the line, for as long as it runs, so another run can go
/// after a step of it: None where none of its steps asks for the box, or
/// where the process that started the run holds it.
fn placed(course: &Course, path: &Path, me: &User) -> io::Result<Option<Own>> {
    let Asked { suite, picked, .. } = &course.asked;
    let runs = |at: &&usize| suite.step(**at).kept.is_none() || picked.released.contains(at);
    let steps: Vec<&usize> = picked.steps.iter().filter(runs).collect();
    if !steps.iter().any(|at| suite.step(**at).hold == Hold::Hold) || boxlock::under(path).is_some() {
        return Ok(None);
    }
    Own::join(path, Some(me), &line::asked(), steps.into_iter().map(|at| suite.name(*at)).collect()).map(Some)
}

/// The box as a step asks for it: The hold it runs under, or why it cannot
/// run. A hold a step before it left is kept for the next of its project
/// that asks for one, and `over` a step between them that needs none, so no
/// other run comes between the two.
fn boxed(hold: Hold, project: &str, over: bool, place: Option<&Own>, kept: &mut Option<(String, Option<BoxLock>)>, me: &User) -> Result<(), String> {
    let keeps = hold == Hold::Hold || (hold == Hold::None && over);
    if !keeps || kept.as_ref().is_some_and(|(whose, _)| whose != project) {
        *kept = None;
    }
    if hold == Hold::None || kept.is_some() {
        return Ok(());
    }
    if let Some(r) = crate::live_load() {
        let loaded = format!("{} from PRISM's load (pid {})", r.ops, r.pid);
        if hold == Hold::Wait {
            return Err(format!("{loaded} holds the box until an unload, and the step takes the box itself"));
        }
        log::info(format!("{loaded} holds the box: the step goes under it"));
        *kept = Some((project.to_string(), None));
        return Ok(());
    }
    let path = paths::box_lock(&me.home);
    if hold == Hold::Wait {
        // The step joins the line itself, and once.
        return match boxlock::under(&path) {
            Some(by) => Err(format!("{} (pid {}) started this run and holds the box, and the step takes the box itself", by.name, by.pid)),
            None => Ok(()),
        };
    }
    let taken = match place {
        Some(place) => {
            place.again();
            BoxLock::take_from(place, &path, Some(me))
        }
        None => BoxLock::take(&path, Some(me)),
    };
    match taken.map_err(|e| format!("the box lock {}: {e}", path.display()))? {
        boxlock::Hold::Never(name) => Err(format!("{name} did not pass, and this run goes after it")),
        taken => {
            *kept = Some((project.to_string(), taken.own()));
            Ok(())
        }
    }
}

/// A suite's run, and what comes of it: Each project that freezes folders
/// runs on them as they stand now.
fn steps(o: &Opts, suite: Suite, picked: Picked, me: &User, layout: &Layout) -> Ends {
    let runs = |project: &&Project| picked.steps.iter().any(|&at| suite.project(at).name == project.name);
    let freezes: Vec<&Project> = suite.projects.iter().filter(runs).filter(|project| !project.freeze.is_empty()).collect();
    let folders: Vec<PathBuf> = freezes.iter().flat_map(|project| project.freeze.iter().cloned()).collect();
    let mut taken = crate::frozen(&folders, me).map_err(|e| crate::setup_error(format!("freeze: {e}")))?.into_iter();
    let view = |project: &&Project| {
        let (own, me): (Vec<Frozen>, User) = (taken.by_ref().take(project.freeze.len()).collect(), me.clone());
        (project.name.clone(), Box::new(move |_: &Step| crate::laid(&own, &me).map_err(|e| format!("freeze: {e}"))) as View)
    };
    let views = freezes.iter().map(view).collect();
    let asked = Asked { suite, picked, views, text: Box::new(report::run_text), kept: "prism-suite", wanted: None };
    let Over { course, beside, left, tracer } = over(asked, o.form == "trace", me, layout)?;
    let (outcomes, suite) = (course.outcomes(), &course.asked.suite);
    let told = match tracer.as_ref().map(|tracer| tracer.told(suite)).transpose() {
        Ok(told) => told,
        Err(e) => {
            log::error(format!("what the steps did with files could not be read: {e}"));
            Some((Json::Null, false))
        }
    };
    let said = told.as_ref().is_none_or(|(_, said)| *said);
    if o.json {
        crate::print_json(document(&course, &outcomes, beside.as_ref(), left.as_ref(), told.map(|(doc, _)| doc)));
    }
    Ok(match (report::held(&outcomes), outcomes.iter().any(|o| o.verdict.failed())) {
        (true, _) => i32::from(!said),
        (false, true) => 1,
        (false, false) => {
            log::error("no step ran: Each was skipped or held");
            2
        }
    })
}

/// Every step picked run in its turn, each judged as it ends, and the report
/// over them: With montauk watching what each does with files where the run is
/// `traced`.
pub fn over(asked: Asked, traced: bool, me: &User, layout: &Layout) -> Result<Over, Stop> {
    let folder = own_folder(layout, me).map(Folder).map_err(|e| crate::setup_error(format!("no folder for what the steps print: {e}")))?;
    let folder = &folder.0;
    log::debug(format!("the steps print under {}", folder.display()));
    let tracer = traced.then(|| Tracer::new(folder, me)).transpose().map_err(crate::setup_error)?;
    let stamp = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let course = Arc::new(Course {
        to: layout.cache.join(format!("{}-{stamp}.log", asked.kept)),
        asked,
        outcomes: Mutex::new(Vec::new()),
        began: Instant::now(),
        waits: Mutex::new((Duration::ZERO, None)),
        edge: Mutex::new(None),
        stood: Mutex::new(None),
        me: me.clone(),
    });
    let Asked { suite, picked, wanted, .. } = &course.asked;
    // A run that is stopped still says what ran, and leaves no folder
    // that holds nothing.
    let (stopped, left) = (Arc::clone(&course), folder.clone());
    let reports = move || {
        stopped.report();
        let _ = std::fs::remove_dir(&left);
    };
    let owed = guard::register(Stage::Final, "report", reports).map_err(crate::setup_error)?;
    let sx = SchedExt::system();
    let mut kept = None;
    let path = paths::box_lock(&me.home);
    let place = match placed(&course, &path, me) {
        Ok(place) => place,
        Err(e) => {
            drop(guard::take(owed));
            return Err(crate::setup_error(e));
        }
    };
    // A run that goes after others starts no step ahead of them, one that
    // needs no box included.
    if let Some(place) = place.as_ref().filter(|_| !line::asked().after.is_empty()) {
        place.again();
        match course.waiting(|| BoxLock::take_from(place, &path, Some(me))) {
            Ok(boxlock::Hold::Never(name)) => {
                drop(guard::take(owed));
                return Err(crate::never(&name));
            }
            Ok(taken) => kept = picked.steps.first().map(|at| (suite.project(*at).name.clone(), taken.own())),
            Err(e) => {
                drop(guard::take(owed));
                return Err(crate::setup_error(format!("the box lock {}: {e}", path.display())));
            }
        }
    }
    for (nth, &at) in picked.steps.iter().enumerate() {
        let name = suite.name(at);
        let out = unrun(&course, at, me).unwrap_or_else(|| {
            let step = suite.step(at);
            log::section(&name, "run");
            if let Err(why) = course.waiting(|| boxed(step.hold, &suite.project(at).name, suite.keeps_over(picked, nth), place.as_ref(), &mut kept, me)) {
                return Outcome::unrun(at, Verdict::Error, why);
            }
            // Read with the lock let go: A thread that asks montauk while
            // PRISM exits halts, and the report the exit owes takes it.
            if course.stood().is_none() {
                let writes = picked.steps.iter().flat_map(|at| suite.project(*at).writes.clone()).collect();
                let stood = Stood::now(writes, me);
                *course.stood() = Some(stood);
            }
            course.edge().get_or_insert_with(Edge::now);
            let before = sx.arm();
            let stand = match step.hold {
                Hold::Wait => Some(Stand::Leaves(&path)),
                _ => kept.as_ref().and_then(|(_, lock)| lock.as_ref()).map(Stand::Holds),
            };
            let out = ran(&course, at, me, layout, folder, stand, tracer.as_ref());
            let now = sx.arm();
            if now != before {
                log::warn(format!("the box went from {before} to {now} while {name} ran"));
            }
            out
        });
        say(&name, &out, *wanted == Some(suite.project(at).name.as_str()));
        if let Some(place) = &place {
            place.ended(&name, out.verdict.passed());
        }
        course.outcomes().push(out);
    }
    drop(kept);
    // Where the guard has the report already, PRISM is on its way out and
    // the guard writes it.
    match guard::take(owed) {
        Some(undo) => drop(undo),
        None => guard::halt(),
    }
    let (beside, left) = course.report();
    Ok(Over { course, beside, left, tracer })
}

/// Why the step at `at` does not run, where it does not: Its file keeps it
/// until it is named, a step it is after did not pass, or the box lacks
/// something it needs.
fn unrun(course: &Course, at: usize, me: &User) -> Option<Outcome> {
    let Asked { suite, picked, .. } = &course.asked;
    let step = suite.step(at);
    if let Some(kept) = step.kept.as_ref().filter(|_| !picked.released.contains(&at)) {
        let why = match kept {
            Kept::Bench(why) => format!("a bench, {why}"),
            Kept::Held(why) => why.clone(),
        };
        return Some(Outcome::unrun(at, Verdict::Held, why));
    }
    if let Some(out) = report::stopped(suite, at, &course.outcomes()) {
        return Some(out);
    }
    let lacks = needs::unmet(suite.project(at), step, me, &|guest| crate::vm::lacks(guest, me));
    (!lacks.is_empty()).then(|| Outcome::unrun(at, Verdict::Skip, lacks.join("; ")))
}

/// Run the step at `at`, what it prints in a file of its own under
/// `folder` and what it does with files kept by `tracer` where one watches,
/// and judge its end.
fn ran(course: &Course, at: usize, me: &User, layout: &Layout, folder: &Path, stand: Option<Stand>, tracer: Option<&Tracer>) -> Outcome {
    let Asked { suite, views, .. } = &course.asked;
    let (project, step) = (suite.project(at), suite.step(at));
    let printed = folder.join(format!("{}.log", file_safe(&suite.name(at).replace([':', ' '], "-"))));
    log::info(format!("limit {}, printed to {}", file::timed(step.limit), printed.display()));
    let (folder, cleanup) = match (step.scratch != Scratch::None).then(|| crate::scratch_dir(me, layout)).transpose() {
        Ok(made) => made.unzip(),
        Err(e) => return Outcome::unrun(at, Verdict::Error, e),
    };
    let found = views.iter().find(|(whose, _)| *whose == project.name).map_or_else(|| Ok(Vec::new()), |(_, laid)| laid(step));
    let ended = found.and_then(|laid| scratch::own(step.scratch, folder.as_deref(), &project.root, laid, me)).map(|own| {
        let given = Given { own: &own.env, laid: &own.laid, stand, through: None };
        let run = |through: Option<&Path>| run::run_step(project, step, me, &printed, &Given { through, ..given });
        match tracer {
            Some(tracer) => tracer.over(at, &project.root, &own.goes, run),
            None => run(None),
        }
    });
    // The step and what it left are gone, and its folder goes now.
    if let Some(cleanup) = cleanup {
        guard::undo_now(cleanup);
    }
    let ran = match ended {
        Ok(ran) => ran,
        Err(e) => return Outcome::unrun(at, Verdict::Error, e),
    };
    course.waits().0 += ran.waited;
    let (verdict, note) = run::verdict(step, &ran);
    let ended = match ran.end {
        End::Exited(ended) | End::TimedOut(ended) => Some(ended),
        End::Unanswered(_) => None,
    };
    Outcome { step: at, verdict, note, took: Some(ran.took), ended, cause: None, log: Some(printed).filter(|log| log.exists()) }
}

/// A step's one line, by its verdict, with its last lines ahead of it where
/// it failed: No error where its failure is `wanted`.
fn say(name: &str, out: &Outcome, wanted: bool) {
    if out.verdict.failed()
        && let Some(log) = &out.log
    {
        let tail = prism_core::child::tail(log, TAIL);
        if !tail.is_empty() {
            log::raw(&tail);
        }
    }
    let took = out.took.map(|took| format!(" in {} s", report::seconds(took))).unwrap_or_default();
    let note = if out.note.is_empty() { String::new() } else { format!(", {}", out.note) };
    let level = match out.verdict {
        Verdict::Pass | Verdict::Held => Level::Info,
        Verdict::Fail | Verdict::Error if wanted => Level::Info,
        Verdict::Warn | Verdict::Skip => Level::Warn,
        Verdict::Fail | Verdict::Error => Level::Error,
    };
    log::emit(level, format!("{}: {name}{took}{note}", out.verdict));
}

/// A step as a document holds it.
pub fn step_json(suite: &Suite, o: &Outcome) -> Json {
    Json::obj([
        ("project", Json::str(&suite.project(o.step).name)),
        ("step", Json::str(&suite.step(o.step).name)),
        ("verdict", Json::str(o.verdict.to_string())),
        ("note", Json::str(&o.note)),
        ("seconds", o.took.map_or(Json::Null, |took| Json::Num(took.as_secs_f64()))),
        ("exit", o.ended.as_ref().map_or(Json::Null, crate::ended_json)),
        ("cause", Json::opt_str(o.cause.map(|cause| suite.name(cause)))),
        ("log", Json::opt_str(o.log.as_ref().map(|log| log.to_string_lossy()))),
    ])
}

fn document(course: &Course, outcomes: &[Outcome], beside: Option<&Beside>, left: Option<&Left>, told: Option<Json>) -> Json {
    let Asked { suite, picked, .. } = &course.asked;
    let passed = |at: usize| suite.after(at).iter().filter(|lean| picked.passed.contains(lean)).map(|lean| suite.name(*lean));
    let untested = outcomes.iter().filter(|o| o.verdict.ran()).flat_map(|o| suite.outside(o.step).iter().cloned().chain(passed(o.step)));
    let mut doc = vec![
        ("steps", Json::Arr(outcomes.iter().map(|o| step_json(suite, o)).collect())),
        ("untested", Json::Arr(untested.map(Json::str).collect())),
        ("report", Json::str(course.to.to_string_lossy())),
        ("held", Json::Bool(report::held(outcomes))),
    ];
    doc.extend(beside::fields(beside));
    doc.extend(left::fields(left));
    doc.extend(told.map(|told| ("trace", told)));
    Json::obj(doc)
}
