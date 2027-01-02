//! The comparison across arms. montauk's rows, one a run and series, are
//! keyed into cells by the metric and the labels beside the axis and grouped
//! by the axis, and each cell goes to sublimation's compare, which takes
//! every statistic: PRISM computes none of them. Under a trajectory a
//! metric's cells go in one call, scanned for the change points they share.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering as Atomic};
use std::thread;

use prism_core::montauk::Words;
use prism_core::table::{self, left};
use prism_core::tools::{self, SUBLIMATION};
use serde::{Deserialize, Serialize, Serializer};

use crate::Means;

/// The seed a comparison resamples from when none is given.
pub const SEED: u64 = 1729;

/// How many of sublimation's calls run side by side.
const SIDE_BY_SIDE: usize = 4;

/// One run's value of one series, as montauk's --rows answers it: A gauge's
/// mean over the run's scrapes or a _total counter's growth, with the
/// version and commit the run's _info series names, each unknown without
/// one.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Row {
    pub metric: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub capture: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub commit: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub value: Option<f64>,
    #[serde(default)]
    pub scrapes: u64,
    #[serde(default)]
    pub file: String,
}

#[derive(Deserialize)]
struct Rows {
    #[serde(default)]
    rows: Vec<Row>,
}

/// montauk's rows over `paths`, each a .prom file or a directory of them,
/// narrowed to the metrics whose name holds `metric`: None of them when
/// nothing matches. A thread that finds PRISM exiting halts.
pub fn rows(montauk: &OsStr, paths: &[PathBuf], metric: Option<&str>) -> Result<Vec<Row>, String> {
    rows_of(montauk, paths, metric, false)
}

/// The rows as `rows` reads them, each label that names a process or a file
/// hashed where `redact` holds, as montauk's --redact hashes it.
pub(crate) fn rows_of(montauk: &OsStr, paths: &[PathBuf], metric: Option<&str>, redact: bool) -> Result<Vec<Row>, String> {
    let words = Words::analyze(montauk, paths).rows(metric).redact(redact).json();
    let read: Rows = serde_json::from_slice(&words.answer(&[])?.stdout).map_err(|e| format!("montauk's rows: {e}"))?;
    Ok(read.rows)
}

/// The labels a sample's braces hold, read from past the one that opens
/// them: Each value as it stood before the text format escaped it.
fn sample_labels(text: &str) -> BTreeMap<String, String> {
    let mut labels = BTreeMap::new();
    let mut chars = text.chars();
    loop {
        let name: String = chars.by_ref().take_while(|c| *c != '=').collect();
        if chars.next() != Some('"') {
            return labels;
        }
        let mut value = String::new();
        loop {
            match chars.next() {
                Some('\\') => match chars.next() {
                    Some('n') => value.push('\n'),
                    Some(escaped) => value.push(escaped),
                    None => return labels,
                },
                Some('"') => break,
                Some(c) => value.push(c),
                None => return labels,
            }
        }
        labels.insert(name.trim().to_string(), value);
        if chars.next() != Some(',') {
            return labels;
        }
    }
}

/// The metric one sample of which says what an arm ran, by the arm as its
/// scheduler label.
const ARM: &str = "prism_arm";

/// What a .prom names `label` as: For its run, on its first _info series,
/// and for each arm of it, on the arm's own sample. Nothing for a file that
/// holds neither or cannot be read.
fn named_in(file: &Path, label: &str) -> (Option<String>, BTreeMap<String, String>) {
    let (mut info, mut arms) = (None, BTreeMap::new());
    let Ok(open) = File::open(file) else { return (None, arms) };
    for line in BufReader::new(open).lines().map_while(Result::ok).filter(|line| !line.starts_with('#')) {
        let Some((name, held)) = line.split_once('{') else { continue };
        if name == ARM {
            let mut labels = sample_labels(held);
            arms.extend(labels.remove("scheduler").zip(labels.remove(label)));
        } else if name.ends_with("_info") {
            info.get_or_insert_with(|| sample_labels(held));
        }
    }
    (info.and_then(|mut info| info.remove(label)), arms)
}

/// `rows` with the axis on each row that has no such label of its own and
/// whose run names one on its _info, or else its arm on the arm's own
/// sample: So runs part along what a .prom says of the whole run, its
/// kernel or a label --info gave, and along what it says each arm ran, a
/// build's version or its tree, as along what each row says. montauk's rows
/// give a run's version and commit from its _info and nothing else of
/// either, so each file is read here once for the rest.
pub fn informed(mut rows: Vec<Row>, ask: &Ask) -> Vec<Row> {
    let Axis::Label(label) = &ask.axis else { return rows };
    let has = |row: &Row| {
        let read = match label.as_str() {
            "version" => row.version.as_str(),
            "commit" => row.commit.as_str(),
            _ => "",
        };
        row.labels.contains_key(label) || !read.is_empty()
    };
    let mut named = BTreeMap::new();
    for row in rows.iter_mut().filter(|row| !has(row)) {
        let (run, arms) = named.entry(row.file.clone()).or_insert_with(|| named_in(Path::new(&row.file), label));
        if let Some(value) = run.as_ref().or_else(|| arms.get(row.labels.get("scheduler")?)) {
            row.labels.insert(label.clone(), value.clone());
        }
    }
    rows
}

