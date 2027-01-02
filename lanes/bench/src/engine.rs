//! One iteration of a cell: Its rest, its background workers up for the
//! whole of it, then its phases in order. A phase starts each process at its
//! offset and lasts until every process it waits for has ended and its least
//! length has passed; then it stops the rest, the last started first, but
//! for each one already stopped at its until. A process's stdout lands in a
//! file of its series, or of its summary split into a file a key, or with its
//! stderr in an output file of its own, and each file it is told to write is
//! one of the series that file names, all under the iteration's directory. A
//! process whose status is read gives its end to that series and fails no
//! cell by it, and one whose CPU time is read gives what the kernel charged
//! its cgroup, a background worker's over the phase. A phase sleeps until the
//! next thing it has to act on, and the kernel wakes it at a process's end:
//! An end is stamped as it happens, and a stop the phase begins does not hold
//! up the ends of the others. The arm the cell runs under is asked whether it
//! still holds each time the kernel tells of a change to it, and on no clock.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::fd::BorrowedFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use prism_core::child::{self, Child, Ended, Left, Output, Spawn};
use prism_core::guard;
use prism_core::user::{self, User};

use crate::spec::{Cell, Phase, Proc, Seconds, gives, series_file};

/// How long a process gets to end on its stop's signal before SIGKILL.
const STOP_BOUND: Duration = Duration::from_secs(5);

/// Whether the arm a cell runs under still holds, as the cell's run asks.
pub trait Holds {
    /// Why the arm no longer holds: None while it does. What `events` lends
    /// is taken here, so each reads ready again at the next change and not
    /// before.
    fn left(&mut self) -> Option<String>;

    /// What reads ready once the answer may have changed.
    fn events(&self) -> Vec<BorrowedFd<'_>>;

    /// How long a run with `wait` ahead of it goes before it asks again: All
    /// of it where every change is told of.
    fn ask(&self, wait: Duration) -> Duration;
}

/// What a cell's processes run with.
pub struct Context<'a> {
    /// The CPUs online at this width.
    pub cpus: &'a [u32],
    /// A workload's binary, by the name a bench file gives it.
    pub workload: &'a dyn Fn(&str) -> Option<PathBuf>,
    /// The command line's variables, by name.
    pub vars: &'a [(String, String)],
    /// Who an `as_user` process runs as, and who owns what a run writes.
    pub user: Option<&'a User>,
    /// The CPUs every process runs on alone, when the cell has only part of
    /// the box: A recorded draw leaves montauk one of its own.
    pub mask: Option<&'a [u32]>,
}

impl Context<'_> {
    pub fn has(&self, var: &Option<String>) -> bool {
        gives(self.vars, var)
    }
}

/// What one iteration of a cell left.
#[derive(Debug, Default)]
pub struct Run {
    /// Each series by name, as the files its processes printed into.
    pub series: BTreeMap<String, Vec<PathBuf>>,
    /// Why it did not hold: A process that failed, or what the poll said.
    pub failures: Vec<String>,
    /// Each series by name, as the pids of the processes that printed it.
    pub pids: BTreeMap<String, Vec<u32>>,
    /// The file each process with an output wrote, in the order they started.
    pub outputs: Vec<PathBuf>,
    /// Each status series by name, as the ends its processes came to: An
    /// exit status, or the signal that ended one negated.
    pub statuses: BTreeMap<String, Vec<i64>>,
    /// What its processes left running outside their groups, each ended as
    /// the process that started it was.
    pub left: Vec<Left>,
}

/// The cell's rest, taken ahead of whatever records its run, so a recording
/// holds the run alone: The arm's reason when it leaves during it. A thread
/// that finds PRISM exiting halts.
pub fn rest(cell: &Cell, arm: &mut dyn Holds) -> Result<(), String> {
    let Some(rest) = cell.rest else { return Ok(()) };
    let t0 = Instant::now();
    loop {
        let left = secs(rest).saturating_sub(t0.elapsed());
        if left.is_zero() {
            return Ok(());
        }
        guard::halt_if_exiting();
        if let Some(why) = arm.left() {
            return Err(why);
        }
        child::wait_any([], &arm.events(), arm.ask(left));
    }
}

