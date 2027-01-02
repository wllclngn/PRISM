//! What a run left behind. The processes that stand as it ends and did not
//! as it began, with no program over them but the box's first process or a
//! systemd: What is alive at either moment is montauk's to say, and which of
//! it a run left is the capture lane's rule. What the run added on disk: The
//! bytes each folder of PRISM's own gained from one moment to the other, and
//! each one the run's project says it writes. And what of it crashed, by the
//! journal. An arm says it as its command ends, a bench as its last cell does
//! and a suite as its last step does. PRISM ends and removes none of it: What
//! a command leaves in its own group its stop ends, and nothing outside that
//! group is the run's for certain.

use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::SystemTime;

use prism_capture::left::{Alive, Crash, LeftBehind, alive_now, crashes, left_behind};
use prism_core::log::{self, Level, listed};
use prism_core::user::User;
use prism_core::{boxlock, guard, paths, tools, tree};
use prism_suite::file::{self, Found, Written};

use crate::json::Json;
use crate::plan;

/// How many processes a line names before it counts the rest.
const NAMED: usize = 8;

/// A box as a run began, which what it left is read against.
pub struct Stood {
    /// What montauk read alive: None, said once, where it read none.
    alive: Option<Vec<Alive>>,
    /// Each path the run may add to, and the bytes it took.
    held: Vec<(PathBuf, u64)>,
    at: SystemTime,
    me: User,
}

/// What a run left behind.
pub struct Left {
    /// None where either of montauk's readings is missing.
    alive: Option<Vec<LeftBehind>>,
    /// The bytes each path gained.
    added: Vec<(PathBuf, i64)>,
    /// What the user may still take on /tmp, where it keeps a quota.
    quota: Option<u64>,
    /// None where the journal is not read.
    crashed: Option<Vec<Crash>>,
    me: User,
}

fn read() -> Option<Vec<Alive>> {
    static SAID: Once = Once::new();
    let alive = tools::montauk("It says what is alive").and_then(|montauk| alive_now(montauk.as_os_str()));
    alive.inspect_err(|e| SAID.call_once(|| log::warn(format!("what the run left behind is unread, which takes montauk 9.2.0 or later: {e}")))).ok()
}

/// What the project PRISM was started in says it writes: Nothing where the
/// folder is in none.
pub fn declared(me: &User) -> Vec<Written> {
    let folder = std::env::current_dir().unwrap_or_default();
    let root = folder.ancestors().find(|at| at.join(file::FILE).is_file());
    root.map(|root| file::suite_at(&Found::project(root.to_path_buf()), &me.home).project.writes).unwrap_or_default()
}

/// The bytes of what `path` stands for now, without the folders that go with
/// a run, another's among them.
fn taken(path: &Path) -> u64 {
    let passing = ["sent", "scratch"].map(|name| Path::new(paths::TMP).join(name));
    tree::takes(file::matched(path), &passing)
}

impl Stood {
    /// The box now, ahead of a run that writes PRISM's own folders and
    /// `writes`.
    pub fn now(writes: Vec<Written>, me: &User) -> Stood {
        let mut all = vec![paths::cache(&me.home), PathBuf::from(paths::TMP)];
        all.extend(writes.into_iter().map(|written| written.path));
        // One that lies in another is counted there.
        let under = |at: usize| (0..all.len()).any(|other| other != at && file::falls_under(&all[at], &all[other]) && (other < at || all[at] != all[other]));
        let held = (0..all.len()).filter(|at| !under(*at)).map(|at| (all[at].clone(), taken(&all[at]))).collect();
        Stood { alive: read(), held, at: SystemTime::now(), me: me.clone() }
    }

    /// What the run left behind from this reading to now, the runs that wait
    /// for the box at `lock` aside. A thread that asks a program while PRISM
    /// exits halts, and the report an exit owes is written on the thread the
    /// exit runs on, so nothing is read there.
    pub fn until_now(&self, lock: &Path) -> Option<Left> {
        if guard::exiting() {
            return None;
        }
        let own = std::process::id();
        let alive = self.alive.as_ref().and_then(|before| Some(left_behind(before, &read()?, own, &boxlock::waiters(lock))));
        let (added, quota) = self.disk();
        Some(Left { alive, added, quota, crashed: crashes(self.at, own).ok(), me: self.me.clone() })
    }

    /// What each path gained since this reading, and what is left of the
    /// quota on /tmp.
    fn disk(&self) -> (Vec<(PathBuf, i64)>, Option<u64>) {
        let added = self.held.iter().map(|(path, was)| (path.clone(), taken(path).cast_signed() - was.cast_signed())).collect();
        (added, self.me.quota_left(Path::new(paths::TMP)))
    }
}

