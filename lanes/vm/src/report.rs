//! What a ticket's runs show, held to what it expects.
//!
//! It reads only what the runs' folders hold, so it is made again at any
//! time against the ticket as it stands: A corrected expectation judges
//! recorded runs again with nothing booted. The phases a run executed come
//! from the spec.toml beside it and not from the ticket, so a run narrowed
//! to some phases is judged on what it ran.
//!
//! A cell's verdict comes from its latest batch of reps, the newest run and
//! the lower-numbered reps just before it: MATCH only where every rep of
//! the batch matches, otherwise the newest rep that did not. Only runs
//! whose recorded identity still names the ticket's kernel and scheduler
//! count: A run of another revision under the same label is reported as
//! stale and not judged.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use prism_core::log;
use prism_core::user::User;
use serde_json::{Map, Value};

use crate::cells::{self, CellRun};
use crate::records::Records;
use crate::rig::{self, Rig};
use crate::{Kernel, LOAD_PHASES, Scheduler, Ticket, kernel, phase_counts, schedulers, sha256, slug, table};

pub const MATCH: &str = "MATCH";
pub const MISMATCH: &str = "MISMATCH";
pub const INCOMPLETE: &str = "INCOMPLETE";
pub const NOT_RUN: &str = "NOT RUN";
const VERDICTS: [&str; 4] = [MATCH, MISMATCH, INCOMPLETE, NOT_RUN];

/// Where an expected error may surface: The verifier's own log, libbpf on
/// veristat's stderr in either pass, or the scheduler's loader where it
/// attaches.
const ERROR_SOURCES: [&str; 4] = ["veristat-v.log", "veristat-v.err", "veristat.err", "sched.log"];
const NO_LOG: &str = "no verifier log: the program failed before the kernel verified it";
const PANIC: &str = "Kernel panic - not syncing";
/// How many of the kernel log's sched_ext lines a cell's section shows.
const SCHED_EXT_CAP: usize = 60;
/// The permutation p a pair is listed under, where a kernel's schedulers
/// are compared.
pub const UNDER_P: f64 = 0.05;
/// How many of those pairs the summary lists.
const SUMMARY_PAIRS: usize = 12;
/// The labels that name a thing of one boot: A guest's pids and tids name
/// other processes in the next, so a series one of them keys is left out
/// where a kernel's schedulers are compared.
pub const OF_ONE_BOOT: [&str; 2] = ["pid", "tid"];
/// What a lockdep report's WARNING: goes on with.
const LOCKDEP: [&str; 8] = ["possible circular", "possible recursive", "possible irq", "inconsistent lock", "suspicious RCU", "bad unlock", "held lock", "lock held"];
/// How many times a text holds one thing.
type Counted = fn(&str) -> usize;
/// What the kernel prints when something is wrong with it, each by how
/// many times a text holds it.
const SIGNATURES: [(&str, Counted); 8] = [
    ("WARNING", |text| text.matches("WARNING:").count()),
    ("BUG", |text| text.matches("BUG:").count()),
    ("Oops", oopses),
    ("lockdep", lockdeps),
    ("RCU stall", rcu_stalls),
    ("soft lockup", |text| text.matches("soft lockup").count()),
    ("hard LOCKUP", |text| text.matches("hard LOCKUP").count()),
    ("Kernel panic", |text| text.matches(PANIC).count()),
];
/// The identity's keys the tables show already: The rest is what the build
/// recorded.
const KERNEL_SHOWN: [&str; 11] = ["label", "kind", "url", "sha", "ref", "mirrors", "image", "modules", "note", "release", "config_extra"];
const SCHEDULER_SHOWN: [&str; 18] =
    ["label", "kind", "repo", "url", "mirrors", "ref", "commit", "worktree", "path", "package", "binary", "objects", "presets", "args", "ops", "note", "sha256", "inputs"];

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Oops as a word of its own.
fn oopses(text: &str) -> usize {
    let alone = |(at, found): &(usize, &str)| !text[..*at].chars().next_back().is_some_and(word) && !text[at + found.len()..].chars().next().is_some_and(word);
    text.match_indices("Oops").filter(alone).count()
}

fn lockdeps(text: &str) -> usize {
    text.match_indices("WARNING: ").filter(|(at, found)| LOCKDEP.iter().any(|kind| text[at + found.len()..].starts_with(kind))).count()
}

/// rcu_NAME detected stall, or self-detected.
fn rcu_stalls(text: &str) -> usize {
    let (mut count, mut from) = (0, 0);
    while let Some(at) = text[from..].find("rcu_").map(|at| from + at) {
        let rest = &text[at + 4..];
        let named: usize = rest.chars().take_while(|c| word(*c)).map(char::len_utf8).sum();
        let said = rest[named..].strip_prefix(' ').filter(|_| named > 0).map(|said| said.strip_prefix("self-").unwrap_or(said));
        match said.and_then(|said| said.strip_prefix("detected stall")) {
            Some(after) => {
                count += 1;
                from = text.len() - after.len();
            }
            None => from = at + 4,
        }
    }
    count
}

/// `text` with every run of 40 to 64 hex digits cut to its first twelve.
fn short(text: &str) -> String {
    let hex = |b: u8| b.is_ascii_digit() || (b'a'..=b'f').contains(&b);
    let bytes = text.as_bytes();
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    while at < bytes.len() {
        let run = bytes[at..].iter().take_while(|b| hex(**b)).count();
        if run >= 40 {
            let taken = run.min(64);
            out.push_str(&text[at..at + 12]);
            at += taken;
        } else if run > 0 {
            out.push_str(&text[at..at + run]);
            at += run;
        } else {
            let c = text[at..].chars().next().unwrap_or(' ');
            out.push(c);
            at += c.len_utf8();
        }
    }
    out
}

/// A value of a record as a report shows it: Text as it is, and anything
/// else as JSON writes it.
fn shown(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A field of a record that is one value and not a list or a table, where
/// it says something.
fn scalar(v: &Value) -> bool {
    matches!(v, Value::Number(_) | Value::Bool(_)) || v.as_str().is_some_and(|s| !s.is_empty())
}

fn text_of(held: &Map<String, Value>, key: &str) -> String {
    held.get(key).and_then(Value::as_str).unwrap_or_default().to_string()
}

/// `text` without its terminal escapes.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        let seq = &rest[at + 2..];
        let params = seq.bytes().take_while(|b| b.is_ascii_digit() || matches!(b, b';' | b'?')).count();
        match seq[params..].chars().next().filter(char::is_ascii_alphabetic) {
            Some(_) => {
                out.push_str(&rest[..at]);
                rest = &seq[params + 1..];
            }
            None => {
                out.push_str(&rest[..at + 2]);
                rest = seq;
            }
        }
    }
    out + rest
}

/// The rows of a CSV as veristat writes one, each field under its header's
/// name: A line with no comma is no row. A field in quotes is read as it is,
/// a quote doubled inside it one quote.
fn csv(text: &str) -> Vec<BTreeMap<String, String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let (mut row, mut field, mut quoted, mut fields) = (Vec::new(), String::new(), false, false);
    let mut chars = text.chars().peekable();
    let mut ended = |row: &mut Vec<String>, field: &mut String, fields: &mut bool| {
        let last = std::mem::take(field);
        if std::mem::take(fields) {
            row.push(last);
            rows.push(std::mem::take(row));
        }
    };
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                row.push(std::mem::take(&mut field));
                fields = true;
            }
            '\n' | '\r' if !quoted => ended(&mut row, &mut field, &mut fields),
            c => field.push(c),
        }
    }
    ended(&mut row, &mut field, &mut fields);
    let mut rows = rows.into_iter();
    let Some(header) = rows.next() else { return Vec::new() };
    rows.map(|row| header.iter().cloned().zip(row).collect()).collect()
}

/// The line veristat -v prints ahead of a program's verifier log: The
/// program and its verdict.
fn processing(line: &str) -> Option<(&str, &str)> {
    const DURATION: &str = ", DURATION US: ";
    let rest = line.strip_prefix("PROCESSING ")?;
    let at = rest.rfind(DURATION)?;
    let (_, prog) = rest[..at].rsplit_once('/')?;
    let tail = &rest[at + DURATION.len()..];
    let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
    let tail = tail[digits..].strip_prefix(", VERDICT: ").filter(|_| digits > 0)?;
    let named: usize = tail.chars().take_while(|c| word(*c)).map(char::len_utf8).sum();
    (named > 0 && tail[named..].starts_with(", VERIFIER LOG:")).then(|| (prog, &tail[..named]))
}

