//! What the tests of every crate share: Each takes this file by its path, so
//! none of them writes these again.
#![allow(dead_code)]

use std::fs;
use std::io::{BufRead, BufReader};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command};
use std::sync::Once;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prism_core::tools::GIT_REDIRECT;

/// Ask `pred` every `step` until it holds, for what a test watches from
/// outside and nothing tells it of: False once `timeout` passes.
pub fn wait_for(timeout: Duration, step: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if pred() {
            return true;
        }
        let elapsed = start.elapsed();
        if elapsed >= timeout {
            return false;
        }
        std::thread::sleep(step.min(timeout - elapsed));
    }
}

/// When a change is made, counted from the start of the wait that is to see
/// it: One that asked every 100 ms would see it 70 ms later.
pub const LATE: Duration = Duration::from_millis(130);
/// How long past a change a wait on the kernel's word has to end.
pub const SEEN: Duration = Duration::from_millis(45);

/// Make `change` LATE into what `wait` runs: How long past the change the
/// wait went on.
pub fn seen_after(change: impl FnOnce() + Send + 'static, wait: impl FnOnce()) -> Duration {
    let changer = std::thread::spawn(move || {
        std::thread::sleep(LATE);
        change();
        Instant::now()
    });
    wait();
    let ended = Instant::now();
    ended.saturating_duration_since(changer.join().expect("the change is made"))
}

/// A process's name and the fields of its /proc stat line past the name:
/// Its state, its parent, its group and its session come first.
pub fn stat_of(pid: u32) -> Option<(String, Vec<String>)> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let (head, rest) = stat.rsplit_once(')')?;
    Some((head.split_once('(')?.1.to_string(), rest.split_whitespace().map(String::from).collect()))
}

/// Whether `pid` is a process that still runs: A zombie does not.
pub fn runs(pid: u32) -> bool {
    stat_of(pid).is_some_and(|(_, fields)| fields.first().is_some_and(|state| state != "Z" && state != "X"))
}

/// Whether a process of group `pgid` still runs: A zombie does not.
pub fn group_runs(pgid: u32) -> bool {
    let group = pgid.to_string();
    let Ok(entries) = fs::read_dir("/proc") else { return false };
    entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .any(|pid| runs(pid) && stat_of(pid).is_some_and(|(_, fields)| fields.get(2) == Some(&group)))
}

/// Whether `pid` ends within five seconds, if it has not.
pub fn gone(pid: u32) -> bool {
    wait_for(Duration::from_secs(5), Duration::from_millis(20), || !runs(pid))
}

/// Ends a process a case let go, with its group, however the case ends: A
/// check that fails between the two would leave it running for good. A
/// number that is another process's by then is left alone.
pub struct Ends {
    pid: u32,
    began: Option<String>,
}

impl Ends {
    pub fn with(pid: u32) -> Ends {
        Ends { pid, began: began(pid) }
    }
}

impl Drop for Ends {
    fn drop(&mut self) {
        if self.began.is_some() && began(self.pid) == self.began {
            let _ = Command::new("kill").args(["-KILL", "--", &format!("-{}", self.pid), &self.pid.to_string()]).status();
        }
    }
}

/// When process `pid` started, as its stat line has it.
fn began(pid: u32) -> Option<String> {
    stat_of(pid)?.1.get(19).cloned()
}

