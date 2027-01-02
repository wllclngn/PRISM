use std::path::{Path, PathBuf};

use prism_core::tools;

/// A command line split into words as a POSIX shell splits it: Whitespace
/// separates, single quotes keep everything, double quotes keep everything
/// but `\"` and `\\`, and a backslash outside quotes keeps the next
/// character.
pub fn split(s: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            '\'' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('\'') => break,
                        Some(ch) => word.push(ch),
                        None => return Err("no closing quotation".into()),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next() {
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some(ch @ ('"' | '\\')) => word.push(ch),
                            Some(ch) => {
                                word.push('\\');
                                word.push(ch);
                            }
                            None => return Err("no closing quotation".into()),
                        },
                        Some(ch) => word.push(ch),
                        None => return Err("no closing quotation".into()),
                    }
                }
            }
            '\\' => {
                in_word = true;
                match chars.next() {
                    Some(ch) => word.push(ch),
                    None => return Err("no escaped character".into()),
                }
            }
            c => {
                in_word = true;
                word.push(c);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Ok(words)
}

fn is_label(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

/// Whether `word` names the kernel's own scheduler, which no command loads.
pub fn kernels_own(word: &str) -> bool {
    word.trim().eq_ignore_ascii_case("eevdf")
}

/// `NAME=COMMAND` as the arm's label and its command as written. The error
/// says what to write.
pub(crate) fn labelled(spec: &str) -> Result<(&str, &str), String> {
    let (label, command) = match spec.split_once('=') {
        Some((label, command)) if !label.trim().is_empty() && !command.trim().is_empty() => {
            (label.trim(), command.trim())
        }
        _ => return Err(format!("--arm '{spec}': write NAME=COMMAND, with its flags if any")),
    };
    if !is_label(label) {
        return Err(format!("--arm '{label}': a label is letters, digits, '_', '.' and '-'"));
    }
    if kernels_own(label) {
        return Err(format!("--arm {label}={command}: EEVDF is the kernel's own arm and takes no command: --arm eevdf alone names it"));
    }
    Ok((label, command))
}

/// `NAME=COMMAND` as the arm's label and argv, the binary made absolute so
/// the arm names the same file under sudo and from any directory. `~` means
/// `home`, the invoking user's, never HOME. The error says what to write.
pub fn parse_spec(spec: &str, home: &Path) -> Result<(String, Vec<String>), String> {
    let (label, command) = labelled(spec)?;
    let mut argv = split(command).map_err(|e| format!("--arm {label}: {e}"))?;
    let exe = match argv[0].strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None if argv[0] == "~" => home.to_path_buf(),
        None => PathBuf::from(&argv[0]),
    };
    let exe = if exe.components().count() > 1 || exe.is_absolute() {
        let exe = std::path::absolute(&exe).map_err(|e| format!("--arm {label}: {e}"))?;
        if !tools::runs(&exe) {
            return Err(format!("--arm {label}: {} is not an executable file", exe.display()));
        }
        exe
    } else {
        tools::on_path(&argv[0]).ok_or_else(|| format!("--arm {label}: {} is not on PATH", argv[0]))?
    };
    argv[0] = exe.to_string_lossy().into_owned();
    Ok((label.to_string(), argv))
}