/// The count of a verifier's "processed N insns" line.
fn processed(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("processed ")?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && rest[digits..].starts_with(" insns")).then(|| &rest[..digits])
}

/// The first line of the verifier's own statistics.
fn stats(line: &str) -> bool {
    processed(line).is_some() || line.starts_with("verification time") || line.starts_with("stack depth")
}

/// What follows veristat's last block: Its table's header row, then Done.
fn table_end(line: &str) -> bool {
    let spaced = |text: &'_ str, word: &str| -> Option<usize> {
        let rest = text.strip_prefix(word)?;
        let trimmed = rest.trim_start();
        (trimmed.len() < rest.len()).then_some(text.len() - trimmed.len())
    };
    let header = spaced(line, "File")
        .and_then(|at| spaced(&line[at..], "Program").map(|more| at + more))
        .and_then(|at| line[at..].strip_prefix("Verdict"))
        .is_some_and(|rest| !rest.chars().next().is_some_and(word));
    let done = line.strip_prefix("Done. Processed ").is_some_and(|rest| {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with(" files")
    });
    header || done
}

/// For each failing program, the line that names why it failed and its
/// "processed N insns" line. The error is the line carrying the text the
/// ticket expects where it names one, else the last line ahead of the
/// verifier's statistics.
///
/// veristat -v prints each program's log buffer without zeroing it first,
/// so a program that failed before the kernel verified it shows what was
/// left in the heap, often an earlier program's whole log. A block counts
/// only where its processed count is the one the CSV pass, whose buffer is
/// zeroed, recorded for that program: `insns` is each program's.
fn error_lines(vlog: &str, failing: &[String], want: &str, insns: &BTreeMap<String, String>) -> Vec<(String, Vec<String>)> {
    let mut blocks: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut current = None;
    for line in vlog.lines() {
        if let Some((prog, verdict)) = processing(line) {
            current = (verdict != "success").then_some(prog);
            if let Some(prog) = current {
                blocks.insert(prog, Vec::new());
            }
        } else if table_end(line) {
            current = None;
        } else if let Some(block) = current.and_then(|prog| blocks.get_mut(prog)) {
            block.push(line.trim_end());
        }
    }
    let mut out = Vec::new();
    for prog in failing {
        let Some(lines) = blocks.get(prog.as_str()) else { continue };
        let counts: Vec<&str> = lines.iter().filter_map(|line| processed(line)).collect();
        let counted = insns.get(prog).map_or("", String::as_str);
        let hit = lines.iter().rev().find(|line| !want.is_empty() && line.contains(want));
        let picked = if counted == "0" {
            vec![NO_LOG.to_string()]
        } else if !counted.is_empty() && counted.bytes().all(|b| b.is_ascii_digit()) && !counts.contains(&counted) {
            let theirs = if counts.is_empty() { "nothing".to_string() } else { counts.join(", ") };
            vec![format!("verbose log not this program's: processed {theirs}, csv pass {counted} insns")]
        } else if counts.is_empty() && hit.is_none() {
            vec![NO_LOG.to_string()]
        } else {
            let end = lines.iter().position(|line| stats(line)).unwrap_or(lines.len());
            let why = hit.or_else(|| lines[..end].iter().rev().find(|line| !line.trim().is_empty()));
            why.into_iter().chain(lines.iter().find(|line| processed(line).is_some())).map(|line| line.to_string()).collect()
        };
        out.push((prog.clone(), picked));
    }
    out
}

/// A line of /dev/kmsg past its head, with the microseconds the head
/// stamps it at.
fn kmsg_stamp(line: &str) -> Option<(u64, &str)> {
    let digits = |text: &'_ str| -> Option<usize> {
        let n = text.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then_some(n)
    };
    let level = digits(line)?;
    let rest = line[level..].strip_prefix(',')?;
    let rest = rest[digits(rest)?..].strip_prefix(',')?;
    let stamp = digits(rest)?;
    let (_, said) = rest[stamp..].strip_prefix(',')?.split_once(';')?;
    Some((rest[..stamp].parse().ok()?, said))
}

/// The kernel log's lines that name sched_ext, each at the seconds it was
/// logged.
fn sched_ext_lines(kmsg: &str) -> Vec<String> {
    let said = |line: &str| match kmsg_stamp(line) {
        Some((micros, rest)) => format!("[{:12.6}] {rest}", micros as f64 / 1e6),
        None => line.to_string(),
    };
    kmsg.lines().filter(|line| line.contains("sched_ext") && !line.starts_with(' ')).map(said).collect()
}

/// One field of a ticket's expectation, held to what a run did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    pub field: &'static str,
    pub expected: String,
    pub got: String,
    /// None where the run never asked for the phase: Shown, not judged, so
    /// a narrowed run neither fails nor passes on work it did not do.
    pub ok: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Phase {
    pub phase: String,
    pub result: String,
    pub ms: String,
    pub detail: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub file: String,
    pub prog: String,
    /// The preset whose constants it verified under, empty for the bare pass.
    pub preset: String,
    pub verdict: String,
    pub insns: String,
    pub states: String,
    pub peak_states: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Veristat {
    /// success, failure, skip, or absent where no table came back.
    pub verdict: String,
    /// The programs that failed, one of a preset's pass as PROG under PRESET,
    /// and a preset no program was verified under.
    pub failing: Vec<String>,
    pub rc: String,
    pub verbose_rc: String,
    pub programs: Vec<Program>,
}

/// What montauk's analysis of the run's capture says.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Analysis {
    pub headline: String,
    /// Each report's name, class and verdict.
    pub reports: Vec<[String; 3]>,
    /// The events its capture dropped: Past none, each report is of what
    /// the capture kept.
    pub dropped: u64,
}