/// A fresh directory for one test, under the system's temp directory. It
/// stays past its test, for what a failed one holds, and goes as a later
/// run asks for its first.
pub fn fixture(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static SWEPT: Once = Once::new();
    let all = std::env::temp_dir().join("prism-tests");
    SWEPT.call_once(|| sweep(&all, "", 2));
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
    let dir = all.join(format!("{name}-{}-{nanos}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir_all(&dir).expect("scratch directory");
    dir
}

/// An executable at `path` that holds `text`, a script by its first line.
pub fn program(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().expect("a folder to stand in")).expect("the program's folder");
    fs::write(path, text).expect("the program's text");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("the program runs");
}

/// The box's git in `dir`, under no one's configuration and one name and
/// time: What it printed.
pub fn git(dir: &Path, words: &[&str]) -> String {
    let out = git_in(dir, words).output().expect("git is on PATH");
    assert!(out.status.success(), "git {words:?} in {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// The same, for the caller to run: In `dir` alone, though a hook of
/// another repository's started the suite, and with no upkeep of git's own,
/// which a commit starts and leaves to run beside the case.
pub fn git_in(dir: &Path, words: &[&str]) -> Command {
    let mut git = Command::new("git");
    git.arg("-C").arg(dir).args(["-c", "maintenance.auto=false"]).args(words).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
    for who in ["AUTHOR", "COMMITTER"] {
        git.env(format!("GIT_{who}_NAME"), "tester").env(format!("GIT_{who}_EMAIL"), "tester@example.org").env(format!("GIT_{who}_DATE"), "1700000000 +0000");
    }
    for name in GIT_REDIRECT {
        git.env_remove(name);
    }
    git
}

/// Remove the directories in `all` of test processes that have ended: Each
/// one's name opens with `opens` and holds its process, with `after` more
/// parts behind it.
pub fn sweep(all: &Path, opens: &str, after: usize) {
    for dir in fs::read_dir(all).into_iter().flatten().flatten().map(|entry| entry.path()) {
        let name = dir.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let maker = name.strip_prefix(opens).and_then(|rest| rest.rsplit('-').nth(after)).and_then(|pid| pid.parse::<u32>().ok());
        if maker.is_some_and(|pid| !Path::new("/proc").join(pid.to_string()).exists()) {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// The suite runs as a user, by no sudo: What a case reads of an account is
/// then its own, and what PRISM asks root for it asks sudo for.
pub fn as_a_user() {
    let uid = fs::metadata("/proc/self").map(|m| m.uid()).expect("this process");
    assert!(uid != 0 && std::env::var_os("SUDO_USER").is_none(), "the suite runs as a user, never as root and under no sudo");
}

/// Send process `pid` the signal kill(1) knows as `name`.
pub fn signal(pid: u32, name: &str) {
    let sent = Command::new("kill").args(["-s", name, "--", &pid.to_string()]).status().expect("kill runs");
    assert!(sent.success(), "{name} reaches process {pid}");
}

/// The words that run a test binary's `helper` test and no other.
pub const HELPER: [&str; 5] = ["--exact", "helper", "--nocapture", "--test-threads=1", "--quiet"];

/// `cmd` with nothing in its environment of a PRISM above it: A suite runs
/// under one, and what a case starts is no child of it.
pub fn on_its_own(cmd: &mut Command) -> &mut Command {
    cmd.env_remove("PRISM_CHILD").env_remove("PRISM_FLOOR").env_remove("PRISM_LOG")
}

/// This test binary run again as one helper role: Only the test named
/// `helper` runs, and it acts out ROLE.
pub fn as_helper(role: &str) -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("the test binary"));
    on_its_own(cmd.args(HELPER).env("PRISM_TEST_ROLE", role));
    cmd
}

/// `helper` started by `launcher`, a command that becomes the words put
/// after its own: In the environment the helper was given.
pub fn through(mut launcher: Command, helper: &Command) -> Command {
    launcher.arg(helper.get_program()).args(helper.get_args());
    for (key, value) in helper.get_envs() {
        match value {
            Some(value) => launcher.env(key, value),
            None => launcher.env_remove(key),
        };
    }
    launcher
}

/// A helper's stdout read up to its READY line: The lines before it, and the
/// reader to go on with.
pub fn until_ready(stdout: ChildStdout) -> (String, BufReader<ChildStdout>) {
    let mut reader = BufReader::new(stdout);
    let (mut before, mut line) = (String::new(), String::new());
    loop {
        line.clear();
        assert!(reader.read_line(&mut line).expect("the helper's stdout") > 0, "the helper ended before READY: {before}");
        if line.trim() == "READY" {
            return (before, reader);
        }
        before.push_str(&line);
    }
}

/// The role this process plays, when it is a helper.
pub fn role() -> Option<String> {
    std::env::var("PRISM_TEST_ROLE").ok()
}

/// The lines a helper logged, without the test harness's own.
pub fn logged(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter(|l| l.starts_with('[') && l.as_bytes().get(9) == Some(&b']'))
        .map(String::from)
        .collect()
}

/// The message part of a logged line, past its stamp and level.
pub fn message(line: &str) -> &str {
    line.get(20..).unwrap_or("")
}