/// `rows` without those of a series any of `labels` keys, and how many
/// series that leaves out: A label that names a thing of one boot, a pid or
/// a tid, keys no series from one run to the next.
pub fn without(rows: Vec<Row>, labels: &[&str]) -> (Vec<Row>, usize) {
    let (out, kept): (Vec<Row>, Vec<Row>) = rows.into_iter().partition(|row| labels.iter().any(|label| row.labels.contains_key(*label)));
    let series: BTreeSet<(&str, &BTreeMap<String, String>)> = out.iter().map(|row| (row.metric.as_str(), &row.labels)).collect();
    (kept, series.len())
}

/// What the runs are compared along.
#[derive(Clone, Debug, PartialEq)]
pub enum Axis {
    /// A label's values: scheduler, version, commit or any other a series
    /// carries.
    Label(String),
    /// Each run's capture.
    Capture,
    /// Named groups, each the rows read from the files at or under its
    /// paths.
    Group(Vec<(String, Vec<PathBuf>)>),
}

impl Axis {
    pub fn name(&self) -> &str {
        match self {
            Axis::Label(label) => label,
            Axis::Capture => "capture",
            Axis::Group(_) => "group",
        }
    }

    /// Whether its values go in version order, and byte order otherwise.
    fn versions(&self) -> bool {
        matches!(self, Axis::Label(label) if label == "version")
    }

    /// Whether its values read in an order of their own, a release after
    /// the one before it.
    pub fn ordered(&self) -> bool {
        self.versions() || *self == Axis::Capture
    }
}

/// The pairs of groups sublimation compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pairs {
    All,
    Adjacent,
    VsBest,
}

impl Pairs {
    pub fn word(self) -> &'static str {
        match self {
            Pairs::All => "all",
            Pairs::Adjacent => "adjacent",
            Pairs::VsBest => "vs-best",
        }
    }

    pub fn named(word: &str) -> Option<Pairs> {
        [Pairs::All, Pairs::Adjacent, Pairs::VsBest].into_iter().find(|p| p.word() == word)
    }
}

/// What a comparison is asked: Its axis, the labels left out of every cell,
/// the pairs, which way is better and the seed.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    pub axis: Axis,
    pub drop: Vec<String>,
    /// Adjacent along an ordered axis and all otherwise, unset.
    pub pairs: Option<Pairs>,
    pub higher_better: bool,
    pub seed: u64,
}

impl Ask {
    /// By a label's values, or by capture under that name.
    pub fn by(label: &str) -> Ask {
        let axis = if label == "capture" { Axis::Capture } else { Axis::Label(label.to_string()) };
        Ask { axis, drop: Vec::new(), pairs: None, higher_better: false, seed: SEED }
    }

    pub fn pairs(&self) -> Pairs {
        self.pairs.unwrap_or(if self.axis.ordered() { Pairs::Adjacent } else { Pairs::All })
    }

    pub fn better(&self) -> &'static str {
        if self.higher_better { "higher" } else { "lower" }
    }
}

/// A group of one cell: sublimation's numbers over its runs, and the runs'
/// values in the order they were read.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Group {
    pub group: String,
    #[serde(default)]
    pub n: u64,
    #[serde(default)]
    pub mean: Option<f64>,
    #[serde(default)]
    pub median: Option<f64>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(skip_deserializing)]
    pub values: Vec<f64>,
    /// best, tied or not-best by Hsu's MCB: None with one group.
    #[serde(default)]
    pub mcb: Option<String>,
}

/// Two groups of one cell compared.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Pair {
    pub a: String,
    pub b: String,
    #[serde(default)]
    pub cliff: Option<f64>,
    #[serde(default)]
    pub magnitude: Option<String>,
    #[serde(default)]
    pub mw_p: Option<f64>,
    #[serde(default)]
    pub perm_p: Option<f64>,
    #[serde(default)]
    pub power_n: Option<u64>,
    #[serde(default)]
    pub power_censored: bool,
}

/// Games-Howell's p for two groups of a cell that holds three or more.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Howell {
    pub a: String,
    pub b: String,
    #[serde(default)]
    pub p: Option<f64>,
}

#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    groups: Vec<Group>,
    #[serde(default)]
    pairs: Vec<Pair>,
    #[serde(default)]
    games_howell: Option<Vec<Howell>>,
}

/// One cell of a metric: The labels beside the axis, in byte order of
/// `k=v`, and its groups in the axis's order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub labels: Vec<(String, String)>,
    pub groups: Vec<Group>,
    pub pairs: Vec<Pair>,
    pub games_howell: Option<Vec<Howell>>,
    /// Its groups' names by their means, the largest first, as
    /// sublimation's sort orders them: Groups of one mean in the cell's own
    /// order, and one with no mean after them. None where the cell is not
    /// ranked, with under three groups or along an axis with an order of
    /// its own.
    pub rank: Vec<String>,
}

/// Labels as a document holds them: One object, in their own order.
fn object<S: Serializer>(labels: &[(String, String)], s: S) -> Result<S::Ok, S::Error> {
    s.collect_map(labels.iter().map(|(name, value)| (name, value)))
}