/// One run, judged.
#[derive(Clone, Debug)]
pub struct Eval {
    pub kernel: String,
    pub scheduler: String,
    pub rep: i64,
    pub dir: PathBuf,
    /// The folder's name.
    pub run: String,
    pub reason: String,
    pub seconds: f64,
    pub release: String,
    /// The kernel's commit, where it was built from one.
    pub commit: String,
    pub kernel_identity: Map<String, Value>,
    pub scheduler_identity: Map<String, Value>,
    /// What the guest said of its boot, each key that arrived.
    pub boot: BTreeMap<String, String>,
    pub modules: BTreeMap<String, String>,
    pub phases: Vec<Phase>,
    /// state, ops, ms, pid and the scheduler's exit.
    pub attach: [String; 5],
    /// state and ms.
    pub detach: [String; 2],
    /// After each load phase: The phase, then state, ops and alive.
    pub health: Vec<[String; 4]>,
    pub veristat: Veristat,
    pub error_lines: Vec<(String, Vec<String>)>,
    /// Each signature's count on the console and in the kernel's log: None
    /// where no log arrived, since a source never read is not a clean one.
    pub signatures: Vec<(&'static str, usize, Option<usize>)>,
    pub sched_ext: Vec<String>,
    pub montauk: Analysis,
    pub tails: Vec<String>,
    pub expected: Vec<(&'static str, String)>,
    pub checks: Vec<Check>,
    pub incomplete: Vec<String>,
    pub verdict: &'static str,
}

/// The phases a run executed, by the spec.toml beside it.
fn run_phases(dir: &Path, t: &Ticket) -> Vec<String> {
    let read = fs::read_to_string(dir.join("spec.toml")).map_err(|e| e.to_string()).and_then(|text| text.parse::<toml::Table>().map_err(|e| e.to_string()));
    let phases = read.and_then(|spec| {
        let listed = spec.get("run").and_then(|run| run.get("phases")).and_then(toml::Value::as_array).ok_or("it names no run.phases")?;
        listed.iter().map(|phase| phase.as_str().map(String::from).ok_or_else(|| "run.phases holds what is no name".to_string())).collect::<Result<Vec<_>, _>>()
    });
    phases.unwrap_or_else(|why| {
        log::warn(format!("{}: spec.toml is not read ({}); judging it against the ticket's phases {}", dir.display(), why.lines().next().unwrap_or_default(), t.run.phases.join(",")));
        t.run.phases.clone()
    })
}

/// How the guest's montauk ended where it did not end clean, and the
/// first error it logged.
fn guest_montauk(rec: &Records) -> (Vec<String>, String) {
    let mut notes = Vec::new();
    if rec.get("montauk.ready") == "timeout" {
        notes.push("guest montauk never reported its trace attached".to_string());
    }
    let exit = rec.get("montauk.exit");
    if !exit.is_empty() && exit != "0" {
        notes.push(format!("guest montauk exit {exit}"));
    }
    let said = |line: &str| {
        line.match_indices("[ERROR]").find_map(|(at, found)| {
            let rest = &line[at + found.len()..];
            (rest.trim_start().len() < rest.len()).then(|| rest.trim().to_string())
        })
    };
    (notes, plain(&rec.text("montauk.log")).lines().find_map(said).unwrap_or_default())
}

/// The run's analysis in a line and its reports' verdicts, from the
/// document montauk wrote: Each report's severity is montauk's own call.
fn montauk(run: &CellRun) -> Analysis {
    let rec = &run.records;
    let (notes, why) = guest_montauk(rec);
    let logged = (!why.is_empty()).then(|| format!("montauk.log: {why}"));
    let env = rig::read_json(&run.dir.join("analyze.json"));
    let error = text_of(&run.cell, "analyze_error");
    if env.is_empty() {
        let head = if !error.is_empty() {
            format!("analysis failed: {}", error.trim().lines().next_back().unwrap_or(&error))
        } else if rec.get("montauk.capture") == "none" {
            "no capture: the guest's kernel gave montauk no virtio port to write one to".to_string()
        } else if !rec.kv.contains_key("montauk.pid") && !rec.kv.contains_key("montauk.exit") {
            "no capture: montauk did not run (no load phase ran)".to_string()
        } else {
            "no capture".to_string()
        };
        let parts: Vec<String> = std::iter::once(head).chain(notes).chain(logged).collect();
        return Analysis { headline: parts.join("; "), ..Analysis::default() };
    }
    let trace = env.get("trace");
    let field = |of: Option<&Value>, key: &str| of.and_then(|held| held.get(key)).map(shown);
    let reports: Vec<&Value> = env.get("reports").and_then(Value::as_array).into_iter().flatten().collect();
    let named = |report: &Value, key: &str| report.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let summary = reports.iter().find(|report| named(report, "name") == "summary").map(|report| named(report, "verdict")).filter(|verdict| !verdict.is_empty());
    let mut parts = vec![summary.unwrap_or_else(|| format!("{} events", field(trace, "events").unwrap_or_else(|| "0".into())))];
    if let Some(kept) = trace.and_then(|trace| trace.get("capture_completeness")).and_then(Value::as_f64) {
        parts.push(format!("{:.2}% of events kept, {} dropped", kept * 100.0, field(trace, "dropped_events").unwrap_or_else(|| "0".into())));
    }
    let offenders: Vec<(i64, String, &Value)> = reports
        .iter()
        .flat_map(|report| report.get("offenders").and_then(Value::as_array).into_iter().flatten().map(|o| (o.get("sev").and_then(Value::as_i64).unwrap_or(0), named(report, "name"), o)))
        .collect();
    match offenders.iter().map(|(sev, _, _)| *sev).max() {
        Some(top) => {
            let tier = |sev: i64| offenders.iter().filter(|(s, _, _)| *s == sev).count();
            let (sev, name, o) = offenders.iter().find(|(sev, _, _)| *sev == top).expect("the top severity is one of them");
            let level = match sev {
                2 => "high".to_string(),
                1 => "med".to_string(),
                0 => "low".to_string(),
                other => other.to_string(),
            };
            let of = |key: &str| field(Some(o), key).unwrap_or_default();
            parts.push(format!("offenders {} high, {} med, {} low; first {level}: {name} {} {} {}={}", tier(2), tier(1), tier(0), of("kind"), of("id"), of("metric"), of("value")));
        }
        None => parts.push("no offenders".to_string()),
    }
    if !error.is_empty() {
        parts.push(format!("the analysis ended on an error: {}", error.trim().lines().next_back().unwrap_or(&error)));
    }
    let noted = !notes.is_empty();
    parts.extend(notes);
    parts.extend(logged.filter(|_| noted));
    let reports = reports.iter().map(|report| [named(report, "name"), named(report, "class"), named(report, "verdict")]).collect();
    let dropped = trace.and_then(|trace| trace.get("dropped_events")).and_then(Value::as_u64).unwrap_or(0);
    Analysis { headline: parts.join("; "), reports, dropped }
}

/// What `t` expects of a cell, each field it names.
fn expected(t: &Ticket, kernel: &str, scheduler: &str) -> Vec<(&'static str, String)> {
    let e = t.expectation(kernel, scheduler);
    let fields = [("veristat", e.veristat), ("fail_progs", e.fail_progs.join(", ")), ("error", e.error), ("attach", e.attach), ("phases", e.phases), ("detach", e.detach), ("exit", e.exit)];
    fields.into_iter().filter(|(_, want)| !want.is_empty()).collect()
}

/// One run held to what `t` expects of its cell.
pub fn evaluate(t: &Ticket, run: &CellRun) -> Eval {
    let rec = &run.records;
    let exp = t.expectation(&run.kernel, &run.scheduler);
    let ran = run_phases(&run.dir, t);
    let asked = |phase: &str| ran.iter().any(|p| p == phase);
    let result = |phase: &str| rec.get(&format!("phase.{phase}.result")).to_string();
    let or_absent = |got: String| if got.is_empty() { "absent".to_string() } else { got };

    // veristat's passes, the bare one first and then one a preset: Each its
    // name, empty for the bare one, and its rows.
    let named = run.cell.get("scheduler_identity").and_then(Value::as_object).map(crate::presets::recorded).unwrap_or_default();
    let of = |row: &BTreeMap<String, String>, key: &str| row.get(key).cloned().unwrap_or_default();
    let sent = |stem: &str, preset: &str, ext: &str| if preset.is_empty() { format!("{stem}.{ext}") } else { format!("{stem}@{preset}.{ext}") };
    let passes: Vec<(String, Vec<BTreeMap<String, String>>)> = std::iter::once(String::new())
        .chain(named.into_iter().map(|(name, _)| name))
        .map(|preset| {
            let rows = csv(&rec.text(&sent("veristat", &preset, "csv")));
            (preset, rows.into_iter().filter(|row| row.get("prog_name").is_some_and(|prog| !prog.is_empty())).collect())
        })
        .collect();
    let under = |prog: &str, preset: &str| if preset.is_empty() { prog.to_string() } else { format!("{prog} under {preset}") };
    let failed = |preset: &str, rows: &[BTreeMap<String, String>]| -> Vec<String> {
        let mut failed: Vec<String> = rows.iter().filter(|row| of(row, "verdict") != "success").map(|row| of(row, "prog_name")).collect();
        failed.sort();
        failed.dedup();
        failed.into_iter().map(|prog| under(&prog, preset)).collect()
    };
    let bare = &passes[0].1;
    let mut failing: Vec<String> = passes.iter().flat_map(|(preset, rows)| failed(preset, rows)).collect();
    if !bare.is_empty() {
        failing.extend(passes[1..].iter().filter(|(_, rows)| rows.is_empty()).map(|(preset, _)| format!("nothing verified under {preset}")));
    }
    let verified = if result("veristat") == "skip" {
        "skip"
    } else if bare.is_empty() {
        "absent"
    } else if failing.is_empty() {
        "success"
    } else {
        "failure"
    };
    let presets_errors = passes[1..].iter().flat_map(|(preset, _)| [sent("veristat-v", preset, "log"), sent("veristat-v", preset, "err"), sent("veristat", preset, "err")]);
    let found = ERROR_SOURCES.into_iter().map(String::from).chain(presets_errors).find(|name| !exp.error.is_empty() && rec.text(name).contains(&exp.error));

    let load_ran: Vec<&String> = ran.iter().filter(|p| phase_counts(p)).collect();
    let bad_load: Vec<String> = load_ran.iter().filter(|p| result(p) != "ok").map(|p| format!("{p}={}", or_absent(result(p)))).collect();
    let phases_got = if bad_load.is_empty() { "ok" } else { "fail" };

    let mut checks = Vec::new();
    let mut check = |field: &'static str, want: &str, got: String, ok: bool, requested: bool| {
        let (got, ok) = if requested { (got, Some(ok)) } else { ("not requested".to_string(), None) };
        checks.push(Check { field, expected: want.to_string(), got, ok });
    };
    if !exp.veristat.is_empty() {
        check("veristat", &exp.veristat, verified.to_string(), verified == exp.veristat, asked("veristat"));
    }
    if !exp.fail_progs.is_empty() {
        let mut want = exp.fail_progs.clone();
        want.sort();
        let listed = want.join(", ");
        want.dedup();
        let mut got = failing.clone();
        got.sort();
        check("fail_progs", &listed, if failing.is_empty() { "none".into() } else { failing.join(", ") }, want == got, asked("veristat"));
    }
    if !exp.error.is_empty() {
        check("error", &exp.error, found.as_ref().map_or_else(|| "not found".to_string(), |name| format!("found in {name}")), found.is_some(), asked("veristat") || asked("attach"));
    }
    if !exp.attach.is_empty() {
        check("attach", &exp.attach, or_absent(result("attach")), result("attach") == exp.attach, asked("attach"));
    }
    if !exp.phases.is_empty() {
        let got = if bad_load.is_empty() { phases_got.to_string() } else { format!("{phases_got} ({})", bad_load.join(", ")) };
        check("phases", &exp.phases, got, phases_got == exp.phases, !load_ran.is_empty());
    }
    if !exp.detach.is_empty() {
        check("detach", &exp.detach, or_absent(result("detach")), result("detach") == exp.detach, asked("detach"));
    }
    if !exp.exit.is_empty() {
        let got = rec.get("sched.exit").to_string();
        let held = exp.exited(&got);
        check("exit", &exp.exit, or_absent(got), held, asked("attach"));
    }

    let console = fs::read(run.dir.join(crate::guest::CONSOLE)).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();
    let kmsg = rec.file("kmsg.txt").map(|sent| String::from_utf8_lossy(&sent.body).into_owned());
    let signatures = SIGNATURES.iter().map(|(name, count)| (*name, count(&console), kmsg.as_deref().map(count))).collect();

    let mut incomplete = Vec::new();
    if !rec.complete {
        incomplete.push(format!("no @@END{}", if rec.truncated { ", stream ended mid-record" } else { "" }));
    }
    if run.reason == cells::UNSTARTED {
        let why = text_of(&run.cell, "error");
        incomplete.push(format!("the guest never ran{}", why.lines().next().map(|line| format!(": {line}")).unwrap_or_default()));
    } else if run.reason != kernel::CLEAN {
        incomplete.push(format!("reaped {}", if run.reason.is_empty() { "without a recorded reason" } else { &run.reason }));
    }
    if console.contains(PANIC) {
        incomplete.push("kernel panic on the console".to_string());
    }
    let verdict = if !incomplete.is_empty() {
        INCOMPLETE
    } else if checks.iter().any(|check| check.ok == Some(false)) {
        MISMATCH
    } else {
        MATCH
    };

    let identity = |key: &str| run.cell.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    let (kernel_identity, scheduler_identity) = (identity("kernel_identity"), identity("scheduler_identity"));
    let tails: Vec<String> = rec
        .files
        .iter()
        .filter(|sent| sent.tail)
        .map(|sent| format!("{}: tail of {} bytes kept, original {}", sent.name, sent.body.len(), rec.kv.get(&format!("file.{}.size", sent.name)).map_or("?", String::as_str)))
        .collect();
    let said = |key: &str| rec.get(key).to_string();
    let release = if said("uname.release").is_empty() { text_of(&kernel_identity, "release") } else { said("uname.release") };
    let error_lines = passes
        .iter()
        .flat_map(|(preset, rows)| {
            let insns = rows.iter().map(|row| (of(row, "prog_name"), of(row, "total_insns"))).collect();
            let lines = error_lines(&rec.text(&sent("veristat-v", preset, "log")), &failed("", rows), &exp.error, &insns);
            lines.into_iter().map(move |(prog, lines)| (under(&prog, preset), lines))
        })
        .collect();
    Eval {
        kernel: run.kernel.clone(),
        scheduler: run.scheduler.clone(),
        rep: run.rep,
        dir: run.dir.clone(),
        run: run.dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        reason: run.reason.clone(),
        seconds: run.seconds,
        release,
        commit: text_of(&kernel_identity, "sha"),
        boot: ["uname.release", "uname.version", "nr_cpus", "btf", "sched_ext", "scratch"].into_iter().filter_map(|key| rec.kv.get(key).map(|v| (key.to_string(), v.clone()))).collect(),
        modules: rec.kv.iter().filter_map(|(key, v)| key.strip_prefix("module.").map(|name| (name.to_string(), v.clone()))).collect(),
        phases: ran.iter().map(|p| Phase { phase: p.clone(), result: or_absent(result(p)), ms: said(&format!("phase.{p}.ms")), detail: said(&format!("phase.{p}.detail")) }).collect(),
        attach: [said("attach.state"), said("attach.ops"), said("attach.ms"), said("sched.pid"), said("sched.exit")],
        detach: [said("detach.state"), said("detach.ms")],
        health: load_ran
            .iter()
            .filter(|p| rec.kv.contains_key(&format!("health.{p}.state")))
            .map(|p| [p.to_string(), said(&format!("health.{p}.state")), said(&format!("health.{p}.ops")), said(&format!("health.{p}.alive"))])
            .collect(),
        veristat: Veristat {
            verdict: verified.to_string(),
            rc: said("veristat.rc"),
            verbose_rc: said("veristat.verbose.rc"),
            programs: passes
                .iter()
                .flat_map(|(preset, rows)| rows.iter().map(move |row| (preset, row)))
                .map(|(preset, row)| Program {
                    file: of(row, "file_name"),
                    prog: of(row, "prog_name"),
                    preset: preset.clone(),
                    verdict: of(row, "verdict"),
                    insns: of(row, "total_insns"),
                    states: of(row, "total_states"),
                    peak_states: of(row, "peak_states"),
                })
                .collect(),
            failing,
        },
        error_lines,
        signatures,
        sched_ext: sched_ext_lines(kmsg.as_deref().unwrap_or_default()),
        montauk: montauk(run),
        tails,
        expected: expected(t, &run.kernel, &run.scheduler),
        checks,
        incomplete,
        verdict,
        kernel_identity,
        scheduler_identity,
    }
}

/// One cell of the matrix, judged on its latest batch of reps.
#[derive(Clone, Debug)]
pub struct Judged {
    pub kernel: String,
    pub scheduler: String,
    pub verdict: &'static str,
    /// The batch, newest first.
    pub evals: Vec<Eval>,
    /// The rep the verdict is: The newest that did not match, else the
    /// newest.
    pub rep: Option<usize>,
    /// How many runs of the current revision there are.
    pub total: usize,
    /// Each run of another revision, with what its identity says otherwise.
    pub stale: Vec<(String, Vec<String>)>,
    pub expected: Vec<(&'static str, String)>,
}

impl Judged {
    pub fn judged(&self) -> Option<&Eval> {
        self.rep.map(|at| &self.evals[at])
    }
}

/// The newest run and the reps of its batch before it, newest first:
/// Walking back, rep numbers fall until rep 0.
fn batch(dirs: &[PathBuf]) -> Vec<&PathBuf> {
    let mut out = Vec::new();
    let mut last = None;
    for dir in dirs.iter().rev() {
        let rep = cells::rep_named(dir);
        if last.is_some_and(|last| rep >= last) {
            break;
        }
        out.push(dir);
        last = Some(rep);
        if rep == 0 {
            break;
        }
    }
    out
}

/// What a recorded run's identity says otherwise than the ticket's kernel
/// and scheduler as they stand: A run of another revision under the same
/// labels. Only the fields the identity recorded are compared.
fn stale(k: &Kernel, s: &Scheduler, cell: &Map<String, Value>, hashes: &mut BTreeMap<String, Value>) -> Vec<String> {
    let mut content = |path: &str| hashes.entry(path.to_string()).or_insert_with(|| sha256::hex_of_file(Path::new(path)).map_or(Value::Null, Value::from)).clone();
    let empty = Map::new();
    let identity = |key: &str| cell.get(key).and_then(Value::as_object).unwrap_or(&empty);
    let (kid, sid) = (identity("kernel_identity"), identity("scheduler_identity"));
    let list = |items: &[String]| Value::from(items.to_vec());
    let differs = |held: &Map<String, Value>, of: &str, want: Vec<(&str, Value)>| -> Vec<String> {
        want.into_iter().filter_map(|(field, value)| held.get(field).filter(|got| **got != value).map(|got| format!("{of} {field} {}", short(&shown(got))))).collect()
    };
    let mut want = vec![("kind", Value::from(k.kind.as_str()))];
    if k.kind == "git" {
        want.extend([("sha", k.sha.as_str().into()), ("cc", k.cc.as_str().into()), ("config_extra", list(&k.config)), ("env", list(&k.env))]);
    } else {
        let modules = if k.modules.is_empty() { Value::Null } else { k.modules.as_str().into() };
        want.extend([("image", k.image.as_str().into()), ("modules", modules), ("image_sha256", content(&k.image))]);
    }
    let mut why = differs(kid, "kernel", want);
    let mut want = vec![("kind", Value::from(s.kind.as_str())), ("args", list(&s.args)), ("ops", s.ops.as_str().into())];
    if s.kind == "cargo" {
        // The identity's binary is the built path or, from the build's own
        // record, its name: The name compares either way.
        if let Some(binary) = sid.get("binary").map(shown).filter(|binary| Path::new(binary).file_name().is_none_or(|name| name.to_string_lossy() != s.binary)) {
            why.push(format!("scheduler binary {binary}"));
        }
        want.push(("package", s.package.as_str().into()));
        let path = schedulers::norm(&s.path);
        if s.worktree.is_empty() {
            want.extend([("source", "commit".into()), ("commit", s.commit.as_str().into()), ("path", path.into())]);
        } else {
            let dir = Path::new(&s.worktree).join(path);
            want.extend([("source", "worktree".into()), ("dir", fs::canonicalize(&dir).unwrap_or(dir).display().to_string().into())]);
        }
    } else if s.kind == "binary" {
        want.extend([("binary", s.binary.as_str().into()), ("binary_sha256", content(&s.binary))]);
    }
    why.extend(differs(sid, "scheduler", want));
    why
}

/// Every cell of `t` judged on the runs the rig keeps of it.
pub fn judged(t: &Ticket, rig: &Rig) -> Vec<Judged> {
    let mut hashes = BTreeMap::new();
    let judge = |((k, s), dirs): ((&Kernel, &Scheduler), Vec<PathBuf>)| {
        let (mut fresh, mut old) = (Vec::new(), Vec::new());
        for dir in dirs {
            let why = stale(k, s, &rig::read_json(&dir.join("cell.json")), &mut hashes);
            match why.is_empty() {
                true => fresh.push(dir),
                false => old.push((dir.file_name().unwrap_or_default().to_string_lossy().into_owned(), why)),
            }
        }
        let evals: Vec<Eval> = batch(&fresh).into_iter().map(|dir| evaluate(t, &cells::load(dir))).collect();
        let rep = (!evals.is_empty()).then(|| evals.iter().position(|eval| eval.verdict != MATCH).unwrap_or(0));
        Judged {
            kernel: k.label.clone(),
            scheduler: s.label.clone(),
            verdict: rep.map_or(NOT_RUN, |at| evals[at].verdict),
            expected: rep.map_or_else(|| expected(t, &k.label, &s.label), |at| evals[at].expected.clone()),
            evals,
            rep,
            total: fresh.len(),
            stale: old,
        }
    };
    t.cells().into_iter().zip(cells::dirs(t, rig)).map(judge).collect()
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// One kernel's schedulers that left recordings: Each scheduler's label and
/// the folders its batch's runs kept theirs in, a run a rep and the oldest
/// first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recorded {
    pub kernel: String,
    pub schedulers: Vec<(String, Vec<PathBuf>)>,
}

/// Whether a run left a recording of load: A load phase of it held, and the
/// files it sent hold a .prom.
fn recording(e: &Eval) -> bool {
    let loaded = e.phases.iter().any(|p| LOAD_PHASES.contains(&p.phase.as_str()) && p.result == "ok");
    loaded && fs::read_dir(e.dir.join("files")).is_ok_and(|sent| sent.flatten().any(|file| file.path().extension().is_some_and(|ext| ext == "prom")))
}

/// Each kernel two or more of whose schedulers left recordings, in the
/// cells' order: What the report compares across schedulers.
pub fn recorded(cells: &[Judged]) -> Vec<Recorded> {
    let mut out: Vec<Recorded> = Vec::new();
    for c in cells {
        let runs: Vec<PathBuf> = c.evals.iter().rev().filter(|e| recording(e)).map(|e| e.dir.join("files")).collect();
        if runs.is_empty() {
            continue;
        }
        match out.iter_mut().find(|r| r.kernel == c.kernel) {
            Some(r) => r.schedulers.push((c.scheduler.clone(), runs)),
            None => out.push(Recorded { kernel: c.kernel.clone(), schedulers: vec![(c.scheduler.clone(), runs)] }),
        }
    }
    out.retain(|r| r.schedulers.len() > 1);
    out
}

/// What the comparison across one kernel's schedulers read, every number
/// of it the comparison's own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Across {
    pub kernel: String,
    /// Each scheduler and how many runs back it.
    pub schedulers: Vec<(String, usize)>,
    pub metrics: usize,
    /// The series read, and those two schedulers or more hold.
    pub series: usize,
    pub compared: usize,
    /// The series a label of [`OF_ONE_BOOT`] keys, left out of both.
    pub left_out: usize,
    /// Every pair of a compared series.
    pub pairs: usize,
    /// The pairs under [`UNDER_P`], the lowest first: The series, the pair,
    /// each group's mean, Cliff's delta, its magnitude and the p.
    pub under: Vec<[String; 7]>,
    /// What the comparison says of itself, a line each.
    pub said: Vec<String>,
    /// Where the whole comparison is written.
    pub whole: Option<PathBuf>,
    /// Why there is none, where there is none.
    pub error: String,
}

const ACROSS_HEADERS: [&str; 7] = ["metric", "pair", "mean a", "mean b", "cliff", "magnitude", "perm p"];

impl Across {
    fn backed(&self, open: &str, close: &str) -> String {
        self.schedulers.iter().map(|(name, runs)| format!("{name}{open}{runs} run{}{close}", plural(*runs))).collect::<Vec<_>>().join(", ")
    }

