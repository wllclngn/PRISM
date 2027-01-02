//! The one report a bench prints and the one emitter of its metrics, both
//! read from the bench's file: A table a cell, a row an arm and a column a
//! reading, and a prom an iteration, each metric prism_BENCH_*.

use std::collections::{BTreeMap, BTreeSet};

use prism_core::table::{self, left, right};
use prism_core::tools::{self, MONTAUK};

use crate::results::{ArmResult, Build, CellResult, Counted, Draw, Iteration, Mapped, Readings};
use crate::spec::{Arm, Bench, Cell, Columns, DrawReading, Reading};
use crate::stats::Value;

/// What a report says of the run beside its readings.
pub struct Meta<'a> {
    pub version: &'a str,
    /// What the head says ahead of the operator's labels, each a header
    /// line: When the run began, and what it ran on.
    pub head: &'a [(String, String)],
    /// The Linux release of the machine the cells ran on, the box's or a
    /// guest's own: The kernel of each .prom's _info, left out where none
    /// was read.
    pub kernel: &'a str,
    pub iterations: usize,
    pub max_cpus: usize,
    /// The cells the run ran, in the bench's order.
    pub cells: &'a [&'a Cell],
    /// Whether --cells named them, short of the whole bench.
    pub subset: bool,
    /// The command line's variables.
    pub vars: &'a [(String, String)],
    /// What the run says of itself beside them, each a header line: Its
    /// calibration and its stream.
    pub notes: &'a [(String, String)],
    /// The operator's labels on the run's _info, as --info gave them.
    pub info: &'a [(String, String)],
    /// Labels every row of an arm carries beside its scheduler and its
    /// width: What sets a run apart from every run without them, as a
    /// guest's kernel and its lay do from the box's.
    pub rows: &'a [(String, String)],
    /// The widths the run could not set, each with why: Nothing ran at them.
    pub not_run: &'a [(usize, String)],
    /// Whether two captures stand at like completeness, each unknown where
    /// its draw read none: What a comparison holds two arms' draws to.
    pub like: &'a dyn Fn(Option<f64>, Option<f64>) -> bool,
    /// The factor that check lets two captures' completeness stand apart by.
    pub like_within: f64,
}

fn shown(value: Option<&Value>, digits: usize, unit: &str) -> String {
    match value {
        Some(Value::Num(v)) => format!("{v:.digits$}{unit}"),
        _ => "--".into(),
    }
}

fn status(arm: &ArmResult, cell: &CellResult) -> &'static str {
    if cell.skipped.is_some() {
        "SKIPPED"
    } else if cell.held() {
        "OK"
    } else if arm.ejected.is_some() {
        "EJECTED"
    } else {
        "FAILED"
    }
}

fn found<'a>(readings: &'a Option<Readings>, name: &str) -> Option<&'a Value> {
    readings.as_ref().and_then(|rs| rs.iter().find(|(n, _)| n == name).map(|(_, v)| v))
}

/// A cell's pooled reading as its table shows it: A pooled mean with its
/// spread beside it, where two or more iterations read.
fn pooled(c: &CellResult, r: &Reading) -> String {
    let value = found(&c.pooled, &r.name);
    let said = match (value, c.spread.iter().find(|(n, _)| *n == r.name)) {
        (Some(Value::Num(v)), Some((_, sd))) => format!("{v:.d$} ±{sd:.d$}{}", r.unit, d = r.digits),
        _ => shown(value, r.digits, &r.unit),
    };
    out_of(said, &c.pooled, r)
}

/// The label of what else ran beside a cell's timed iterations.
const OTHER_WORK: &str = "OTHER WORK PEAK";

/// The iteration of a cell everything outside PRISM took the most of a CPU
/// during: A reading of the iterations stands on each of them, so the one
/// most disturbed is the one shown.
fn most_disturbed(c: &CellResult) -> Option<&Iteration> {
    c.iterations.get(c.disturbed?)
}

/// The most everything outside PRISM took of a CPU during any one of a
/// cell's iterations, as its table shows it.
fn other_work(c: &CellResult) -> String {
    match most_disturbed(c).and_then(|it| it.other_work) {
        Some(peak) => format!("{peak:.1}%"),
        None => "--".into(),
    }
}

/// What ran beside PRISM's work as a line lists it: Each by its name with
/// its share of one CPU, or, in a bench that redacts, how many there were,
/// each called `one` or `many` of them, and their shares alone.
fn busy_listed(busy: &[(String, f64)], redact: bool, (one, many): (&str, &str)) -> String {
    if !redact {
        let named: Vec<String> = busy.iter().map(|(name, pct)| format!("{name} {pct:.0}%")).collect();
        return named.join(", ");
    }
    let shares: Vec<String> = busy.iter().map(|(_, pct)| format!("{pct:.0}%")).collect();
    let n = shares.len();
    let listed = match shares.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => shares.join(""),
    };
    format!("{n} {}, {listed}", if n == 1 { one } else { many })
}

/// What the counter `series`, read by a label, gave over `arm`'s iterations
/// of a cell, as the line headed `label` says it: Each value that rose by
/// its name with its rise, summed over the iterations that read it and the
/// largest first, or none where none rose. A bench that redacts kept no
/// name, and its line says how much rose and under how many values. None
/// where no iteration read it.
fn counted(label: &str, arm: &str, c: &CellResult, series: &str, redact: bool) -> Option<String> {
    let read: Vec<&Counted> = c.iterations.iter().flat_map(|it| &it.counted).filter(|k| k.series == series).collect();
    let over = match read.len() {
        0 => return None,
        1 => String::new(),
        n => format!(", summed over {n} iterations"),
    };
    let rose = c.counted.iter().find(|k| k.series == series).map_or(&[][..], |k| k.rose.as_slice());
    let said = match rose {
        [] => "none".to_string(),
        [(_, sum), ..] if redact => {
            let most = read.iter().map(|k| k.rose.len()).max().unwrap_or(0);
            format!("{} under {most} unnamed", plain(*sum))
        }
        rose => rose.iter().map(|(name, rise)| format!("{name} {}", plain(*rise))).collect::<Vec<_>>().join(", "),
    };
    Some(format!("{label}, {arm}{over}: {said}"))
}

/// What an arm read of its scheduler's maps, under `head`: A row a field,
/// sublimation's describe of its samples, each of them every entry of the
/// map and, of a per-CPU map, every CPU's value of it; then a line for each
/// reason a field was not read, or not to the run's end, one reason many
/// fields share said once. Nothing where the run named none.
fn mapped(head: &str, read: &[Mapped]) -> Vec<String> {
    if read.is_empty() {
        return Vec::new();
    }
    let mut out = vec![head.to_string()];
    let rows: Vec<Vec<String>> = read
        .iter()
        .filter_map(|m| {
            let d = m.said.as_ref()?;
            let whole = [&d.min, &d.q25, &d.q50, &d.q75, &d.max].map(ToString::to_string);
            Some(std::iter::once(m.of.clone()).chain([d.n.to_string()]).chain(whole).chain([plain(d.mean), plain(d.stdev)]).collect())
        })
        .collect();
    if !rows.is_empty() {
        out.extend(table::report(&["FIELD", "N", "MIN", "Q25", "MEDIAN", "Q75", "MAX", "MEAN", "STDEV"], &rows));
    }
    let mut whys: Vec<(&str, Vec<&str>)> = Vec::new();
    for m in read {
        let Some(why) = m.unread.as_deref() else { continue };
        match whys.iter_mut().find(|(said, _)| *said == why) {
            Some((_, of)) => of.push(&m.of),
            None => whys.push((why, vec![&m.of])),
        }
    }
    out.extend(whys.iter().map(|(why, of)| format!("{}: not read: {why}", of.join(", "))));
    out
}

