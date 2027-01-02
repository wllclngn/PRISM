//! What a step writes that goes with it, out of one folder of the run's: Its
//! TMPDIR, or all of it. A step whose writes are all scratch finds its
//! caller's home to read and not to write, no session, and its project's
//! folder under an overlay, so each of the three is after it as it was ahead
//! of it.

use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use prism_core::child::{Laid, Writes};
use prism_core::log::reason;
use prism_core::user::{self, User};
use prism_core::{paths, tree};

use crate::file::Scratch;

/// What a step starts with of its own.
#[derive(Debug, Default)]
pub struct Own {
    /// Each variable that names a folder of it.
    pub env: Vec<(&'static str, PathBuf)>,
    /// What it finds laid over the box's own files.
    pub laid: Vec<Laid>,
    /// The folders under which what it writes goes with it, so no step after
    /// it finds that.
    pub goes: Vec<PathBuf>,
}

/// What a step in `root` that finds `laid` gets of `folder`, which is fresh
/// and `me`'s and goes with the step.
pub fn own(scratch: Scratch, folder: Option<&Path>, root: &Path, laid: Vec<Laid>, me: &User) -> Result<Own, String> {
    match (scratch, folder) {
        (Scratch::All, Some(folder)) => all(folder, root, laid, me).map_err(|e| format!("{}: {}", folder.display(), reason(&e))),
        (_, Some(folder)) => Ok(Own { env: vec![("TMPDIR", folder.into())], laid, goes: vec![folder.into()] }),
        (_, None) => Ok(Own { laid, ..Own::default() }),
    }
}

/// A folder the step finds under an overlay.
struct Over<'a> {
    at: PathBuf,
    /// What shows there, by a path the step still finds it at.
    from: PathBuf,
    /// The same, as PRISM finds it.
    like: PathBuf,
    /// The files laid in it, by their paths there: An overlay takes none that
    /// is mounted in what it shows, so they are copied.
    files: Vec<(PathBuf, &'a Path)>,
}

fn all(folder: &Path, root: &Path, mut laid: Vec<Laid>, me: &User) -> io::Result<Own> {
    let [home, tmp, run] = ["home", "tmp", "run"].map(|name| folder.join(name));
    for dir in [&home, &tmp, &run] {
        DirBuilder::new().mode(0o700).create(dir)?;
    }
    let (session, mut ours) = (paths::user_run(me.uid), Vec::new());
    if me.home.is_dir() {
        ours.push(Laid { from: me.home.clone(), at: me.home.clone(), writes: Writes::Nowhere });
    }
    if session.is_dir() {
        ours.push(Laid { from: run, at: session.clone(), writes: Writes::There });
    }
    for (nth, Over { at, from, like, files }) in over(root, &laid).into_iter().enumerate() {
        let aside = folder.join(format!("tree-{nth}"));
        tree::aside(&aside, &like, &files)?;
        ours.push(Laid { from, at, writes: Writes::Aside(aside) });
    }
    user::give_tree(folder, Some(me))?;
    laid.extend(ours);
    Ok(Own { env: vec![("HOME", home), ("TMPDIR", tmp)], laid, goes: vec![folder.into(), root.into(), session] })
}

/// The project's folder and each folder `laid` shows in it, one ahead of what
/// is in it. An overlay shows nothing that is mounted in what it is over, so
/// each takes one of its own.
fn over<'a>(root: &Path, laid: &'a [Laid]) -> Vec<Over<'a>> {
    let stands = laid.iter().rev().find_map(|one| Some(one.from.join(root.strip_prefix(&one.at).ok()?)));
    let mut over = vec![Over { at: root.into(), from: root.into(), like: stands.unwrap_or_else(|| root.into()), files: Vec::new() }];
    // What is laid in a folder shows where that folder is laid after it.
    let shows = |nth: usize| {
        laid[nth + 1..].iter().fold(laid[nth].at.clone(), |at, after| match at.strip_prefix(&after.from) {
            Ok(rest) => after.at.join(rest),
            Err(_) => at,
        })
    };
    let mut inside: Vec<(PathBuf, &Laid)> = laid.iter().enumerate().map(|(nth, one)| (shows(nth), one)).filter(|(at, _)| at != root && at.starts_with(root)).collect();
    inside.sort_by(|a, b| a.0.cmp(&b.0));
    for (at, one) in inside {
        if one.from.is_dir() {
            // By then the overlay hides what stands in the folder itself.
            let from = if one.at.starts_with(root) { &one.from } else { &one.at };
            over.push(Over { at, from: from.clone(), like: one.from.clone(), files: Vec::new() });
        } else if let Some(holds) = over.iter_mut().rev().find(|over| at.starts_with(&over.at)) {
            let name = at.strip_prefix(&holds.at).map(Path::to_path_buf).unwrap_or_default();
            holds.files.push((name, &one.from));
        }
    }
    over
}