/// A cell as a document holds it: Its name, its labels, whether its groups
/// are compared, and a rank of null where it has none.
impl Serialize for Cell {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Written<'a> {
            cell: String,
            #[serde(serialize_with = "object")]
            labels: &'a [(String, String)],
            groups: &'a [Group],
            rank: Option<&'a [String]>,
            compared: bool,
            pairs: &'a [Pair],
            games_howell: &'a Option<Vec<Howell>>,
        }
        let rank = (!self.rank.is_empty()).then_some(self.rank.as_slice());
        let compared = self.groups.len() > 1;
        Written { cell: self.name(), labels: &self.labels, groups: &self.groups, rank, compared, pairs: &self.pairs, games_howell: &self.games_howell }.serialize(s)
    }
}

impl Cell {
    /// The cell as a report names it, its labels a space apart: A series
    /// with no label beside the axis is the one cell of its metric.
    pub fn name(&self) -> String {
        if self.labels.is_empty() {
            return "(no labels)".to_string();
        }
        self.labels.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(" ")
    }
}

/// A metric's cells, in the order of their labels.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Metric {
    pub metric: String,
    pub cells: Vec<Cell>,
}

/// A comparison's answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Compared {
    /// How many files the rows were read from.
    pub files: usize,
    pub by: String,
    pub better: &'static str,
    pub pairs: &'static str,
    pub seed: u64,
    /// Rows left out for want of the axis.
    pub skipped: usize,
    /// What sublimation cannot say, since it sees no run: A line each.
    pub warnings: Vec<String>,
    pub metrics: Vec<Metric>,
}

/// A trajectory's scan, each None sublimation's own default.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scan {
    pub perms: Option<u64>,
    pub alpha: Option<String>,
    pub min_effect: Option<String>,
}

/// A cell a change point moved, and by how much: The cell as a report names
/// it, with its labels.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Moved {
    pub cell: String,
    #[serde(skip_deserializing, serialize_with = "object")]
    pub labels: Vec<(String, String)>,
    #[serde(default)]
    pub cliff: Option<f64>,
}

/// A change point the cells of a metric share.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Jump {
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub range: Vec<String>,
    #[serde(default)]
    pub p_dense: Option<f64>,
    #[serde(default)]
    pub p_sparse: Option<f64>,
    #[serde(default)]
    pub cells_moved: u64,
    #[serde(default)]
    pub cells_total: u64,
    #[serde(default)]
    pub effect: Option<f64>,
    #[serde(default)]
    pub top: Vec<Moved>,
}

/// sublimation's scan of one metric along the axis.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Trajectory {
    #[serde(default)]
    pub segments: Vec<String>,
    #[serde(default)]
    pub cells: u64,
    #[serde(default)]
    pub perms: u64,
    #[serde(default)]
    pub alpha: Option<f64>,
    #[serde(default)]
    pub min_effect: Option<f64>,
    /// The curve one cell alone follows: None over more than one.
    #[serde(default)]
    pub shape: Option<String>,
    #[serde(default)]
    pub jumps: Vec<Jump>,
}

#[derive(Deserialize)]
struct Scanned {
    trajectory: Trajectory,
}

/// A metric's trajectory.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Along {
    pub metric: String,
    #[serde(flatten)]
    pub trajectory: Trajectory,
}

/// A trajectory's answer over every metric.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Trajectories {
    pub files: usize,
    pub by: String,
    pub seed: u64,
    pub skipped: usize,
    pub metrics: Vec<Along>,
}

const FNV_OFFSET: u64 = 14695981039346656037;
const FNV_PRIME: u64 = 0x100000001b3;
const SPLIT: u64 = 0x9e3779b97f4a7c15;

/// FNV-1a carried on from `state`.
fn fnv(state: u64, text: &str) -> u64 {
    text.bytes().fold(state, |state, byte| (state ^ u64::from(byte)).wrapping_mul(FNV_PRIME))
}

/// The seed a metric's scan takes from the one a comparison was given.
pub fn metric_seed(seed: u64, metric: &str) -> u64 {
    fnv(seed ^ FNV_OFFSET, metric)
}

/// The seed one cell takes, `key` its labels as `k=v` in byte order with a
/// comma between: A cell's own, so one cell's draws move no other's.
pub fn cell_seed(seed: u64, metric: &str, key: &str) -> u64 {
    fnv(metric_seed(seed, metric) ^ SPLIT, key)
}

