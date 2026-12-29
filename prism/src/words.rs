//! A word of a command line, as every form of PRISM's reads one.

use std::ffi::OsStr;

/// The option `word` gives and the value written into it, as in
/// --option=value.
pub fn option(word: &str) -> (&str, Option<&str>) {
    match word.split_once('=') {
        Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
        _ => (word, None),
    }
}

/// The value of `flag`: The one written into its word, else the next word
/// of `rest`.
pub fn value<W: AsRef<OsStr>>(flag: &str, written: Option<&str>, rest: &mut impl Iterator<Item = W>) -> Result<String, String> {
    if let Some(value) = written {
        return Ok(value.to_string());
    }
    let next = rest.next().ok_or_else(|| format!("{flag} takes a value"))?;
    let next = next.as_ref();
    next.to_str().map(String::from).ok_or_else(|| format!("{} is not UTF-8", next.to_string_lossy()))
}