    /// How many of its pairs chance alone would put under [`UNDER_P`].
    fn chance(&self) -> String {
        format!("{:.1}", self.pairs as f64 * UNDER_P)
    }
}

/// [`OF_ONE_BOOT`] as a line says it.
fn of_one_boot() -> String {
    OF_ONE_BOOT.join(" or a ")
}

/// The report's section across schedulers, with none where no kernel's
/// were compared.
fn across_text(across: &[Across]) -> Vec<String> {
    if across.is_empty() {
        return Vec::new();
    }
    let mut l = vec![
        String::new(),
        "SCHEDULERS COMPARED".to_string(),
        "  prism compare by group of each kernel's cells whose load phases ran, over the recording".to_string(),
        format!("  each guest's montauk kept, a group a scheduler and a run a rep; pairs at perm p < {UNDER_P}"),
        format!("  a series a {} keys is left out, a boot's pids naming other processes in the next", of_one_boot()),
    ];
    for a in across {
        let schedulers = a.backed(" (", ")");
        if !a.error.is_empty() {
            l.push(format!("  {}: {schedulers}; not compared: {}", a.kernel, a.error));
            continue;
        }
        l.push(format!(
            "  {}: {schedulers}; {} of {} series across {} metrics compared, {} of {} pairs under p {UNDER_P} (about {} expected by chance alone)",
            a.kernel,
            a.compared,
            a.series,
            a.metrics,
            a.under.len(),
            a.pairs,
            a.chance()
        ));
        if a.left_out > 0 {
            l.push(format!("    left out: {} series a {} keys", a.left_out, of_one_boot()));
        }
        l.extend(a.said.iter().map(|said| format!("    compare: {said}")));
        l.extend(a.whole.iter().map(|whole| format!("    whole: {}", whole.display())));
        if !a.under.is_empty() {
            l.extend(table(&ACROSS_HEADERS, &rows(a.under.iter().cloned()), "    "));
        }
    }
    l
}

/// The summary's section across schedulers, its table the first pairs of
/// each kernel's.
fn across_markdown(across: &[Across]) -> Vec<String> {
    if across.is_empty() {
        return Vec::new();
    }
    let mut l = vec![String::new(), "#### Schedulers compared".to_string()];
    for a in across {
        let schedulers = a.backed(" ", "");
        l.push(String::new());
        if !a.error.is_empty() {
            l.push(format!("**{}** ({schedulers}): not compared: {}.", a.kernel, a.error));
            continue;
        }
        let left_out = if a.left_out > 0 { format!(" Left out: {} series a {} keys.", a.left_out, of_one_boot()) } else { String::new() };
        l.push(format!(
            "**{}** ({schedulers}): {} of {} pairs under permutation p {UNDER_P}, about {} expected by chance alone.{left_out}",
            a.kernel,
            a.under.len(),
            a.pairs,
            a.chance()
        ));
        if !a.under.is_empty() {
            l.push(String::new());
            l.extend(md_table(&ACROSS_HEADERS, &rows(a.under.iter().take(SUMMARY_PAIRS).cloned())));
        }
    }
    l
}

fn stale_line(c: &Judged) -> String {
    match c.stale.last() {
        Some((name, why)) => format!("{} run{} of another revision not counted, newest {name}: {}", c.stale.len(), plural(c.stale.len()), why.join(", ")),
        None => String::new(),
    }
}

fn counts(cells: &[Judged]) -> String {
    let each: Vec<String> = VERDICTS.iter().map(|verdict| format!("{} {verdict}", cells.iter().filter(|c| c.verdict == *verdict).count())).collect();
    format!("{} of {} cells", each.join(", "), cells.len())
}

/// Why a run is what it is, in a line.
fn notes(e: &Eval) -> String {
    let mut out = e.incomplete.clone();
    out.extend(e.checks.iter().filter(|check| check.ok == Some(false)).map(|check| format!("{}: expected {}, got {}", check.field, check.expected, check.got)));
    let hits: Vec<String> = e.signatures.iter().filter(|(_, console, kmsg)| *console > 0 || kmsg.is_some_and(|n| n > 0)).map(|(name, console, kmsg)| format!("{name} {}", (*console).max(kmsg.unwrap_or(0)))).collect();
    if !hits.is_empty() {
        out.push(format!("splats: {}", hits.join(", ")));
    }
    out.join("; ")
}

/// Why a cell's verdict is what it is, in a line.
pub fn cell_notes(c: &Judged) -> String {
    match c.judged() {
        Some(e) => notes(e),
        None => Some(stale_line(c)).filter(|line| !line.is_empty()).unwrap_or_else(|| "no run recorded".into()),
    }
}

/// How many of the batch's reps matched, of how many.
pub fn reps(c: &Judged) -> String {
    format!("{}/{}", c.evals.iter().filter(|e| e.verdict == MATCH).count(), c.evals.len())
}

/// One column of the matrix for a judged run: veristat, attach, phases,
/// detach or exit, how the scheduler's program ended.
pub fn phase_cell(e: Option<&Eval>, field: &str) -> String {
    let Some(e) = e else { return "-".into() };
    match field {
        "veristat" if e.veristat.failing.is_empty() => e.veristat.verdict.clone(),
        "veristat" => format!("{} ({})", e.veristat.verdict, e.veristat.failing.join(", ")),
        "phases" => {
            let load: Vec<&Phase> = e.phases.iter().filter(|p| phase_counts(&p.phase)).collect();
            let bad: Vec<String> = load.iter().filter(|p| p.result != "ok").map(|p| format!("{}={}", p.phase, p.result)).collect();
            if load.is_empty() {
                "none run".into()
            } else if load.iter().all(|p| p.result == "skip") {
                "skip".into()
            } else if bad.is_empty() {
                "ok".into()
            } else {
                format!("fail: {}", bad.join(", "))
            }
        }
        "exit" => Some(&e.attach[4]).filter(|exit| !exit.is_empty()).map_or_else(|| "-".to_string(), |exit| exit.clone()),
        _ => e.phases.iter().find(|p| p.phase == field).map_or_else(|| "-".to_string(), |p| p.result.clone()),
    }
}

/// The matrix's columns a run is judged in: exit among them where the ticket
/// says how a scheduler's program ends.
fn judged_in(t: &Ticket) -> Vec<&'static str> {
    ["veristat", "attach", "phases", "detach"].into_iter().chain(t.names_exit().then_some("exit")).collect()
}

