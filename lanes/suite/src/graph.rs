//! The one graph a run's steps are: Every project's file joined, each step
//! a node and each step it is after a lean. The graph is sorted by what
//! still waits: A step that waits on nothing is ready, the first of them in
//! the order the files give goes next, and it counts down whatever named
//! it. So a run goes the same way every time, and a project names only what
//! it leans on itself.

use std::collections::BTreeSet;

pub use prism_core::graph::sorted;

use crate::file::{Hold, Kept, Project, Read, Step};

/// The steps of a run, in the order their projects and files give them.
#[derive(Clone, Debug, Default)]
pub struct Suite {
    pub projects: Vec<Project>,
    nodes: Vec<Node>,
    /// Every step, each after what it is after: Short of the whole where
    /// some of them wait on each other.
    order: Vec<usize>,
}

#[derive(Clone, Debug)]
struct Node {
    project: usize,
    /// Its place in its project's file.
    step: usize,
    /// The steps it is after, by their places here.
    after: Vec<usize>,
    /// Those of a project that is not in the run.
    outside: Vec<String>,
}

/// The steps a command line picks, and those of them that run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Picked {
    /// In the order they run.
    pub steps: Vec<usize>,
    /// The bench and held steps named, which run for it.
    pub released: BTreeSet<usize>,
    /// The steps said to have passed in a run before: None of them runs, and
    /// what is after one goes.
    pub passed: BTreeSet<usize>,
}

/// The projects read, joined: The suite, and every fault that only the
/// whole shows. A project whose file is no TOML has no steps to lean on, so
/// a lean on one is no fault of its own.
pub fn joined(read: &[Read]) -> (Suite, Vec<String>) {
    let mut faults = Vec::new();
    let projects: Vec<Project> = read.iter().map(|read| read.project.clone()).collect();
    for (i, project) in projects.iter().enumerate() {
        if let Some(other) = projects[..i].iter().find(|other| other.name == project.name) {
            faults.push(format!("two projects are named {}: {} and {}", project.name, other.root.display(), project.root.display()));
        }
    }
    let mut suite = Suite { projects, nodes: Vec::new(), order: Vec::new() };
    for (project, held) in suite.projects.iter().enumerate() {
        suite.nodes.extend((0..held.steps.len()).map(|step| Node { project, step, after: Vec::new(), outside: Vec::new() }));
    }
    for at in 0..suite.nodes.len() {
        let project = suite.nodes[at].project;
        let own = suite.projects[project].name.clone();
        for lean in suite.step(at).after.clone() {
            let (whose, step) = lean.split_once(':').unwrap_or((&own, &lean));
            // The nearest reading first: A project's own name is itself.
            let named = if whose == own { Some(project) } else { suite.projects.iter().position(|p| p.name == whose) };
            let found = named.and_then(|project| suite.find(project, step));
            match (named, found) {
                (_, Some(found)) if found == at => faults.push(format!("{} is after itself", suite.name(at))),
                (_, Some(found)) => suite.nodes[at].after.push(found),
                (None, None) => suite.nodes[at].outside.push(lean),
                (Some(project), None) if !read[project].parsed => {}
                (Some(_), None) => faults.push(format!("{} is after {whose}:{step}, and {whose} has no step of that name", suite.name(at))),
            }
        }
    }
    let (order, loops) = sorted(&suite.nodes.iter().map(|node| node.after.clone()).collect::<Vec<_>>());
    suite.order = order;
    for turn in loops {
        let names: Vec<String> = turn.iter().chain(turn.first()).map(|at| suite.name(*at)).collect();
        faults.push(format!("no step of a loop can go first: {}", names.join(" is after ")));
    }
    (suite, faults)
}