/// How two versions stand: One leading v or V aside, two runs of digits
/// compare as integers, a digit sorts before any other byte and other bytes
/// by value. Where one ends first, the longer sorts first when it goes on
/// with -, ~ or a letter, a pre-release, and the shorter otherwise. The rule
/// can run in a circle, so it sorts nothing by itself: `in_version_order`
/// does.
pub fn version_cmp(a: &str, b: &str) -> Ordering {
    let bare = |v: &str| v.strip_prefix(['v', 'V']).unwrap_or(v).as_bytes().to_vec();
    let (a, b) = (bare(a), bare(b));
    let digits = |bytes: &[u8], from: usize| bytes[from..].iter().take_while(|b| b.is_ascii_digit()).count();
    let whole = |run: &[u8]| run.iter().skip_while(|d| **d == b'0').copied().collect::<Vec<u8>>();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match (a[i].is_ascii_digit(), b[j].is_ascii_digit()) {
            (true, true) => {
                let (x, y) = (digits(&a, i), digits(&b, j));
                let (left, right) = (whole(&a[i..i + x]), whole(&b[j..j + y]));
                match left.len().cmp(&right.len()).then_with(|| left.cmp(&right)) {
                    Ordering::Equal => {}
                    other => return other,
                }
                i += x;
                j += y;
            }
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            (false, false) => {
                match a[i].cmp(&b[j]) {
                    Ordering::Equal => {}
                    other => return other,
                }
                i += 1;
                j += 1;
            }
        }
    }
    let pre_release = |next: u8| next == b'-' || next == b'~' || next.is_ascii_alphabetic();
    match (a.get(i), b.get(j)) {
        (Some(next), None) if pre_release(*next) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (None, Some(next)) if pre_release(*next) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        _ => Ordering::Equal,
    }
}

/// `values` in version order: Each placed by how many of the others sort
/// strictly before it, ties in byte order.
pub fn in_version_order(mut values: Vec<String>) -> Vec<String> {
    values.sort();
    let before = |v: &String| values.iter().filter(|o| version_cmp(o, v) == Ordering::Less).count();
    let mut placed: Vec<(usize, String)> = values.iter().map(|v| (before(v), v.clone())).collect();
    placed.sort();
    placed.into_iter().map(|(_, v)| v).collect()
}

/// A cell's labels as `k=v`, in byte order.
type CellKey = Vec<String>;

/// A cell's groups in the axis's order, each with its runs' values in the
/// order they were read.
type Groups = Vec<(String, Vec<f64>)>;

/// The rows keyed into each metric's cells.
struct Keyed<'a> {
    files: usize,
    skipped: usize,
    /// The files each group's rows were read from.
    backing: BTreeMap<String, BTreeSet<&'a str>>,
    metrics: BTreeMap<&'a str, BTreeMap<CellKey, Groups>>,
}

fn keyed<'a>(rows: &'a [Row], ask: &Ask) -> Result<Keyed<'a>, String> {
    let axis = &ask.axis;
    if let Axis::Label(label) = axis
        && ask.drop.contains(label)
    {
        return Err(format!("--drop-label {label} leaves out the axis itself"));
    }
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let named: Vec<(&str, Vec<PathBuf>)> = match axis {
        Axis::Group(groups) => groups.iter().map(|(name, paths)| (name.as_str(), paths.iter().map(|p| real(p)).collect())).collect(),
        _ => Vec::new(),
    };
    let mut homes: BTreeMap<&str, Option<&str>> = BTreeMap::new();
    let mut out = Keyed { files: 0, skipped: 0, backing: BTreeMap::new(), metrics: BTreeMap::new() };
    let mut runs: BTreeSet<(&str, CellKey, String, &str, &str)> = BTreeSet::new();
    let mut files: BTreeSet<&str> = BTreeSet::new();
    for row in rows {
        files.insert(&row.file);
        let Some(value) = row.value else { continue };
        let mut labels: BTreeMap<&str, &str> = row.labels.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        if !row.version.is_empty() {
            labels.entry("version").or_insert(&row.version);
        }
        if !row.commit.is_empty() {
            labels.entry("commit").or_insert(&row.commit);
        }
        let group = match axis {
            Axis::Label(label) => labels.remove(label.as_str()).map(String::from),
            Axis::Capture => Some(row.capture.clone()),
            Axis::Group(_) => {
                if !homes.contains_key(row.file.as_str()) {
                    let file = real(Path::new(&row.file));
                    let mut of = named.iter().filter(|(_, paths)| paths.iter().any(|p| file.starts_with(p))).map(|(name, _)| *name);
                    let home = of.next();
                    if let (Some(first), Some(second)) = (home, of.next()) {
                        return Err(format!("{} is in two groups, {first} and {second}", row.file));
                    }
                    homes.insert(&row.file, home);
                }
                homes[row.file.as_str()].map(String::from)
            }
        };
        let Some(group) = group else {
            out.skipped += 1;
            continue;
        };
        if group.contains(['\t', '\n']) {
            return Err(format!("the {} value {group:?} of {} holds a tab or a line end", axis.name(), row.metric));
        }
        // A build's commit moves with its version, so each stays out of a
        // cell compared along the other.
        match axis {
            Axis::Label(label) if label == "version" => drop(labels.remove("commit")),
            Axis::Label(label) if label == "commit" => drop(labels.remove("version")),
            _ => {}
        }
        for label in &ask.drop {
            labels.remove(label.as_str());
        }
        let mut key: CellKey = labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
        key.sort();
        if !runs.insert((&row.metric, key.clone(), group.clone(), &row.capture, &row.file)) {
            return Err(format!(
                "{} [{}] holds two rows of one run under {} {group} ({}): A run counts once, so the labels left out of a cell have to leave its series apart",
                row.metric,
                key.join(" "),
                axis.name(),
                row.file
            ));
        }
        out.backing.entry(group.clone()).or_default().insert(&row.file);
        let cell = out.metrics.entry(&row.metric).or_default().entry(key).or_default();
        match cell.iter_mut().find(|(g, _)| *g == group) {
            Some((_, values)) => values.push(value),
            None => cell.push((group, vec![value])),
        }
    }
    out.files = files.len();
    let versions = axis.versions();
    for groups in out.metrics.values_mut().flat_map(|cells| cells.values_mut()) {
        if versions {
            let order = in_version_order(groups.iter().map(|(g, _)| g.clone()).collect());
            groups.sort_by_key(|(g, _)| order.iter().position(|o| o == g));
        } else {
            groups.sort_by(|(a, _), (b, _)| a.cmp(b));
        }
    }
    Ok(out)
}

