//! What a suite's steps were seen to do with files, held to what their files
//! say of them. A graph is only as true as what each project writes down: A
//! step that reads another's build and never says so passes on a box that has
//! the build and breaks on one that has not, and nothing in the file shows
//! it. This names what was seen and is nowhere said. It starts nothing and
//! changes nothing: What a project leans on is the project's to write.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use prism_core::log::listed;

use crate::file::{Need, Project, Step, falls_under};
use crate::graph::Suite;

/// A file one step touched and another wrote, each step by its place.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Shared {
    pub by: usize,
    pub wrote: usize,
    pub file: String,
}

/// What a step's file does not say, or says and the step does not do.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Finding {
    /// It reads what `wrote` writes, and neither goes after the other.
    Unsaid { step: usize, wrote: usize, files: Vec<String> },
    /// It reads files of the project in the folder `whose`, and its file
    /// names nothing there.
    Beside { step: usize, whose: String, files: Vec<String> },
    /// These write the same files under `folder` with no order among them.
    Both { steps: Vec<usize>, folder: String, files: Vec<String> },
    /// It leaves files at `at`, which its project's file does not declare.
    Undeclared { step: usize, at: String, files: Vec<String> },
    /// It goes after `lean` and read nothing that one wrote. An order can
    /// have a reason no file shows, so this is a note.
    Unused { step: usize, lean: usize },
}

