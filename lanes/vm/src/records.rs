//! The record stream a ticket's guest writes its results as, read on the
//! host:
//!
//!   @@KV <key>=<value>\n
//!   @@FILE <name> <nbytes> <flag>\n<nbytes raw bytes>\n      flag = full | tail
//!   @@END\n
//!
//! A file's bytes are taken by their count and never scanned, so a payload
//! that carries "@@" or a newline is no header. Bytes between two records
//! that are no header, the kernel's own words on the port before the guest
//! made it raw, are passed over. A stream that ends inside a header or a
//! payload is truncated, and every record that arrived whole before it
//! stands.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use crate::slug;

const KV: &[u8] = b"@@KV ";
const FILE: &[u8] = b"@@FILE ";
const END: &[u8] = b"@@END\n";
const TAGS: [&[u8]; 3] = [KV, FILE, END];

/// One file the guest sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sent {
    pub name: String,
    pub body: Vec<u8>,
    /// Whether the guest sent only its end, the file past its cap.
    pub tail: bool,
}

/// What a guest's stream holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Records {
    /// Each key's value, the last where the guest wrote one twice.
    pub kv: BTreeMap<String, String>,
    /// How many key records arrived, a key written twice counted twice.
    pub kvs: usize,
    /// Each file in the order its name first arrived, the last body under a
    /// name sent twice.
    pub files: Vec<Sent>,
    /// Whether the guest's @@END arrived.
    pub complete: bool,
    /// Whether the stream ended inside a record.
    pub truncated: bool,
}

impl Records {
    /// The value of `key`, empty where the guest wrote none.
    pub fn get(&self, key: &str) -> &str {
        self.kv.get(key).map_or("", String::as_str)
    }

    /// The file sent as `name`.
    pub fn file(&self, name: &str) -> Option<&Sent> {
        self.files.iter().find(|f| f.name == name)
    }

    /// The text of the file sent as `name`, empty where none was.
    pub fn text(&self, name: &str) -> String {
        self.file(name).map(|f| String::from_utf8_lossy(&f.body).into_owned()).unwrap_or_default()
    }
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?.windows(needle.len()).position(|w| w == needle).map(|at| from + at)
}

/// The first header at or after `i`: Where it starts and which it is. With no
/// tag, the offset is the stream's length where the rest is no header, and
/// short of it where a tag begins that the stream cut off.
fn next_header(data: &[u8], mut i: usize) -> (usize, Option<&'static [u8]>) {
    let n = data.len();
    loop {
        let Some(j) = find(data, b"@@", i) else {
            return (if n > i && data.ends_with(b"@") { n - 1 } else { n }, None);
        };
        let head = &data[j..n.min(j + FILE.len())];
        if let Some(tag) = TAGS.into_iter().find(|tag| head.starts_with(tag)) {
            return (j, Some(tag));
        }
        if j + head.len() == n && TAGS.iter().any(|tag| tag.starts_with(head)) {
            return (j, None);
        }
        i = j + 1;
    }
}

/// A file record's header line: Its name, its byte count and whether it is a
/// tail. The name may hold spaces; the count and the flag are the last two
/// words.
fn file_header(line: &str) -> Option<(&str, usize, bool)> {
    let mut words = line.rsplitn(3, ' ');
    let (flag, size, name) = (words.next()?, words.next()?, words.next()?);
    let tail = match flag {
        "full" => false,
        "tail" => true,
        _ => return None,
    };
    if name.is_empty() || size.is_empty() || !size.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // A count past any stream's length reads as one the stream cut short.
    Some((name, size.parse().unwrap_or(usize::MAX), tail))
}

/// Read a stream.
pub fn records_of(data: &[u8]) -> Records {
    let mut rec = Records::default();
    let n = data.len();
    let mut i = 0;
    while i < n {
        let (j, tag) = next_header(data, i);
        let Some(tag) = tag else {
            rec.truncated = j < n;
            break;
        };
        if tag == END {
            rec.complete = true;
            break;
        }
        let Some(eol) = find(data, b"\n", j) else {
            rec.truncated = true;
            break;
        };
        let mut line = &data[j + tag.len()..eol];
        while let Some(rest) = line.strip_suffix(b"\r") {
            line = rest;
        }
        let line = String::from_utf8_lossy(line);
        i = eol + 1;
        if tag == KV {
            if let Some((key, value)) = line.split_once('=').filter(|(key, _)| !key.is_empty()) {
                rec.kv.insert(key.to_string(), value.to_string());
                rec.kvs += 1;
            }
            continue;
        }
        let Some((name, size, tail)) = file_header(&line) else {
            continue;
        };
        let Some(body) = i.checked_add(size).and_then(|end| data.get(i..end)) else {
            rec.truncated = true;
            break;
        };
        let sent = Sent { name: name.to_string(), body: body.to_vec(), tail };
        match rec.files.iter_mut().find(|f| f.name == name) {
            Some(held) => *held = sent,
            None => rec.files.push(sent),
        }
        i += size;
        if i == n {
            // The payload is whole; only its closing newline never arrived.
            rec.truncated = true;
        } else if data[i] == b'\n' {
            i += 1;
        }
    }
    rec
}

/// The folder of the guest whose files it sends by their paths beneath it,
/// each name opening with this: What a ticket's bench kept of its pass.
pub const TREE: &str = "bench/";

/// The name a sent file takes on the host. A name is the guest's word, and
/// none may step outside the folder it is written to.
pub fn host_name(name: &str) -> String {
    match slug(name) {
        s if s == "." || s == ".." => "x".into(),
        s => s,
    }
}

/// Write every file of `rec` under `dir`/files, each by its host name, but
/// those of the guest's [`TREE`], which [`extract_tree`] lays out.
pub fn extract(rec: &Records, dir: &Path) -> io::Result<()> {
    let out = dir.join("files");
    fs::create_dir_all(&out)?;
    for sent in rec.files.iter().filter(|sent| !sent.name.starts_with(TREE)) {
        fs::write(out.join(host_name(&sent.name)), &sent.body)?;
    }
    Ok(())
}

/// What [`extract_tree`] wrote nowhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unlaid {
    /// The files whose end alone the guest sent, each past its cap, by
    /// their paths in the tree: A part of a file reads as a whole one that
    /// says less.
    pub tails: Vec<String>,
    /// The names that step outside the tree.
    pub outside: Vec<String>,
}

/// Write each file of the guest's [`TREE`] under `dir` at its path beneath
/// it, with the folders it lies in, and say how many. A name is the
/// guest's word: One with a part that is no plain name is written nowhere,
/// as is a file whose end alone arrived, and each is told of.
pub fn extract_tree(rec: &Records, dir: &Path) -> io::Result<(usize, Unlaid)> {
    let (mut laid, mut unlaid) = (0, Unlaid::default());
    for sent in &rec.files {
        let Some(rel) = sent.name.strip_prefix(TREE) else { continue };
        let plain = !rel.is_empty() && rel.split('/').all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains('\0'));
        if !plain {
            unlaid.outside.push(sent.name.clone());
            continue;
        }
        if sent.tail {
            unlaid.tails.push(rel.to_string());
            continue;
        }
        let at = dir.join(rel);
        if let Some(above) = at.parent() {
            fs::create_dir_all(above)?;
        }
        fs::write(&at, &sent.body)?;
        laid += 1;
    }
    Ok((laid, unlaid))
}
