//! prism compare: The comparison across arms, its command line and the
//! document it writes under --json.

use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use prism_bench::rounds::Manifest;
use prism_capture::compare::{self as pc, Ask, Axis, Cell, Compared, Pairs, Scan, Trajectories};
use prism_core::log::{self, Level};
use prism_core::tools::{self, SUBLIMATION};
use prism_core::user::User;

use crate::json::Json;
use crate::words;

const USAGE: &str = "usage: prism compare [OPTIONS] [PATH...]
       prism compare --rounds DIR

  the comparison across arms: Each PATH a .prom file or a directory of them, read as montauk's
  rows, one a run and series. The runs are grouped along an axis and compared cell by cell, a
  cell a metric with the labels beside the axis, and every statistic is sublimation's.

options:
      --by LABEL              the axis: scheduler unless given, capture, version, commit or
                              any label's name
      --group NAME=PATH       a named group of runs in place of --by and PATH, a file or a
                              directory; repeatable, and a name given again adds a run to it
      --metric SUBSTR         the metrics whose name holds SUBSTR and no other
      --drop-label LABEL      leave LABEL out of every cell, as version and commit between
                              two builds; repeatable, and refused where a run would count twice
      --pairs WHICH           all, adjacent or vs-best: adjacent along versions and captures
                              unless given, and all otherwise
      --higher-better         the larger value is the better one
      --seed N                the seed the resampling starts from (default 1729)
      --trajectory            each metric scanned along the axis for the change points its
                              cells share, in place of the pairs
      --perms N               the scan's permutations (--trajectory)
      --alpha A               the scan's significance level (--trajectory)
      --min-effect E          the least effect a change point holds (--trajectory)
      --rounds DIR            the rounds of a pass that prism bench --rounds ran, read as the
                              pass reads them at its end: DIR is the folder its ROUNDS line
                              names, which holds each round as it ended, so a pass that was
                              stopped is read over the rounds it finished. Alone
      --json                  one JSON document on stdout
  -q, --quiet                 warnings and errors only
  -v, --verbose               debug lines too
  -h, --help                  this text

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
}

fn parse(args: &[OsString]) -> Result<Option<Opts>, String> {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut by: Option<String> = None;
    let mut groups: Vec<(String, Vec<PathBuf>)> = Vec::new();
    let mut ask = Ask::by("scheduler");
    let mut o = Opts { rounds: None, paths: Vec::new(), ask: ask.clone(), metric: None, trajectory: false, scan: Scan::default(), json: false };
    // The first option given that a read of a pass's rounds does not take.
    let mut other: Option<String> = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            paths.push(PathBuf::from(arg));
            continue;
        };
        let (flag, written) = words::option(text);
        let mut value = |name: &str| words::value(name, written, &mut args);
        let number = |flag: &str, v: String, holds: fn(f64) -> bool, what: &str| match v.parse::<f64>() {
            Ok(n) if holds(n) => Ok(v),
            _ => Err(format!("{flag} {v}: {what}")),
        };
        if !["-h", "--help", "-q", "--quiet", "-v", "--verbose", "--rounds"].contains(&flag) {
            other.get_or_insert_with(|| flag.to_string());
        }
        match flag {
            "-h" | "--help" => return Ok(None),
            "-q" | "--quiet" => log::set_floor(Level::Warn),
            "-v" | "--verbose" => log::set_floor(Level::Debug),
            "--rounds" => o.rounds = Some(PathBuf::from(value(flag)?)),
            "--json" => o.json = true,
            "--by" => by = Some(value(flag)?).filter(|l| !l.is_empty()).ok_or("--by takes a label's name")?.into(),
            "--group" => {
                let spec = value(flag)?;
                let (name, path) = match spec.split_once('=') {
                    Some((name, path)) if !name.is_empty() && !path.is_empty() => (name.to_string(), PathBuf::from(path)),
                    _ => return Err(format!("--group {spec}: write NAME=PATH")),
                };
                match groups.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, held)) => held.push(path),
                    None => groups.push((name, vec![path])),
                }
            }
            "--metric" => o.metric = Some(value(flag)?),
            "--drop-label" => match value(flag)? {
                label if label.is_empty() => return Err("--drop-label takes a label's name".into()),
                label => ask.drop.push(label),
            },
            "--pairs" => {
                let which = value(flag)?;
                ask.pairs = Some(Pairs::named(&which).ok_or_else(|| format!("--pairs {which}: all, adjacent or vs-best"))?);
            }
            "--higher-better" => ask.higher_better = true,
            "--seed" => {
                let seed = value(flag)?;
                ask.seed = seed.parse().map_err(|_| format!("--seed {seed}: a whole number"))?;
            }
            "--trajectory" => o.trajectory = true,
            "--perms" => {
                let perms = value(flag)?;
                o.scan.perms = Some(perms.parse().ok().filter(|n| *n > 0).ok_or_else(|| format!("--perms {perms}: a whole number above 0"))?);
            }
            "--alpha" => o.scan.alpha = Some(number(flag, value(flag)?, |a| a > 0.0 && a < 1.0, "a number between 0 and 1")?),
            "--min-effect" => o.scan.min_effect = Some(number(flag, value(flag)?, |e| e >= 0.0, "a number, 0 or above")?),
            f if f.starts_with('-') && f != "-" => return Err(format!("unknown option {f}")),
            path => paths.push(PathBuf::from(path)),
        }
    }
    if o.rounds.is_some() {
        return match other {
            Some(other) => Err(format!("--rounds reads a pass as the pass reads itself, and takes no {other} beside it")),
            None => Ok(Some(o)),
        };
    }
    if o.trajectory && ask.pairs.is_some() {
        return Err("--pairs compares groups and --trajectory scans along them: give one".into());
    }
    if !o.trajectory && o.scan != Scan::default() {
        return Err("--perms, --alpha and --min-effect are --trajectory's".into());
    }
    match (by, groups.is_empty(), paths.first()) {
        (Some(_), false, _) => return Err("--by and --group are two axes: give one".into()),
        (None, false, Some(path)) => return Err(format!("--group names every file read, and {} is in no group", path.display())),
        (_, true, None) => return Err("no PATH given".into()),
        (None, false, None) => {
            o.paths = groups.iter().flat_map(|(_, held)| held.iter().cloned()).collect();
            ask.axis = Axis::Group(groups);
        }
        (by, true, Some(_)) => {
            o.paths = paths;
            if let Some(label) = by {
                ask.axis = Ask::by(&label).axis;
            }
        }
    }
    o.ask = ask;
    Ok(Some(o))
}

