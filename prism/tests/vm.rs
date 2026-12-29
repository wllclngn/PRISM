//! prism vm over a guest that boots an image, as a user runs it: The binary
//! itself, against the lane's stand-ins for QEMU, ssh, curl and qemu-img.
//! PRISM keeps its guests and the box's lock in one folder of the user's and
//! its runs in another, so each case puts folders of its own over the two, in
//! a mount namespace nothing else sees.
#[path = "../../lanes/vm/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use common::booted::staged;
use common::{kept, stand_in};
use prism_core::user::User;
use prism_vm::{guest, recording};

/// What puts the case's folders in place, each named with the place it
/// takes, and starts the rest of its words as the user again.
const APART: &str = r#"u=$1; g=$2; shift 2
while [ "$1" != -- ]; do mkdir -p "$1" "$2" && mount --bind "$1" "$2" || exit 99; shift 2; done
shift
exec unshare -U --map-user="$u" --map-group="$g" "$@""#;

/// prism vm for the case in `dir`.
fn vm(dir: &Path, words: &[&str]) -> Output {
    let me = User::invoking().expect("the invoking user");
    let (uid, gid) = (me.uid.to_string(), me.gid.to_string());
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urm", "sh", "-c", APART, "sh", &uid, &gid]);
    for (own, place) in [("cache", me.home.join(".cache/prism")), ("tmp", "/tmp/prism".into())] {
        cmd.arg(dir.join(own)).arg(place);
    }
    cmd.arg("--").arg(env!("CARGO_BIN_EXE_prism")).arg("vm").args(words);
    cmd.env("PATH", path).env("XDG_RUNTIME_DIR", dir).env("GIT_CONFIG_GLOBAL", "/dev/null");
    cmd.env_remove("PRISM_CHILD").env_remove("PRISM_FLOOR").env_remove("PRISM_LOG");
    cmd.output().expect("unshare, of util-linux")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The run's folder, as its log names it.
fn folder(log: &str) -> String {
    let at = log.lines().find_map(|line| line.split_once("FOLDER: ")).map(|(_, at)| at.trim().to_string()).unwrap_or_else(|| panic!("no folder in:\n{log}"));
    assert!(at.starts_with("/tmp/prism/vm/case/"), "{at}");
    at
}

/// Where the case has the folder a run named.
fn own(dir: &Path, folder: &str) -> PathBuf {
    dir.join("tmp").join(folder.strip_prefix("/tmp/prism/").expect("under the runs' folder"))
}

/// A guest whose command starts as the image's own user, with nothing to
/// push and one path to bring back.
const GUEST: &str = "name = \"case\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\npull = [\"/var/tmp/results\"]\n";

/// A guest is built once and run over and over: Each run ends with its
/// command's own answer, a test's 77 and 78 among them, and --json says how
/// it went in one document.
#[test]
fn a_guest_is_built_once_and_each_run_ends_with_its_commands_own_answer() {
    let dir = staged("binary", GUEST);
    let file = dir.join("guest.toml").display().to_string();
    let run = |words: &[&str]| vm(&dir, &[&["run"], words, &[file.as_str(), "make", "test"]].concat());

    // Nothing to boot before it is built.
    let out = run(&[]);
    let form = format!("case has no finished provision: prism vm build {file}");
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).lines().any(|line| line.ends_with(&form)), "{}{}", text(&out.stdout), text(&out.stderr));
    assert!(kept(&dir, "qemu.argv").is_empty());

    let out = vm(&dir, &["build", &file]);
    assert_eq!(out.status.code(), Some(0), "{}{}", text(&out.stdout), text(&out.stderr));
    assert!(dir.join("cache/vm/guests/case/ready.toml").is_file(), "in the case's own cache");
    let again = vm(&dir, &["build", &file]);
    assert!(again.status.success() && text(&again.stdout).contains("case is built from what its file says now: "), "{}", text(&again.stdout));
    assert_eq!(kept(&dir, "qemu.argv").len(), 2, "two boots for the one build");

    fs::create_dir_all(dir.join("state/guest/var/tmp/results")).unwrap();
    fs::write(dir.join("state/guest/var/tmp/results/r.txt"), "a result\n").unwrap();
    for (exit, code) in [(0, 0), (3, 1), (77, 77), (78, 78)] {
        fs::write(dir.join("state/exit"), exit.to_string()).unwrap();
        let out = run(&["--json"]);
        assert_eq!(out.status.code(), Some(code), "{exit}: {}", text(&out.stderr));
        assert!(text(&out.stderr).lines().any(|line| line.ends_with(&format!("COMMAND: exited {exit}"))), "{}", text(&out.stderr));
        let folder = folder(&text(&out.stderr));
        let journal = if exit == 0 { "null".to_string() } else { format!("\"{folder}/{}\"", guest::JOURNAL_FILE) };
        let doc = format!(
            "{{\"guest\":\"case\",\"command\":[\"make\",\"test\"],\"exit\":{{\"code\":{exit},\"signal\":null,\"sent\":null}},\"timed_out\":false,\"guest_down\":false,\"folder\":\"{folder}\",\"pulled\":[\"{folder}/results\"],\"recording\":null,\"journal\":{journal}}}\n"
        );
        assert_eq!(text(&out.stdout), doc);
        assert_eq!(fs::read_to_string(own(&dir, &folder).join("results/r.txt")).unwrap(), "a result\n");
    }
}

/// A run past its file's bound is stopped and ends 1, whatever its command
/// would have said.
#[test]
fn a_run_past_its_bound_ends_1() {
    let dir = staged("binary-bound", &format!("{GUEST}bound = 1\n"));
    let file = dir.join("guest.toml").display().to_string();
    assert!(vm(&dir, &["build", &file]).status.success());
    fs::write(dir.join("state/sleep"), "60").unwrap();
    let out = vm(&dir, &["run", &file, "make", "test"]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stdout));
    assert!(text(&out.stdout).lines().any(|line| line.contains("[ERROR]  COMMAND: ") && line.ends_with(", past its bound of 1 s")), "{}", text(&out.stdout));
}

/// --montauk hands the guest this box's montauk with words of its own, and
/// the document names the capture.
#[test]
fn a_run_records_its_command_in_the_guest() {
    let dir = staged("binary-montauk", GUEST);
    let file = dir.join("guest.toml").display().to_string();
    assert!(vm(&dir, &["build", &file]).status.success());
    stand_in(&dir, "montauk", "#!/bin/sh\nexit 0\n");
    let out = vm(&dir, &["drive", "--json", "--montauk", "--trace 'make,sh' --trace-syscall-set", &file, "sh", "-c", "exit 78"]);
    assert_eq!(out.status.code(), Some(78), "{}", text(&out.stderr));
    let folder = folder(&text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("\"recording\":\"{folder}/{}\"", recording::CAPTURE)), "{}", text(&out.stdout));
    assert_eq!(fs::read_to_string(own(&dir, &folder).join(recording::CAPTURE)).unwrap(), "a capture\n");
    let steps = kept(&dir, "ssh.log");
    assert!(steps.iter().any(|step| step.contains("/montauk --trace make,sh --trace-syscall-set --trace-out ")), "{steps:#?}");
}
