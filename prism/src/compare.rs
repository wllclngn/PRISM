//! prism compare: The comparison across arms and its command line.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use prism_bench::rounds::Manifest;
use prism_capture::compare::{self as pc, Ask, Axis, Pairs, Scan};
use prism_core::log::{self, Level};
use prism_core::tools::{self, SUBLIMATION};

use crate::words::{self, Flag};
use crate::{Ends, Stop};

const USAGE_HEAD: &str = "usage: prism compare [OPTIONS] [PATH...]
       prism compare --rounds DIR

  the comparison across arms: Each PATH a .prom file or a directory of them, read as montauk's
  rows, one a run and series. The runs are grouped along an axis and compared cell by cell, a
  cell a metric with the labels beside the axis, and every statistic is sublimation's.

options:";

const USAGE_TAIL: &str = "
exit status: 0 with an answer, 1 when no row is read or montauk or sublimation fails, and 2
for a usage or setup error.";

pub struct Opts {
    /// The folder of a pass in rounds, which is read alone.
    rounds: Option<PathBuf>,
    paths: Vec<PathBuf>,
    ask: Ask,
    metric: Option<String>,
    trajectory: bool,
    scan: Scan,
    json: bool,
    /// The floor the line sets, where it sets one.
    pub floor: Option<Level>,
}

/// The line as it is typed: What it asks, and the axis it names, by a label
/// or by groups, ahead of that axis's place in what it asks.
struct Typed {
    o: Opts,
    by: Option<String>,
    groups: Vec<(String, Vec<PathBuf>)>,
}

