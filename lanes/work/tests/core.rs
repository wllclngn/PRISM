#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::fixture;

/// What framebench's core leaves every side to define.
const EVERY_SIDE: [&str; 18] = [
    "fb_alloc_zeroed",
    "fb_nap",
    "fb_now_ns",
    "fb_rt_priority",
    "fb_samples",
    "fb_signal_drain",
    "fb_signal_post",
    "fb_sleep_for",
    "fb_sleep_until",
    "fb_summary",
    "fb_thread_join",
    "fb_thread_name",
    "fb_thread_start",
    "fb_timer_start",
    "fb_timer_wait",
    "fb_wait",
    "fb_wake_all",
    "fb_wake_one",
];

fn core() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../workloads/framebench_core.c")
}

/// The names the core's object leaves undefined, compiled alone under `gates`
/// with every warning an error and no function's frame past 4000 bytes, where
/// a side with no compiler runtime has nothing to probe a larger one with.
fn asked(case: &str, gates: &[&str]) -> Vec<String> {
    let object = fixture(&format!("core-{case}")).join("core.o");
    let cc = env::var("CC").unwrap_or_else(|_| "cc".into());
    let built = Command::new(&cc)
        .args(["-std=c23", "-O2", "-fno-stack-protector", "-fno-pie", "-Wall", "-Wextra", "-Wframe-larger-than=4000", "-Werror", "-c", "-o"])
        .arg(&object)
        .args(gates)
        .arg(core())
        .output()
        .expect("the compiler ran");
    assert!(built.status.success(), "{case}: {}", String::from_utf8_lossy(&built.stderr));
    let nm = Command::new("nm").args(["-u", "--format=posix"]).arg(&object).output().expect("nm ran");
    assert!(nm.status.success(), "{case}: {}", String::from_utf8_lossy(&nm.stderr));
    let mut names: Vec<String> = String::from_utf8_lossy(&nm.stdout).lines().filter_map(|l| l.split_whitespace().next()).map(String::from).collect();
    names.sort();
    names
}

fn with(more: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = EVERY_SIDE.iter().chain(more).map(|n| n.to_string()).collect();
    names.sort();
    names
}

#[test]
fn the_game_s_core_asks_its_side_for_the_header_s_names_and_nothing_of_a_libc() {
    assert_eq!(asked("bare", &[]), with(&[]));
    assert_eq!(asked("prism", &["-DFB_HUB", "-DFB_BG_SPAWN"]), with(&["fb_bg_spawn", "fb_hub_call", "fb_hub_start", "fb_hub_stop"]));
    assert_eq!(asked("semaphore", &["-DFB_SEMAPHORE"]), with(&["fb_done_set", "fb_done_wait", "fb_sem_release", "fb_sem_wait"]));
}
