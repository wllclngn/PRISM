//! The one logger. Every line is `[HH:MM:SS] [LEVEL]   message`, flat, the
//! message at one column for every level. Each line goes to the command's log
//! file once one is open, and to the terminal at or above the floor: INFO, or
//! DEBUG under -v and WARN under -q. A child of a PRISM command (PRISM_CHILD=1)
//! keeps its parent's floor (PRISM_FLOOR), appends to its parent's log
//! (PRISM_LOG) and prints no intro, finish or report of its own.

use std::ffi::OsString;
use std::fmt::Display;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::SystemTime;

use crate::sys;
use crate::user::{self, User};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Debug,
    #[default]
    Info,
    Warn,
    Error,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }

    pub fn parse(s: &str) -> Option<Level> {
        match s {
            "DEBUG" => Some(Level::Debug),
            "INFO" => Some(Level::Info),
            "WARN" => Some(Level::Warn),
            "ERROR" => Some(Level::Error),
            _ => None,
        }
    }

    fn pad(self) -> &'static str {
        match self {
            Level::Info | Level::Warn => "   ",
            Level::Debug | Level::Error => "  ",
        }
    }
}

struct State {
    ready: bool,
    floor: Level,
    child: bool,
    stderr: bool,
    file: Option<File>,
    path: Option<PathBuf>,
}

static STATE: Mutex<State> = Mutex::new(State {
    ready: false,
    floor: Level::Info,
    child: false,
    stderr: false,
    file: None,
    path: None,
});

fn state() -> MutexGuard<'static, State> {
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !st.ready {
        st.ready = true;
        st.child = std::env::var("PRISM_CHILD").is_ok_and(|v| v == "1");
        if let Some(level) = std::env::var("PRISM_FLOOR").ok().and_then(|v| Level::parse(&v)) {
            st.floor = level;
        }
        // The log a parent names stands already, a file in a folder of the
        // user's own: Nothing is made at the name, no link there is
        // followed, and a folder that is not PRISM's to write under holds
        // no log of PRISM's.
        if let Some(path) = std::env::var_os("PRISM_LOG").filter(|p| !p.is_empty()).map(PathBuf::from)
            && path.parent().is_some_and(|dir| user::refused(dir, User::invoking().ok().as_ref()).is_none())
            && let Ok(file) = OpenOptions::new().append(true).custom_flags(sys::O_NOFOLLOW).open(&path)
        {
            st.file = Some(file);
            st.path = Some(path);
        }
    }
    st
}

/// Set the terminal floor and open `command`'s log in `dir`, owned by
/// `owner`: A file of its own, numbered past one a run in the same second
/// made. A child keeps its parent's floor and its parent's log.
pub fn start(command: &str, dir: &Path, floor: Level, owner: Option<&User>) -> io::Result<PathBuf> {
    let mut st = state();
    if !st.child {
        st.floor = floor;
    }
    if let Some(path) = &st.path {
        return Ok(path.clone());
    }
    let stamp = stamp();
    let mut n = 1;
    let (path, file) = loop {
        let name = if n == 1 { format!("{command}-{stamp}.log") } else { format!("{command}-{stamp}-{n}.log") };
        let path = dir.join(name);
        match user::new_file(&path, owner) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => return Err(e),
        }
    };
    st.file = Some(file);
    st.path = Some(path.clone());
    drop(st);
    crate::journal::note_log(&path);
    Ok(path)
}

/// Append to the log at `path` for the length of `act`, when this process has
/// no log of its own open: What cleans up after a run that died says so in
/// that run's log. Only while the folder the log stands in is still the
/// user's own, since one that has changed hands holds whatever its holder
/// put at the log's name.
pub fn into(path: &Path, act: impl FnOnce()) {
    let held = path.parent().is_some_and(|dir| user::refused(dir, User::invoking().ok().as_ref()).is_none());
    let lent = {
        let mut st = state();
        match held.then(|| OpenOptions::new().append(true).open(path)) {
            Some(Ok(file)) if st.file.is_none() => {
                st.file = Some(file);
                true
            }
            _ => false,
        }
    };
    act();
    if lent {
        state().file = None;
    }
}

pub fn set_floor(level: Level) {
    state().floor = level;
}

/// Print to stderr rather than stdout, which a command's one JSON document
/// then has to itself.
pub fn to_stderr() {
    state().stderr = true;
}

pub fn is_child() -> bool {
    state().child
}

pub fn path() -> Option<PathBuf> {
    state().path.clone()
}

/// What a command PRISM starts inherits: It is a child, at this floor,
/// appending to this log.
pub fn child_env() -> Vec<(&'static str, OsString)> {
    let st = state();
    let mut env = vec![
        ("PRISM_CHILD", OsString::from("1")),
        ("PRISM_FLOOR", OsString::from(st.floor.name())),
    ];
    if let Some(path) = &st.path {
        env.push(("PRISM_LOG", path.clone().into_os_string()));
    }
    env
}

/// `[HH:MM:SS]` without the brackets.
pub fn clock() -> String {
    let t = sys::local_time(SystemTime::now());
    format!("{:02}:{:02}:{:02}", t.hour, t.minute, t.second)
}