/// A reading as its table shows it, `said`, out of the reading it names
/// where it names one: 3/4.
fn out_of(said: String, readings: &Option<Readings>, r: &Reading) -> String {
    match &r.out_of {
        Some(total) if said != "--" => format!("{said}/{}", shown(found(readings, total), 0, "")),
        _ => said,
    }
}

fn widths_of(arms: &[ArmResult]) -> Vec<usize> {
    let mut seen = Vec::new();
    for a in arms {
        if !seen.contains(&a.cores) {
            seen.push(a.cores);
        }
    }
    seen
}

/// A header line: Its name, then the value from column 13.
pub fn head(name: &str, value: &str) -> String {
    format!("{:<12} {value}", format!("{name}:"))
}

/// One row of a rounds pass's paired table: Of the rounds whose cell held
/// both arms, those `b` read above `a`, below it and level with it, the rounds
/// that held one of the two and those withheld, a reading montauk took of two
/// captures at unlike completeness.
#[derive(Clone, Debug, PartialEq)]
pub struct PairCount {
    pub metric: String,
    pub cell: String,
    pub a: String,
    pub b: String,
    pub above: u64,
    pub below: u64,
    pub level: u64,
    pub lost: u64,
    pub withheld: u64,
}

/// How many rounds a direction needs before a sign test reads it: 2 * 0.5^6
/// is under 0.05, and 2 * 0.5^5 is not.
const SIGN_TEST_FLOOR: &str = "a sign test needs six untied rounds, all one way, for two-sided p < 0.05";

/// A rounds pass's paired table, each round read against itself: Every two
/// of `arms`, in field order, with their rows, and the rule that withholds a
/// round, `like` the factor two captures' completeness may stand apart by.
pub fn paired_table(rounds: usize, arms: &[String], rows: &[PairCount], like: f64) -> Vec<String> {
    if rows.is_empty() {
        return Vec::new();
    }
    let mut out = vec![
        format!("PAIRED BY ROUND  ({rounds} rounds, each read against itself)"),
        format!("  {SIGN_TEST_FLOOR}"),
        format!("  a reading of a draw's capture pairs only at like completeness, both known and within {like}x; past it the round is WITHHELD"),
    ];
    for (i, a) in arms.iter().enumerate() {
        for b in &arms[i + 1..] {
            let theirs: Vec<&PairCount> = rows.iter().filter(|r| r.a == *a && r.b == *b).collect();
            if theirs.is_empty() {
                continue;
            }
            out.push(String::new());
            out.push(format!(
                "  {a} against {b}: The rounds {b} read ABOVE {a}, BELOW it and LEVEL with it, the rounds that LOST one of the two and those WITHHELD"
            ));
            let counted = |r: &&PairCount| {
                let [above, below, level, lost, withheld] = [r.above, r.below, r.level, r.lost, r.withheld].map(|n| n.to_string());
                [above, below, level, lost, withheld, format!("{}  [{}]", r.metric, r.cell)]
            };
            let columns = [right(4, 0), right(1, 0), right(1, 0), right(1, 5), right(1, 0), left(2, 0)];
            out.extend(table::laid(&columns, &["ABOVE", "BELOW", "LEVEL", "LOST", "WITHHELD", "ROW"], &theirs.iter().map(counted).collect::<Vec<_>>()));
        }
    }
    out
}

/// An arm's k-th draw of a cell, where montauk recorded it.
fn recorded_draw<'a>(arm: &'a ArmResult, cell: &str, k: usize) -> Option<&'a Draw> {
    arm.cell(cell).and_then(|c| c.draws.get(k)).filter(|d| d.not_recorded.is_none())
}

/// One width's comparison, where the bench asks one and two arms or more
/// ran: A row a recorded draw and a column an arm, the bench's reading under
/// the field's first arm and under each other, each other's with what it
/// stands at against the first's, lower the better. Two captures at unlike
/// completeness keep their readings and lose what stands between them.
fn comparison(bench: &Bench, meta: &Meta, up: &[&ArmResult]) -> Vec<String> {
    let Some(asked) = &bench.comparison else { return Vec::new() };
    let Some(reading) = bench.draw_readings.iter().find(|r| r.name == asked.reading) else { return Vec::new() };
    let Some((first, others)) = up.split_first().filter(|(_, others)| !others.is_empty()) else { return Vec::new() };
    let traced = |d: Option<&Draw>, name: &str| d.and_then(|d| d.traced.iter().find(|(n, _)| n == name)).and_then(|(_, v)| *v);
    let said = |v: Option<f64>| shown(v.map(Value::Num).as_ref(), reading.digits, &reading.unit);
    let kept = |v: Option<f64>| v.map_or_else(|| "unknown".to_string(), |share| format!("{:.1}%", share * 100.0));
    let mut rows: Vec<Vec<String>> = Vec::new();
    for cell in meta.cells {
        let most = up.iter().filter_map(|a| a.cell(&cell.name)).map(|c| c.draws.len()).max().unwrap_or(0);
        for k in 0..most {
            let base = recorded_draw(first, &cell.name, k);
            let stood = traced(base, &asked.reading);
            let title = if most > 1 { format!("{}, DRAW {}", cell.title, k + 1) } else { cell.title.clone() };
            let mut row = vec![title, said(stood)];
            for arm in others {
                let theirs = recorded_draw(arm, &cell.name, k);
                let read = traced(theirs, &asked.reading);
                let (ours, its) = (traced(base, &asked.completeness), traced(theirs, &asked.completeness));
                row.push(match (stood, read) {
                    (Some(_), Some(_)) if !(meta.like)(ours, its) => format!("{} WITHHELD at {} against {}", said(read), kept(ours), kept(its)),
                    (Some(a), Some(b)) if a == b => format!("{} level", said(read)),
                    (Some(a), Some(b)) if a > 0.0 && b > 0.0 && b < a => format!("{} {:.1}x better", said(read), a / b),
                    (Some(a), Some(b)) if a > 0.0 && b > 0.0 => format!("{} {:.1}x worse", said(read), b / a),
                    _ => said(read),
                });
            }
            if row[1..].iter().any(|c| c != "--") {
                rows.push(row);
            }
        }
    }
    if rows.is_empty() {
        return Vec::new();
    }
    let reference = first.label();
    let mut out = vec![
        format!("COMPARISON  ({} of each recorded draw, lower the better: each arm against {reference})", reading.label),
        format!(
            "  what an arm stands at against {reference} is said only at like completeness, both captures' known and within {}x; past it that is WITHHELD and both readings stay",
            meta.like_within
        ),
    ];
    let mut header = vec!["DRAW".to_string(), reference];
    header.extend(others.iter().map(|a| a.label()));
    out.extend(table::report(&header, &rows));
    out
}

