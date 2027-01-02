//! A reading's statistic taken from its series' files by sublimation's CLI
//! with --json: PRISM computes none of them itself. Every call is one command
//! line through `answered`, which adds --json and reads the answer into a
//! Rust type, and these are all PRISM asks of sublimation: count; quantile Q
//! --nearest; min, max, mean, sum and stdev; where CLAUSE then count or mean;
//! histogram --edges E1,E2.., how many values stand at or under each edge
//! with how many there are and their sum, at once;
//! group 1 count, alone or after a where; describe, a column's mean and
//! spread at once, and under --field N --integer a column of whole numbers
//! summed up; group 1 sum 2 then where, sort --keyed and head, what stands
//! under each name summed, held to a bound, put in order and cut to its
//! first few; and search -n -a -F, the scan of a scheduler's output. A
//! series of more files than sublimation's command line takes goes to it as
//! one file on its stdin, their lines in turn.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use prism_core::tools::{self, SUBLIMATION};
use serde::Deserialize;
use serde_json::Number;

use crate::spec::{Reading, Stat};

/// The most FILEs sublimation's command line takes.
pub const FILES: usize = 256;

/// What a reading read.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Num(f64),
    Hist(Hist),
    /// Its series was empty.
    Missing,
}

/// A cumulative histogram: At each edge, how many values were at most it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hist {
    pub edges: Vec<f64>,
    pub cumulative: Vec<u64>,
    pub count: u64,
    pub sum: f64,
}

