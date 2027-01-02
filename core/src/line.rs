//! The line for the box. The lock says who has the box, and the line says who
//! has it next: Every run that asks for it keeps a place here from then until
//! it ends, a file of its own in a folder beside the lock's. A run goes after
//! what it names, a run that lets others ahead goes behind them, and the rest
//! go as they came.
//!
//! No process runs the line. Each run that waits reads the same places and
//! sorts them the same way, and the one that is next waits on the lock. One
//! that has the lock out of its turn, the order having changed as it waited,
//! lets it go again. So a program that takes the lock and knows no line still
//! never shares the box, and a run that dies holds nobody up.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::changes::Changes;
use crate::child;
use crate::graph;
use crate::guard::{self, Replay, Stage};
use crate::journal::{self, unword, word};
use crate::sys;
use crate::user::{self, User};

/// How long a wait goes before it looks again where the kernel would not say
/// when a run in the line ends.
const ASK: Duration = Duration::from_millis(500);
/// How often a run whose place is gone from the folder writes it again.
const AGAIN: u32 = 3;
/// How long after a run lets go of the box the line waits for how it ended.
/// Most say so in the same breath, and one that writes a report first holds
/// up nobody but whoever goes after it.
const WORD: Duration = Duration::from_secs(2);

/// What a run ends with that never started, what it was to go after not
/// having passed, and one whose command says by it that nothing ran.
pub const NEVER: i32 = 77;
/// What a run ends with whose command says by it that it passed and that a
/// part of it could not run: A pass to whoever goes after it.
pub const PARTLY: i32 = 78;

/// What a run asks of the line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asks {
    /// What it is called, after its project's name.
    pub job: Option<String>,
    /// What has to have passed before it starts.
    pub after: Vec<String>,
    /// It lets every run go ahead that does not say the same.
    pub later: bool,
}

static ASKS: OnceLock<Asks> = OnceLock::new();

/// What this run asks of the line, said once and ahead of its first turn.
pub fn ask(asks: Asks) {
    let _ = ASKS.set(asks);
}

/// What this run asks of the line.
pub fn asked() -> Asks {
    ASKS.get().cloned().unwrap_or_default()
}

impl Asks {
    /// Read `flag` where it is one of the line's, its value by `value`:
    /// Whether it is.
    pub fn option(&mut self, flag: &str, value: impl FnOnce() -> Result<String, String>) -> Result<bool, String> {
        match flag {
            "--later" => self.later = true,
            "--job" => {
                let name = value()?;
                if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) {
                    return Err(format!("--job {name}: a name of letters, digits, - _ and ."));
                }
                self.job = Some(name);
            }
            "--after" => {
                let given = value()?;
                let names: Vec<String> = given.split(',').map(str::trim).filter(|name| !name.is_empty()).map(String::from).collect();
                if names.is_empty() {
                    return Err("--after names no job".into());
                }
                self.after.extend(names);
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The first of the line's options that was given, for a command that
    /// takes no place in it.
    pub fn given(&self) -> Option<&'static str> {
        let all = [("--after", !self.after.is_empty()), ("--job", self.job.is_some()), ("--later", self.later)];
        all.into_iter().find_map(|(flag, given)| given.then_some(flag))
    }
}

/// Which run a place is: Its pid, when it started and which of its places.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Id {
    pub pid: u32,
    pub start: u64,
    pub nth: u32,
}

impl Id {
    fn name(self) -> String {
        format!("{}-{}-{}", self.pid, self.start, self.nth)
    }

    fn parsed(name: &str) -> Option<Id> {
        let mut parts = name.split('-');
        let id = Id { pid: parts.next()?.parse().ok()?, start: parts.next()?.parse().ok()?, nth: parts.next()?.parse().ok()? };
        parts.next().is_none().then_some(id)
    }
}

/// How a run stands to the box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// It waits for its turn.
    Waits,
    /// It has the box.
    Has,
    /// It let the box go and comes back for it, as a suite does from one
    /// project to the next.
    Between,
    /// It let the box go for good and is about to say how it ended.
    Leaves,
    /// It ended, and whether it passed. Its place stays for whoever is after
    /// it.
    Ended(bool),
}

/// One run's place, as its file has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub id: Id,
    /// The folder it was started in, by its name.
    pub project: String,
    pub job: Option<String>,
    /// The steps a suite will run, each as PROJECT:STEP.
    pub steps: Vec<String>,
    /// What it is after, each by the name it gave and the place it found.
    pub after: Vec<(String, Id)>,
    pub later: bool,
    /// When it asked for the box, and when it let it go where that was for
    /// good, in nanoseconds since the epoch.
    pub asked: u64,
    pub stands: Stands,
    /// Each step that has ended, and whether it passed.
    pub ended: BTreeMap<String, bool>,
}