/// The families a prom holds of its draws' captures, as a comparison holds
/// them to like completeness: The family of each draw's completeness, the
/// capture's own `field`, where the bench reads it, and of every other
/// reading montauk takes of a capture.
pub fn captured(bench: &Bench, field: &str) -> (Option<String>, Vec<String>) {
    let (whole, read): (Vec<&DrawReading>, Vec<&DrawReading>) =
        bench.draw_readings.iter().partition(|r| r.capture.as_deref() == Some(field));
    let family = |r: &DrawReading| recorded_family(bench, &r.name);
    (whole.first().map(|r| family(r)), read.into_iter().map(family).collect())
}

/// The family a reading of a recorded draw takes in a prom, the cell a label.
fn recorded_family(bench: &Bench, name: &str) -> String {
    format!("prism_{}_recorded_{name}", bench.name)
}

/// The run's report.
pub fn text(bench: &Bench, meta: &Meta, arms: &[ArmResult]) -> String {
    let mut out = vec![format!("PRISM {}", bench.title)];
    out.extend(bench.credit.clone());
    out.push(head("PRISM", meta.version));
    out.extend(meta.head.iter().map(|(name, value)| head(name, value)));
    out.extend(meta.info.iter().map(|(k, v)| head(&k.to_uppercase(), v)));
    out.push(head("ITERATIONS", &meta.iterations.to_string()));
    out.push(head("MAX CPUS", &meta.max_cpus.to_string()));
    if meta.subset {
        let names: Vec<&str> = meta.cells.iter().map(|c| c.name.as_str()).collect();
        out.push(head("CELLS", &names.join(", ")));
    }
    for (name, value) in meta.vars {
        out.push(head(&name.to_uppercase(), value));
    }
    for (name, value) in meta.notes {
        out.push(head(name, value));
    }
    out.extend(builds(arms).into_iter().map(|(arm, build)| head("BUILD", &format!("{arm}: {}", build.said()))));
    let mut widths = widths_of(arms);
    widths.extend(meta.not_run.iter().map(|(n, _)| *n));
    widths.sort_unstable();
    widths.dedup();
    for cores in widths {
        let here: Vec<&ArmResult> = arms.iter().filter(|a| a.cores == cores).collect();
        out.push(String::new());
        out.push(format!("[{cores} CORES]"));
        if let Some((_, why)) = meta.not_run.iter().find(|(n, _)| *n == cores) {
            out.push(format!("not run: {why}"));
        }
        if !bench.scaled.is_empty() {
            let numbers: Vec<String> = bench.scaled.iter().map(|n| format!("{}={}", n.name, n.value(cores))).collect();
            out.push(format!("scaled: {}", numbers.join(", ")));
        }
        for arm in &here {
            if let Some(why) = &arm.not_up {
                out.push(format!("{}: did not come up: {why}", arm.label()));
            } else if let Some(said) = arm.out_of_run() {
                out.push(format!("{}: {said}", arm.label()));
            }
        }
        let up: Vec<&ArmResult> = here.iter().copied().filter(|a| a.ran()).collect();
        if up.is_empty() {
            continue;
        }
        if up.iter().any(|a| a.thermal.iter().any(Option::is_some)) {
            let rows: Vec<Vec<String>> = up
                .iter()
                .map(|a| vec![a.label(), shown(a.thermal[0].map(Value::Num).as_ref(), 0, ""), shown(a.thermal[1].map(Value::Num).as_ref(), 0, "")])
                .collect();
            out.push(String::new());
            out.extend(table::report(&["SCHEDULER", "START C", "END C"], &rows));
        }
        let compared = comparison(bench, meta, &up);
        if !compared.is_empty() {
            out.push(String::new());
            out.extend(compared);
        }
        for cell in meta.cells {
            let ran: Vec<(&ArmResult, &CellResult)> = up.iter().filter_map(|a| a.cell(&cell.name).map(|c| (*a, c))).collect();
            if ran.is_empty() {
                continue;
            }
            // A draw-only cell's readings are its draw's, under RECORDED.
            let labelled: Vec<&Reading> = cell.readings.iter().filter(|r| r.label.is_some() && !cell.draw_only).collect();
            let label = |r: &Reading| r.label.clone().unwrap_or_default();
            let beside: Vec<String> = ran.iter().map(|(_, c)| other_work(c)).collect();
            let beside = Some(beside).filter(|shares| shares.iter().any(|share| share != "--"));
            out.push(String::new());
            out.push(cell.title.clone());
            match bench.columns {
                Columns::Readings => {
                    let mut header = vec!["SCHEDULER".to_string(), "STATUS".to_string()];
                    header.extend(labelled.iter().map(|r| label(r)));
                    header.extend(beside.iter().map(|_| OTHER_WORK.to_string()));
                    let rows: Vec<Vec<String>> = ran
                        .iter()
                        .enumerate()
                        .map(|(at, (a, c))| {
                            let mut row = vec![a.label(), status(a, c).to_string()];
                            row.extend(labelled.iter().map(|r| pooled(c, r)));
                            row.extend(beside.iter().map(|shares| shares[at].clone()));
                            row
                        })
                        .collect();
                    out.extend(table::report(&header, &rows));
                }
                Columns::Arms => {
                    let mut header = vec!["READING".to_string()];
                    header.extend(ran.iter().map(|(a, _)| a.label()));
                    let status_row = std::iter::once("STATUS".to_string()).chain(ran.iter().map(|(a, c)| status(a, c).to_string()));
                    let mut rows: Vec<Vec<String>> = vec![status_row.collect()];
                    for r in &labelled {
                        let cells: Vec<String> = ran.iter().map(|(_, c)| pooled(c, r)).collect();
                        if cells.iter().any(|c| c != "--") {
                            rows.push(std::iter::once(label(r)).chain(cells).collect());
                        }
                    }
                    if let Some(shares) = beside {
                        rows.push(std::iter::once(OTHER_WORK.to_string()).chain(shares).collect());
                    }
                    out.extend(table::report(&header, &rows));
                }
            }
            // The programs behind each arm's peak, of the iteration it is of.
            for (a, c) in &ran {
                if let Some(it) = most_disturbed(c).filter(|it| !it.beside.is_empty()) {
                    out.push(format!("{OTHER_WORK}, {}: {}", a.label(), busy_listed(&it.beside, bench.redact, ("program", "programs"))));
                }
            }
            // What each counter read by a label gave, an arm a line.
            for counter in cell.counters.iter().filter(|k| k.each.is_some()) {
                let label = counter.label.as_deref().unwrap_or(&counter.series);
                out.extend(ran.iter().filter_map(|(a, c)| counted(label, &a.label(), c, &counter.series, bench.redact)));
            }
            // What each arm read of its scheduler's maps over its timed runs.
            for (a, c) in ran.iter().filter(|(_, c)| !c.mapped.is_empty()) {
                out.push(String::new());
                out.extend(mapped(&format!("MAPS OF {}, a sample a second over each timed run", a.label()), &c.mapped));
            }
            let kept: Vec<String> = ran
                .iter()
                .flat_map(|(a, c)| {
                    c.iterations.iter().enumerate().flat_map(move |(k, it)| {
                        it.outputs.iter().map(move |p| format!("{}, iteration {}: {}", a.label(), k + 1, p.display()))
                    })
                })
                .collect();
            if !kept.is_empty() {
                out.push(String::new());
                out.push("OUTPUT".into());
                out.extend(kept);
            }
            let most = ran.iter().map(|(_, c)| c.draws.len()).max().unwrap_or(0);
            for k in 0..most {
                let drawn: Vec<(&ArmResult, &Draw)> = ran.iter().filter_map(|(a, c)| c.draws.get(k).map(|d| (*a, d))).collect();
                out.push(String::new());
                out.extend(recorded(bench, cell, cores, (k, most), &drawn));
            }
        }
        let evented: Vec<&&ArmResult> = up.iter().filter(|a| !a.events.is_empty()).collect();
        if !evented.is_empty() {
            out.push(String::new());
            out.push("SCHED_EXT EVENTS AT STOP".into());
            for arm in evented {
                let mut events = arm.events.clone();
                events.sort();
                let words: Vec<String> = events.iter().map(|(k, v)| format!("{k}={v}")).collect();
                out.extend(wrapped(&format!("{}:", arm.label()), &words, 100));
            }
        }
        if let Some(a) = &bench.arm {
            out.extend(loads(a, &up));
        }
    }
    let failures: Vec<String> = meta
        .not_run
        .iter()
        .map(|(n, why)| format!("{n} cores: not run: {why}"))
        .chain(arms.iter().flat_map(|a| {
            let not_up = a.not_up.iter().map(move |why| format!("{} at {} cores: did not come up: {why}", a.label(), a.cores));
            let ejected = a.ejected.iter().map(move |why| format!("{} at {} cores: ejected: {why}", a.label(), a.cores));
            let draws = a.cells.iter().flat_map(move |c| {
                c.draws.iter().enumerate().flat_map(move |(k, d)| {
                    let which = if c.draws.len() > 1 { format!("draw {}", k + 1) } else { "draw".to_string() };
                    let not_recorded = d.not_recorded.iter().map(|why| format!("not recorded: {why}"));
                    not_recorded
                        .chain(d.failures.iter().cloned())
                        .map(move |f| format!("{} at {} cores, {} {which}: {f}", a.label(), a.cores, c.cell))
                })
            });
            let cells = a.cells.iter().flat_map(move |c| {
                let read = c.iterations.iter().enumerate().flat_map(move |(k, it)| {
                    it.failures.iter().map(move |f| format!("{} at {} cores, {} iteration {}: {f}", a.label(), a.cores, c.cell, k + 1))
                });
                read.chain(c.unpooled.iter().map(move |f| format!("{} at {} cores, {} pooled: {f}", a.label(), a.cores, c.cell)))
            });
            let loads = a.loads.iter().enumerate().flat_map(move |(i, l)| {
                l.failures.iter().map(move |f| format!("{} at {} cores, load {}: {f}", a.label(), a.cores, i + 1))
            });
            not_up.chain(ejected).chain(draws).chain(cells).chain(loads)
        }))
        .collect();
    if !failures.is_empty() {
        out.push(String::new());
        out.push("FAILURES".into());
        for f in failures {
            out.extend(f.lines().map(String::from));
        }
    }
    out.join("\n") + "\n"
}

