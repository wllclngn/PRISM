//! A command line's words, as every command of PRISM's reads them: A word
//! that gives an option, and the table a command holds its options in.

use std::ffi::OsStr;
use std::io::{self, Write};

use prism_core::line::Asks;
use prism_core::log;

use crate::Stop;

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

/// One option of a command: The words that give it, how it is read, what
/// takes it and its lines of the usage text. A command holds its options in
/// one table of these, which its parser, its usage text and its refusals
/// all read, so an option is written once.
pub struct Flag<O: 'static, T: 'static = ()> {
    pub names: &'static [&'static str],
    pub reads: Reads<O>,
    pub takes: T,
    pub help: &'static str,
}

/// How an option is read into what its command is asked.
pub enum Reads<O: 'static> {
    /// It asks for the usage text.
    Help,
    /// It stands alone.
    Alone(fn(&mut O)),
    /// It reads a value: The one written into its word, else the next word.
    Valued(fn(&mut O, String) -> Result<(), String>),
}

impl<O, T> Flag<O, T> {
    pub const fn help(names: &'static [&'static str], takes: T, help: &'static str) -> Flag<O, T> {
        Flag { names, reads: Reads::Help, takes, help }
    }

    pub const fn alone(names: &'static [&'static str], takes: T, set: fn(&mut O), help: &'static str) -> Flag<O, T> {
        Flag { names, reads: Reads::Alone(set), takes, help }
    }

    pub const fn valued(names: &'static [&'static str], takes: T, set: fn(&mut O, String) -> Result<(), String>, help: &'static str) -> Flag<O, T> {
        Flag { names, reads: Reads::Valued(set), takes, help }
    }

    /// What a refusal calls it: Its long name.
    pub fn name(&self) -> &'static str {
        self.names[self.names.len() - 1]
    }

    pub fn helps(&self) -> bool {
        matches!(self.reads, Reads::Help)
    }

    pub fn reads_value(&self) -> bool {
        matches!(self.reads, Reads::Valued(_))
    }

    /// Read it into `o`, its value the one `written` into its word or the
    /// next word of `rest`.
    pub fn take<W: AsRef<OsStr>>(&self, written: Option<&str>, rest: &mut impl Iterator<Item = W>, o: &mut O) -> Result<(), String> {
        match self.reads {
            Reads::Help => Ok(()),
            Reads::Alone(set) => {
                set(o);
                Ok(())
            }
            Reads::Valued(set) => set(o, value(self.name(), written, rest)?),
        }
    }
}

/// The forms of a command that take an option: None where every form does.
pub type Forms = &'static [&'static str];

impl<O> Flag<O, Forms> {
    /// Why it is refused under `form`: None where `form` takes it.
    pub fn refused(&self, form: &str) -> Option<String> {
        (!self.takes.is_empty() && !self.takes.contains(&form)).then(|| format!("{} goes with {}, not {form}", self.name(), log::listed(self.takes)))
    }
}

/// The option of `table` that the word `flag` gives.
pub fn flag<'t, O, T>(table: &'t [Flag<O, T>], flag: &str) -> Option<&'t Flag<O, T>> {
    table.iter().find(|f| f.names.contains(&flag))
}

/// Read `text` into `o` where it gives an option of `table`, its value from
/// `rest` where it reads one: The option, and None for any other word.
pub fn read<'t, O, T, W: AsRef<OsStr>>(table: &'t [Flag<O, T>], text: &str, rest: &mut impl Iterator<Item = W>, o: &mut O) -> Result<Option<&'t Flag<O, T>>, String> {
    let (word, written) = option(text);
    let Some(found) = flag(table, word) else { return Ok(None) };
    found.take(written, rest, o)?;
    Ok(Some(found))
}

/// The usage lines of `flags`, each option's beneath the one before it.
pub fn lines<'t, O: 'static, T: 'static>(flags: impl IntoIterator<Item = &'t Flag<O, T>>) -> String {
    flags.into_iter().map(|f| f.help).filter(|help| !help.is_empty()).collect::<Vec<_>>().join("\n")
}

/// What a command line asks, or the stop once its usage is printed: On
/// stdout where the line asks for it, and on stderr beneath what is wrong
/// with the line.
pub fn asked<O>(command: &str, usage: &str, parsed: Result<Option<O>, String>) -> Result<O, Stop> {
    match parsed {
        Ok(Some(o)) => Ok(o),
        Ok(None) => {
            println!("{usage}");
            Err(Stop(0))
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "{command}: {e}\n\n{usage}");
            Err(Stop(2))
        }
    }
}

/// One of the line's own options that reads a value, read into `asks`.
pub fn line(asks: &mut Asks, flag: &str, value: String) -> Result<(), String> {
    asks.option(flag, || Ok(value)).map(drop)
}

pub fn set<V>(slot: &mut Option<V>, value: V) -> Result<(), String> {
    *slot = Some(value);
    Ok(())
}

pub fn add<V>(list: &mut Vec<V>, value: V) -> Result<(), String> {
    list.push(value);
    Ok(())
}