/// What prism compare was asked, or the exit code once the usage is printed.
pub fn parsed(args: &[OsString]) -> Result<Opts, i32> {
    match parse(args) {
        Ok(Some(o)) => Ok(o),
        Ok(None) => {
            println!("{USAGE}");
            Err(0)
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "prism compare: {e}\n\n{USAGE}");
            Err(2)
        }
    }
}

fn num(v: Option<f64>) -> Json {
    v.map_or(Json::Null, Json::Num)
}

fn count(n: u64) -> Json {
    i64::try_from(n).map_or_else(|_| Json::str(n.to_string()), Json::Int)
}

fn labels(of: &[(String, String)]) -> Json {
    Json::obj(of.iter().map(|(k, v)| (k.as_str(), Json::str(v))))
}

fn cell_document(c: &Compared, cell: &Cell) -> Json {
    let groups = cell.groups.iter().map(|g| {
        Json::obj([
            ("group", Json::str(&g.group)),
            ("n", count(g.n)),
            ("mean", num(g.mean)),
            ("median", num(g.median)),
            ("min", num(g.min)),
            ("max", num(g.max)),
            ("values", Json::Arr(g.values.iter().map(|v| Json::Num(*v)).collect())),
            ("mcb", Json::opt_str(g.mcb.as_deref())),
        ])
    });
    let pairs = cell.pairs.iter().map(|p| {
        Json::obj([
            ("a", Json::str(&p.a)),
            ("b", Json::str(&p.b)),
            ("cliff", num(p.cliff)),
            ("magnitude", Json::opt_str(p.magnitude.as_deref())),
            ("mw_p", num(p.mw_p)),
            ("perm_p", num(p.perm_p)),
            ("power_n", p.power_n.map_or(Json::Null, count)),
            ("power_censored", Json::Bool(p.power_censored)),
        ])
    });
    let howell = |all: &Vec<pc::Howell>| Json::Arr(all.iter().map(|h| Json::obj([("a", Json::str(&h.a)), ("b", Json::str(&h.b)), ("p", num(h.p))])).collect());
    Json::obj([
        ("cell", Json::str(cell.name())),
        ("labels", labels(&cell.labels)),
        ("groups", Json::Arr(groups.collect())),
        ("rank", if c.ranked(cell) { Json::Arr(cell.rank().into_iter().map(Json::str).collect()) } else { Json::Null }),
        ("compared", Json::Bool(cell.groups.len() > 1)),
        ("pairs", Json::Arr(pairs.collect())),
        ("games_howell", cell.games_howell.as_ref().map_or(Json::Null, howell)),
    ])
}

/// montauk's rows of the files at or under `paths` that a comparison reads:
/// All but each arm's build, which is no reading.
pub fn readings(montauk: &OsStr, paths: &[PathBuf], metric: Option<&str>) -> Result<Vec<pc::Row>, String> {
    Ok(pc::rows(montauk, paths, metric)?.into_iter().filter(|row| row.metric != prism_bench::BUILD).collect())
}