/// A process's name as a line under a draw writes it. Both lines name what
/// ran before the recording began and is none of PRISM's own, so a montauk
/// among them is never the draw's recorder, the user's monitor for one, and
/// is called another, where the draw's header says where the recorder runs.
fn not_the_recorder(comm: &str) -> String {
    match comm {
        MONTAUK => format!("another {MONTAUK}"),
        other => other.to_string(),
    }
}

/// A served value at its plainest: A whole number bare, any other to the
/// digits its size leaves room for, with no zero trailing.
fn plain(v: f64) -> String {
    if v.fract() == 0.0 {
        return format!("{v:.0}");
    }
    let digits = match v.abs() {
        a if a >= 100.0 => 1,
        a if a >= 1.0 => 3,
        _ => 6,
    };
    format!("{v:.digits$}").trim_end_matches('0').trim_end_matches('.').to_string()
}

/// What the draws' recordings hold of the readings served to montauk's
/// providers, a scheduler's own among them: Under a line saying what a value
/// is, a table of a row a series and a column an arm whose recording holds
/// any, a series an arm's lacks reading --. Nothing where no recording holds
/// one.
fn served(took: &[(&ArmResult, &Draw)]) -> Vec<String> {
    let serving: Vec<(&ArmResult, &Draw)> = took.iter().copied().filter(|(_, d)| !d.served.is_empty()).collect();
    // A family's series stand together, in the order of their labels.
    let series: BTreeSet<(&str, &[(String, String)])> =
        serving.iter().flat_map(|(_, d)| d.served.iter().map(|s| (s.family.as_str(), s.labels.as_slice()))).collect();
    if series.is_empty() {
        return Vec::new();
    }
    let mut header = vec!["SERIES".to_string()];
    header.extend(serving.iter().map(|(a, _)| a.label()));
    let rows: Vec<Vec<String>> = series
        .into_iter()
        .map(|(family, labels)| {
            // The series as its provider writes it: The family, and its
            // labels in braces where it has any.
            let name = if labels.is_empty() {
                family.to_string()
            } else {
                let listed: Vec<String> = labels.iter().map(|(k, v)| format!("{k}=\"{v}\"")).collect();
                format!("{family}{{{}}}", listed.join(","))
            };
            let cells = serving
                .iter()
                .map(|(_, d)| d.served.iter().find(|s| s.family == family && s.labels == labels).map_or_else(|| "--".to_string(), |s| plain(s.value)));
            std::iter::once(name).chain(cells).collect()
        })
        .collect();
    std::iter::once("SERVED TO montauk OVER THE RECORDING: A _total ITS RISE, ANY OTHER ITS MEAN".to_string()).chain(table::report(&header, &rows)).collect()
}