fn labels_of(key: &CellKey) -> Vec<(String, String)> {
    key.iter().filter_map(|pair| pair.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// `text` as a file sublimation reads its lines from.
pub(crate) fn lines_file(text: &str) -> io::Result<File> {
    let mut file = tools::unnamed()?;
    file.write_all(text.as_bytes())?;
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

/// sublimation's --json answer to `compare` with `words` over `lines`, each
/// a group, a value and a cell a tab apart, read as `T`. A thread that
/// finds PRISM exiting halts.
fn asked<T: serde::de::DeserializeOwned>(words: &[String], lines: &str, of: &str) -> Result<T, String> {
    let file = lines_file(lines).map_err(|e| format!("{of}: its lines for {SUBLIMATION}: {e}"))?;
    let words = ["compare", "1", "2", "--delim", "\t"].into_iter().chain(words.iter().map(String::as_str));
    let answer = tools::sublimation(words, Some(file), &format!("compare, {of}"))?;
    serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} compare, {of}: its answer did not read: {e}"))
}

/// Each of `jobs` through `each`, a few side by side, in the jobs' order.
fn side_by_side<J: Sync, T: Send>(jobs: &[J], each: impl Fn(&J) -> Result<T, String> + Sync) -> Result<Vec<T>, String> {
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<Result<T, String>>>> = Mutex::new(jobs.iter().map(|_| None).collect());
    let workers = thread::available_parallelism().map_or(1, |n| n.get()).min(SIDE_BY_SIDE).min(jobs.len());
    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let at = next.fetch_add(1, Atomic::Relaxed);
                    let Some(job) = jobs.get(at) else { break };
                    let answer = each(job);
                    done.lock().unwrap_or_else(|e| e.into_inner())[at] = Some(answer);
                }
            });
        }
    });
    let done = done.into_inner().unwrap_or_else(|e| e.into_inner());
    done.into_iter().map(|answer| answer.unwrap_or_else(|| Err("a comparison's worker ended early".to_string()))).collect()
}

fn lines_of(groups: &[(String, Vec<f64>)], cell: Option<&str>) -> String {
    let mut lines = String::new();
    for (group, values) in groups {
        for value in values {
            match cell {
                Some(cell) => lines.push_str(&format!("{group}\t{value}\t{cell}\n")),
                None => lines.push_str(&format!("{group}\t{value}\n")),
            }
        }
    }
    lines
}

/// What sublimation cannot say of the cells, since it sees no run: The
/// groups one run backs, and each label that moves with the axis and so
/// keeps cells to one of its values.
fn warnings(keyed: &Keyed, ask: &Ask) -> Vec<String> {
    let axis = ask.axis.name();
    let mut out = Vec::new();
    if keyed.backing.len() < 2 {
        return out;
    }
    let lone: Vec<&str> = keyed.backing.iter().filter(|(_, files)| files.len() == 1).map(|(g, _)| g.as_str()).collect();
    if !lone.is_empty() {
        out.push(format!(
            "{axis} value(s) one run backs: {}. A run is what a comparison resamples, so a p-value says nothing of a group of one: Repeat the run for each",
            lone.join(", ")
        ));
    }
    // A label's metrics, the cells it keeps to one value and the cells in all.
    let mut moving: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for cells in keyed.metrics.values() {
        let groups: BTreeSet<&str> = cells.values().flatten().map(|(g, _)| g.as_str()).collect();
        if groups.len() < 2 {
            continue;
        }
        let kept = cells.values().filter(|held| held.len() == 1).count();
        let mut under: BTreeMap<&str, BTreeMap<&str, BTreeSet<&str>>> = BTreeMap::new();
        for (key, held) in cells {
            for (label, value) in key.iter().filter_map(|pair| pair.split_once('=')) {
                under.entry(label).or_default().entry(value).or_default().extend(held.iter().map(|(g, _)| g.as_str()));
            }
        }
        for (label, values) in under {
            if values.values().all(|groups| groups.len() == 1) {
                let at = moving.entry(label).or_default();
                *at = (at.0 + 1, at.1 + kept, at.2 + cells.len());
            }
        }
    }
    for (label, (metrics, kept, cells)) in moving {
        out.push(format!(
            "label '{label}' moves with {axis} and keeps {kept} of {cells} cells in {metrics} metric(s) to one {axis} value: Where it is each value's own, leave it out with --drop-label {label} to compare across it"
        ));
    }
    out
}

/// Why `rows` cannot be compared as `ask` says, when they cannot: The axis
/// left out of its own cells, a file in two groups or a run that would count
/// twice in one cell.
pub fn refusal(rows: &[Row], ask: &Ask) -> Option<String> {
    keyed(rows, ask).err()
}