fn kernel_source(k: &Kernel) -> String {
    match (k.kind.as_str(), k.branch.is_empty(), k.modules.is_empty()) {
        ("git", true, _) => k.url.clone(),
        ("git", false, _) => format!("{} ({})", k.url, k.branch),
        (_, _, true) => k.image.clone(),
        (_, _, false) => format!("{}, modules {}", k.image, k.modules),
    }
}

/// The first `n` characters of `text`.
fn head(text: &str, n: usize) -> &str {
    text.char_indices().nth(n).map_or(text, |(at, _)| &text[..at])
}

fn kernel_commit(k: &Kernel, cells: &[Judged]) -> String {
    if k.kind == "git" {
        return head(&k.sha, 12).to_string();
    }
    let hash = cells.iter().filter(|c| c.kernel == k.label).filter_map(Judged::judged).map(|e| text_of(&e.kernel_identity, "image_sha256")).find(|hash| !hash.is_empty());
    hash.map(|hash| format!("image sha256 {}", head(&hash, 12))).unwrap_or_default()
}

fn releases(label: &str, cells: &[Judged]) -> String {
    let mut found: Vec<&str> = cells.iter().filter(|c| c.kernel == label).filter_map(Judged::judged).map(|e| e.release.as_str()).filter(|release| !release.is_empty()).collect();
    found.sort_unstable();
    found.dedup();
    if found.is_empty() { "not booted".into() } else { found.join(", ") }
}