/// Run `cell` once, its files under `dir`, its rest already taken. `arm` is
/// asked between steps whether it still holds: A reason ends the cell there,
/// its failure naming the phase it ended. A thread that finds PRISM exiting
/// halts while the guard ends what it started.
pub fn run_cell(cell: &Cell, ctx: &Context, dir: &Path, arm: &mut dyn Holds) -> Run {
    let mut run = Run::default();
    if let Err(e) = user::make_dirs(dir, ctx.user) {
        run.failures.push(format!("{}: {e}", dir.display()));
        return run;
    }
    let mut background: Vec<(&Proc, String, Child)> = Vec::new();
    for spec in &cell.background {
        let argvs = match expand(spec, ctx) {
            Ok(argvs) => argvs,
            Err(e) => {
                run.failures.push(format!("background: {e}"));
                return run;
            }
        };
        for argv in argvs {
            let label = shown(&argv);
            match start(&argv, spec, ctx, Output::Null, Output::Null) {
                Ok(child) => background.push((spec, label, child)),
                Err(e) => {
                    run.failures.push(format!("background {label} did not start: {e}"));
                    return run;
                }
            }
        }
    }
    for phase in &cell.phases {
        if !ctx.has(&phase.needs) {
            continue;
        }
        run_phase(phase, ctx, dir, arm, &background, &mut run);
        if !run.failures.is_empty() {
            break;
        }
    }
    for (_, label, child) in &mut background {
        if let Some(status) = child.status() {
            run.failures.push(format!("background {label} ended during the cell ({status})"));
        }
    }
    // Every worker is told to stop before any is waited on: They end
    // together, in the time the slowest takes.
    for (_, _, child) in &mut background {
        child.stop_begin();
    }
    for (_, _, child) in &mut background {
        child.stop();
        run.left.extend(child.left().iter().cloned());
    }
    run
}

fn shown(argv: &[OsString]) -> String {
    let words: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let name = Path::new(&words[0]).file_name().map_or(words[0].clone(), |n| n.to_string_lossy().into_owned());
    std::iter::once(name).chain(words[1..].iter().cloned()).collect::<Vec<_>>().join(" ")
}

fn secs(s: f64) -> Duration {
    Duration::from_secs_f64(s)
}

/// `s` as a length: Its seconds, or the run's value of the variable it
/// names, None where the run gives none.
fn resolved(s: &Seconds, ctx: &Context) -> Option<Duration> {
    s.given(ctx.vars).map(secs)
}

fn start(argv: &[OsString], spec: &Proc, ctx: &Context, stdout: Output, stderr: Output) -> io::Result<Child> {
    let mut spawn = Spawn::new(argv).stdout(stdout).stderr(stderr).stop_signal(spec.signal.number()).stop_bound(STOP_BOUND);
    if spec.as_user
        && let Some(u) = ctx.user
    {
        spawn = spawn.as_user(u);
    }
    if let Some(mask) = ctx.mask {
        spawn = spawn.cpus(mask);
    }
    match spawn.start() {
        Err(_) if guard::exiting() => guard::halt(),
        started => started,
    }
}

/// Every copy of `spec` as the argv it runs. A word's {series:NAME} has no
/// file here: Only a phase gives a process one.
pub fn expand(spec: &Proc, ctx: &Context) -> Result<Vec<Vec<OsString>>, String> {
    copies(spec, ctx).into_iter().map(|cpu| argv(spec, ctx, cpu, &mut |_| None)).collect()
}

/// The CPU of each copy of `spec`, which only an each_cpu copy has.
fn copies(spec: &Proc, ctx: &Context) -> Vec<Option<u32>> {
    let taken = spec.count(ctx.cpus.len());
    if spec.each_cpu { ctx.cpus[..taken].iter().map(|&c| Some(c)).collect() } else { vec![None; taken] }
}

/// One copy's argv: `file` is the path a {series:NAME} word names.
fn argv(spec: &Proc, ctx: &Context, cpu: Option<u32>, file: &mut dyn FnMut(&str) -> Option<String>) -> Result<Vec<OsString>, String> {
    let n = ctx.cpus.len();
    let program = match (ctx.workload)(&spec.run[0]) {
        Some(path) => path.into_os_string(),
        None => fill_with(&spec.run[0], cpu, n, ctx.vars, file)?.into(),
    };
    let mut argv = vec![program];
    for word in &spec.run[1..] {
        argv.push(fill_with(word, cpu, n, ctx.vars, file)?.into());
    }
    Ok(argv)
}

