//! The programs PRISM runs by name: Where one is, how a word of a command
//! line is written for a shell, git held to the one repository it is asked
//! of, where montauk is and what sublimation answers.

use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::child::{Captured, Spawn};
use crate::sys;
use crate::user::User;

/// sublimation, as PATH finds it.
pub const SUBLIMATION: &str = "sublimation";

/// montauk, as PATH finds it.
pub const MONTAUK: &str = "montauk";

/// What would turn git to a repository other than the one it is run in: A
/// hook of git's sets them for all it starts.
pub const GIT_REDIRECT: [&str; 6] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_OBJECT_DIRECTORY", "GIT_CEILING_DIRECTORIES"];

/// Whether the file at `path` is a program that runs.
pub fn runs(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The file the program `name` is: Itself where it is a path, else the first
/// of its name that runs in the directories of `path`, a PATH.
pub fn found(name: impl AsRef<OsStr>, path: Option<&OsStr>) -> Option<PathBuf> {
    let name = name.as_ref();
    match name.as_encoded_bytes().contains(&b'/') {
        true => Some(PathBuf::from(name)).filter(|file| runs(file)),
        false => env::split_paths(path?).map(|dir| dir.join(name)).find(|file| runs(file)),
    }
}

/// The file the program `name` is on PRISM's own PATH.
pub fn on_path(name: &str) -> Option<PathBuf> {
    found(name, env::var_os("PATH").as_deref())
}

/// Where montauk is on PRISM's own PATH, or the refusal every command gives
/// a box without it: `what` says, as a sentence, what it was wanted for.
pub fn montauk(what: &str) -> Result<PathBuf, String> {
    on_path(MONTAUK).ok_or_else(|| format!("{MONTAUK} is not on PATH: {what}"))
}

/// `word` for a POSIX shell: As it is where a shell reads nothing in it,
/// else in single quotes.
pub fn quote(word: &str) -> String {
    let bare = !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if bare { word.to_string() } else { single_quoted(word) }
}

/// `word` in single quotes, each quote in it written as `'\''`: One word to
/// a shell whatever it holds, and never a word of the shell's own or an
/// assignment.
pub fn single_quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// Whether `s` is a name as a shell writes a variable's and Prometheus a
/// label's: A letter or _ first, then letters, digits and _.
pub fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// git in the repository at `dir`, as `me`. It asks no one for a name or a
/// word, so a remote that wants one fails the fetch; nothing of PRISM's own
/// environment turns it to another repository; and it refreshes no index,
/// so reading a repository of the user's never writes to it.
pub fn git<S: AsRef<OsStr>>(dir: &Path, words: &[S], me: &User) -> Spawn {
    let argv = [OsStr::new("git"), OsStr::new("-C"), dir.as_os_str()].into_iter().chain(words.iter().map(AsRef::as_ref));
    let spawn = Spawn::new(argv).as_user(me).env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0");
    GIT_REDIRECT.into_iter().fold(spawn, Spawn::env_remove)
}

/// What git answered `what` with: What it printed, or why it gave no answer.
pub fn answered(what: &str, out: io::Result<Captured>) -> Result<Vec<u8>, String> {
    let out = out.map_err(|e| format!("git did not run: {e}"))?;
    match out.ended.code {
        Some(0) => Ok(out.stdout),
        _ => Err(format!("git {what} {}: {}", out.ended, String::from_utf8_lossy(&out.stderr).trim())),
    }
}

/// A file with no name, for what a program reads on its stdin: Made in the
/// folder for temporary files without ever being named there, so no name
/// another user took stands in its way, no one else opens it and nothing is
/// left of it once it is closed.
pub fn unnamed() -> io::Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(sys::O_TMPFILE).mode(0o600).open(env::temp_dir())
}

/// sublimation's --json answer to `words`, its lines read from `stdin` where
/// one is given. It exits 1 where nothing matched, which it answers whole;
/// any other end is an error, `what` naming the question. A thread that
/// finds PRISM exiting halts.
pub fn sublimation<S: AsRef<OsStr>>(words: impl IntoIterator<Item = S>, stdin: Option<File>, what: &str) -> Result<Vec<u8>, String> {
    let mut argv = vec![OsString::from(SUBLIMATION)];
    argv.extend(words.into_iter().map(|word| word.as_ref().to_os_string()));
    argv.push("--json".into());
    let spawn = Spawn::new(argv);
    let spawn = match stdin {
        Some(lines) => spawn.stdin(lines),
        None => spawn,
    };
    let out = spawn.answer().map_err(|e| format!("{SUBLIMATION} did not run: {e}"))?;
    match out.ended.code {
        Some(0 | 1) => Ok(out.stdout),
        _ => Err(format!("{SUBLIMATION} {what}: {}: {}", out.ended, String::from_utf8_lossy(&out.stderr).trim())),
    }
}
