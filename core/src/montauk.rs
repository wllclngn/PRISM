//! montauk's words as PRISM writes them: Each option PRISM gives montauk is
//! spelled here and nowhere else, and every montauk PRISM starts on the box
//! starts from a command line built here.

use std::ffi::{OsStr, OsString};
use std::path::Path;

use crate::child::{Captured, Spawn};
use crate::tools::MONTAUK;

/// The options a user's own words for montauk are checked against: What a
/// bench's query opens with and may not hold, and what a guest's recording
/// takes and may not.
pub const SELECT: &str = "--select";
pub const STATS: &str = "--stats";
pub const JSON: &str = "--json";
pub const INTERSECT: &str = "--intersect";
pub const SUBTRACT: &str = "--subtract";
pub const TRACE: &str = "--trace";
pub const TRACE_OUT: &str = "--trace-out";

/// What montauk prints once its trace has attached, whatever else it makes
/// then: Every process that starts from there on is followed.
pub const ATTACHED: &str = "eBPF trace attached";

/// What a guest's first process puts in the place of a word of the command
/// line it is given: The trees it traces, the folder its scrapes go to and
/// the port its capture leaves by.
pub const GUEST_PATTERN: &str = "{pattern}";
pub const GUEST_LOG: &str = "{log}";
pub const GUEST_CAPTURE: &str = "{capture}";

/// One montauk command line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Words(Vec<OsString>);

impl Words {
    fn of(montauk: &OsStr) -> Words {
        Words(vec![montauk.to_os_string()])
    }

    fn word(mut self, word: impl AsRef<OsStr>) -> Words {
        self.0.push(word.as_ref().to_os_string());
        self
    }

    fn pair(self, option: &str, value: impl AsRef<OsStr>) -> Words {
        self.word(option).word(value)
    }

    fn flag(self, option: &str, on: bool) -> Words {
        if on { self.word(option) } else { self }
    }

    /// montauk's snapshot of the box as it stands, once `json` is asked of
    /// it.
    pub fn snapshot(montauk: &OsStr) -> Words {
        Words::of(montauk)
    }

    /// The `n` processes montauk ranks most anomalous now.
    pub fn anomalies(montauk: &OsStr, n: usize) -> Words {
        Words::of(montauk).pair("--anomalies", n.to_string())
    }

    /// Every process alive on the box as montauk reads it now, which it
    /// answers as one JSON document.
    pub fn processes(montauk: &OsStr) -> Words {
        Words::of(montauk).word("--processes")
    }

    /// montauk's version, as its analyzer says it.
    pub fn version(montauk: &OsStr) -> Words {
        Words::of(montauk).word("--analyze").word("--version")
    }

    /// The analyzer over each of `over`, a capture, a recording's directory
    /// or a .prom file.
    pub fn analyze<P: AsRef<OsStr>>(montauk: &OsStr, over: impl IntoIterator<Item = P>) -> Words {
        over.into_iter().fold(Words::of(montauk).word("--analyze"), Words::word)
    }

    /// A recording of the process trees `pattern` names, its snapshots in
    /// `log`.
    pub fn trace(montauk: &OsStr, pattern: &str, log: impl AsRef<OsStr>) -> Words {
        Words::of(montauk).pair(TRACE, pattern).pair("--log", log)
    }

    /// A metrics recording, montauk with no face and no trace, its scrapes
    /// in `log`.
    pub fn scrapes(montauk: &OsStr, log: &Path) -> Words {
        Words::of(montauk).word("--headless").pair("--log", log)
    }

    /// The recording a guest's first process starts, as that process reads
    /// it, one key and its value a line: `attached` is what montauk prints
    /// once its trace has attached, each `word` a word of its command line,
    /// the program first, and each `streamed` a word it takes only where
    /// its capture has a port to leave by. It has no face, traces
    /// GUEST_PATTERN with the per-switch stream, in a ring of `ring`, and
    /// writes a snapshot to GUEST_LOG each `interval_ms`.
    pub fn guest(montauk: &str, ring: &str, interval_ms: u32) -> String {
        let always = Words::of(OsStr::new(montauk)).word("--headless").pair(TRACE, GUEST_PATTERN).sched_detail(true).ring(ring).pair("--log", GUEST_LOG).interval_ms(interval_ms);
        let streamed = Words(Vec::new()).events_to(Path::new(GUEST_CAPTURE), true);
        let lines = |key: &str, words: &Words| words.0.iter().map(|word| format!("{key}={}\n", word.to_string_lossy())).collect::<String>();
        format!("attached={ATTACHED}\n{}{}", lines("word", &always), lines("streamed", &streamed))
    }

    /// How often it writes a snapshot, in ms.
    pub fn interval_ms(self, ms: u32) -> Words {
        self.pair("--log-interval-ms", ms.to_string())
    }

    /// How often it samples the thermal and power collectors, in ms.
    pub fn thermal_ms(self, ms: u32) -> Words {
        self.pair("--thermal-interval-ms", ms.to_string())
    }

    /// The system-wide PMU.
    pub fn pmu(self, on: bool) -> Words {
        self.flag("--pmu-system", on)
    }

    /// The trace's event ring, as montauk reads a size.
    pub fn ring(self, bytes: &str) -> Words {
        self.pair("--trace-ring-bytes", bytes)
    }