/// `word` with each placeholder replaced: {cpu} the copy's CPU, {cpus} the
/// width, and a variable its value, which is never read for placeholders.
pub fn fill(word: &str, cpu: Option<u32>, cpus: usize, vars: &[(String, String)]) -> Result<String, String> {
    fill_with(word, cpu, cpus, vars, &mut |_| None)
}

fn fill_with(
    word: &str,
    cpu: Option<u32>,
    cpus: usize,
    vars: &[(String, String)],
    file: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<String, String> {
    let mut out = String::with_capacity(word.len());
    let mut rest = word;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or_else(|| format!("'{word}' opens a {{ it does not close"))?;
        match &after[..close] {
            "cpu" => out.push_str(
                &cpu.map(|c| c.to_string()).ok_or_else(|| format!("'{word}' names {{cpu}} outside each_cpu"))?,
            ),
            "cpus" => out.push_str(&cpus.to_string()),
            name => match series_file(name) {
                Some(series) => out.push_str(
                    &file(series).ok_or_else(|| format!("'{word}' names {{{name}}}, and only a phase gives a process a file"))?,
                ),
                None => out.push_str(
                    vars.iter()
                        .find(|(k, _)| k == name)
                        .map(|(_, v)| v.as_str())
                        .ok_or_else(|| format!("'{word}' names {{{name}}}, which this run was not given"))?,
                ),
            },
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

struct Planned<'a> {
    spec: &'a Proc,
    group: usize,
    argv: Vec<OsString>,
    at: Duration,
    timeout: Option<Duration>,
    /// Each file a {series:NAME} word gives it, by its series.
    files: Vec<(String, PathBuf)>,
}

struct Live {
    plan: usize,
    child: Child,
    started: Instant,
    ended: Option<Instant>,
    /// Told to stop, at its until or its timeout, and not yet read as ended.
    stopping: bool,
    timed_out: bool,
    /// How it ended, kept where its status is read.
    end: Option<Ended>,
}

fn run_phase(phase: &Phase, ctx: &Context, dir: &Path, arm: &mut dyn Holds, background: &[(&Proc, String, Child)], run: &mut Run) {
    let mut order: Vec<(&Proc, usize, Option<u32>)> = Vec::new();
    for (group, spec) in phase.procs.iter().enumerate() {
        order.extend(copies(spec, ctx).into_iter().map(|cpu| (spec, group, cpu)));
    }
    order.sort_by_key(|(spec, _, _)| secs(spec.at));
    let mut plans: Vec<Planned> = Vec::with_capacity(order.len());
    for (next, (spec, group, cpu)) in order.into_iter().enumerate() {
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        let mut file = |series: &str| {
            let path = dir.join(format!("{}-{series}-{next}.txt", phase.name));
            let shown = path.to_string_lossy().into_owned();
            files.push((series.to_string(), path));
            Some(shown)
        };
        match argv(spec, ctx, cpu, &mut file) {
            Ok(argv) => {
                let timeout = spec.timeout.as_ref().and_then(|t| resolved(t, ctx));
                plans.push(Planned { spec, group, argv, at: secs(spec.at), timeout, files });
            }
            Err(e) => {
                run.failures.push(format!("{}: {e}", phase.name));
                return;
            }
        }
    }
    let stderr = dir.join(format!("{}.stderr", phase.name));
    let stderr_file = match user::append_file(&stderr, ctx.user) {
        Ok(file) => file,
        Err(e) => {
            run.failures.push(format!("{}: {e}", stderr.display()));
            return;
        }
    };
    let least = phase.seconds.as_ref().and_then(|s| resolved(s, ctx));
    let mut live: Vec<Live> = Vec::with_capacity(plans.len());
    let mut next = 0;
    let mut aborted = false;
    // Each background worker whose CPU time is read, as the phase begins.
    let workers: Vec<(&str, &Child, Option<Duration>)> = background
        .iter()
        .filter(|_| phase.read())
        .filter_map(|(spec, _, child)| Some((spec.cpu_time.as_deref()?, child, child.cpu())))
        .collect();
    let t0 = Instant::now();
    loop {
        let seen = Instant::now();
        let now = seen.duration_since(t0);
        // What ended since the last look is read ahead of everything else
        // the pass does, so no end is stamped behind a start or a stop.
        for l in live.iter_mut().filter(|l| l.ended.is_none()) {
            let p = &plans[l.plan];
            if l.stopping {
                let ran = l.child.running();
                if ran && l.child.stop_left().is_some() {
                    continue;
                }
                // Ended on its signal, or its bound has passed and the stop
                // kills it.
                let ended = l.child.stop();
                if !l.timed_out && ended.code != Some(0) && p.spec.status.is_none() {
                    run.failures.push(format!("{}: {} {ended} on its stop", phase.name, shown(&p.argv)));
                }
                l.end = Some(ended);
                l.ended = Some(if ran { Instant::now() } else { seen });
            } else if !p.spec.stop && !l.child.running() {
                l.ended = Some(seen);
            }
        }
        for l in live.iter_mut().filter(|l| l.ended.is_none() && !l.stopping) {
            let p = &plans[l.plan];
            let Some(until) = p.spec.until.filter(|&u| now >= secs(u)) else { continue };
            if l.child.running() {
                // Told to stop here and read at the look that sees its end:
                // The phase's clock and every other end run on meanwhile.
                l.child.stop_begin();
                l.stopping = true;
                continue;
            }
            match l.child.wait() {
                Ok(ended) if p.spec.status.is_some() => l.end = Some(ended),
                waited => {
                    let ended = waited.map_or_else(|e| e.to_string(), |e| e.to_string());
                    run.failures.push(format!("{}: {} {ended} before its stop at {until}s", phase.name, shown(&p.argv)));
                }
            }
            l.ended = Some(seen);
        }
        // A process whose start has come waits out a stop under way, as it
        // would a stop that ran to its end before the phase went on.
        let stopping = live.iter().any(|l| l.stopping && l.ended.is_none());
        while !stopping && next < plans.len() && plans[next].at <= now {
            let p = &plans[next];
            let created = |path: &Path| user::new_file(path, ctx.user).map_err(|e| format!("{}: {e}", path.display()));
            let printed = match (&p.spec.series, p.spec.summary.is_empty()) {
                (Some(name), _) => Some(dir.join(format!("{}-{name}-{next}.txt", phase.name))),
                (None, false) => Some(dir.join(format!("{}-{next}.stdout", phase.name))),
                (None, true) if p.spec.output => Some(dir.join(format!("{}-{next}.out", phase.name))),
                (None, true) => None,
            };
            let files = printed
                .as_deref()
                .map_or(Ok(Output::Null), |path| created(path).map(Output::File))
                .and_then(|stdout| {
                    for (_, path) in &p.files {
                        created(path)?;
                    }
                    let errout = match (&stdout, p.spec.output) {
                        (Output::File(out), true) => out.try_clone(),
                        _ => stderr_file.try_clone(),
                    };
                    Ok((stdout, Output::File(errout.map_err(|e| e.to_string())?)))
                });
            let (stdout, errout) = match files {
                Ok(files) => files,
                Err(e) => {
                    run.failures.push(format!("{}: {e}", phase.name));
                    aborted = true;
                    break;
                }
            };
            if let (Some(name), Some(path)) = (&p.spec.series, &printed) {
                run.series.entry(name.clone()).or_default().push(path.clone());
            }
            if let (true, Some(path)) = (p.spec.output, &printed) {
                run.outputs.push(path.clone());
            }
            for (series, path) in &p.files {
                run.series.entry(series.clone()).or_default().push(path.clone());
            }
            match start(&p.argv, p.spec, ctx, stdout, errout) {
                Ok(child) => {
                    for name in p.spec.printed() {
                        run.pids.entry(name.to_string()).or_default().push(child.pid());
                    }
                    live.push(Live {
                        plan: next,
                        child,
                        started: Instant::now(),
                        ended: None,
                        stopping: false,
                        timed_out: false,
                        end: None,
                    });
                }
                Err(e) => {
                    run.failures.push(format!("{}: {} did not start: {e}", phase.name, shown(&p.argv)));
                    aborted = true;
                    break;
                }
            }
            next += 1;
        }
        if aborted {
            break;
        }
        for l in live.iter_mut().filter(|l| l.ended.is_none() && !l.stopping && !plans[l.plan].spec.stop) {
            let Some(limit) = plans[l.plan].timeout.filter(|&limit| l.started.elapsed() >= limit) else { continue };
            if !l.child.running() {
                // Ended on its own as its limit came: The next look reads it.
                continue;
            }
            l.child.stop_begin();
            l.stopping = true;
            l.timed_out = true;
            if plans[l.plan].spec.status.is_none() {
                run.failures.push(format!(
                    "{}: {} ran past its timeout of {}s",
                    phase.name,
                    shown(&plans[l.plan].argv),
                    limit.as_secs_f64()
                ));
            }
        }
        guard::halt_if_exiting();
        if let Some(why) = arm.left() {
            run.failures.push(format!("{}: {why}", phase.name));
            aborted = true;
            break;
        }
        let waited = live.iter().all(|l| plans[l.plan].spec.stop || l.ended.is_some());
        if next == plans.len() && waited && least.is_none_or(|d| now >= d) {
            break;
        }
        // The pass sleeps until the next thing it has to act on: An end, a
        // start, a stop or a bound that comes due, the phase's own length,
        // or the kernel's word of its arm.
        let stopping = live.iter().any(|l| l.stopping && l.ended.is_none());
        let mut wait = Duration::MAX;
        if let Some(p) = plans.get(next).filter(|_| !stopping) {
            wait = wait.min(p.at.saturating_sub(now));
        }
        for l in live.iter_mut().filter(|l| l.ended.is_none()) {
            let p = &plans[l.plan];
            if l.stopping {
                wait = wait.min(l.child.stop_left().unwrap_or_default());
                continue;
            }
            if let Some(until) = p.spec.until {
                wait = wait.min(secs(until).saturating_sub(now));
            }
            if let Some(limit) = p.timeout.filter(|_| !p.spec.stop) {
                wait = wait.min(limit.saturating_sub(l.started.elapsed()));
            }
        }
        if let Some(d) = least
            && now < d
        {
            wait = wait.min(d - now);
        }
        let ends = live.iter().filter(|l| l.ended.is_none() && (l.stopping || !plans[l.plan].spec.stop));
        child::wait_any(ends.map(|l| &l.child), &arm.events(), arm.ask(wait));
    }
    let mut took: Vec<(&str, Option<Duration>)> =
        workers.iter().map(|(name, child, before)| (*name, child.cpu().zip(*before).map(|(now, before)| now.saturating_sub(before)))).collect();
    let failed_before = run.failures.len();
    let mut told = None;
    for at in (0..live.len()).rev() {
        let group = plans[live[at].plan].group;
        if told != Some(group) {
            told = Some(group);
            // The copies of one process are all told to stop before any is
            // waited on, so they end together. A process is still stopped
            // whole ahead of the one started before it.
            for l in live.iter_mut().filter(|l| plans[l.plan].group == group && l.ended.is_none()) {
                if l.child.running() {
                    l.child.stop_begin();
                    l.stopping = true;
                }
            }
        }
        let l = &mut live[at];
        let p = &plans[l.plan];
        let label = shown(&p.argv);
        let read = p.spec.status.is_some();
        if p.spec.stop {
            if l.ended.is_some() {
                continue;
            }
            if l.stopping || l.child.running() {
                let ended = l.child.stop();
                if ended.code != Some(0) && !aborted && !read {
                    run.failures.push(format!("{}: {label} {ended} on its stop", phase.name));
                }
                l.end = Some(ended);
            } else if !aborted {
                match l.child.wait() {
                    Ok(ended) if read => l.end = Some(ended),
                    waited => {
                        let ended = waited.map_or_else(|e| e.to_string(), |e| e.to_string());
                        run.failures.push(format!("{}: {label} {ended} before the phase ended", phase.name));
                    }
                }
            } else {
                // Ended already in a phase cut short: Only what it left is
                // still to end.
                let _ = l.child.wait();
            }
        } else if l.stopping {
            // Told to stop already, at its timeout or with its copies: Read
            // in the phase, or still to end where the phase was cut short.
            if l.ended.is_none() {
                l.child.stop();
            }
        } else if l.child.running() {
            l.child.stop();
        } else {
            match l.child.wait() {
                Ok(ended) if read => l.end = Some(ended),
                Ok(ended) if ended.code == Some(0) => {}
                Ok(ended) => run.failures.push(format!("{}: {label} {ended}", phase.name)),
                Err(e) => run.failures.push(format!("{}: {label}: {e}", phase.name)),
            }
        }
    }
    run.left.extend(live.iter().flat_map(|l| l.child.left().iter().cloned()));
    if run.failures.len() > failed_before {
        let tail = child::tail(&stderr, 10);
        if !tail.is_empty() {
            run.failures.push(format!("{} stderr:\n{tail}", phase.name));
        }
    }
    if !aborted && run.failures.len() == failed_before {
        spans(phase, &plans, &live, dir, ctx.user, run);
        statuses(phase, &plans, &live, dir, ctx.user, run);
        summaries(phase, &plans, dir, ctx.user, run);
        took.extend(live.iter().filter_map(|l| Some((plans[l.plan].spec.cpu_time.as_deref()?, l.child.cpu()))));
        cpu_times(phase, &took, dir, ctx.user, run);
    }
    if fs::metadata(&stderr).is_ok_and(|m| m.len() == 0) || run.failures.len() == failed_before {
        let _ = fs::remove_file(&stderr);
    }
}

/// `values`, a line each, as `file`, one of the series `name`.
fn add(run: &mut Run, name: &str, file: PathBuf, values: &str, owner: Option<&User>) {
    match user::new_file(&file, owner).and_then(|mut f| io::Write::write_all(&mut f, values.as_bytes())) {
        Ok(()) => run.series.entry(name.to_string()).or_default().push(file),
        Err(e) => run.failures.push(format!("{}: {e}", file.display())),
    }
}

/// Each process group's span, first start to last end, as one value of its
/// series.
fn spans(phase: &Phase, plans: &[Planned], live: &[Live], dir: &Path, owner: Option<&User>, run: &mut Run) {
    for (group, spec) in phase.procs.iter().enumerate() {
        let Some(name) = &spec.span else { continue };
        let members: Vec<&Live> = live.iter().filter(|l| plans[l.plan].group == group).collect();
        let first = members.iter().map(|l| l.started).min();
        let last = members.iter().filter_map(|l| l.ended).max();
        let (Some(first), Some(last)) = (first, last) else { continue };
        add(run, name, dir.join(format!("{}-{name}-{group}.txt", phase.name)), &format!("{}\n", (last - first).as_secs_f64()), owner);
    }
}

/// Each status a process's end gives its series: The exit status, or the
/// signal that ended it negated, a file of the series a process.
fn statuses(phase: &Phase, plans: &[Planned], live: &[Live], dir: &Path, owner: Option<&User>, run: &mut Run) {
    for l in live {
        let Some(name) = &plans[l.plan].spec.status else { continue };
        let Some(value) = l.end.as_ref().and_then(|e| e.code.map(i64::from).or(e.signal.map(|s| -i64::from(s)))) else {
            run.failures.push(format!("{}: {} left no status for series {name}", phase.name, shown(&plans[l.plan].argv)));
            continue;
        };
        add(run, name, dir.join(format!("{}-{name}-{}.txt", phase.name, l.plan)), &format!("{value}\n"), owner);
        run.statuses.entry(name.clone()).or_default().push(value);
    }
}

/// The CPU seconds `took` gives each series, a line a process.
fn cpu_times(phase: &Phase, took: &[(&str, Option<Duration>)], dir: &Path, owner: Option<&User>, run: &mut Run) {
    for name in took.iter().map(|(name, _)| *name).collect::<BTreeSet<_>>() {
        let of = took.iter().filter(|(series, _)| *series == name);
        match of.map(|(_, cpu)| cpu.map(|cpu| format!("{}\n", cpu.as_secs_f64()))).collect::<Option<String>>() {
            Some(values) => add(run, name, dir.join(format!("{}-{name}.cpu.txt", phase.name)), &values, owner),
            None => run.failures.push(format!("{}: the kernel gave no CPU time for series {name}", phase.name)),
        }
    }
}

/// Each summary key's values from the KEY=VALUE lines a process printed, a
/// file of the key's series a process.
fn summaries(phase: &Phase, plans: &[Planned], dir: &Path, owner: Option<&User>, run: &mut Run) {
    for (next, p) in plans.iter().enumerate().filter(|(_, p)| !p.spec.summary.is_empty()) {
        let printed = dir.join(format!("{}-{next}.stdout", phase.name));
        let text = match fs::read_to_string(&printed) {
            Ok(text) => text,
            Err(e) => {
                run.failures.push(format!("{}: {e}", printed.display()));
                continue;
            }
        };
        let pairs: Vec<(&str, &str)> = text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
        for key in &p.spec.summary {
            let values: String = pairs.iter().filter(|(k, _)| k == key).map(|(_, v)| format!("{v}\n")).collect();
            add(run, key, dir.join(format!("{}-{key}-{next}.txt", phase.name)), &values, owner);
        }
    }
}
