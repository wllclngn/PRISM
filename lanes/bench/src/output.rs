//! A scheduler's output as its bench's [arm] reads it: Scanned by
//! sublimation's literal search, and the lines a report shows of it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use prism_core::tools::SUBLIMATION;

use crate::spec::Scan;
use crate::stats::{Lines, answered};

/// The lines of `file` that `s` flags, each with its line number, in the
/// file's order: Those holding a `fail` pattern as spelled or an `any_case`
/// one in any case, less those holding an `except` one in any case.
pub fn scan(file: &Path, s: &Scan) -> Result<Vec<(usize, String)>, String> {
    let mut flagged = found(file, false, &s.fail)?;
    flagged.extend(found(file, true, &s.any_case)?);
    for n in found(file, true, &s.except)?.keys() {
        flagged.remove(n);
    }
    Ok(flagged.into_iter().collect())
}

/// The lines of `file` holding one of `patterns`, by line number.
fn found(file: &Path, any_case: bool, patterns: &[String]) -> Result<BTreeMap<usize, String>, String> {
    if patterns.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut verb: Vec<String> = ["search", "-n", "-a", "-F"].iter().map(|w| w.to_string()).collect();
    if any_case {
        verb.push("-i".into());
    }
    for p in patterns {
        verb.push("-e".into());
        verb.push(p.clone());
    }
    let answer: Lines = answered(&verb, &[file.to_path_buf()], &[])?;
    answer
        .lines
        .iter()
        .map(|l| match l.split_once(':').and_then(|(n, text)| n.parse::<usize>().ok().map(|n| (n, text.to_string()))) {
            Some(line) => Ok(line),
            None => Err(format!("{SUBLIMATION} search: its line {l:?} carries no line number")),
        })
        .collect()
}

/// The first `head` and the last `tail` lines of `file`, and how many lie
/// between them.
pub fn excerpt(file: &Path, head: usize, tail: usize) -> io::Result<(Vec<String>, usize, Vec<String>)> {
    let bytes = fs::read(file)?;
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    let owned = |ls: &[&str]| ls.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    if lines.len() <= head + tail {
        return Ok((owned(&lines), 0, Vec::new()));
    }
    Ok((owned(&lines[..head]), lines.len() - head - tail, owned(&lines[lines.len() - tail..])))
}