/// A cell's draws at one width, the k-th of each arm's `of`: For those
/// montauk recorded, their layout and a table of a row a reading and a column
/// an arm; a line for each it did not; then montauk's verdicts as montauk
/// words them, each with its class and the causes montauk ranks first.
fn recorded(bench: &Bench, cell: &Cell, cores: usize, (k, of): (usize, usize), drawn: &[(&ArmResult, &Draw)]) -> Vec<String> {
    let apart = if cell.draw_only { "" } else { " (TRACED: NOT COMPARABLE TO THE TIMED CELL)" };
    let which = if of > 1 { format!(", DRAW {} OF {of}", k + 1) } else { String::new() };
    let mut out = vec![format!("RECORDED {}, {cores} CORES{which}{apart}", cell.title)];
    let took: Vec<(&ArmResult, &Draw)> = drawn.iter().copied().filter(|(_, d)| d.not_recorded.is_none()).collect();
    if let Some((_, first)) = took.first() {
        out.push(match (first.drain, first.pinned) {
            (Some(cpu), _) => format!("LOAD ON {} CPUS, montauk ALONE ON CPU {cpu}", first.load),
            (None, Some(cpu)) => format!("LOAD ON {} CPUS, montauk ON CPU {cpu}", first.load),
            (None, None) => format!("LOAD ON {} CPUS", first.load),
        });
    }
    let mut header = vec!["READING".to_string()];
    header.extend(took.iter().map(|(a, _)| a.label()));
    let row = |label: &str, cells: Vec<String>| std::iter::once(label.to_string()).chain(cells).collect::<Vec<_>>();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for r in cell.readings.iter().filter(|r| r.label.is_some()) {
        let cells = took.iter().map(|(_, d)| out_of(shown(found(&d.readings, &r.name), r.digits, &r.unit), &d.readings, r)).collect();
        rows.push(row(r.label.as_deref().unwrap_or(""), cells));
    }
    for r in &bench.draw_readings {
        let cells = took
            .iter()
            .map(|(_, d)| {
                let v = d.traced.iter().find(|(n, _)| *n == r.name).and_then(|(_, v)| *v);
                shown(v.map(Value::Num).as_ref(), r.digits, &r.unit)
            })
            .collect();
        rows.push(row(&r.label, cells));
    }
    for (edge, label) in ["CPU MAX C, START", "CPU MAX C, END"].into_iter().enumerate() {
        let cells = took.iter().map(|(_, d)| shown(d.thermal[edge].map(Value::Num).as_ref(), 0, "")).collect();
        rows.push(row(label, cells));
    }
    rows.retain(|r| r[1..].iter().any(|c| c != "--"));
    if !rows.is_empty() {
        out.extend(table::report(&header, &rows));
    }
    out.extend(served(&took));
    for (a, d) in &took {
        out.extend(mapped(&format!("MAPS OF {}, a sample a second over the draw", a.label()), &d.mapped));
    }
    for (a, d) in drawn {
        if let Some(why) = &d.not_recorded {
            out.push(format!("{}: not recorded: {why}", a.label()));
        }
    }
    for (a, d) in &took {
        let Some(c) = a.cell(&cell.name) else { continue };
        for (series, ends) in d.statuses.iter().filter(|(_, ends)| ends.iter().all(|e| *e == 0)) {
            let timed: Vec<&Vec<i64>> = c.iterations.iter().filter_map(|it| it.statuses.get(series)).collect();
            let failed = timed.iter().filter(|t| t.iter().any(|e| *e != 0)).count();
            if failed > 0 && !ends.is_empty() {
                out.push(format!(
                    "{}: The draw's {series} read 0 where {failed} of {} timed iterations' did not: Its capture holds no failing run",
                    a.label(),
                    timed.len()
                ));
            }
        }
        for p in &d.outputs {
            out.push(format!("{}, draw output: {}", a.label(), p.display()));
        }
    }
    for v in &bench.draw_verdicts {
        for (a, d) in &took {
            let Some(given) = d.verdicts.iter().find(|g| g.label == v.label) else { continue };
            let class = given.class.as_ref().map_or_else(String::new, |c| format!(" [{c}]"));
            out.push(format!("{}, {}{class}: {}", v.label, a.label(), given.said));
            for o in &given.offenders {
                let obj = o.obj.as_ref().map_or_else(String::new, |obj| format!(" on {obj}"));
                let value = o.value.map_or_else(|| "--".to_string(), |x| x.to_string());
                out.push(format!("  {}{obj}: {}, {} {value}", o.id, o.kind, o.metric));
            }
        }
    }
    for r in &bench.draw_reports {
        for (a, d) in &took {
            let Some((_, text)) = d.reports.iter().find(|(label, _)| *label == r.label) else { continue };
            out.push(format!("{}, {}:", r.label, a.label()));
            out.extend(text.lines().map(|l| format!("  {l}")));
        }
    }
    for (a, d) in took.iter().filter(|(_, d)| !d.beside.is_empty()) {
        let beside: Vec<(String, f64)> = d.beside.iter().map(|(comm, pct)| (not_the_recorder(comm), *pct)).collect();
        out.push(format!("beside the draw, {}: {}", a.label(), busy_listed(&beside, bench.redact, ("process", "processes"))));
    }
    for (a, d) in &took {
        let Some(outside) = &d.outside else { continue };
        if outside.dropped > 0 {
            out.push(format!("held a CPU longest beside the draw, {}: unread, the recording dropped {} events", a.label(), outside.dropped));
            continue;
        }
        if outside.read == 0 && outside.unread == 0 {
            out.push(format!("held a CPU longest beside the draw, {}: unread, the recording holds no switch-in", a.label()));
            continue;
        }
        let held: Vec<String> = outside
            .held
            .iter()
            .map(|h| {
                let who = if bench.redact || h.comm.is_empty() { String::new() } else { format!("{} ", not_the_recorder(&h.comm)) };
                format!("{who}{:.1}ms on cpu{}", h.longest_ms, h.cpu)
            })
            .collect();
        let listed = if held.is_empty() { "none".to_string() } else { held.join(", ") };
        out.push(format!(
            "held a CPU longest beside the draw, {}: {listed} (of the threads that ran before it; {} runs read, {} unread)",
            a.label(),
            outside.read,
            outside.unread
        ));
    }
    out
}

/// How the bench's [arm] makes, stops and grades each load, in one line.
fn arm_line(a: &Arm) -> String {
    let mut parts = Vec::new();
    if let Some(under) = &a.under {
        parts.push(format!("under {}", under[0]));
    }
    if let Some(hold) = a.hold {
        parts.push(format!("held {hold}s from its start"));
    }
    parts.push(format!("stopped by {}, SIGKILL past {}s", a.stop.name(), a.bound_s()));
    if let Some(exit) = &a.exit {
        let codes: Vec<String> = exit.iter().map(i32::to_string).collect();
        parts.push(format!("exit {} holds", codes.join(" or ")));
    }
    if a.scan.is_some() {
        parts.push("its output scanned".into());
    }
    parts.join(", ")
}