impl Place {
    /// What another run calls it: PROJECT:JOB, where it was given a job's
    /// name.
    pub fn called(&self) -> Option<String> {
        self.job.as_ref().map(|job| format!("{}:{job}", self.project))
    }

    /// Its steps that `name` means: The one of that name, or every one of the
    /// project of that name.
    fn means<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a String> {
        self.steps.iter().filter(move |step| *step == name || step.split_once(':').is_some_and(|(project, _)| project == name))
    }

    fn answers(&self, name: &str) -> bool {
        self.project == name || self.called().is_some_and(|called| called == name) || self.means(name).next().is_some()
    }

    /// Whether what `name` means here passed: None until that is known.
    pub fn passed(&self, name: &str) -> Option<bool> {
        let run = match self.stands {
            Stands::Ended(passed) => Some(passed),
            _ => None,
        };
        let mut steps = self.means(name).peekable();
        if steps.peek().is_none() {
            return run;
        }
        // A step that has not ended as its run does never ran.
        let steps: Vec<Option<bool>> = steps.map(|step| self.ended.get(step).copied().or(run.map(|_| false))).collect();
        match (steps.contains(&Some(false)), steps.contains(&None)) {
            (true, _) => Some(false),
            (_, true) => None,
            _ => Some(true),
        }
    }

    /// The place as its file has it, a word a value and a line each.
    pub fn text(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut line = |key: &str, words: &[&[u8]]| {
            out.extend_from_slice(key.as_bytes());
            words.iter().for_each(|w| word(&mut out, w));
            out.push(b'\n');
        };
        line("project", &[self.project.as_bytes()]);
        line("asked", &[self.asked.to_string().as_bytes()]);
        if let Some(job) = &self.job {
            line("job", &[job.as_bytes()]);
        }
        self.steps.iter().for_each(|step| line("step", &[step.as_bytes()]));
        self.after.iter().for_each(|(name, at)| line("after", &[name.as_bytes(), at.name().as_bytes()]));
        if self.later {
            line("later", &[]);
        }
        self.ended.iter().for_each(|(step, passed)| line(if *passed { "passed" } else { "failed" }, &[step.as_bytes()]));
        let stands: &[u8] = match self.stands {
            Stands::Waits => b"waits",
            Stands::Has => b"has",
            Stands::Between => b"between",
            Stands::Leaves => b"leaves",
            Stands::Ended(true) => b"passed",
            Stands::Ended(false) => b"failed",
        };
        // Last, so a file cut short says how nothing stands and is no place.
        line("stands", &[stands]);
        out
    }

    /// The place `text` holds: None where it holds none whole.
    pub fn parsed(id: Id, text: &[u8]) -> Option<Place> {
        let mut place = Place {
            id,
            project: String::new(),
            job: None,
            steps: Vec::new(),
            after: Vec::new(),
            later: false,
            asked: 0,
            stands: Stands::Waits,
            ended: BTreeMap::new(),
        };
        let mut whole = false;
        for line in text.split(|b| *b == b'\n') {
            let mut words = line.split(|b| *b == b' ');
            let key = words.next()?;
            let words: Vec<String> = words.map(|w| unword(w).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())).collect::<Option<_>>()?;
            match (key, words.as_slice()) {
                (b"project", [name]) => place.project = name.clone(),
                (b"asked", [at]) => place.asked = at.parse().ok()?,
                (b"job", [name]) => place.job = Some(name.clone()),
                (b"step", [name]) => place.steps.push(name.clone()),
                (b"after", [name, at]) => place.after.push((name.clone(), Id::parsed(at)?)),
                (b"later", []) => place.later = true,
                (b"passed" | b"failed", [step]) => {
                    place.ended.insert(step.clone(), key == b"passed");
                }
                (b"stands", [stands]) => {
                    whole = true;
                    place.stands = match stands.as_str() {
                        "waits" => Stands::Waits,
                        "has" => Stands::Has,
                        "between" => Stands::Between,
                        "leaves" => Stands::Leaves,
                        "passed" => Stands::Ended(true),
                        "failed" => Stands::Ended(false),
                        _ => return None,
                    };
                }
                _ => {}
            }
        }
        whole.then_some(place)
    }

    /// Whether it still counts: Its run lives, or left word of how it ended.
    fn counts(&self) -> bool {
        matches!(self.stands, Stands::Ended(_)) || journal::runs(self.id.pid, self.id.start)
    }

    fn sorts_by(&self) -> (bool, u64, Id) {
        (self.later, self.asked, self.id)
    }
}

