//! A ticket held to the kernels a project's CI verifies on. A ticket that
//! stands in for a CI job is only as good as its kernels are the job's: The
//! workflow is read as it stands at each check, build and run, and a ticket
//! whose kernels are no longer the ones it names is refused.

use std::fs;
use std::path::Path;

use prism_core::child::Spawn;
use prism_core::user::User;

use crate::boot::{self, Fault};
use crate::{reason, rig};

/// What a ticket's `ci` names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ci {
    /// The workflow: Its URL, or a file of this box's.
    pub workflow: String,
    /// The jobs of it whose matrices hold the kernels.
    pub jobs: Vec<String>,
    /// Each git kernel of the whole ticket as its URL and its ref, which a
    /// narrowed matrix leaves as they are.
    pub kernels: Vec<(String, String)>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// A plain or a quoted value, past what a comment adds to its line.
fn value(v: &str) -> &str {
    let v = v.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = v.strip_prefix(quote) {
            return rest.split(quote).next().unwrap_or_default();
        }
    }
    v.split(" #").next().unwrap_or_default().trim_end()
}

/// The lines under `key` among `lines`, themselves the lines of one mapping:
/// None where the mapping has no such key with a block under it.
fn under<'a, 'b>(lines: &'b [&'a str], key: &str) -> Option<&'b [&'a str]> {
    let level = indent(lines.first()?);
    let at = lines.iter().position(|line| indent(line) == level && line.trim_end().trim_start() == format!("{key}:"))?;
    let below = &lines[at + 1..];
    // A list may stand at its key's own level.
    let inside = |line: &&str| indent(line) > level || indent(line) == level && line.trim_start().starts_with("- ");
    let end = below.iter().position(|line| !inside(line)).unwrap_or(below.len());
    (end > 0).then(|| &below[..end])
}

/// The kernels `job` of a workflow runs on, each its URL and its tag: The
/// `kernel` list of its matrix, a block of `key: value` lines an entry. A
/// job that is not there and a list written any other way are errors, since
/// an answer with a kernel missing would pass for the whole.
pub fn matrix(workflow: &str, job: &str) -> Result<Vec<(String, String)>, String> {
    let lines: Vec<&str> = workflow.lines().filter(|line| !matches!(line.trim_start().chars().next(), None | Some('#'))).collect();
    let jobs = under(&lines, "jobs").ok_or("the workflow names no jobs")?;
    let job_lines = under(jobs, job).ok_or_else(|| format!("the workflow has no job {job}"))?;
    let listed = under(job_lines, "strategy").and_then(|s| under(s, "matrix")).and_then(|m| under(m, "kernel"));
    let listed = listed.ok_or_else(|| format!("job {job} has no matrix of kernels under strategy"))?;
    let mut found: Vec<[Option<String>; 2]> = Vec::new();
    for line in listed {
        let line = line.trim_start();
        let field = match line.strip_prefix("- ") {
            Some(first) => {
                found.push([None, None]);
                first
            }
            None => line,
        };
        let entry = found.last_mut().ok_or_else(|| format!("job {job}: its kernels are no list"))?;
        let (key, said) = field.split_once(':').filter(|(key, _)| !key.contains(['{', '['])).ok_or_else(|| format!("job {job}: a kernel is written in a form that is not read: {line}"))?;
        match key.trim() {
            "url" => entry[0] = Some(value(said).to_string()),
            "tag" => entry[1] = Some(value(said).to_string()),
            _ => {}
        }
    }
    found
        .into_iter()
        .map(|entry| match entry {
            [Some(url), Some(tag)] if !url.is_empty() && !tag.is_empty() => Ok((url, tag)),
            _ => Err(format!("job {job}: a kernel of its matrix has no url and tag")),
        })
        .collect()
}

/// Why the ticket's kernels are not the ones `workflow` runs its jobs on:
/// Nothing where they are.
pub fn drift(ci: &Ci, workflow: &str) -> Result<Option<String>, String> {
    let mut theirs: Vec<(String, String)> = Vec::new();
    for job in &ci.jobs {
        for kernel in matrix(workflow, job)? {
            if !theirs.contains(&kernel) {
                theirs.push(kernel);
            }
        }
    }
    let bare = |url: &str| url.trim_end_matches('/').trim_end_matches(".git").to_string();
    let holds = |all: &[(String, String)], k: &(String, String)| all.iter().any(|a| bare(&a.0) == bare(&k.0) && a.1 == k.1);
    let named = |all: Vec<&(String, String)>| all.into_iter().map(|(url, tag)| format!("{tag} of {url}")).collect::<Vec<_>>().join(", ");
    let lacks = named(theirs.iter().filter(|k| !holds(&ci.kernels, k)).collect());
    let extra = named(ci.kernels.iter().filter(|k| !holds(&theirs, k)).collect());
    let said = match (lacks.is_empty(), extra.is_empty()) {
        (true, true) => return Ok(None),
        (false, true) => format!("it lacks {lacks}"),
        (true, false) => format!("it names {extra}, which they do not run on"),
        (false, false) => format!("it lacks {lacks}, and names {extra}, which they do not run on"),
    };
    Ok(Some(format!("the ticket's kernels are not the ones {} of {} run on now: {said}", ci.jobs.join(" and "), ci.workflow)))
}

/// The workflow as it stands now.
fn read(ci: &Ci, me: &User) -> Result<String, String> {
    if !ci.workflow.starts_with("https://") {
        return fs::read_to_string(Path::new(&ci.workflow)).map_err(|e| reason(&e));
    }
    let argv = ["curl", "-fsSL", "--retry", "3", "--connect-timeout", "20", "--max-time", "120", &ci.workflow];
    match rig::captured(Spawn::new(argv).as_user(me), "curl") {
        Ok(out) if out.ended.code == Some(0) => String::from_utf8(out.stdout).map_err(|_| "it is not text".into()),
        Ok(out) => Err(format!("curl {}", out.ended)),
        Err(Fault::Setup(why) | Fault::Failed(why)) => Err(why),
    }
}

/// What keeps a ticket from standing in for its CI: A workflow that did not
/// come, which leaves it unknown, or kernels that are not the workflow's.
pub fn lacks(ci: &Ci, me: &User) -> Vec<String> {
    if ci.workflow.starts_with("https://")
        && let Some(lack) = boot::off_path("curl", "curl")
    {
        return vec![lack];
    }
    match read(ci, me).and_then(|text| drift(ci, &text)) {
        Ok(None) => Vec::new(),
        Ok(Some(why)) => vec![why],
        Err(why) => vec![format!("whether the ticket's kernels are still the ones of {} is not known: {why}", ci.workflow)],
    }
}