/// The loads of `up`'s arms at one width: Each arm's loads held, the lines
/// their scans flagged and how the last ended, then the head and tail of
/// the last one's output.
fn loads(a: &Arm, up: &[&ArmResult]) -> Vec<String> {
    let loaded: Vec<&ArmResult> = up.iter().copied().filter(|r| !r.loads.is_empty()).collect();
    if loaded.is_empty() {
        return Vec::new();
    }
    let mut out = vec![String::new(), "LOADS".into(), arm_line(a)];
    let mut header = vec!["SCHEDULER".to_string(), "HELD".to_string()];
    if a.scan.is_some() {
        header.push("FLAGGED".into());
    }
    header.push("LAST ENDED".into());
    let rows: Vec<Vec<String>> = loaded
        .iter()
        .map(|r| {
            let mut row = vec![r.label(), format!("{}/{}", r.loads.iter().filter(|l| l.held()).count(), r.loads.len())];
            if a.scan.is_some() {
                row.push(r.loads.iter().map(|l| l.flagged).sum::<usize>().to_string());
            }
            row.push(r.loads.last().map(|l| l.ended.clone()).unwrap_or_default());
            row
        })
        .collect();
    out.extend(table::report(&header, &rows));
    for r in &loaded {
        let Some(l) = r.loads.last().filter(|l| !l.head.is_empty() || !l.tail.is_empty()) else { continue };
        out.push(String::new());
        out.push(format!("{}: its own output ({})", r.label(), l.output.display()));
        out.extend(l.head.iter().map(|line| format!("  {line}")));
        if l.between > 0 {
            out.push(format!("  ... {} more line(s) in the file ...", l.between));
        }
        out.extend(l.tail.iter().map(|line| format!("  {line}")));
    }
    out
}

/// `words` after `head`, wrapped at `width` with later lines indented.
fn wrapped(head: &str, words: &[String], width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = head.to_string();
    for w in words {
        if line.len() + 1 + w.len() > width && line.len() > head.len() {
            lines.push(line);
            line = format!("{:width$}", "", width = head.len());
        }
        line.push(' ');
        line.push_str(w);
    }
    lines.push(line);
    lines
}

fn escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n")
}

fn labels(pairs: &[(&str, String)]) -> String {
    let inner: Vec<String> = pairs.iter().map(|(k, v)| format!("{k}=\"{}\"", escape(v))).collect();
    format!("{{{}}}", inner.join(","))
}

