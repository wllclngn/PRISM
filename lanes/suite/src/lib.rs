//! The suite lane: A project's tests, run as the project says to run them.
//! Each project describes its suite in one file of its own tree, the files
//! of every folder handed over are joined into one graph, and the graph is
//! sorted so that each step runs after what it is after. A step's exit code
//! is its whole answer, and a step that fails stops only what named it.
#![forbid(unsafe_code)]

pub mod file;
pub mod graph;
pub mod needs;
pub mod report;
pub mod run;
pub mod trace;

/// Names as a sentence lists them: a, b and c.
fn listed<S: AsRef<str>>(names: &[S]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}