    /// What each BPF program cost.
    pub fn bpf_stats(self) -> Words {
        self.word("--bpf-stats")
    }

    /// Where the events go: A file montauk writes as it ends, or, for a
    /// `stream`, a device they leave by as it writes them.
    pub fn events_to(self, at: &Path, stream: bool) -> Words {
        self.pair(if stream { "--stream-out" } else { TRACE_OUT }, at)
    }

    /// The per-switch scheduler-decision stream.
    pub fn sched_detail(self, on: bool) -> Words {
        self.flag("--sched-detail", on)
    }

    /// The event classes to capture.
    pub fn classes(self, classes: Option<&str>) -> Words {
        classes.into_iter().fold(self, |words, classes| words.pair("--trace-classes", classes))
    }

    /// The syscalls to record a record a call of.
    pub fn syscalls(self, calls: Option<&str>) -> Words {
        calls.into_iter().fold(self, |words, calls| words.pair("--trace-syscalls", calls))
    }

    /// The most bytes of a path to keep.
    pub fn path_bytes(self, bytes: Option<u32>) -> Words {
        bytes.into_iter().fold(self, |words, bytes| words.pair("--trace-path-bytes", bytes.to_string()))
    }

    /// Where inside each BPF program the cycles go, line by line.
    pub fn bpf_lines(self, on: bool) -> Words {
        self.flag("--bpf-lines", on)
    }

    /// The reports to write, every one where none is named.
    pub fn reports(self, names: &[&str]) -> Words {
        if names.is_empty() { self } else { self.pair("--report", names.join(",")) }
    }

    /// A report held to one process's events.
    pub fn pid(self, pid: u32) -> Words {
        self.pair("--pid", pid.to_string())
    }

    /// A report held to the threads whose name holds `name`.
    pub fn comm(self, name: &str) -> Words {
        self.pair("--comm", name)
    }

    /// Each name of a process or a file hashed.
    pub fn redact(self, on: bool) -> Words {
        self.flag("--redact", on)
    }

    /// Every report over a recording's directory, as one digest.
    pub fn digest(self) -> Words {
        self.word("--digest")
    }

    /// Its rows over what it analyzes, one a run and series, of the metrics
    /// whose name holds `metric` where one is given.
    pub fn rows(self, metric: Option<&str>) -> Words {
        metric.into_iter().fold(self.word("--rows"), |words, metric| words.pair("--metric", metric))
    }

    /// A query's own words, as a bench's file gives them.
    pub fn query<S: AsRef<OsStr>>(self, words: impl IntoIterator<Item = S>) -> Words {
        words.into_iter().fold(self, Words::word)
    }

    /// The events a query reads.
    pub fn select(self, what: &str) -> Words {
        self.pair(SELECT, what)
    }

    /// The selection less the events of `what` that answer it.
    pub fn subtract(self, what: &str) -> Words {
        self.pair(SUBTRACT, what)
    }

    /// The selection held to the events that one of `what` answers.
    pub fn intersect(self, what: &str) -> Words {
        self.pair(INTERSECT, what)
    }

    /// The fields two sets of events answer each other by.
    pub fn on(self, fields: &str) -> Words {
        self.pair("--on", fields)
    }

    /// What an answering event holds.
    pub fn on_where(self, holds: &str) -> Words {
        self.pair("--on-where", holds)
    }

    /// What a selected event holds.
    pub fn holding(self, holds: &str) -> Words {
        self.pair("--where", holds)
    }

    /// Each selected event paired with the next of `ends` that closes it.
    pub fn paired(self, ends: &str) -> Words {
        self.pair("--pair", ends)
    }

    /// The fields the selection is keyed by.
    pub fn by(self, fields: &str) -> Words {
        self.pair("--by", fields)
    }

    /// How many the selection holds.
    pub fn count(self) -> Words {
        self.word("--count")
    }

    /// The last of each key.
    pub fn last(self) -> Words {
        self.word("--last")
    }

    /// The statistics of the selection's values.
    pub fn stats(self, stats: &str) -> Words {
        self.pair(STATS, stats)
    }

    /// The answer as one JSON document.
    pub fn json(self) -> Words {
        self.word(JSON)
    }

    /// The command line, its program first.
    pub fn argv(&self) -> &[OsString] {
        &self.0
    }

    /// montauk's mode, its first word past its program, for a line that
    /// says what was asked of it.
    fn mode(&self) -> String {
        self.0.get(1).map(|word| word.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The process these words start.
    pub fn spawn(&self) -> Spawn {
        Spawn::new(&self.0)
    }

    /// What montauk printed for them, run with `env` beside PRISM's, refused
    /// unless it exited 0. A thread that finds PRISM exiting halts.
    pub fn answer(&self, env: &[(OsString, OsString)]) -> Result<Captured, String> {
        let mode = self.mode();
        let spawn = env.iter().fold(self.spawn(), |spawn, (key, value)| spawn.env(key, value));
        let out = spawn.answer().map_err(|e| format!("{MONTAUK} {mode} did not run: {e}"))?;
        if out.ended.code != Some(0) {
            let why = String::from_utf8_lossy(&out.stderr);
            let last = why.trim().lines().last().unwrap_or("").to_string();
            return Err(format!("{MONTAUK} {mode} {}: {last}", out.ended));
        }
        Ok(out)
    }
}