/// Metric families in the order each first appears, each one's HELP and
/// TYPE once before its samples.
#[derive(Default)]
struct Families {
    order: Vec<String>,
    families: BTreeMap<String, (String, &'static str, Vec<String>)>,
}

impl Families {
    fn add(&mut self, name: &str, help: &str, kind: &'static str, sample: String) {
        if !self.families.contains_key(name) {
            self.order.push(name.to_string());
        }
        self.families.entry(name.to_string()).or_insert_with(|| (help.to_string(), kind, Vec::new())).2.push(sample);
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for name in &self.order {
            let (help, kind, samples) = &self.families[name];
            if !help.is_empty() {
                out.push_str(&format!("# HELP {name} {help}\n"));
            }
            out.push_str(&format!("# TYPE {name} {kind}\n"));
            for s in samples {
                out.push_str(s);
                out.push('\n');
            }
        }
        out
    }
}

/// A draw as gauges: Whether montauk recorded it, then the cell's readings
/// over it and montauk's, each prism_BENCH_recorded_NAME with the cell a
/// label, and its temperature.
fn drawn(f: &mut Families, p: &str, bench: &Bench, cell: &Cell, d: &Draw, l: &[(&str, String)]) {
    let recorded = format!("{p}_recorded");
    let said = u8::from(d.not_recorded.is_none());
    f.add(&recorded, "whether montauk recorded the cell's draw (1) or not (0)", "gauge", format!("{recorded}{} {said}", labels(l)));
    if let Some(took) = d.took.filter(|_| d.held()) {
        let metric = format!("{p}_{}", TOOK[1]);
        f.add(&metric, "recorded draw: how long it took, from its rest to montauk's last report of it (s)", "gauge", format!("{metric}{} {took}", labels(l)));
    }
    for (name, value) in d.readings.iter().flatten() {
        let Value::Num(v) = value else { continue };
        let r = cell.readings.iter().find(|r| r.name == *name);
        let said = r.map(|r| if r.help.is_empty() { r.label.clone().unwrap_or_default() } else { r.help.clone() });
        let metric = format!("{p}_recorded_{name}");
        f.add(&metric, &format!("recorded draw: {}", said.unwrap_or_default()), "gauge", format!("{metric}{} {v}", labels(l)));
    }
    for (name, value) in &d.traced {
        let Some(v) = value else { continue };
        let r = bench.draw_readings.iter().find(|r| r.name == *name);
        let said = r.map(|r| if r.help.is_empty() { r.label.clone() } else { r.help.clone() });
        let metric = recorded_family(bench, name);
        f.add(&metric, &format!("recorded draw: {}", said.unwrap_or_default()), "gauge", format!("{metric}{} {v}", labels(l)));
    }
    for (edge, value) in ["start", "end"].iter().zip(d.thermal) {
        let Some(v) = value else { continue };
        let mut at = l.to_vec();
        at.push(("edge", edge.to_string()));
        let metric = format!("{p}_recorded_cpu_max_c");
        f.add(&metric, "recorded draw: package max temperature at the draw's edge (C)", "gauge", format!("{metric}{} {v}", labels(&at)));
    }
    let help = "recorded draw: what a field of the loaded scheduler's BPF maps held, a sample a second, by each statistic of sublimation's describe";
    maps(f, &format!("{p}_recorded_{MAP}"), help, &d.mapped, l);
}

/// What a run read of its scheduler's maps as gauges of `family`: Each
/// statistic sublimation's describe gives of a field's samples, the map,
/// its field and the statistic a label each, a field of none the map's
/// whole value.
fn maps(f: &mut Families, family: &str, help: &str, read: &[Mapped], l: &[(&str, String)]) {
    let taken: Vec<&str> = l.iter().map(|(name, _)| *name).collect();
    let [map_label, field_label, stat_label] = ["map", "field", "stat"].map(|name| own_label(name, &taken));
    for m in read {
        let Some(d) = &m.said else { continue };
        let (map, field) = m.of.split_once('.').unwrap_or((&m.of, ""));
        let whole = [("min", &d.min), ("q25", &d.q25), ("q50", &d.q50), ("q75", &d.q75), ("max", &d.max)].map(|(stat, value)| (stat, value.to_string()));
        let stats = std::iter::once(("n", d.n.to_string())).chain(whole).chain([("mean", d.mean.to_string()), ("stdev", d.stdev.to_string())]);
        for (stat, value) in stats {
            let mut at = l.to_vec();
            at.extend([(map_label.as_str(), map.to_string()), (field_label.as_str(), field.to_string()), (stat_label.as_str(), stat.to_string())]);
            f.add(family, help, "gauge", format!("{family}{} {value}", labels(&at)));
        }
    }
}

/// The metrics a prom holds of what an iteration keeps beside its readings:
/// Each counter read by a label and each series a provider served to
/// montauk, both of its recording, and each field it read of the loaded
/// scheduler's maps.
const COUNTED: &str = "counted";
const SERVED: &str = "served";
const MAP: &str = "map";

/// The metrics a prom holds of how long a cell took where it held, a timed
/// run of it and a recorded draw.
const TOOK: [&str; 2] = ["took_s", "recorded_took_s"];

/// Those two families of `bench`'s proms, a timed run's ahead of a draw's.
pub fn took_families(bench: &Bench) -> [String; 2] {
    TOOK.map(|family| format!("prism_{}_{family}", bench.name))
}

/// The families of `bench`'s proms that hold no reading of it: What an
/// iteration keeps and how long it took. A pass in rounds pairs no row of
/// them.
pub fn kept_families(bench: &Bench) -> Vec<String> {
    let kept = [COUNTED, SERVED, MAP].map(|family| format!("prism_{}_{family}", bench.name));
    kept.into_iter().chain(took_families(bench)).collect()
}

/// A label's name beside those `taken`: Its own, or exported_NAME while one
/// of them holds it, as Prometheus names a scraped label its own collides
/// with.
fn own_label(name: &str, taken: &[&str]) -> String {
    let mut name = name.to_string();
    while taken.contains(&name.as_str()) {
        name = format!("exported_{name}");
    }
    name
}

/// What an iteration keeps of the recording its counters are read from,
/// which goes with the pass. Each counter read by a label is
/// prism_BENCH_counted, its series a label and each value of its label
/// another, one that did not rise at 0, and in a bench that redacts its
/// rises summed under no value. Each series a provider served to montauk is
/// prism_BENCH_served, its family a label beside its own.
fn keeps(f: &mut Families, p: &str, redact: bool, it: &Iteration, l: &[(&str, String)]) {
    let counted = format!("{p}_{COUNTED}");
    let help = "what a counter read by a label rose by over the cell's timed run, under each value of that label";
    for c in &it.counted {
        let mut of = l.to_vec();
        of.push(("series", c.series.clone()));
        if redact {
            f.add(&counted, help, "gauge", format!("{counted}{} {}", labels(&of), c.summed.unwrap_or(0.0)));
            continue;
        }
        let taken: Vec<&str> = of.iter().map(|(name, _)| *name).collect();
        let each = own_label(&c.each, &taken);
        let values = c.rose.iter().map(|(value, rise)| (value, *rise)).chain(c.still.iter().map(|value| (value, 0.0)));
        for (value, rise) in values {
            let mut at = of.clone();
            at.push((each.as_str(), value.clone()));
            f.add(&counted, help, "gauge", format!("{counted}{} {rise}", labels(&at)));
        }
    }
    let served = format!("{p}_{SERVED}");
    let help = "what a provider served to montauk over the cell's timed run, by its family: a _total its rise, any other its mean";
    for s in &it.served {
        let mut names: Vec<String> = Vec::with_capacity(s.labels.len());
        for (name, _) in &s.labels {
            let taken: Vec<&str> = l.iter().map(|(name, _)| *name).chain(["family"]).chain(names.iter().map(String::as_str)).collect();
            let own = own_label(name, &taken);
            names.push(own);
        }
        let mut of = l.to_vec();
        of.push(("family", s.family.clone()));
        of.extend(names.iter().map(String::as_str).zip(s.labels.iter().map(|(_, value)| value.clone())));
        f.add(&served, help, "gauge", format!("{served}{} {}", labels(&of), s.value));
    }
    let help = "what a field of the loaded scheduler's BPF maps held over the cell's timed run, a sample a second, by each statistic of sublimation's describe";
    maps(f, &format!("{p}_{MAP}"), help, &it.mapped, l);
}

/// The metric that names each arm's build, one sample an arm: Its program's
/// digest as binary, what the program answered to --version where it gave
/// an answer, where PRISM made the tree it stands in or ran its build, the
/// tree's digest, the commit it stood on and whether it held work not
/// committed, and the labels --info gave the arm alone. No bench's metric
/// takes the name, each being prism_BENCH_NAME, and it is no reading, so no
/// comparison reads it as one.
pub const BUILD: &str = "prism_arm";

/// Each arm of `arms` that ran and its build, once an arm.
fn builds(arms: &[ArmResult]) -> Vec<(String, &Build)> {
    let mut named: Vec<(String, &Build)> = Vec::new();
    for arm in arms.iter().filter(|a| a.ran()) {
        if let Some(build) = &arm.build
            && !named.iter().any(|(label, _)| *label == arm.label())
        {
            named.push((arm.label(), build));
        }
    }
    named
}

/// The labels PRISM writes on a run's _info itself, which --info cannot set.
pub const OWN_INFO: [&str; 4] = ["prism_version", "kernel", "iteration", "iterations"];

/// The labels PRISM writes on an arm's own sample itself.
const OWN_ARM: [&str; 4] = ["scheduler", "binary", "tree", "dirty"];

/// A label --info gives: On the run's _info, or on the own sample of the arm
/// it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub arm: Option<String>,
    pub key: String,
    pub value: String,
}

/// The labels of `info` on `arm`, or on the run for None.
pub fn labels_on(info: &[Info], arm: Option<&str>) -> Vec<(String, String)> {
    info.iter().filter(|label| label.arm.as_deref() == arm).map(|label| (label.key.clone(), label.value.clone())).collect()
}

/// One --info word as the label it gives: A Prometheus label name PRISM does
/// not write there itself, given once, and a one-line value. An arm's stands
/// after the arm's name and a colon.
pub fn info_label(word: &str, given: &[Info]) -> Result<Info, String> {
    let Some((name, value)) = word.split_once('=') else {
        return Err(format!("--info {word}: write KEY=VALUE, as in version=1.2.0"));
    };
    let (arm, key) = name.rsplit_once(':').map_or((None, name), |(arm, key)| (Some(arm), key));
    if !tools::identifier(key) || key.starts_with("__") {
        return Err(format!("--info '{key}': a label name is letters, digits and '_', opening with no digit and no '__'"));
    }
    if arm.map_or(&OWN_INFO, |_| &OWN_ARM).contains(&key) {
        return Err(format!("--info {name}: PRISM writes that label itself"));
    }
    if given.iter().any(|label| label.arm.as_deref() == arm && label.key == key) {
        return Err(format!("--info {name}: the label is given twice"));
    }
    if value.is_empty() {
        return Err(format!("--info {name}: give it a value"));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("--info {name}: a value is one line"));
    }
    Ok(Info { arm: arm.map(String::from), key: key.to_string(), value: value.to_string() })
}