fn date_of(t: &sys::LocalTime) -> String {
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// `YYYY-MM-DD HH:MM:SS`, the local time `at` was.
pub fn date_time(at: SystemTime) -> String {
    date_of(&sys::local_time(at))
}

/// `YYYY-MM-DD HH:MM:SS +HHMM`, the local time `at` was and how far that
/// stood from UTC, which a stamp does not say.
pub fn date_zone(at: SystemTime) -> String {
    let t = sys::local_time(at);
    let (sign, minutes) = (if t.offset < 0 { '-' } else { '+' }, t.offset.unsigned_abs() / 60);
    format!("{} {sign}{:02}{:02}", date_of(&t), minutes / 60, minutes % 60)
}

/// `YYYYMMDD-HHMMSS`, the stamp a run's files carry.
pub fn stamp() -> String {
    stamp_at(SystemTime::now())
}

fn stamp_of(t: &sys::LocalTime) -> String {
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.year, t.month, t.day, t.hour, t.minute, t.second)
}

/// The stamp of a run that began at `at`.
pub fn stamp_at(at: SystemTime) -> String {
    stamp_of(&sys::local_time(at))
}

/// `YYYYMMDD-HHMMSSZ` at UTC, the stamp of a run whose folder sorts by its
/// name: A local time repeats an hour a year.
pub fn stamp_utc(at: SystemTime) -> String {
    format!("{}Z", stamp_of(&sys::utc_time(at)))
}

/// `YYYY-MM-DD HH:MM:SS`, the local second a report says it was made in.
pub fn dated() -> String {
    date_of(&sys::local_time(SystemTime::now()))
}

/// The kernel's words for an error, without its number.
pub fn reason(e: &io::Error) -> String {
    let text = e.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_string()
}

/// `names` as a sentence lists them: a, b and c.
pub fn listed<S: AsRef<str>>(names: &[S]) -> String {
    let names: Vec<&str> = names.iter().map(AsRef::as_ref).collect();
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

/// One message as the logger prints it: Each of its lines stamped, with any
/// leading whitespace dropped.
pub fn render(clock: &str, level: Level, msg: &str) -> String {
    let msg = msg.strip_suffix('\n').unwrap_or(msg);
    let mut out = String::new();
    for line in msg.split('\n') {
        out.push_str(&format!("[{clock}] [{}]{}{}\n", level.name(), level.pad(), line.trim_start()));
    }
    out
}

fn put(st: &mut State, text: &str, shown: bool) {
    if let Some(file) = st.file.as_mut() {
        let _ = file.write_all(text.as_bytes());
    }
    if shown {
        show(st, text);
    }
}

fn show(st: &State, text: &str) {
    if st.stderr {
        let _ = io::stderr().lock().write_all(text.as_bytes());
    } else {
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
}

/// Ask the user `question` on the terminal, whatever the floor, as
/// `[HH:MM:SS] [INFO]   QUESTION [Y/N]: `, and read the answer from stdin: y
/// or yes in any case is a yes, and anything else a no, the end of input
/// among them. The log keeps the question with its answer.
pub fn ask(question: &str) -> bool {
    ask_on(&mut io::stdin().lock(), question)
}

/// `ask`, the answer read from `input`.
pub fn ask_on(input: &mut impl BufRead, question: &str) -> bool {
    let line = render(&clock(), Level::Info, &format!("{question} [Y/N]: "));
    let prompt = line.trim_end_matches('\n');
    show(&state(), prompt);
    let mut answer = String::new();
    let ended = !matches!(input.read_line(&mut answer), Ok(n) if n > 0);
    let answer = answer.trim();
    let mut st = state();
    if ended {
        show(&st, "\n");
    }
    if let Some(file) = st.file.as_mut() {
        let _ = file.write_all(format!("{prompt}{answer}\n").as_bytes());
    }
    answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes")
}

pub fn emit(level: Level, msg: impl Display) {
    let text = render(&clock(), level, &msg.to_string());
    let mut st = state();
    let shown = level >= st.floor;
    put(&mut st, &text, shown);
}

pub fn debug(msg: impl Display) {
    emit(Level::Debug, msg);
}

pub fn info(msg: impl Display) {
    emit(Level::Info, msg);
}

pub fn warn(msg: impl Display) {
    emit(Level::Warn, msg);
}

pub fn error(msg: impl Display) {
    emit(Level::Error, msg);
}

/// A blank line, a table row or a child's line, verbatim: Shown with INFO,
/// kept in the log.
pub fn raw(text: &str) {
    let mut st = state();
    let shown = st.floor <= Level::Info;
    put(&mut st, &format!("{text}\n"), shown);
}

/// The one separator.
pub fn blank() {
    raw("");
}

/// A phase: One blank line, then `<Name>: <VERB>`.
pub fn section(name: &str, verb: &str) {
    blank();
    info(format!("{name}: {}", verb.to_uppercase()));
}

/// A command's first line. A child prints none.
pub fn intro(line: impl Display) {
    if !is_child() {
        info(line);
    }
}

/// A command's last line: Where its log landed. A child's parent says it.
pub fn finish() {
    if is_child() {
        return;
    }
    if let Some(path) = path() {
        info(format!("LOG: {}", path.display()));
    }
}

/// The one interrupt line. A child's goes to the log only, since its parent
/// says it on the terminal.
pub fn interrupted() {
    let line = "interrupted: Cleaning up";
    if is_child() { debug(line) } else { warn(line) }
}

/// A pre-formatted block, printed verbatim and framed by one blank line. A
/// child prints none; its parent owns the report.
pub fn report(text: &str) {
    if is_child() {
        return;
    }
    blank();
    raw(text.trim_end_matches('\n'));
    blank();
}

/// Log `msg` as an error and exit 2 through the exit guard.
pub fn die(msg: impl Display) -> ! {
    error(msg);
    crate::guard::exit(2)
}