/// Whether a place can go, by what it is after.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Due {
    /// All of it passed.
    Now,
    /// Some of it has just let go of the box and is about to say how it
    /// ended.
    Soon,
    /// Some of it is still to run.
    NotYet,
    /// The one named did not pass, so this place never goes.
    Never(String),
}

/// Whether the place at `at` can go, at `now` in nanoseconds since the epoch.
pub fn due(line: &[Place], at: usize, now: u64) -> Due {
    let just_left = |place: &Place| place.stands == Stands::Leaves && now.saturating_sub(place.asked) < u64::try_from(WORD.as_nanos()).unwrap_or(u64::MAX);
    let mut due = Due::Now;
    for (name, id) in &line[at].after {
        let found = line.iter().find(|place| place.id == *id);
        match found.map(|place| (place.passed(name), just_left(place))) {
            // One that is gone was killed, and left no word.
            None | Some((Some(false), _)) => return Due::Never(name.clone()),
            Some((Some(true), _)) => {}
            Some((None, true)) if due == Due::Now => due = Due::Soon,
            Some((None, true)) => {}
            Some((None, false)) => due = Due::NotYet,
        }
    }
    due
}

/// The order `line` goes in: As its places asked, those that let others ahead
/// behind them, each after what it is after, and what others are after as
/// early as the first of them.
pub fn order(line: &[Place]) -> Vec<usize> {
    let at = |id: &Id| line.iter().position(|place| place.id == *id);
    let after: Vec<Vec<usize>> =
        line.iter().map(|place| place.after.iter().filter_map(|(name, id)| at(id).filter(|at| line[*at].passed(name).is_none())).collect()).collect();
    let mut by: Vec<usize> = (0..line.len()).collect();
    by.sort_by_key(|at| line[*at].sorts_by());
    let mut rank = vec![0; line.len()];
    by.iter().enumerate().for_each(|(i, at)| rank[*at] = i);
    // As many rounds as the longest chain has links settle it.
    for _ in 0..line.len() {
        for (waiter, leans) in after.iter().enumerate() {
            for lean in leans {
                rank[*lean] = rank[*lean].min(rank[waiter]);
            }
        }
    }
    by.sort_by_key(|at| rank[*at]);
    let mut spot = vec![0; line.len()];
    by.iter().enumerate().for_each(|(i, at)| spot[*at] = i);
    let leans: Vec<Vec<usize>> = by.iter().map(|at| after[*at].iter().map(|lean| spot[*lean]).collect()).collect();
    graph::sorted(&leans).0.into_iter().map(|i| by[i]).collect()
}

/// The place that has the box next at `now`: None while the one ahead of the
/// rest waits only on a run that is about to say how it ended.
pub fn next(line: &[Place], now: u64) -> Option<usize> {
    for at in order(line) {
        if line[at].stands != Stands::Waits {
            continue;
        }
        match due(line, at, now) {
            Due::Now => return Some(at),
            Due::Soon => return None,
            Due::NotYet | Due::Never(_) => {}
        }
    }
    None
}

/// Where the line for the lock at `lock` is kept.
fn folder(lock: &Path) -> PathBuf {
    lock.with_extension("line")
}

/// The folder's own lock, so that nothing is read half changed: To read
/// alone, or to change.
fn still(dir: &Path, changes: bool) -> io::Result<File> {
    let held = File::open(dir)?;
    if changes { held.lock()? } else { held.lock_shared()? }
    Ok(held)
}

/// Every place in `dir`, one of a run that was killed left out.
fn places(dir: &Path) -> Vec<Place> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let mut line: Vec<Place> = entries
        .filter_map(|entry| Place::parsed(Id::parsed(entry.file_name().to_str()?)?, &fs::read(entry.path()).ok()?))
        .filter(Place::counts)
        .collect();
    line.sort_by_key(Place::sorts_by);
    line
}

/// Every place in the line for the lock at `lock`.
pub fn places_of(lock: &Path) -> Vec<Place> {
    let dir = folder(lock);
    let _still = still(&dir, false);
    places(&dir)
}