fn sched_source(s: &Scheduler) -> String {
    match s.kind.as_str() {
        "cargo" if !s.commit.is_empty() => {
            let from = if s.url.is_empty() { &s.repo } else { &s.url };
            let under = if s.path == "." { String::new() } else { format!(":{}", s.path) };
            let local = if !s.url.is_empty() && !s.repo.is_empty() { format!(" (local {})", s.repo) } else { String::new() };
            format!("{from}@{}{under}{local}", head(&s.commit, 12))
        }
        "cargo" => format!("worktree {}", s.worktree),
        "binary" => s.binary.clone(),
        _ => "kernel default".into(),
    }
}

/// What the build recorded of the kernel or the scheduler `label` beyond
/// what the tables show, by the first cell that ran it.
fn identity(label: &str, cells: &[Judged], kernel: bool) -> String {
    let of = |c: &&Judged| if kernel { c.kernel == label } else { c.scheduler == label };
    let Some(e) = cells.iter().filter(of).find_map(Judged::judged) else { return String::new() };
    let (held, tabled): (_, &[&str]) = if kernel { (&e.kernel_identity, &KERNEL_SHOWN) } else { (&e.scheduler_identity, &SCHEDULER_SHOWN) };
    held.iter().filter(|(key, v)| !tabled.contains(&key.as_str()) && scalar(v)).map(|(key, v)| format!("{key}={}", short(&shown(v)))).collect::<Vec<_>>().join(" ")
}

fn rows<const N: usize>(rows: impl IntoIterator<Item = [String; N]>) -> Vec<Vec<String>> {
    rows.into_iter().map(Vec::from).collect()
}