/// Every option, in the usage text's order, with whether a read of a pass's
/// rounds takes it beside --rounds.
const FLAGS: &[Flag<Typed, bool>] = &[
    Flag::valued(&["--by"], false, |t, v| if v.is_empty() { Err("--by takes a label's name".into()) } else { words::set(&mut t.by, v) }, "      --by LABEL              the axis: scheduler unless given, capture, version, commit or
                              any label's name, a series' own, one its run's _info holds,
                              as kernel, or one its arm's own prism_arm does, as tree"),
    Flag::valued(&["--group"], false, group, "      --group NAME=PATH       a named group of runs in place of --by and PATH, a file or a
                              directory; repeatable, and a name given again adds a run to it"),
    Flag::valued(&["--metric"], false, |t, v| words::set(&mut t.o.metric, v), "      --metric SUBSTR         the metrics whose name holds SUBSTR and no other"),
    Flag::valued(&["--drop-label"], false, |t, v| if v.is_empty() { Err("--drop-label takes a label's name".into()) } else { words::add(&mut t.o.ask.drop, v) }, "      --drop-label LABEL      leave LABEL out of every cell, as version and commit between
                              two builds; repeatable, and refused where a run would count twice"),
    Flag::valued(&["--pairs"], false, |t, v| words::set(&mut t.o.ask.pairs, Pairs::named(&v).ok_or_else(|| format!("--pairs {v}: all, adjacent or vs-best"))?), "      --pairs WHICH           all, adjacent or vs-best: adjacent along versions and captures
                              unless given, and all otherwise"),
    Flag::alone(&["--higher-better"], false, |t| t.o.ask.higher_better = true, "      --higher-better         the larger value is the better one"),
    Flag::valued(&["--seed"], false, |t, v| v.parse().map(|seed| t.o.ask.seed = seed).map_err(|_| format!("--seed {v}: a whole number")), "      --seed N                the seed the resampling starts from (default 1729)"),
    Flag::alone(&["--trajectory"], false, |t| t.o.trajectory = true, "      --trajectory            each metric scanned along the axis for the change points its
                              cells share, in place of the pairs"),
    Flag::valued(&["--perms"], false, |t, v| words::set(&mut t.o.scan.perms, v.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("--perms {v}: a whole number above 0"))?), "      --perms N               the scan's permutations (--trajectory)"),
    Flag::valued(&["--alpha"], false, |t, v| words::set(&mut t.o.scan.alpha, number("--alpha", v, |a| a > 0.0 && a < 1.0, "a number between 0 and 1")?), "      --alpha A               the scan's significance level (--trajectory)"),
    Flag::valued(&["--min-effect"], false, |t, v| words::set(&mut t.o.scan.min_effect, number("--min-effect", v, |e| e >= 0.0, "a number, 0 or above")?), "      --min-effect E          the least effect a change point holds (--trajectory)"),
    Flag::valued(&["--rounds"], true, |t, v| words::set(&mut t.o.rounds, PathBuf::from(v)), "      --rounds DIR            the rounds of a pass that prism bench --rounds ran, read as the
                              pass reads them at its end: DIR is the folder its ROUNDS line
                              names, which holds each round as it ended, so a pass that was
                              stopped is read over the rounds it finished. Alone"),
    Flag::alone(&["--json"], false, |t| t.o.json = true, "      --json                  one JSON document on stdout"),
    Flag::alone(&["-q", "--quiet"], true, |t| t.o.floor = Some(Level::Warn), "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], true, |t| t.o.floor = Some(Level::Debug), "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], true, "  -h, --help                  this text"),
];

fn group(t: &mut Typed, spec: String) -> Result<(), String> {
    let (name, path) = match spec.split_once('=') {
        Some((name, path)) if !name.is_empty() && !path.is_empty() => (name.to_string(), PathBuf::from(path)),
        _ => return Err(format!("--group {spec}: write NAME=PATH")),
    };
    match t.groups.iter_mut().find(|(n, _)| *n == name) {
        Some((_, held)) => held.push(path),
        None => t.groups.push((name, vec![path])),
    }
    Ok(())
}

/// `v` where it is a number that `holds`, as sublimation is handed it.
fn number(flag: &str, v: String, holds: fn(f64) -> bool, what: &str) -> Result<String, String> {
    match v.parse::<f64>() {
        Ok(n) if holds(n) => Ok(v),
        _ => Err(format!("{flag} {v}: {what}")),
    }
}

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TAIL}", words::lines(FLAGS))
}

fn parse(args: &[OsString]) -> Result<Option<Opts>, String> {
    let o = Opts { rounds: None, paths: Vec::new(), ask: Ask::by("scheduler"), metric: None, trajectory: false, scan: Scan::default(), json: false, floor: None };
    let mut t = Typed { o, by: None, groups: Vec::new() };
    // The first word given that a read of a pass's rounds does not take.
    let mut other: Option<String> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            t.o.paths.push(PathBuf::from(arg));
            continue;
        };
        let read = words::read(FLAGS, text, &mut args, &mut t)?;
        if !read.is_some_and(|flag| flag.takes) {
            other.get_or_insert_with(|| words::option(text).0.to_string());
        }
        match read {
            Some(flag) if flag.helps() => return Ok(None),
            Some(_) => {}
            None if text.starts_with('-') && text != "-" => return Err(format!("unknown option {}", words::option(text).0)),
            None => t.o.paths.push(PathBuf::from(text)),
        }
    }
    let Typed { mut o, by, groups } = t;
    if o.rounds.is_some() {
        return match other {
            Some(other) => Err(format!("--rounds reads a pass as the pass reads itself, and takes no {other} beside it")),
            None => Ok(Some(o)),
        };
    }
    if o.trajectory && o.ask.pairs.is_some() {
        return Err("--pairs compares groups and --trajectory scans along them: give one".into());
    }
    if !o.trajectory && o.scan != Scan::default() {
        return Err("--perms, --alpha and --min-effect are --trajectory's".into());
    }
    match (by, groups.is_empty(), o.paths.first()) {
        (Some(_), false, _) => return Err("--by and --group are two axes: give one".into()),
        (None, false, Some(path)) => return Err(format!("--group names every file read, and {} is in no group", path.display())),
        (_, true, None) => return Err("no PATH given".into()),
        (None, false, None) => {
            o.paths = groups.iter().flat_map(|(_, held)| held.iter().cloned()).collect();
            o.ask.axis = Axis::Group(groups);
        }
        (by, true, Some(_)) => {
            if let Some(label) = by {
                o.ask.axis = Ask::by(&label).axis;
            }
        }
    }
    Ok(Some(o))
}