/// `rows` compared as `ask` says: Each cell's groups through sublimation's
/// compare, a cell's seed its own. A thread that finds PRISM exiting halts.
pub fn compared(rows: &[Row], ask: &Ask) -> Result<Compared, String> {
    let keyed = keyed(rows, ask)?;
    let pairs = ask.pairs();
    struct Job<'a> {
        metric: &'a str,
        key: &'a CellKey,
        groups: &'a Groups,
    }
    let jobs: Vec<Job> = keyed
        .metrics
        .iter()
        .flat_map(|(metric, cells)| cells.iter().map(move |(key, groups)| Job { metric, key, groups }))
        .collect();
    let answers = side_by_side(&jobs, |job| {
        let mut words = vec!["--pairs".to_string(), pairs.word().to_string()];
        words.extend(["--seed".to_string(), cell_seed(ask.seed, job.metric, &job.key.join(",")).to_string()]);
        if ask.higher_better {
            words.push("--higher-better".to_string());
        }
        let of = format!("{} [{}]", job.metric, job.key.join(" "));
        let answer: Answer = asked(&words, &lines_of(job.groups, None), &of)?;
        if !answer.groups.iter().map(|g| &g.group).eq(job.groups.iter().map(|(g, _)| g)) {
            return Err(format!("{SUBLIMATION} compare, {of}: its groups are not the {} it was given", job.groups.len()));
        }
        Ok(answer)
    })?;
    let mut metrics: Vec<Metric> = Vec::new();
    for (job, answer) in jobs.iter().zip(answers) {
        let groups = answer.groups.into_iter().zip(job.groups).map(|(g, (_, values))| Group { values: values.clone(), ..g }).collect();
        let cell = Cell { labels: labels_of(job.key), groups, pairs: answer.pairs, games_howell: answer.games_howell, rank: Vec::new() };
        match metrics.last_mut().filter(|m| m.metric == job.metric) {
            Some(metric) => metric.cells.push(cell),
            None => metrics.push(Metric { metric: job.metric.to_string(), cells: vec![cell] }),
        }
    }
    if !ask.axis.ordered() {
        rank(&mut metrics)?;
    }
    Ok(Compared {
        files: keyed.files,
        by: ask.axis.name().to_string(),
        better: ask.better(),
        pairs: pairs.word(),
        seed: ask.seed,
        skipped: keyed.skipped,
        warnings: warnings(&keyed, ask),
        metrics,
    })
}

/// The rank by mean of every cell that holds three groups or more, by one
/// sort of sublimation's over them all: Each group a line of its cell, its
/// place in the cell and its mean, the largest mean first and then the
/// cells in their order, which keeps each cell's lines as the first sort
/// left them.
fn rank(metrics: &mut [Metric]) -> Result<(), String> {
    let mut lines = String::new();
    for (at, cell) in metrics.iter().flat_map(|m| &m.cells).enumerate().filter(|(_, cell)| cell.groups.len() > 2) {
        for (group, mean) in cell.groups.iter().enumerate().filter_map(|(group, g)| Some((group, g.mean?))) {
            lines.push_str(&format!("{at}\t{group}\t{mean}\n"));
        }
    }
    let by_mean = ["sort", "--keyed", "--field", "3", "--numeric", "--desc", "--delim", "\t"];
    let by_cell = ["--then", "sort", "--keyed", "--field", "1", "--numeric", "--delim", "\t"];
    let mut ranked: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for line in crate::lines_of(&[by_mean.as_slice(), by_cell.as_slice()].concat(), &lines)? {
        let mut columns = line.split('\t').map(str::parse::<usize>);
        match (columns.next(), columns.next()) {
            (Some(Ok(at)), Some(Ok(group))) => ranked.entry(at).or_default().push(group),
            _ => return Err(format!("{SUBLIMATION} sort: its line {line:?} is no cell and group")),
        }
    }
    for (at, cell) in metrics.iter_mut().flat_map(|m| &mut m.cells).enumerate().filter(|(_, cell)| cell.groups.len() > 2) {
        let by_mean = ranked.remove(&at).unwrap_or_default();
        let with_none = (0..cell.groups.len()).filter(|group| cell.groups[*group].mean.is_none());
        cell.rank = by_mean.into_iter().chain(with_none).filter_map(|group| cell.groups.get(group)).map(|g| g.group.clone()).collect();
    }
    Ok(())
}

/// Each run of `rows`, a file in the order first read, and its own value
/// for each cell and group: No statistic, since a run holds one row a cell
/// and group.
pub fn by_run(rows: &[Row], ask: &Ask) -> Result<Vec<(String, Vec<Means>)>, String> {
    let mut files: Vec<&str> = Vec::new();
    for row in rows {
        if !files.contains(&row.file.as_str()) {
            files.push(&row.file);
        }
    }
    let mut out = Vec::new();
    for file in files {
        let own: Vec<Row> = rows.iter().filter(|r| r.file == file).cloned().collect();
        let keyed = keyed(&own, ask)?;
        let mut means = Vec::new();
        for (metric, cells) in &keyed.metrics {
            for (key, groups) in cells {
                let cell = Cell { labels: labels_of(key), ..Cell::default() }.name();
                let groups = groups.iter().filter_map(|(g, values)| values.first().map(|v| (g.clone(), *v))).collect();
                means.push(Means { metric: (*metric).to_string(), cell, groups });
            }
        }
        out.push((file.to_string(), means));
    }
    Ok(out)
}