/// Iteration `k`'s prom: Each arm's readings from that iteration, each
/// prism_BENCH_NAME with the cell a label beside the arm's, whether each cell
/// held in it, what else ran on the box beside it and how long it took, the
/// temperature and sched_ext events of the arm's turn that
/// ended in it, so a turn over several iterations counts once, and under an
/// [arm] whether the load it ended held at its stop. Each
/// carries the draw a draw-only cell took in it, with whether it held, and
/// the first the draw ahead of a cell's timed iterations, so no draw counts
/// twice. Its _info holds
/// PRISM's version as prism_version and the machine's Linux release as
/// kernel beside the operator's --info labels,
/// which is where montauk's rows read a run's version and commit. What the
/// iteration keeps of its cells' recordings stands after all of it. Each
/// arm's build is one sample of BUILD.
pub fn prom(bench: &Bench, meta: &Meta, arms: &[ArmResult], k: usize, unix: u64) -> String {
    let p = format!("prism_{}", bench.name);
    let mut f = Families::default();
    let mut kept = Families::default();
    let mut info = vec![("prism_version", meta.version.to_string())];
    if !meta.kernel.is_empty() {
        info.push(("kernel", meta.kernel.to_string()));
    }
    info.extend(meta.info.iter().map(|(name, value)| (name.as_str(), value.clone())));
    info.push(("iteration", (k + 1).to_string()));
    info.push(("iterations", meta.iterations.to_string()));
    f.add(&format!("{p}_info"), "build and run metadata (value always 1)", "gauge", format!("{p}_info{} 1", labels(&info)));
    f.add(&format!("{p}_timestamp_seconds"), "unix time of the run", "gauge", format!("{p}_timestamp_seconds {unix}"));
    for (arm, build) in builds(arms) {
        let mut l = vec![("scheduler", arm), ("binary", build.binary.clone())];
        if let Some(version) = &build.version {
            l.push(("version", version.clone()));
        }
        if let Some(tree) = &build.tree {
            l.push(("tree", tree.digest.clone()));
            if !tree.commit.is_empty() {
                l.push(("commit", tree.commit.clone()));
            }
            l.push(("dirty", u8::from(tree.dirty).to_string()));
        }
        // The operator's word on the commit stands in the place of the tree's.
        l.retain(|(own, _)| !build.info.iter().any(|(name, _)| name == own));
        l.extend(build.info.iter().map(|(name, value)| (name.as_str(), value.clone())));
        f.add(BUILD, "the build each arm ran, the version its program answered and the tree it was built from (value always 1)", "gauge", format!("{BUILD}{} 1", labels(&l)));
    }
    for arm in arms.iter().filter(|a| a.ran()) {
        let mut base = vec![("scheduler", arm.label()), ("cores", arm.cores.to_string())];
        base.extend(meta.rows.iter().map(|(name, value)| (name.as_str(), value.clone())));
        for turn in arm.turns.iter().filter(|t| t.after == k) {
            for (edge, value) in ["start", "end"].iter().zip(turn.thermal) {
                if let Some(v) = value {
                    let mut l = base.clone();
                    l.push(("edge", edge.to_string()));
                    f.add(&format!("{p}_cpu_max_c"), "package max temperature at the arm's edge (C)", "gauge", format!("{p}_cpu_max_c{} {v}", labels(&l)));
                }
            }
            for (event, count) in &turn.events {
                let mut l = base.clone();
                l.push(("event", event.clone()));
                f.add(&format!("{p}_scx_event"), "kernel sched_ext event counter at the arm's stop", "gauge", format!("{p}_scx_event{} {count}", labels(&l)));
            }
        }
        if let Some(a) = &bench.arm {
            for load in arm.loads.iter().filter(|l| l.after == k) {
                let held = u8::from(load.held());
                f.add(&format!("{p}_stop_held"), "whether the load held at its stop (1) or failed (0)", "gauge", format!("{p}_stop_held{} {held}", labels(&base)));
                if a.scan.is_some() {
                    let help = "lines of the scheduler's output its scan flagged";
                    f.add(&format!("{p}_output_flagged"), help, "gauge", format!("{p}_output_flagged{} {}", labels(&base), load.flagged));
                }
            }
        }
        for cell in meta.cells {
            let Some(result) = arm.cell(&cell.name) else { continue };
            if result.skipped.is_some() {
                continue;
            }
            // A draw-only cell's runs are its draws, the k-th this iteration's.
            let it = result.iterations.get(k);
            let draw = if result.draw_only { result.draws.get(k) } else { result.draws.first().filter(|_| k == 0) };
            let held = if result.draw_only { draw.is_some_and(Draw::held) } else { it.is_some_and(Iteration::held) };
            let mut l = base.clone();
            l.push(("cell", cell.name.clone()));
            f.add(&format!("{p}_held"), "whether the cell held in this iteration (1) or failed (0)", "gauge", format!("{p}_held{} {}", labels(&l), u8::from(held)));
            // A cell that failed under an arm that went on holding lost its
            // gate and not its scheduler; one its arm never reached had none
            // to live through it.
            let gone = if result.draw_only { draw.map(|d| d.gone) } else { it.map(|i| i.gone) };
            let lived = u8::from(gone == Some(false));
            let help = "whether the arm's scheduler lived through the cell in this iteration (1) or was gone by its end (0)";
            f.add(&format!("{p}_survived"), help, "gauge", format!("{p}_survived{} {lived}", labels(&l)));
            if let Some(share) = it.and_then(|i| i.other_work) {
                let help = "CPU time everything outside PRISM took while the cell ran, as a percent of one CPU";
                f.add(&format!("{p}_other_work_pct"), help, "gauge", format!("{p}_other_work_pct{} {share}", labels(&l)));
            }
            if let Some(took) = it.filter(|i| i.held()).and_then(|i| i.took) {
                let metric = format!("{p}_{}", TOOK[0]);
                f.add(&metric, "how long the cell's timed run took, from its rest to its readings (s)", "gauge", format!("{metric}{} {took}", labels(&l)));
            }
            if let Some(d) = draw {
                drawn(&mut f, &p, bench, cell, d, &l);
            }
            if let Some(i) = it {
                keeps(&mut kept, &p, bench.redact, i, &l);
            }
            let Some(readings) = it.and_then(|i| i.readings.as_ref()) else { continue };
            for r in &cell.readings {
                let name = format!("{p}_{}", r.name);
                let help = if r.help.is_empty() { r.label.clone().unwrap_or_default() } else { r.help.clone() };
                match readings.iter().find(|(n, _)| *n == r.name).map(|(_, v)| v) {
                    Some(Value::Num(v)) => f.add(&name, &help, "gauge", format!("{name}{} {v}", labels(&l))),
                    Some(Value::Hist(h)) => {
                        for (edge, c) in h.edges.iter().zip(&h.cumulative) {
                            let mut at = l.clone();
                            at.push(("le", edge.to_string()));
                            f.add(&name, &help, "histogram", format!("{name}_bucket{} {c}", labels(&at)));
                        }
                        let mut at = l.clone();
                        at.push(("le", "+Inf".into()));
                        f.add(&name, &help, "histogram", format!("{name}_bucket{} {}", labels(&at), h.count));
                        f.add(&name, &help, "histogram", format!("{name}_sum{} {}", labels(&l), h.sum));
                        f.add(&name, &help, "histogram", format!("{name}_count{} {}", labels(&l), h.count));
                    }
                    _ => {}
                }
            }
        }
    }
    f.render() + &kept.render()
}