impl Value {
    pub fn num(&self) -> Option<f64> {
        match self {
            Value::Num(v) => Some(*v),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    value: Option<f64>,
}

/// sublimation's histogram at edges: How many values stand at or under each
/// edge, in the edges' order, how many there are and their sum. Of no value
/// it answers the count alone.
#[derive(Deserialize)]
struct Counts {
    n: u64,
    #[serde(default)]
    edges: Vec<AtOrUnder>,
    #[serde(default)]
    sum: f64,
}

#[derive(Deserialize)]
struct AtOrUnder {
    count: u64,
}

#[derive(Deserialize)]
pub(crate) struct Lines {
    pub(crate) lines: Vec<String>,
}

/// What sublimation's describe says of a column of whole numbers: How many
/// there are, the least, the quartiles and the most as the numbers they
/// are, each written whole, and the mean and the sample (n-1) standard
/// deviation.
#[derive(Clone, Debug, PartialEq)]
pub struct Described {
    pub n: u64,
    pub min: Number,
    pub q25: Number,
    pub q50: Number,
    pub q75: Number,
    pub max: Number,
    pub mean: f64,
    pub stdev: f64,
}

/// describe's answer, which holds a count alone of a column with no number.
#[derive(Deserialize)]
struct Describe {
    n: u64,
    min: Option<Number>,
    q25: Option<Number>,
    q50: Option<Number>,
    q75: Option<Number>,
    max: Option<Number>,
    mean: Option<f64>,
    stdev: Option<f64>,
}

/// sublimation's describe of column `column` of `files`, its numbers read
/// as the 64-bit integers they are, signed or not: None where the files
/// hold none. A thread that finds PRISM exiting halts.
pub fn described(files: &[PathBuf], column: usize) -> Result<Option<Described>, String> {
    if files.is_empty() {
        return Ok(None);
    }
    let said: Describe = answered(&verb(&["describe", "--field", &column.to_string(), "--integer"]), files, &[])?;
    let whole = || Some(Described { n: said.n, min: said.min?, q25: said.q25?, q50: said.q50?, q75: said.q75?, max: said.max?, mean: said.mean?, stdev: said.stdev? });
    Ok(whole())
}

/// One sublimation command line over `files`, and the number it answers:
/// None when the series held none. A thread that finds PRISM exiting halts.
fn ask(verb: &[String], files: &[PathBuf], then: &[&str]) -> Result<Option<f64>, String> {
    if files.is_empty() {
        return Ok(None);
    }
    let answer: Answer = answered(verb, files, then)?;
    Ok(answer.value)
}

/// How many lines of `file` each value of its first column leads, of the
/// lines the `where` clause `test` holds when one is given: sublimation's
/// group count. A thread that finds PRISM exiting halts.
pub fn count_by_first(file: &Path, test: Option<&str>) -> Result<BTreeMap<String, u64>, String> {
    let files = [file.to_path_buf()];
    let answer: Lines = match test {
        Some(t) => answered(&verb(&["where", t]), &files, &["--then", "group", "1", "count"])?,
        None => answered(&verb(&["group", "1", "count"]), &files, &[])?,
    };
    answer
        .lines
        .iter()
        .map(|l| match l.split_once(' ').map(|(k, n)| (k, n.parse::<u64>())) {
            Some((k, Ok(n))) => Ok((k.to_string(), n)),
            _ => Err(format!("{SUBLIMATION} group: its line {l:?} is no key and count")),
        })
        .collect()
}

/// The median of each of `groups`, in their order: sublimation's, every
/// group in one call. A thread that finds PRISM exiting halts.
pub fn medians(groups: &[Vec<f64>]) -> Result<Vec<f64>, String> {
    let lines: String = groups.iter().enumerate().flat_map(|(at, group)| group.iter().map(move |value| format!("{at} {value}\n"))).collect();
    let mut medians = vec![None; groups.len()];
    for line in lines_of(&["group", "1", "median", "2", "--json"], &lines)? {
        let read = line.split_once(' ').and_then(|(at, median)| Some((at.parse::<usize>().ok()?, median.parse::<f64>().ok()?)));
        let (at, median) = read.ok_or_else(|| format!("{SUBLIMATION} group: its line {line:?} is no group and median"))?;
        medians[at] = Some(median);
    }
    medians.into_iter().collect::<Option<_>>().ok_or_else(|| format!("{SUBLIMATION} group: a group of no value has no median"))
}

/// One file of every line of `files`, each file's in turn: What sublimation
/// reads on its stdin in their place. A file whose last line ends in no
/// newline is given one, so no value of one file runs into the next file's
/// first.
fn joined(files: &[PathBuf]) -> Result<File, String> {
    let said = |e: io::Error| format!("the lines of {} files as one: {e}", files.len());
    let mut all = tools::unnamed().map_err(said)?;
    for file in files {
        let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        all.write_all(&bytes).map_err(said)?;
        if bytes.last().is_some_and(|last| *last != b'\n') {
            all.write_all(b"\n").map_err(said)?;
        }
    }
    all.seek(SeekFrom::Start(0)).map_err(said)?;
    Ok(all)
}

/// sublimation's --json answer to one command line over `files`, read as `T`.
/// More than `FILES` of them are read from its stdin as one, where a line it
/// refuses is counted across them all.
pub(crate) fn answered<T: serde::de::DeserializeOwned>(verb: &[String], files: &[PathBuf], then: &[&str]) -> Result<T, String> {
    let (as_one, named): (_, &[PathBuf]) = if files.len() > FILES { (Some(joined(files)?), &[]) } else { (None, files) };
    let of = if as_one.is_some() { format!(", its lines those of {} files in turn", files.len()) } else { String::new() };
    let what = verb.iter().map(String::as_str).chain(then.iter().copied()).collect::<Vec<_>>().join(" ");
    let words = verb.iter().map(OsStr::new).chain(named.iter().map(|file| file.as_os_str())).chain(then.iter().map(OsStr::new));
    let answer = tools::sublimation(words, as_one, &what).map_err(|e| format!("{e}{of}"))?;
    serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} {what}: its answer did not read: {e}"))
}

/// The lines sublimation's --json answers one command line with over
/// `lines`, its stdin: None of no line, which it is not asked.
pub(crate) fn lines_of(words: &[&str], lines: &str) -> Result<Vec<String>, String> {
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let what = words.join(" ");
    let said = |e: io::Error| format!("{SUBLIMATION} {what}: its lines: {e}");
    let mut file = tools::unnamed().map_err(said)?;
    file.write_all(lines.as_bytes()).map_err(said)?;
    file.seek(SeekFrom::Start(0)).map_err(said)?;
    let answer = tools::sublimation(words, Some(file), &what)?;
    let read: Lines = serde_json::from_slice(&answer).map_err(|e| format!("{SUBLIMATION} {what}: its answer did not read: {e}"))?;
    Ok(read.lines)
}

fn verb(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

fn count(files: &[PathBuf]) -> Result<Option<f64>, String> {
    ask(&verb(&["count"]), files, &[])
}

/// How many values hold `clause`, a `where` clause on the one column.
fn counted(files: &[PathBuf], clause: String) -> Result<Option<f64>, String> {
    ask(&["where".to_string(), clause], files, &["--then", "count"])
}

/// `r` read over `files`, its hist at `edges`.
pub fn read(r: &Reading, files: &[PathBuf], edges: &[f64]) -> Result<Value, String> {
    let num = |v: Option<f64>| v.map_or(Value::Missing, Value::Num);
    let over = r.over.unwrap_or(0.0);
    match r.stat {
        Stat::Count => count(files).map(num),
        Stat::Quantile => {
            let q = r.q.unwrap_or(0.5).to_string();
            ask(&verb(&["quantile", &q, "--nearest"]), files, &[]).map(num)
        }
        Stat::Min => ask(&verb(&["min"]), files, &[]).map(num),
        Stat::Max => ask(&verb(&["max"]), files, &[]).map(num),
        Stat::Mean => ask(&verb(&["mean"]), files, &[]).map(num),
        Stat::Sum => ask(&verb(&["sum"]), files, &[]).map(num),
        Stat::Stdev => ask(&verb(&["stdev"]), files, &[]).map(num),
        Stat::Above => counted(files, format!("1 > {over}")).map(num),
        Stat::Equal => counted(files, format!("1 == {over}")).map(num),
        Stat::ShareAbove => {
            let total = count(files)?.unwrap_or(0.0);
            if total == 0.0 {
                return Ok(Value::Missing);
            }
            Ok(Value::Num(counted(files, format!("1 > {over}"))?.unwrap_or(0.0) / total))
        }
        Stat::Hist => {
            if files.is_empty() {
                return Ok(Value::Missing);
            }
            let at = edges.iter().map(f64::to_string).collect::<Vec<_>>().join(",");
            let read: Counts = answered(&verb(&["histogram", "--edges", &at]), files, &[])?;
            if read.n == 0 {
                return Ok(Value::Missing);
            }
            if read.edges.len() != edges.len() {
                return Err(format!("{SUBLIMATION} histogram --edges {at}: {} edges answered of {}", read.edges.len(), edges.len()));
            }
            let cumulative = read.edges.iter().map(|edge| edge.count).collect();
            Ok(Value::Hist(Hist { edges: edges.to_vec(), cumulative, count: read.n, sum: read.sum }))
        }
        Stat::TailMean => {
            let q = r.q.unwrap_or(0.5).to_string();
            let Some(edge) = ask(&verb(&["quantile", &q, "--nearest"]), files, &[])? else {
                return Ok(Value::Missing);
            };
            ask(&["where".to_string(), format!("1 >= {edge}")], files, &["--then", "mean"]).map(num)
        }
    }
}

/// The mean of the numbers in `file`, one a line, and their sample (n-1)
/// standard deviation where there are two or more: sublimation's describe,
/// which says both. None where the file holds no number.
pub fn mean_and_spread(file: &Path) -> Result<Option<(f64, Option<f64>)>, String> {
    let said: Describe = answered(&verb(&["describe"]), &[file.to_path_buf()], &[])?;
    Ok(said.mean.map(|mean| (mean, said.stdev.filter(|_| said.n >= 2))))
}