/// `rows` scanned along the axis: Every cell of a metric in one call of
/// sublimation's compare --trajectory, its lines in the axis's order and
/// then the cells', each cell under the name its seed would hash. A metric
/// with one value along the axis has nothing to scan and is left out. The
/// scan has no direction, so which way is better changes nothing of it. A
/// thread that finds PRISM exiting halts.
pub fn trajectories(rows: &[Row], ask: &Ask, scan: &Scan) -> Result<Trajectories, String> {
    let keyed = keyed(rows, ask)?;
    let versions = ask.axis.versions();
    struct Job<'a> {
        metric: &'a str,
        cells: &'a BTreeMap<CellKey, Groups>,
        lines: String,
    }
    let jobs: Vec<Job> = keyed
        .metrics
        .iter()
        .filter_map(|(metric, cells)| {
            let mut along: Vec<String> = cells.values().flatten().map(|(g, _)| g.clone()).collect();
            along.sort();
            along.dedup();
            if along.len() < 2 {
                return None;
            }
            let along = if versions { in_version_order(along) } else { along };
            let mut lines = String::new();
            for value in &along {
                for (key, groups) in cells {
                    let held: Groups = groups.iter().filter(|(g, _)| g == value).cloned().collect();
                    lines.push_str(&lines_of(&held, Some(&key.join(","))));
                }
            }
            Some(Job { metric, cells, lines })
        })
        .collect();
    let answers = side_by_side(&jobs, |job| {
        let mut words = vec!["--trajectory".to_string(), "--cell".to_string(), "3".to_string()];
        words.extend(["--seed".to_string(), metric_seed(ask.seed, job.metric).to_string()]);
        if let Some(perms) = scan.perms {
            words.extend(["--perms".to_string(), perms.to_string()]);
        }
        if let Some(alpha) = &scan.alpha {
            words.extend(["--alpha".to_string(), alpha.clone()]);
        }
        if let Some(effect) = &scan.min_effect {
            words.extend(["--min-effect".to_string(), effect.clone()]);
        }
        let mut scanned: Scanned = asked(&words, &job.lines, job.metric)?;
        for moved in scanned.trajectory.jumps.iter_mut().flat_map(|jump| jump.top.iter_mut()) {
            if let Some(key) = job.cells.keys().find(|key| key.join(",") == moved.cell) {
                let cell = Cell { labels: labels_of(key), ..Cell::default() };
                moved.cell = cell.name();
                moved.labels = cell.labels;
            }
        }
        Ok(scanned.trajectory)
    })?;
    Ok(Trajectories {
        files: keyed.files,
        by: ask.axis.name().to_string(),
        seed: ask.seed,
        skipped: keyed.skipped,
        metrics: jobs.iter().zip(answers).map(|(job, trajectory)| Along { metric: job.metric.to_string(), trajectory }).collect(),
    })
}