/// Clear `dir` of what no one needs: The place of a run that was killed, and
/// the word of one that ended with nobody after it.
fn sweep(dir: &Path) {
    let line = places(dir);
    let named = |id: Id| line.iter().any(|place| place.after.iter().any(|(_, at)| *at == id));
    let needed = |id: Id| line.iter().any(|place| place.id == id && (!matches!(place.stands, Stands::Ended(_)) || named(id)));
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_str().and_then(Id::parsed).is_some_and(|id| !needed(id)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// What `asks` names, found in `line` for a run of `project`: A job of the
/// project's own by its name alone, ahead of a project of that name.
fn found(asks: &Asks, project: &str, line: &[Place]) -> Result<Vec<(String, Id)>, String> {
    let mut after = Vec::new();
    for name in &asks.after {
        let named = [format!("{project}:{name}"), name.clone()].into_iter().find(|name| line.iter().any(|place| place.answers(name)));
        let Some(named) = named else {
            return Err(format!("--after {name}: nothing in the line is called that, and prism queue lists what is"));
        };
        after.extend(line.iter().filter(|place| place.answers(&named)).map(|place| (named.clone(), place.id)));
    }
    Ok(after)
}

fn nanos() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().and_then(|since| u64::try_from(since.as_nanos()).ok()).unwrap_or(0)
}

/// This run's own place, which goes with the run.
#[derive(Clone)]
pub struct Own(Arc<Mutex<Kept>>);

struct Kept {
    dir: PathBuf,
    owner: Option<User>,
    place: Place,
    /// It comes back for the box each time it lets it go.
    again: bool,
}

impl Kept {
    fn file(&self) -> PathBuf {
        self.dir.join(self.place.id.name())
    }

    /// Write the place, with the folder's lock held.
    fn write(&self) -> io::Result<()> {
        fs::write(self.file(), self.place.text())?;
        user::give(&self.file(), self.owner.as_ref())
    }

    /// Change the place and tell the line.
    fn tell(&mut self, change: impl FnOnce(&mut Place)) {
        let told = still(&self.dir, true).and_then(|_still| {
            change(&mut self.place);
            self.write()
        });
        if let Err(e) = told {
            crate::log::warn(format!("the line for the box was not told: {}: {e}", self.dir.display()));
        }
    }

    /// Say how the run ended to whoever is after it, and leave the line.
    fn end(&mut self) {
        let Ok(_still) = still(&self.dir, true) else { return };
        self.place.stands = Stands::Ended(matches!(guard::code(), Some(0 | PARTLY)));
        let id = self.place.id;
        if places(&self.dir).iter().any(|place| place.after.iter().any(|(_, at)| *at == id)) {
            let _ = self.write();
        } else {
            let _ = fs::remove_file(self.file());
        }
        sweep(&self.dir);
    }
}

impl Own {
    /// Take a place in the line for the lock at `lock`, for a run that asks
    /// `asks` of it. `steps` are a suite's, which asks for the box by `again`
    /// as often as it needs it, the first time too. InvalidInput where nothing
    /// in the line is called what the run is to go after.
    pub fn join(lock: &Path, owner: Option<&User>, asks: &Asks, steps: Vec<String>) -> io::Result<Own> {
        static NTH: Mutex<u32> = Mutex::new(0);
        let dir = folder(lock);
        user::make_dirs(&dir, owner)?;
        let pid = std::process::id();
        let nth = {
            let mut nth = NTH.lock().unwrap_or_else(|e| e.into_inner());
            *nth += 1;
            *nth
        };
        let project = std::env::current_dir().ok().and_then(|dir| Some(dir.file_name()?.to_string_lossy().into_owned())).unwrap_or_default();
        let _still = still(&dir, true)?;
        sweep(&dir);
        let after = found(asks, &project, &places(&dir)).map_err(|why| io::Error::new(io::ErrorKind::InvalidInput, why))?;
        let place = Place {
            id: Id { pid, start: child::start_time(pid).unwrap_or(0), nth },
            project,
            job: asks.job.clone(),
            after,
            later: asks.later,
            asked: nanos(),
            // A suite's first steps may need no box, and nobody waits for it
            // on those.
            stands: if steps.is_empty() { Stands::Waits } else { Stands::Between },
            ended: BTreeMap::new(),
            steps,
        };
        let again = place.stands == Stands::Between;
        let kept = Kept { dir, owner: owner.cloned(), place, again };
        let gone = kept.file();
        let own = Own(Arc::new(Mutex::new(kept)));
        let ends = own.clone();
        guard::register_with(Stage::Final, "the run's place in the line", &[Replay::Remove { path: gone }], move || ends.kept().end())?;
        // A run with no place written has the box as the lock comes free, and
        // `turn` says so.
        let _ = own.kept().write();
        Ok(own)
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Ask for the box, behind whoever came meanwhile.
    pub fn again(&self) {
        self.kept().tell(|place| (place.stands, place.asked) = (Stands::Waits, nanos()));
    }

    /// Say that a step of a suite's ended, and whether it passed.
    pub fn ended(&self, step: &str, passed: bool) {
        self.kept().tell(|place| {
            place.ended.insert(step.to_string(), passed);
        });
    }

    /// Say that the run lets go of the box, ahead of letting go of it.
    pub(crate) fn lets_go(&self) {
        let mut kept = self.kept();
        let stands = if kept.again { Stands::Between } else { Stands::Leaves };
        kept.tell(|place| (place.stands, place.asked) = (stands, nanos()));
    }

    /// Whether this run is next as the line stands, said to the line where
    /// it is, with nothing changed between the two.
    fn has_it(&self) -> io::Result<bool> {
        let mut kept = self.kept();
        let _still = still(&kept.dir, true)?;
        let mut line = places(&kept.dir);
        if line.iter().all(|place| place.id != kept.place.id) {
            let _ = kept.write();
            line = places(&kept.dir);
        }
        let next = next(&line, nanos()).is_some_and(|at| line[at].id == kept.place.id);
        if next {
            kept.place.stands = Stands::Has;
            let _ = kept.write();
        }
        Ok(next)
    }

    /// Wait until this run is next and has the lock on `file`: What it goes
    /// after that did not pass, where it never is. `waits` is told once how
    /// many go ahead of it, where it has to wait at all.
    pub(crate) fn turn(&self, file: &File, waits: impl FnOnce(usize)) -> io::Result<Option<String>> {
        let (dir, id) = {
            let kept = self.kept();
            (kept.dir.clone(), kept.place.id)
        };
        let mut waits = Some(waits);
        let mut changes = Changes::within(&dir);
        let mut gone = 0;
        loop {
            // The guard has said how this run ended, and is ending it.
            if guard::exiting() {
                guard::halt();
            }
            changes.take();
            let line = match still(&dir, false) {
                Ok(_still) => places(&dir),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    user::make_dirs(&dir, self.kept().owner.as_ref())?;
                    changes = Changes::within(&dir);
                    Vec::new()
                }
                Err(e) => return Err(e),
            };
            let Some(at) = line.iter().position(|place| place.id == id) else {
                // The folder was cleared from outside, and the run stands
                // where it stood. Where its place does not stay, the lock
                // alone says when its turn is.
                gone += 1;
                if gone > AGAIN {
                    crate::log::warn(format!("no line can be kept in {}: the box is had as it comes free", dir.display()));
                    file.lock()?;
                    return Ok(None);
                }
                self.kept().tell(|_| {});
                continue;
            };
            let now = nanos();
            if let Due::Never(name) = due(&line, at, now) {
                return Ok(Some(name));
            }
            if next(&line, now) == Some(at) {
                match file.try_lock() {
                    Ok(()) => {}
                    Err(fs::TryLockError::WouldBlock) => {
                        if let Some(waits) = waits.take() {
                            waits(0);
                        }
                        file.lock()?;
                    }
                    Err(fs::TryLockError::Error(e)) => return Err(e),
                }
                if self.has_it()? {
                    return Ok(None);
                }
                file.unlock()?;
                continue;
            }
            if let Some(waits) = waits.take() {
                waits(order(&line).into_iter().take_while(|i| *i != at).filter(|i| line[*i].stands == Stands::Waits).count());
            }
            // The folder tells of every change a run makes, and a run that
            // is killed is told of by its own end.
            let others = line.iter().filter(|place| place.id != id && !matches!(place.stands, Stands::Ended(_)));
            // The time a run has to say how it ended passes with no word of
            // the kernel's.
            let soon = (0..line.len()).any(|at| line[at].stands == Stands::Waits && due(&line, at, now) == Due::Soon);
            let (ends, bound) = match others.map(|place| sys::process(place.id.pid)).collect::<io::Result<Vec<OwnedFd>>>() {
                Ok(ends) => (ends, if soon { ASK } else { Duration::MAX }),
                Err(_) => (Vec::new(), ASK),
            };
            let events: Vec<_> = changes.event().into_iter().chain(ends.iter().map(|end| end.as_fd())).collect();
            child::wait_any([], &events, changes.ask(bound));
        }
    }
}