/// One cell's section of the report.
fn cell_section(c: &Judged, t: &Ticket, rig: &Rig) -> Vec<String> {
    let mut l = vec![format!("CELL {} x {}", c.kernel, c.scheduler), format!("  verdict: {}", c.verdict)];
    let stale = stale_line(c);
    let Some(e) = c.judged() else {
        let runs = cells::ticket_dir(t, rig).join("runs");
        l.push(format!("  no run {} under {}", if stale.is_empty() { "recorded" } else { "of the current revision" }, runs.display()));
        if !stale.is_empty() {
            l.push(format!("  stale: {stale}"));
        }
        let expected: Vec<String> = c.expected.iter().map(|(field, want)| format!("{field} {want}")).collect();
        l.push(format!("  expected: {}", if expected.is_empty() { "nothing asserted".into() } else { expected.join(", ") }));
        return l;
    };
    let older = c.total - c.evals.len();
    let earlier = if older > 0 { format!("; {older} earlier run{} not counted", plural(older)) } else { String::new() };
    l.push(format!("  run: {} (rep {}; batch of {}, {} MATCH{earlier})", e.run, e.rep, c.evals.len(), reps(c)));
    if !stale.is_empty() {
        l.push(format!("  stale: {stale}"));
    }
    l.push(format!("  dir: {}", e.dir.display()));
    l.push(format!("  reaped: {} after {:.1} s", if e.reason.is_empty() { "unknown" } else { &e.reason }, e.seconds));
    l.extend(e.incomplete.iter().map(|why| format!("  incomplete: {why}")));
    if !e.boot.is_empty() {
        let of = |key: &str| e.boot.get(key).map_or("?", String::as_str);
        l.push(format!("  booted: {}, {} cpus, btf {}, sched_ext {}, scratch {}", of("uname.release"), of("nr_cpus"), of("btf"), of("sched_ext"), of("scratch")));
    }
    if !e.commit.is_empty() {
        l.push(format!("  kernel commit: {}", e.commit));
    }
    if !e.modules.is_empty() {
        l.push(format!("  modules: {}", e.modules.iter().map(|(name, state)| format!("{name} {state}")).collect::<Vec<_>>().join(", ")));
    }
    let one = |v: &Value| matches!(v, Value::String(_) | Value::Number(_) | Value::Bool(_));
    let built: Vec<String> = e.scheduler_identity.iter().filter(|(_, v)| one(v)).map(|(key, v)| format!("{key}={}", short(&shown(v)))).collect();
    if !built.is_empty() {
        l.push(format!("  scheduler: {}", built.join(" ")));
    }

    l.push("  expected against got".into());
    if e.checks.is_empty() {
        l.push("    nothing asserted for this cell".into());
    } else {
        let judged = |ok: Option<bool>| match ok {
            Some(true) => "ok",
            Some(false) => MISMATCH,
            None => "not judged",
        };
        l.extend(table(&["field", "expected", "got", "result"], &rows(e.checks.iter().map(|x| [x.field.to_string(), x.expected.clone(), x.got.clone(), judged(x.ok).to_string()])), "    "));
    }
    if !e.phases.is_empty() {
        l.push("  phases".into());
        let or_dash = |ms: &str| if ms.is_empty() { "-".to_string() } else { ms.to_string() };
        l.extend(table(&["phase", "result", "ms", "detail"], &rows(e.phases.iter().map(|p| [p.phase.clone(), p.result.clone(), or_dash(&p.ms), p.detail.clone()])), "    "));
    }
    let facts = |name: &str, said: &[(&str, &str, &str)]| {
        let said: Vec<String> = said.iter().filter(|(_, value, _)| !value.is_empty()).map(|(before, value, after)| format!("{before}{value}{after}")).collect();
        (!said.is_empty()).then(|| format!("  {name}: {}", said.join(", ")))
    };
    let [state, ops, ms, pid, exit] = &e.attach;
    l.extend(facts("attach", &[("state ", state, ""), ("ops ", ops, ""), ("", ms, " ms"), ("pid ", pid, ""), ("scheduler exit ", exit, "")]));
    let [state, ms] = &e.detach;
    l.extend(facts("detach", &[("state ", state, ""), ("", ms, " ms")]));
    if !e.health.is_empty() {
        l.push("  health after each load phase".into());
        l.extend(table(&["phase", "state", "ops", "alive"], &rows(e.health.iter().cloned()), "    "));
    }

    let v = &e.veristat;
    let rc = |before: &str, rc: &str| if rc.is_empty() { String::new() } else { format!(", {before}rc {rc}") };
    l.push(format!("  veristat: {}{}{}", v.verdict, rc("", &v.rc), rc("verbose ", &v.verbose_rc)));
    if !v.programs.is_empty() {
        let many = v.programs.iter().any(|p| p.file != v.programs[0].file);
        let named = |p: &Program| {
            let prog = if many { format!("{}/{}", p.file, p.prog) } else { p.prog.clone() };
            if p.preset.is_empty() { prog } else { format!("{prog} under {}", p.preset) }
        };
        let programs = v.programs.iter().map(|p| [named(p), p.verdict.clone(), p.insns.clone(), p.states.clone(), p.peak_states.clone()]);
        l.extend(table(&["program", "verdict", "insns", "states", "peak_states"], &rows(programs), "    "));
    }
    if !e.error_lines.is_empty() {
        l.push("  verifier errors".into());
        l.extend(e.error_lines.iter().flat_map(|(prog, lines)| lines.iter().map(move |line| format!("    {prog}: {}", line.trim()))));
    } else if !v.failing.is_empty() {
        l.push(format!("  verifier errors: no verbose log for {}", v.failing.join(", ")));
    }

    if !e.signatures.is_empty() {
        let logged = e.signatures.iter().all(|(_, _, kmsg)| kmsg.is_some());
        let scanned = format!("the console{}", if logged { " or kmsg" } else { " (no kmsg.txt arrived)" });
        let hits: Vec<[String; 3]> = e
            .signatures
            .iter()
            .filter(|(_, console, kmsg)| *console > 0 || kmsg.is_some_and(|n| n > 0))
            .map(|(name, console, kmsg)| [name.to_string(), console.to_string(), kmsg.map_or_else(|| "-".to_string(), |n| n.to_string())])
            .collect();
        if hits.is_empty() {
            l.push(format!("  kernel signatures: none on {scanned}"));
        } else {
            l.push(format!("  kernel signatures on {scanned}"));
            l.extend(table(&["signature", "console", "kmsg"], &rows(hits), "    "));
        }
    }
    if !e.sched_ext.is_empty() {
        l.push(format!("  sched_ext in kmsg ({} lines)", e.sched_ext.len()));
        l.extend(e.sched_ext.iter().take(SCHED_EXT_CAP).map(|line| format!("    {line}")));
        if e.sched_ext.len() > SCHED_EXT_CAP {
            l.push(format!("    {} more in files/kmsg.txt", e.sched_ext.len() - SCHED_EXT_CAP));
        }
    }
    l.push(format!("  montauk: {}", e.montauk.headline));
    // The verdicts under a lossy capture are montauk's, and PRISM's word
    // stands over them: A pair one half of which was dropped reads as broken.
    if e.montauk.dropped > 0 {
        l.push(format!(
            "    a lossy capture, {} events dropped: A report below reads what it kept, and what one finds missing may have been dropped",
            e.montauk.dropped
        ));
    }
    if !e.montauk.reports.is_empty() {
        let or_dash = |class: &str| if class.is_empty() { "-".to_string() } else { class.to_string() };
        l.extend(table(&["report", "class", "verdict"], &rows(e.montauk.reports.iter().map(|[name, class, verdict]| [name.clone(), or_dash(class), verdict.clone()])), "    "));
    }
    l.extend(e.tails.iter().map(|tail| format!("  truncated: {tail}")));
    let others: Vec<[String; 4]> = c
        .evals
        .iter()
        .enumerate()
        .filter(|(at, _)| Some(*at) != c.rep)
        .map(|(_, x)| [x.run.clone(), x.verdict.to_string(), if x.reason.is_empty() { "?".into() } else { x.reason.clone() }, notes(x)])
        .collect();
    if !others.is_empty() {
        l.push("  other reps in the batch".into());
        l.extend(table(&["run", "verdict", "reaped", "notes"], &rows(others), "    "));
    }
    l
}