/// `v` to `digits` significant digits, as C's %g prints it.
fn sig(v: f64, digits: usize) -> String {
    if v == 0.0 {
        return "0".to_string();
    }
    if !v.is_finite() {
        return v.to_string();
    }
    let places = digits.saturating_sub(1);
    let sci = format!("{v:.places$e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let trimmed = |s: &str| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s.to_string() };
    if exp < -4 || exp >= digits as i32 {
        let sign = if exp < 0 { '-' } else { '+' };
        return format!("{}e{sign}{:02}", trimmed(mantissa), exp.abs());
    }
    let places = usize::try_from(places as i32 - exp).unwrap_or(0);
    trimmed(&format!("{v:.places$}"))
}

fn num(v: Option<f64>, digits: usize) -> String {
    v.map_or_else(|| "-".to_string(), |v| sig(v, digits))
}

fn fixed(v: Option<f64>, places: usize) -> String {
    v.map_or_else(|| "-".to_string(), |v| format!("{v:.places$}"))
}

fn signed(v: Option<f64>) -> String {
    v.map_or_else(|| "-".to_string(), |v| format!("{v:+.2}"))
}

fn spread(g: &Group) -> String {
    format!("{} ({}..{})", num(g.mean, 6), num(g.min, 4), num(g.max, 4))
}

/// The comparison as a report prints it: Each metric, each of its cells and
/// each pair's numbers a line, MCB's word for each group and, where they
/// are ranked, the groups by their means.
pub fn comparison_text(c: &Compared) -> String {
    let mut lines: Vec<String> = Vec::new();
    for metric in &c.metrics {
        lines.push(String::new());
        lines.push(format!("METRIC {}", metric.metric));
        for cell in &metric.cells {
            lines.push(format!("  [{}]", cell.name()));
            if let [only] = cell.groups.as_slice() {
                lines.push(format!("    only {} [N={}]: mean {}, no comparison", only.group, only.n, spread(only)));
                continue;
            }
            let group = |name: &str| cell.groups.iter().find(|g| g.group == name);
            for pair in &cell.pairs {
                let (Some(a), Some(b)) = (group(&pair.a), group(&pair.b)) else { continue };
                let power = match pair.power_n {
                    Some(n) if pair.power_censored => format!(">{n}"),
                    Some(n) => n.to_string(),
                    None => "-".to_string(),
                };
                lines.push(format!(
                    "    {} vs {} [N={}/{}]: mean {} vs {} | cliff {} ({}) | mw p={} | perm p={} | power {power}",
                    a.group,
                    b.group,
                    a.n,
                    b.n,
                    spread(a),
                    spread(b),
                    signed(pair.cliff),
                    pair.magnitude.as_deref().unwrap_or("-"),
                    fixed(pair.mw_p, 3),
                    fixed(pair.perm_p, 3),
                ));
            }
            let words: Vec<String> = cell.groups.iter().map(|g| format!("{}={}", g.group, g.mcb.as_deref().unwrap_or("-"))).collect();
            lines.push(format!("    MCB ({}=better): {}", c.better, words.join(" ")));
            if !cell.rank.is_empty() {
                lines.push("    rank by mean, largest first:".to_string());
                let ranked = |name: &String| [name.clone(), group(name).map_or_else(String::new, |g| num(g.mean, 6))];
                lines.extend(table::laid(&[left(6, 0), left(2, 0)], &[""; 0], &cell.rank.iter().map(ranked).collect::<Vec<_>>()));
            }
        }
    }
    lines.join("\n")
}

/// `answer`, a comparison's or a trajectory's by `name`, as the one JSON
/// document --json writes.
fn written(name: &str, answer: &impl Serialize) -> String {
    format!("{{\"schema_version\":1,\"{name}\":{}}}", serde_json::to_string(answer).unwrap_or_else(|_| "null".to_string()))
}

/// A comparison as one JSON document: What was asked, each warning, and
/// each metric's cells with a cell's labels as an object beside its name.
pub fn document(c: &Compared) -> String {
    written("compare", c)
}

/// A trajectory's scans as one JSON document.
pub fn trajectory_document(t: &Trajectories) -> String {
    written("trajectory", t)
}

/// The pairs of `c` whose permutation p is under `under`, the lowest first
/// and the comparison's own order within one p, by sublimation's sort,
/// each a table's row: The metric with its cell's labels, the pair, each
/// group's mean, Cliff's delta, its magnitude and the p. A thread that
/// finds PRISM exiting halts.
pub fn pairs_under(c: &Compared, under: f64) -> Result<Vec<[String; 7]>, String> {
    let mut held: Vec<(f64, [String; 7])> = Vec::new();
    for metric in &c.metrics {
        for cell in &metric.cells {
            let series = if cell.labels.is_empty() { metric.metric.clone() } else { format!("{}{{{}}}", metric.metric, cell.name()) };
            let mean = |name: &str| num(cell.groups.iter().find(|g| g.group == name).and_then(|g| g.mean), 6);
            for pair in &cell.pairs {
                let Some(p) = pair.perm_p.filter(|p| *p < under) else { continue };
                let magnitude = pair.magnitude.clone().unwrap_or_else(|| "-".to_string());
                held.push((p, [series.clone(), format!("{} vs {}", pair.a, pair.b), mean(&pair.a), mean(&pair.b), signed(pair.cliff), magnitude, format!("{p:.4}")]));
            }
        }
    }
    let lines: String = held.iter().enumerate().map(|(at, (p, _))| format!("{at}\t{p}\n")).collect();
    let mut rows: Vec<Option<[String; 7]>> = held.into_iter().map(|(_, row)| Some(row)).collect();
    crate::lines_of(&["sort", "--keyed", "--field", "2", "--numeric", "--delim", "\t"], &lines)?
        .iter()
        .map(|line| {
            let at = line.split('\t').next().and_then(|at| at.parse::<usize>().ok());
            at.and_then(|at| rows.get_mut(at)?.take()).ok_or_else(|| format!("{SUBLIMATION} sort: its line {line:?} is no pair it was given"))
        })
        .collect()
}

/// The trajectories as a report prints them: Each metric's change points, or
/// that it has none.
pub fn trajectory_text(t: &Trajectories) -> String {
    let mut lines: Vec<String> = Vec::new();
    for along in &t.metrics {
        let scan = &along.trajectory;
        lines.push(String::new());
        lines.push(format!("TRAJECTORY {} ({} {} values, {} cells)", along.metric, scan.segments.len(), t.by, scan.cells));
        if scan.jumps.is_empty() {
            lines.push(format!("  no change point at alpha {}", num(scan.alpha, 6)));
        }
        for jump in &scan.jumps {
            lines.push(format!(
                "  jump {} -> {}: p_dense={} p_sparse={}, cells moved {}/{}, median |delta| {}",
                jump.from,
                jump.to,
                fixed(jump.p_dense, 3),
                fixed(jump.p_sparse, 3),
                jump.cells_moved,
                jump.cells_total,
                fixed(jump.effect, 2),
            ));
            for moved in &jump.top {
                lines.push(format!("    top: [{}] delta {}", moved.cell, signed(moved.cliff)));
            }
        }
    }
    lines.join("\n")
}