/// What prism compare was asked, or the stop once the usage is printed.
pub fn parsed(args: &[OsString]) -> Result<Opts, Stop> {
    words::asked("prism compare", &usage(), parse(args))
}

/// montauk's rows of the files at or under `paths` that a comparison reads:
/// All but each arm's build, which is no reading.
pub fn readings(montauk: &OsStr, paths: &[PathBuf], metric: Option<&str>) -> Result<Vec<pc::Row>, String> {
    Ok(pc::rows(montauk, paths, metric)?.into_iter().filter(|row| row.metric != prism_bench::BUILD).collect())
}

/// What was read, said once: The rows left out for want of the axis, and
/// the files read with what was asked of them.
fn said(files: usize, by: &str, asked: &str, skipped: usize) {
    if skipped > 0 {
        log::info(format!("{skipped} series left out: no {by} on them"));
    }
    log::info(format!("{files} file(s) by {by}, {asked}"));
}

/// The rounds of the pass whose folder is `dir`, read and kept there: Its
/// exit code.
fn rounds(dir: &Path, montauk: &Path) -> Ends {
    let manifest = Manifest::read(dir).map_err(crate::setup_error)?;
    let me = crate::invoking()?;
    let text = crate::rounds::read(dir, &manifest, montauk, &me).map_err(|e| crate::failed(format!("the rounds' read: {e}")))?;
    crate::print_out(text.trim_end());
    Ok(0)
}

/// prism compare.
pub fn run(o: &Opts) -> Ends {
    let montauk = tools::montauk("prism compare reads its rows").map_err(crate::setup_error)?;
    if tools::on_path(SUBLIMATION).is_none() {
        return Err(crate::setup_error("prism compare takes its statistics from sublimation, and sublimation is not on PATH"));
    }
    if let Some(dir) = &o.rounds {
        return rounds(dir, &montauk);
    }
    if let Some(gone) = o.paths.iter().find(|p| !p.exists()) {
        return Err(crate::setup_error(format!("{}: no such file or directory", gone.display())));
    }
    let rows = pc::informed(readings(montauk.as_os_str(), &o.paths, o.metric.as_deref()).map_err(crate::failed)?, &o.ask);
    if let Some(why) = pc::refusal(&rows, &o.ask) {
        return Err(crate::setup_error(why));
    }
    let axis = o.ask.axis.name();
    let (answered, written) = if o.trajectory {
        let t = pc::trajectories(&rows, &o.ask, &o.scan).map_err(crate::failed)?;
        said(t.files, &t.by, "scanned along it", t.skipped);
        if t.metrics.is_empty() {
            log::warn(format!("no metric holds two {axis} values, so there is nothing to scan along"));
        }
        (!t.metrics.is_empty(), if o.json { pc::trajectory_document(&t) } else { pc::trajectory_text(&t) })
    } else {
        let c = pc::compared(&rows, &o.ask).map_err(crate::failed)?;
        said(c.files, &c.by, &format!("{} the better", c.better), c.skipped);
        for warning in &c.warnings {
            log::warn(warning);
        }
        if c.metrics.is_empty() {
            log::warn(format!("no row to compare by {axis}"));
        }
        (!c.metrics.is_empty(), if o.json { pc::document(&c) } else { pc::comparison_text(&c) })
    };
    if !answered && !o.json {
        return Ok(1);
    }
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{written}");
    let _ = out.flush();
    Ok(if answered { 0 } else { 1 })
}
