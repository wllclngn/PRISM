#![allow(dead_code, unused_imports)]

#[path = "../../../../core/tests/common/mod.rs"]
mod shared;

use std::fs;
use std::path::{Path, PathBuf};

use prism_bench::{Bench, Context};
pub use shared::{as_helper, fixture, gone, program, role};

pub fn bench(text: &str) -> Bench {
    prism_bench::parse(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// A bench named t of one cell named c, the cell's body after its name.
pub fn one_cell(top: &str, body: &str) -> String {
    format!("name = \"t\"\ntitle = \"T\"\n{top}\n[[cell]]\nname = \"c\"\ntitle = \"C\"\n{body}")
}

pub fn write(dir: &Path, name: &str, values: &[f64]) -> PathBuf {
    let path = dir.join(name);
    let text: String = values.iter().map(|v| format!("{v}\n")).collect();
    fs::write(&path, text).expect("series file");
    path
}

pub fn values(path: &Path) -> Vec<f64> {
    fs::read_to_string(path)
        .expect("series file")
        .lines()
        .map(|l| l.trim().parse().unwrap_or_else(|_| panic!("{l:?} in {}", path.display())))
        .collect()
}

pub fn no_workload(_: &str) -> Option<PathBuf> {
    None
}

pub fn ctx<'a>(cpus: &'a [u32], vars: &'a [(String, String)]) -> Context<'a> {
    Context { cpus, workload: &no_workload, vars, user: None, mask: None }
}
