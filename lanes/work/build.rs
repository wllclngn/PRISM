//! Builds the C workloads under PRISM's workloads/ into OUT_DIR, where the
//! lane embeds them.

use std::env;
use std::path::PathBuf;
use std::process::Command;

/// Each workload, the sources it is built from and the gates its build sets.
/// The game is framebench's core and PRISM's side of it, which runs the hub
/// and the spawner.
const WORKLOADS: [(&str, &[&str], &[&str]); 4] = [
    ("probe", &["probe.c", "common.c"], &[]),
    ("work", &["work.c", "common.c"], &[]),
    ("game", &["framebench.c", "framebench_core.c"], &["-DFB_HUB", "-DFB_BG_SPAWN"]),
    ("load", &["loadgen.c", "common.c"], &[]),
];
const FLAGS: [&str; 6] = ["-std=c23", "-O2", "-march=native", "-pthread", "-Wall", "-Wextra"];

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let dir = manifest.join("../../workloads");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
    println!("cargo::rerun-if-env-changed=CC");
    println!("cargo::rerun-if-changed={}", dir.display());
    for (name, files, gates) in WORKLOADS {
        let sources: Vec<PathBuf> = files.iter().map(|f| dir.join(f)).collect();
        let binary = out.join(format!("prism-{name}"));
        let built = Command::new(&cc)
            .args(FLAGS)
            .args(gates)
            .arg("-o")
            .arg(&binary)
            .args(&sources)
            .output()
            .unwrap_or_else(|e| panic!("{cc} did not run: {e}"));
        let stderr = String::from_utf8_lossy(&built.stderr);
        if !built.status.success() {
            panic!("{name} did not build from {files:?}:\n{stderr}");
        }
        for line in stderr.lines().filter(|l| !l.trim().is_empty()) {
            println!("cargo::warning={name}: {line}");
        }
    }
}
