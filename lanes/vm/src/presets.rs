//! A scheduler's presets for veristat. What the verifier walks turns on the
//! constants a program is loaded with, so a program can verify bare and be
//! refused at a real load. sched_ext's CI verifies each crate bare and then
//! under every file of its veristat folder, each one bpftool's dump of the
//! constants some real load set, and a cell does the same.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::{reason, sha256, slug};

/// One preset, as a build's record keeps it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    /// Its file's name less its extension.
    pub name: String,
    pub file: String,
    pub sha256: String,
    /// Each constant it sets, `name = value` as veristat's -G reads one.
    pub set: Vec<String>,
    /// The constants of it left as the program has them: The length of a map
    /// a loader sizes and veristat cannot.
    pub left_out: Vec<String>,
}

impl Preset {
    pub fn record(&self) -> Value {
        json!({"name": self.name, "file": self.file, "sha256": self.sha256, "set": self.set, "left_out": self.left_out})
    }
}

/// The presets of a build's record: Each one's name and the text veristat
/// reads it from, a constant a line.
pub fn recorded(identity: &Map<String, Value>) -> Vec<(String, String)> {
    let text = |set: &Value| set.as_array().into_iter().flatten().filter_map(Value::as_str).map(|line| format!("{line}\n")).collect::<String>();
    let all = identity.get("presets").and_then(Value::as_array).into_iter().flatten();
    all.filter_map(|p| Some((p.get("name")?.as_str()?.to_string(), text(p.get("set")?)))).collect()
}

/// `value` as veristat sets `name` to it: A number, a flag as 1 or 0, a
/// string a byte an element with its NUL, and an array or a struct each
/// element and each field by itself.
fn set(out: &mut Vec<String>, name: &str, value: &Value) -> Result<(), String> {
    match value {
        Value::Number(n) => out.push(format!("{name} = {n}")),
        Value::Bool(b) => out.push(format!("{name} = {}", i32::from(*b))),
        Value::String(s) => out.extend(s.bytes().chain([0]).enumerate().map(|(i, byte)| format!("{name}[{i}] = {byte}"))),
        Value::Array(items) => items.iter().enumerate().try_for_each(|(i, item)| set(out, &format!("{name}[{i}]"), item))?,
        Value::Object(fields) => fields.iter().try_for_each(|(field, item)| set(out, &format!("{name}.{field}"), item))?,
        Value::Null => return Err(format!("{name} has no value")),
    }
    Ok(())
}

/// Each constant a dump of a program's constants sets, in its order.
/// bpftool writes them under `formatted.value` with -j and under `value`
/// without it, each section a list of one name and its value. A name with a
/// dot in it is a function's own, which veristat reads as a struct's field.
pub fn globals(dump: &str) -> Result<Vec<String>, String> {
    let root: Value = serde_json::from_str(dump).map_err(|e| format!("it is not JSON: {e}"))?;
    let first = root.as_array().and_then(|maps| maps.first()).ok_or("it is no dump of a map, a list of one")?;
    let sections = first.get("formatted").and_then(|f| f.get("value")).and_then(Value::as_object).or_else(|| first.get("value").and_then(Value::as_object));
    let sections = sections.ok_or("it names no value of the map's, as bpftool map dump writes one for a map with BTF")?;
    let mut out = Vec::new();
    for entry in sections.values().filter_map(Value::as_array).flatten().filter_map(Value::as_object) {
        for (name, value) in entry.iter().filter(|(name, _)| !name.contains('.')) {
            set(&mut out, name, value)?;
        }
    }
    Ok(out)
}

/// The constants that name how long `object`'s resizable maps are. Such a
/// map is a section of a byte, .data.NAME or .bss.NAME, that the loader sizes
/// before it loads and says the size of in NAME_len. veristat sizes none, so
/// a length past the byte would fail a program that loads.
pub fn resizable(object: &[u8]) -> BTreeSet<String> {
    let number = |at: usize, bytes: usize| -> Option<usize> {
        let mut wide = [0u8; 8];
        wide[..bytes].copy_from_slice(object.get(at..at.checked_add(bytes)?)?);
        usize::try_from(u64::from_le_bytes(wide)).ok()
    };
    let sections = || -> Option<Vec<(String, usize)>> {
        object.starts_with(b"\x7fELF").then_some(())?;
        // The section table's offset, an entry's size, how many there are
        // and the one that holds their names.
        let (table, each, count, names) = (number(0x28, 8)?, number(0x3a, 2)?, number(0x3c, 2)?, number(0x3e, 2)?);
        let entry = |i: usize| table.checked_add(i.checked_mul(each)?);
        let names = number(entry(names)?.checked_add(0x18)?, 8)?;
        (0..count)
            .map(|i| {
                let at = entry(i)?;
                let name = object.get(names.checked_add(number(at, 4)?)?..)?;
                let name = &name[..name.iter().position(|b| *b == 0)?];
                Some((String::from_utf8_lossy(name).into_owned(), number(at.checked_add(0x20)?, 8)?))
            })
            .collect()
    };
    let map = |name: &str| name.strip_prefix(".data.").or_else(|| name.strip_prefix(".bss.")).filter(|map| !map.is_empty()).map(String::from);
    sections().unwrap_or_default().into_iter().filter(|(_, size)| *size <= 1).filter_map(|(name, _)| map(&name)).map(|map| format!("{map}_len")).collect()
}

/// A line of -G's as the constant it sets: `a` for a = 1, a[0] = 1 and
/// a.b = 1.
fn constant(line: &str) -> &str {
    line.split([' ', '[', '.']).next().unwrap_or_default()
}

/// The presets `words` name under `root`, each a file or a folder every
/// *.json of which is one, in the order of their names, for a scheduler that
/// loads `objects`.
pub fn presets_under(root: &Path, words: &[String], objects: &[&[u8]]) -> Result<Vec<Preset>, String> {
    let lengths: BTreeSet<String> = objects.iter().flat_map(|object| resizable(object)).collect();
    let mut found: Vec<Preset> = Vec::new();
    for word in words {
        let at = root.join(word);
        let mut files: Vec<PathBuf> = vec![at.clone()];
        if at.is_dir() {
            let held = fs::read_dir(&at).map_err(|e| format!("preset {}: {}", at.display(), reason(&e)))?;
            files = held.flatten().map(|entry| entry.path()).filter(|path| path.extension().is_some_and(|e| e == "json")).collect();
            files.sort();
            if files.is_empty() {
                return Err(format!("preset {}: the folder holds no .json", at.display()));
            }
        }
        for file in files {
            let refused = |why: String| format!("preset {}: {why}", file.display());
            let bytes = fs::read(&file).map_err(|e| refused(reason(&e)))?;
            let name = slug(&file.file_stem().unwrap_or_default().to_string_lossy());
            if found.iter().any(|p| p.name == name) {
                return Err(refused(format!("another preset is named {name}")));
            }
            let (left, set): (Vec<String>, Vec<String>) = globals(&String::from_utf8_lossy(&bytes)).map_err(refused)?.into_iter().partition(|line| lengths.contains(constant(line)));
            if set.is_empty() {
                return Err(refused("it sets no constant".into()));
            }
            let left: BTreeSet<&str> = left.iter().map(|line| constant(line)).collect();
            let kept = file.strip_prefix(root).unwrap_or(&file).display().to_string();
            found.push(Preset { name, file: kept, sha256: sha256::hex(&bytes), left_out: left.into_iter().map(String::from).collect(), set });
        }
    }
    Ok(found)
}