impl Suite {
    /// How many steps it holds.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub fn project(&self, at: usize) -> &Project {
        &self.projects[self.nodes[at].project]
    }

    pub fn step(&self, at: usize) -> &Step {
        let node = &self.nodes[at];
        &self.projects[node.project].steps[node.step]
    }

    /// The step as PROJECT:STEP, by its place where its file names none.
    pub fn name(&self, at: usize) -> String {
        let (project, step) = (&self.project(at).name, &self.step(at).name);
        match step.is_empty() {
            true => format!("{project}:step {}", self.nodes[at].step + 1),
            false => format!("{project}:{step}"),
        }
    }

    /// The steps `at` is after, those of the run.
    pub fn after(&self, at: usize) -> &[usize] {
        &self.nodes[at].after
    }

    /// Whether `at` goes after `lean`, at any depth.
    pub fn follows(&self, at: usize, lean: usize) -> bool {
        let (mut seen, mut left) = (BTreeSet::new(), self.after(at).to_vec());
        while let Some(next) = left.pop() {
            if next == lean {
                return true;
            }
            if seen.insert(next) {
                left.extend(self.after(next));
            }
        }
        false
    }

    /// The steps `at` is after that no project of the run holds.
    pub fn outside(&self, at: usize) -> &[String] {
        &self.nodes[at].outside
    }

    /// The step of `project` named `name`: The first of that name.
    fn find(&self, project: usize, name: &str) -> Option<usize> {
        (0..self.nodes.len()).find(|at| self.nodes[*at].project == project && self.step(*at).name == name)
    }

    /// The steps a word of the command line names, and whether it names one
    /// step and not a whole project.
    fn named(&self, word: &str) -> Result<(Vec<usize>, bool), String> {
        if let Some((project, step)) = word.split_once(':') {
            let found = self.projects.iter().position(|p| p.name == project).and_then(|project| self.find(project, step));
            return found.map(|at| (vec![at], true)).ok_or_else(|| format!("no step {word} is in this run: prism suite list names each"));
        }
        let steps: Vec<usize> = (0..self.projects.len()).filter_map(|project| self.find(project, word)).collect();
        let project = self.projects.iter().position(|p| p.name == word);
        match (steps.as_slice(), project) {
            ([], None) => Err(format!("no step or project {word} is in this run: prism suite list names each")),
            ([], Some(project)) => Ok(((0..self.nodes.len()).filter(|at| self.nodes[*at].project == project).collect(), false)),
            ([one], None) => Ok((vec![*one], true)),
            (several, project) => {
                let mut names: Vec<String> = several.iter().map(|at| self.name(*at)).collect();
                names.extend(project.map(|_| format!("the project {word}")));
                Err(format!("{word} is {}: Name the step you mean as PROJECT:STEP", prism_core::log::listed(&names)))
            }
        }
    }

    /// What a command line picks: `only` these steps with everything each is
    /// after, or every step, and the bench and held steps that `only` or
    /// `with` names one by one. A project's name releases none of its own.
    /// Those of `passed` are left out, with what they alone are after.
    pub fn pick(&self, only: &[String], with: &[String], passed: &[String]) -> Result<Picked, String> {
        let mut done = BTreeSet::new();
        for word in passed {
            done.extend(self.named(word)?.0);
        }
        let mut released = BTreeSet::new();
        let mut chosen = BTreeSet::new();
        let mut asked = Vec::new();
        for (word, whole) in only.iter().map(|word| (word, true)).chain(with.iter().map(|word| (word, false))) {
            let (steps, one) = self.named(word)?;
            if one && steps.iter().any(|at| done.contains(at)) {
                return Err(format!("{word} is named to run and as passed: Name it once"));
            }
            if one {
                released.extend(&steps);
                asked.extend(&steps);
            } else if !whole {
                return Err(format!("--with takes a step's own name, and {word} is a project's"));
            }
            chosen.extend(steps);
        }
        if only.is_empty() {
            chosen = (0..self.nodes.len()).collect();
        }
        // A step picked brings what it is after, to the first of it.
        chosen.retain(|at| !done.contains(at));
        let mut left: Vec<usize> = chosen.iter().copied().collect();
        while let Some(at) = left.pop() {
            left.extend(self.after(at).iter().filter(|lean| !done.contains(lean) && chosen.insert(**lean)));
        }
        for at in asked {
            if let Some((step, kept)) = self.stopped_by(at, &chosen, &released) {
                return Err(format!("{} is after {}, which is {} until it is named ({}): Name it too", self.name(at), self.name(step), kept.word(), kept.why()));
            }
        }
        released.retain(|at| self.step(*at).kept.is_some());
        Ok(Picked { steps: self.order.iter().copied().filter(|at| chosen.contains(at)).collect(), released, passed: done })
    }

    /// Whether a run that has the box keeps it over the `nth` of the steps
    /// picked, one that needs none: A later step of the project holds it
    /// again, with none ahead of that one that takes the box itself. Letting
    /// go would put the project at the end of the line for a step of a
    /// moment.
    pub fn keeps_over(&self, picked: &Picked, nth: usize) -> bool {
        let project = self.nodes[picked.steps[nth]].project;
        let runs = |at: &&usize| self.step(**at).kept.is_none() || picked.released.contains(at);
        let later = picked.steps[nth + 1..].iter().take_while(|at| self.nodes[**at].project == project).filter(runs);
        later.map(|at| self.step(*at).hold).find(|hold| *hold != Hold::None) == Some(Hold::Hold)
    }

    /// The first step of `chosen` under `at`, at any depth, that runs only
    /// where it is named and is not.
    fn stopped_by(&self, at: usize, chosen: &BTreeSet<usize>, released: &BTreeSet<usize>) -> Option<(usize, &Kept)> {
        let (mut seen, mut left) = (BTreeSet::new(), self.after(at).to_vec());
        while let Some(lean) = left.pop() {
            if !chosen.contains(&lean) || !seen.insert(lean) {
                continue;
            }
            if let Some(kept) = self.step(lean).kept.as_ref().filter(|_| !released.contains(&lean)) {
                return Some((lean, kept));
            }
            left.extend(self.after(lean));
        }
        None
    }
}