/// `path` as `project` means it: From its folder where it is relative, its .
/// and .. taken out.
fn meant(project: &Project, path: &str) -> PathBuf {
    let mut out = PathBuf::new();
    for part in project.root.join(path).components() {
        match part {
            Component::ParentDir => drop(out.pop()),
            Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// Whether `step` names something in `folder`: In its command, what it needs
/// or what it starts with.
fn names(project: &Project, step: &Step, folder: &Path) -> bool {
    let needs = step.needs.iter().flat_map(|need| match need {
        Need::Path(path) => vec![path.to_string_lossy().into_owned()],
        Need::Program(program) => vec![program.clone()],
        Need::Guest(words) => words.clone(),
        Need::Device(_) | Need::Host(_) | Need::PipeWire => Vec::new(),
    });
    let env = project.env.iter().chain(&step.env).map(|(_, value)| value.clone());
    // A word such as --root=PATH names the path in it.
    let said = |word: String| word.split(['=', ':']).any(|part| part.contains('/') && meant(project, part).starts_with(folder));
    step.run.iter().cloned().chain(needs).chain(env).any(said)
}

/// What `traced`, the steps seen, did and their files do not say. `reads` are
/// the files each read that another wrote and `writes` those that two wrote,
/// and `touched` is every file each read.
pub fn findings(suite: &Suite, traced: &BTreeMap<usize, &BTreeSet<String>>, reads: &[Shared], writes: &[Shared]) -> Vec<Finding> {
    let ordered = |a: usize, b: usize| suite.follows(a, b) || suite.follows(b, a);
    let own: BTreeSet<(usize, &str)> = writes.iter().map(|shared| (shared.by, shared.file.as_str())).collect();
    let mut found = Vec::new();

    let mut unsaid: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
    // A file both wrote is of the two writers' and no lean.
    for shared in reads.iter().filter(|shared| !ordered(shared.by, shared.wrote) && !own.contains(&(shared.by, shared.file.as_str()))) {
        unsaid.entry((shared.by, shared.wrote)).or_default().push(shared.file.clone());
    }
    let leans: BTreeSet<(usize, &String)> = unsaid.iter().flat_map(|((step, _), files)| files.iter().map(|file| (*step, file))).collect();

    let mut beside: BTreeMap<(usize, String), Vec<String>> = BTreeMap::new();
    for (step, files) in traced {
        let project = suite.project(*step);
        let Some(folder) = project.root.parent() else { continue };
        for file in files.iter().filter(|file| !leans.contains(&(*step, *file))) {
            let path = Path::new(file);
            let Some(whose) = path.strip_prefix(folder).ok().filter(|_| !path.starts_with(&project.root)).and_then(|under| under.components().next()) else { continue };
            let theirs = folder.join(whose);
            // A file that lies in the folder itself is no project's.
            if theirs != path {
                beside.entry((*step, theirs.to_string_lossy().into_owned())).or_default().push(file.clone());
            }
        }
    }
    let after_one_of = |step: usize, whose: &Path| (0..suite.len()).any(|other| suite.project(other).root == whose && suite.follows(step, other));
    beside.retain(|(step, whose), _| !names(suite.project(*step), suite.step(*step), Path::new(whose)) && !after_one_of(*step, Path::new(whose)));

    // The writers of one folder are one finding, however many pairs they are.
    let mut both: BTreeMap<String, (BTreeSet<usize>, BTreeSet<String>)> = BTreeMap::new();
    for shared in writes.iter().filter(|shared| !ordered(shared.by, shared.wrote)) {
        let folder = Path::new(&shared.file).parent().map_or_else(String::new, |folder| folder.to_string_lossy().into_owned());
        let (steps, files) = both.entry(folder).or_default();
        steps.extend([shared.by, shared.wrote]);
        files.insert(shared.file.clone());
    }

    let used: BTreeSet<(usize, usize)> = reads.iter().chain(writes).map(|shared| (shared.by, shared.wrote)).collect();
    let unused = traced.keys().flat_map(|step| suite.after(*step).iter().map(move |lean| (*step, *lean)));

    found.extend(unsaid.into_iter().map(|((step, wrote), files)| Finding::Unsaid { step, wrote, files }));
    found.extend(beside.into_iter().map(|((step, whose), files)| Finding::Beside { step, whose, files }));
    found.extend(both.into_iter().map(|(folder, (steps, files))| Finding::Both { steps: steps.into_iter().collect(), folder, files: files.into_iter().collect() }));
    found.extend(unused.filter(|(step, lean)| traced.contains_key(lean) && !used.contains(&(*step, *lean))).map(|(step, lean)| Finding::Unused { step, lean }));
    found
}

/// What `step` leaves outside its project's tree that its file does not
/// declare, of the files it `left` standing: Those in one of `roots`, the
/// folders a project builds in, by the path right under it. What is in one of
/// `own`, which are PRISM's, is no project's to declare.
pub fn undeclared(suite: &Suite, step: usize, left: &BTreeSet<String>, roots: &[PathBuf], own: &[PathBuf]) -> Vec<Finding> {
    let project = suite.project(step);
    let declared: Vec<&PathBuf> = project.writes.iter().map(|written| &written.path).chain(own).chain([&project.root]).collect();
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for file in left {
        let path = Path::new(file);
        let under = |root: &PathBuf| Some(root.join(path.strip_prefix(root).ok()?.components().next()?));
        if let Some(at) = roots.iter().find_map(under).filter(|_| !declared.iter().any(|known| falls_under(path, known))) {
            found.entry(at.to_string_lossy().into_owned()).or_default().push(file.clone());
        }
    }
    found.into_iter().map(|(at, files)| Finding::Undeclared { step, at, files }).collect()
}

impl Finding {
    /// Whether it is a word missing from a file, and not a note.
    pub fn missing(&self) -> bool {
        !matches!(self, Finding::Unused { .. })
    }

    /// The finding in one line, under a word for its kind.
    pub fn said(&self, suite: &Suite) -> String {
        let count = |files: &[String]| if files.len() == 1 { "a file".to_string() } else { format!("{} files", files.len()) };
        let first = |files: &[String]| match files {
            [] => String::new(),
            [one] => one.clone(),
            [one, rest @ ..] => format!("{one} and {} more", rest.len()),
        };
        match self {
            Finding::Unsaid { step, wrote, files } => {
                format!("UNSAID: {} reads {} that {} writes, and neither goes after the other: {}", suite.name(*step), count(files), suite.name(*wrote), first(files))
            }
            Finding::Beside { step, whose, files } => {
                format!("BESIDE: {} reads {} of {whose}, which its file never names: {}", suite.name(*step), count(files), first(files))
            }
            Finding::Both { steps, folder, files } => {
                let names: Vec<String> = steps.iter().map(|step| suite.name(*step)).collect();
                format!("BOTH: {} write {} in {folder} in no order: {}", listed(&names), count(files), first(files))
            }
            Finding::Undeclared { step, at, files } => {
                format!("UNDECLARED: {} leaves {} at {at}, which its file does not declare under writes: {}", suite.name(*step), count(files), first(files))
            }
            Finding::Unused { step, lean } => format!("UNUSED: {} goes after {} and read nothing it wrote", suite.name(*step), suite.name(*lean)),
        }
    }
}
