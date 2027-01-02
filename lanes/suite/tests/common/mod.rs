//! What the suite lane's tests share.
// Each test's own crate takes what it needs of these.
#![allow(dead_code, unused_imports)]

#[path = "../../../../core/tests/common/mod.rs"]
mod shared;

use std::fs;
use std::path::{Path, PathBuf};

use prism_suite::file::{self, Read};
use prism_suite::graph::{self, Suite};
pub use shared::{as_helper, fixture, program, runs};

/// A project under `folder` whose suite is `text`: Its own folder.
pub fn project(folder: &Path, name: &str, text: &str) -> PathBuf {
    let root = folder.join(name);
    fs::create_dir_all(root.join("tests")).expect("the project's folder");
    fs::write(root.join(file::FILE), text).expect("the project's file");
    root
}

/// The suite `text` writes for the project at /work/NAME, its user's home
/// /home/u.
pub fn parsed(name: &str, text: &str) -> Read {
    file::suite_of(text, &Path::new("/work").join(name), Path::new("/home/u"))
}

/// A step's name and what it is after.
pub type Lean<'a> = (&'a str, &'a [&'a str]);

/// The projects of `files` joined, each a name and its steps.
pub fn suite(files: &[(&str, &[Lean])]) -> (Suite, Vec<String>) {
    let read: Vec<Read> = files
        .iter()
        .map(|(name, steps)| {
            let steps: String = steps.iter().map(|(step, after)| format!("[[step]]\nname = \"{step}\"\nrun = [\"true\"]\nlimit = \"1m\"\nafter = {after:?}\n")).collect();
            let read = parsed(name, &format!("project = \"{name}\"\n{steps}"));
            assert_eq!(read.faults, Vec::<String>::new());
            read
        })
        .collect();
    graph::joined(&read)
}

/// Words of a command line.
pub fn words(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}
