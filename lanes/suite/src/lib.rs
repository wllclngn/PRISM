//! The suite lane: A project's tests, run as the project says to run them.
//! Each project describes its suite in one file of its own tree, the files
//! of every folder handed over are joined into one graph, and the graph is
//! sorted so that each step runs after what it is after. A step's exit code
//! is its whole answer, and a step that fails stops only what named it.
#![forbid(unsafe_code)]

pub mod against;
pub mod file;
pub mod graph;
pub mod needs;
pub mod report;
pub mod run;
pub mod scratch;
pub mod trace;
