//! What a run leaves of a program that crashes, as far as its limits say.
mod common;

use std::process::Command;

use common::{PRISM, drop_log, on_its_own, text};

/// A command that says its soft limit on a core file and its hard one.
const SAYS: [&str; 3] = ["/bin/sh", "-c", "echo \"| $(ulimit -S -c) $(ulimit -H -c)\""];

/// What a run's command says, its PRISM started by a shell that would let
/// it leave the largest core file the box allows.
fn said(arms: &[&[&str]]) -> String {
    let mut run = Command::new("/bin/sh");
    run.args(["-c", "ulimit -S -c \"$(ulimit -H -c)\"; exec \"$@\"", "sh"]);
    for options in arms {
        run.args([PRISM, "arm", "--no-lock"]).args(*options);
    }
    let out = on_its_own(run.args(SAYS)).output().unwrap();
    drop_log(&out);
    let printed = text(&out.stdout);
    printed.lines().find_map(|line| line.strip_prefix("| ")).unwrap_or_else(|| panic!("{printed}{}", text(&out.stderr))).to_string()
}

/// Whatever its caller's limit, a run's command may leave no core file, and
/// can raise its own where it means to. One whose run asks may leave any the
/// box allows, and a PRISM under that run leaves it so.
#[test]
fn what_a_run_starts_leaves_no_core_file_unless_the_run_asks() {
    let none = said(&[&[]]);
    let hard = none.strip_prefix("0 ").unwrap_or_else(|| panic!("{none}"));
    let all = format!("{hard} {hard}");
    assert_eq!(said(&[&["--core-files"]]), all);
    assert_eq!(said(&[&["--core-files"], &[]]), all);
    assert_eq!(said(&[&[], &[]]), none);
}