/// The whole report as text: The matrix, the kernels, the schedulers, what
/// `across` read of each kernel's schedulers compared and a section a cell.
/// `note` says what a narrowed report was narrowed to, and `generated` when
/// it was made.
pub fn text(t: &Ticket, cells: &[Judged], across: &[Across], note: &str, generated: &str, rig: &Rig) -> String {
    let mut l = vec![format!("vm-matrix report for {}", t.id)];
    l.extend([("title", &t.title), ("url", &t.url)].into_iter().filter(|(_, said)| !said.is_empty()).map(|(key, said)| format!("{key}: {said}")));
    l.push(format!("source: {}", t.source));
    if !note.is_empty() {
        l.push(format!("narrowed: {note}"));
    }
    l.extend([format!("generated: {generated}"), format!("result: {}", counts(cells)), String::new(), "MATRIX".into()]);
    let fields = judged_in(t);
    let matrix = cells.iter().map(|c| {
        let e = c.judged();
        let ran = [c.kernel.clone(), c.scheduler.clone(), c.verdict.to_string(), reps(c), e.map_or_else(|| "-".to_string(), |e| e.reason.clone())];
        ran.into_iter().chain(fields.iter().map(|field| phase_cell(e, field))).chain([cell_notes(c)]).collect()
    });
    l.extend(table(&[&["kernel", "scheduler", "verdict", "reps", "reaped"], fields.as_slice(), &["notes"]].concat(), &matrix.collect::<Vec<_>>(), "  "));
    l.extend([String::new(), "KERNELS".into()]);
    let kernels = t.kernels.iter().map(|k| [k.label.clone(), k.kind.clone(), releases(&k.label, cells), kernel_commit(k, cells), kernel_source(k), k.note.clone()]);
    l.extend(table(&["label", "kind", "release", "commit", "source", "note"], &rows(kernels), "  "));
    l.extend(t.kernels.iter().map(|k| (k, identity(&k.label, cells, true))).filter(|(_, more)| !more.is_empty()).map(|(k, more)| format!("  {}: {more}", k.label)));
    l.extend([String::new(), "SCHEDULERS".into()]);
    let or = |said: String, otherwise: &str| if said.is_empty() { otherwise.to_string() } else { said };
    let schedulers = t.schedulers.iter().map(|s| [s.label.clone(), s.kind.clone(), sched_source(s), or(s.ops.clone(), "any"), or(s.args.join(" "), "-"), s.note.clone()]);
    l.extend(table(&["label", "kind", "source", "ops", "args", "note"], &rows(schedulers), "  "));
    for s in &t.schedulers {
        let more = identity(&s.label, cells, false);
        if !more.is_empty() {
            l.push(format!("  {}: {more}", s.label));
        }
        l.extend(s.sha256.iter().map(|(path, hash)| format!("  {}: pinned {path} sha256 {}", s.label, head(hash, 16))));
    }
    l.extend(across_text(across));
    for c in cells {
        l.push(String::new());
        l.extend(cell_section(c, t, rig));
    }
    l.join("\n") + "\n"
}

fn md_table(headers: &[&str], rows: &[Vec<String>]) -> Vec<String> {
    let cell = |c: &String| Some(c.replace('|', "\\|").replace('\n', " ")).filter(|c| !c.is_empty()).unwrap_or_else(|| " ".into());
    let mut out = vec![format!("| {} |", headers.join(" | ")), format!("|{}|", vec!["---"; headers.len()].join("|"))];
    out.extend(rows.iter().map(|row| format!("| {} |", row.iter().map(cell).collect::<Vec<_>>().join(" | "))));
    out
}

/// The report's summary as Markdown, to post where the ticket lives.
pub fn markdown(t: &Ticket, cells: &[Judged], across: &[Across], note: &str) -> String {
    let mut l = vec![format!("### vm-matrix: {}", if t.url.is_empty() { t.id.clone() } else { format!("[{}]({})", t.id, t.url) }), String::new()];
    if !t.title.is_empty() {
        l.extend([t.title.clone(), String::new()]);
    }
    if !note.is_empty() {
        l.extend([format!("Narrowed to {note}; summary.md covers the whole matrix."), String::new()]);
    }
    let count = |verdict: &str| cells.iter().filter(|c| c.verdict == verdict).count();
    let rest: Vec<String> = VERDICTS[1..].iter().filter(|verdict| count(verdict) > 0).map(|verdict| format!("{} {verdict}", count(verdict))).collect();
    let tail = match rest.split_last() {
        None => String::new(),
        Some((only, [])) => format!("; {only}"),
        Some((last, more)) => format!("; {} and {last}", more.join(", ")),
    };
    l.extend([format!("**Result:** {} of {} cells MATCH the ticket's expectations{tail}.", count(MATCH), cells.len()), String::new(), "#### Kernels".into(), String::new()]);
    let kernels = t.kernels.iter().map(|k| [k.label.clone(), releases(&k.label, cells), kernel_commit(k, cells), kernel_source(k), k.note.clone()]);
    l.extend(md_table(&["label", "release", "commit", "source", "note"], &rows(kernels)));
    l.extend([String::new(), "#### Schedulers".into(), String::new()]);
    let or_any = |ops: &str| if ops.is_empty() { "any".to_string() } else { ops.to_string() };
    let schedulers = t.schedulers.iter().map(|s| [s.label.clone(), s.kind.clone(), sched_source(s), identity(&s.label, cells, false), or_any(&s.ops), s.note.clone()]);
    l.extend(md_table(&["label", "kind", "source", "build identity", "ops", "note"], &rows(schedulers)));
    l.extend([String::new(), "#### Matrix".into(), String::new()]);
    let fields = judged_in(t);
    let matrix = cells.iter().map(|c| {
        let e = c.judged();
        let ran = [c.kernel.clone(), c.scheduler.clone(), format!("**{}**", c.verdict)];
        ran.into_iter().chain(fields.iter().map(|field| phase_cell(e, field))).chain([cell_notes(c)]).collect()
    });
    l.extend(md_table(&[&["kernel", "scheduler", "verdict"], fields.as_slice(), &["notes"]].concat(), &matrix.collect::<Vec<_>>()));
    let errors: Vec<(&Judged, &(String, Vec<String>))> = cells.iter().filter_map(|c| c.judged().map(|e| (c, e))).flat_map(|(c, e)| e.error_lines.iter().map(move |lines| (c, lines))).collect();
    if !errors.is_empty() {
        l.extend([String::new(), "#### Failing programs".into(), String::new(), "```".into()]);
        for (c, (prog, lines)) in errors {
            l.push(format!("{} / {} / {prog}", c.kernel, c.scheduler));
            l.extend(lines.iter().map(|line| format!("  {}", line.trim())));
        }
        l.push("```".into());
    }
    l.extend(across_markdown(across));
    l.join("\n") + "\n"
}

/// A written report's header and matrix, for the terminal.
pub fn overview(report: &str) -> String {
    let blocks: Vec<&str> = report.split("\n\n").take(2).collect();
    format!("{}\n", blocks.join("\n\n").trim_end())
}

/// What a report's two files are named by `tag`, which names a narrowed
/// report so the whole matrix's are never written over by a part's.
pub fn files(t: &Ticket, tag: &str, rig: &Rig) -> (PathBuf, PathBuf) {
    let dir = cells::ticket_dir(t, rig);
    let suffix = if tag.is_empty() { String::new() } else { format!("-{}", slug(tag)) };
    (dir.join(format!("report{suffix}.txt")), dir.join(format!("summary{suffix}.md")))
}

/// Where the whole comparison across `kernel`'s schedulers is kept, beside
/// the report `tag` names and never over another report's.
pub fn compared_file(t: &Ticket, tag: &str, kernel: &str, rig: &Rig) -> PathBuf {
    let suffix = if tag.is_empty() { String::new() } else { format!("-{}", slug(tag)) };
    cells::ticket_dir(t, rig).join(format!("compare-{}{suffix}.json", slug(kernel)))
}

/// A report that was written.
pub struct Written {
    pub text: PathBuf,
    pub summary: PathBuf,
    /// What the terminal is shown of it.
    pub overview: String,
    pub cells: Vec<Judged>,
}

impl Written {
    /// Every cell is a MATCH, and there is one.
    pub fn all_match(&self) -> bool {
        !self.cells.is_empty() && self.cells.iter().all(|c| c.verdict == MATCH)
    }
}

/// Judge every cell of `t` on the runs the rig keeps and write the report
/// and its summary beside them, each kernel's schedulers that left
/// recordings compared by `compare`.
pub fn build(t: &Ticket, tag: &str, note: &str, rig: &Rig, me: &User, compare: &dyn Fn(&Recorded) -> Across) -> io::Result<Written> {
    let cells = judged(t, rig);
    let across: Vec<Across> = recorded(&cells).iter().map(compare).collect();
    let (text_at, summary_at) = files(t, tag, rig);
    let report = text(t, &cells, &across, note, &log::dated(), rig);
    rig::write_whole(&text_at, report.as_bytes(), me)?;
    rig::write_whole(&summary_at, markdown(t, &cells, &across, note).as_bytes(), me)?;
    Ok(Written { text: text_at, summary: summary_at, overview: overview(&report), cells })
}