/// A comparison as one document: What was asked, each warning, and each
/// metric's cells with a cell's labels as an object beside its name.
pub fn document(c: &Compared) -> Json {
    let metrics = c.metrics.iter().map(|m| {
        Json::obj([("metric", Json::str(&m.metric)), ("cells", Json::Arr(m.cells.iter().map(|cell| cell_document(c, cell)).collect()))])
    });
    Json::obj([
        ("schema_version", Json::Int(1)),
        (
            "compare",
            Json::obj([
                ("files", count(c.files as u64)),
                ("by", Json::str(&c.by)),
                ("better", Json::str(c.better)),
                ("pairs", Json::str(c.pairs)),
                ("seed", count(c.seed)),
                ("skipped", count(c.skipped as u64)),
                ("warnings", Json::Arr(c.warnings.iter().map(Json::str).collect())),
                ("metrics", Json::Arr(metrics.collect())),
            ]),
        ),
    ])
}

fn trajectory_document(t: &Trajectories) -> Json {
    let metrics = t.metrics.iter().map(|along| {
        let scan = &along.trajectory;
        let jumps = scan.jumps.iter().map(|j| {
            let top = j.top.iter().map(|m| Json::obj([("cell", Json::str(&m.cell)), ("labels", labels(&m.labels)), ("cliff", num(m.cliff))]));
            Json::obj([
                ("from", Json::str(&j.from)),
                ("to", Json::str(&j.to)),
                ("range", Json::Arr(j.range.iter().map(Json::str).collect())),
                ("p_dense", num(j.p_dense)),
                ("p_sparse", num(j.p_sparse)),
                ("cells_moved", count(j.cells_moved)),
                ("cells_total", count(j.cells_total)),
                ("effect", num(j.effect)),
                ("top", Json::Arr(top.collect())),
            ])
        });
        Json::obj([
            ("metric", Json::str(&along.metric)),
            ("segments", Json::Arr(scan.segments.iter().map(Json::str).collect())),
            ("cells", count(scan.cells)),
            ("perms", count(scan.perms)),
            ("alpha", num(scan.alpha)),
            ("min_effect", num(scan.min_effect)),
            ("shape", Json::opt_str(scan.shape.as_deref())),
            ("jumps", Json::Arr(jumps.collect())),
        ])
    });
    Json::obj([
        ("schema_version", Json::Int(1)),
        (
            "trajectory",
            Json::obj([
                ("files", count(t.files as u64)),
                ("by", Json::str(&t.by)),
                ("seed", count(t.seed)),
                ("skipped", count(t.skipped as u64)),
                ("metrics", Json::Arr(metrics.collect())),
            ]),
        ),
    ])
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
fn rounds(dir: &Path, montauk: &Path) -> i32 {
    let manifest = match Manifest::read(dir) {
        Ok(manifest) => manifest,
        Err(e) => return crate::setup_error(e),
    };
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => return crate::setup_error(format!("the invoking user: {e}")),
    };
    match crate::rounds::read(dir, &manifest, montauk, &me) {
        Ok(text) => {
            crate::print_out(text.trim_end());
            0
        }
        Err(e) => {
            log::error(format!("the rounds' read: {e}"));
            1
        }
    }
}

/// prism compare: Its exit code.
pub fn run(o: &Opts) -> i32 {
    let Some(montauk) = tools::on_path("montauk") else {
        return crate::setup_error("prism compare reads montauk's rows, and montauk is not on PATH");
    };
    if tools::on_path(SUBLIMATION).is_none() {
        return crate::setup_error("prism compare takes its statistics from sublimation, and sublimation is not on PATH");
    }
    if let Some(dir) = &o.rounds {
        return rounds(dir, &montauk);
    }
    if let Some(gone) = o.paths.iter().find(|p| !p.exists()) {
        return crate::setup_error(format!("{}: no such file or directory", gone.display()));
    }
    let rows = match readings(montauk.as_os_str(), &o.paths, o.metric.as_deref()) {
        Ok(rows) => rows,
        Err(e) => {
            log::error(e);
            return 1;
        }
    };
    if let Some(why) = pc::refusal(&rows, &o.ask) {
        return crate::setup_error(why);
    }
    let failed = |e: String| {
        log::error(e);
        1
    };
    let axis = o.ask.axis.name();
    let (answered, written) = if o.trajectory {
        let t = match pc::trajectories(&rows, &o.ask, &o.scan) {
            Ok(t) => t,
            Err(e) => return failed(e),
        };
        said(t.files, &t.by, "scanned along it", t.skipped);
        if t.metrics.is_empty() {
            log::warn(format!("no metric holds two {axis} values, so there is nothing to scan along"));
        }
        (!t.metrics.is_empty(), if o.json { trajectory_document(&t).render() } else { pc::trajectory_text(&t) })
    } else {
        let c = match pc::compared(&rows, &o.ask) {
            Ok(c) => c,
            Err(e) => return failed(e),
        };
        said(c.files, &c.by, &format!("{} the better", c.better), c.skipped);
        for warning in &c.warnings {
            log::warn(warning);
        }
        if c.metrics.is_empty() {
            log::warn(format!("no row to compare by {axis}"));
        }
        (!c.metrics.is_empty(), if o.json { document(&c).render() } else { pc::text(&c) })
    };
    if !answered && !o.json {
        return 1;
    }
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{written}");
    let _ = out.flush();
    if answered { 0 } else { 1 }
}