/// One process a run left, as a line names it.
fn process(l: &LeftBehind) -> String {
    let does = match l.process.state.as_str() {
        "R" => "running".to_string(),
        "S" => "asleep".to_string(),
        "T" => "stopped".to_string(),
        state => format!("in state {state}"),
    };
    let under = l.under.as_deref().unwrap_or("nothing alive");
    let below = if l.below == 0 { String::new() } else { format!(", with {} under it", l.below) };
    format!("{} (pid {}), {does} under {under} for {}{below}", l.process.name, l.process.pid, plan::length(l.process.age_s))
}

/// The first of `all` and how many more there are.
fn some(all: &[String], between: &str) -> String {
    let mut each = all.iter().take(NAMED).cloned().collect::<Vec<_>>();
    if all.len() > NAMED {
        each.push(format!("{} more", all.len() - NAMED));
    }
    if each.is_empty() { "none".to_string() } else { each.join(between) }
}

/// `bytes` in the largest unit they fill.
fn amount(bytes: u64) -> String {
    const UNITS: [(u64, &str); 3] = [(1 << 30, "GiB"), (1 << 20, "MiB"), (1 << 10, "KiB")];
    let (unit, name) = UNITS.into_iter().find(|(unit, _)| bytes >= *unit).unwrap_or(UNITS[2]);
    format!("{:.1} {name}", bytes as f64 / unit as f64)
}

impl Left {
    /// The same of a run that has written more since, its own files among it.
    pub fn with_all_written(self, stood: &Stood) -> Left {
        let (added, quota) = stood.disk();
        Left { added, quota, ..self }
    }

    /// What a line says of it, each under its name, and whether it is one to
    /// look at.
    pub fn facts(&self) -> Vec<(&'static str, String, bool)> {
        let mut facts = Vec::new();
        if let Some(alive) = &self.alive {
            facts.push(("LEFT BEHIND", some(&alive.iter().map(process).collect::<Vec<_>>(), "; "), !alive.is_empty()));
        }
        let one = |(path, bytes): &(PathBuf, i64)| {
            let sign = if *bytes < 0 { '-' } else { '+' };
            format!("{sign}{} in {}", amount(bytes.unsigned_abs()), self.me.tilde(&path.to_string_lossy()))
        };
        let added: Vec<String> = self.added.iter().filter(|(_, bytes)| *bytes != 0).map(one).collect();
        let quota = self.quota.map(|left| format!("; {} of the quota on /tmp is left", amount(left))).unwrap_or_default();
        facts.push(("ON DISK", if added.is_empty() { "nothing added".into() } else { listed(&added) } + &quota, false));
        if let Some(crashed) = self.crashed.as_ref().filter(|crashed| !crashed.is_empty()) {
            let names: Vec<String> = crashed.iter().map(|crash| format!("{} (pid {}) by {}", crash.name, crash.pid, crash.signal)).collect();
            facts.push(("CRASHED", format!("{}: {}", names.len(), some(&names, ", ")), true));
        }
        facts
    }

    /// Say it as the run ends: A warning where there is something to look at.
    pub fn say(&self) {
        for (name, said, look) in self.facts() {
            log::emit(if look { Level::Warn } else { Level::Info }, format!("{name}: {said}"));
        }
    }
}

/// What a document holds of what a run left behind, null for what is unread.
pub fn fields(left: Option<&Left>) -> [(&'static str, Json); 4] {
    let one = |l: &LeftBehind| {
        Json::obj([
            ("pid", Json::Int(i64::from(l.process.pid))),
            ("name", Json::str(&l.process.name)),
            ("cmd", Json::str(&l.process.cmd)),
            ("state", Json::str(&l.process.state)),
            ("age_s", Json::Num(l.process.age_s)),
            ("under", Json::opt_str(l.under.clone())),
            ("below", Json::Int(l.below as i64)),
        ])
    };
    let added = |(path, n): &(PathBuf, i64)| Json::obj([("path", Json::str(path.to_string_lossy())), ("bytes", Json::Int(*n))]);
    let crash = |c: &Crash| Json::obj([("pid", c.pid.parse().map_or(Json::Null, Json::Int)), ("name", Json::str(&c.name)), ("signal", Json::str(&c.signal))]);
    [
        ("left", left.and_then(|left| left.alive.as_ref()).map_or(Json::Null, |alive| Json::Arr(alive.iter().map(one).collect()))),
        ("added", left.map_or(Json::Null, |left| Json::Arr(left.added.iter().map(added).collect()))),
        ("quota_left", Json::opt_int(left.and_then(|left| left.quota).map(u64::cast_signed))),
        ("crashed", left.and_then(|left| left.crashed.as_ref()).map_or(Json::Null, |crashed| Json::Arr(crashed.iter().map(crash).collect()))),
    ]
}
