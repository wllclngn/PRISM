//! A loaded scheduler's BPF maps, read from outside it. The scheduler is the
//! one whose struct_ops map a link of the kernel's attaches, its maps those
//! made of the same loaded program as that one, and a number in a map's
//! value is found by the name of its field in the types the program itself
//! carries. Every call is a read, the maps opened to read alone, and each
//! is root's to make. No scheduler and no map is named here: A run names
//! the maps it reads.

use std::collections::BTreeMap;
use std::io;

use prism_core::bpf;

use crate::btf::{Btf, Field};

/// The struct a sched_ext scheduler hands the kernel to run by.
const OPS: &str = "sched_ext_ops";
/// As much of a map's name as the kernel keeps.
const KEPT: usize = 15;
/// The kernel's number for the map a struct_ops program is attached by.
const STRUCT_OPS: u32 = 26;

/// A name as the kernel keeps a map's.
fn kept(name: &str) -> &str {
    name.get(..KEPT).unwrap_or(name)
}

/// What the kernel tells of one map, as far as a field of its value is
/// found by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    /// Its name, as much of it as the kernel keeps.
    pub name: String,
    /// The kind of map, by the kernel's number for it.
    pub kind: u32,
    pub value_size: u32,
    /// Its value's type in the program's BTF: 0 with none.
    pub value_type: u32,
}

/// One number a map held: Which of the run's words it is of, the entry it
/// stood in and, in a per-CPU map, the CPU whose it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub of: usize,
    pub key: u32,
    pub cpu: Option<u32>,
    pub value: i128,
}

/// Why the kernel gave none of its BPF `objects`.
fn unasked(objects: &str, e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::PermissionDenied => format!("the kernel's BPF {objects} are root's to read"),
        _ => format!("the kernel's BPF {objects}: {e}"),
    }
}

fn kind_said(kind: u32) -> String {
    match kind {
        1 => "a hash map".into(),
        5 => "a per-CPU hash map".into(),
        27 => "a ring buffer".into(),
        29 => "a map of task storage".into(),
        kind => format!("a map of the kernel's kind {kind}"),
    }
}

/// The map of `maps`, a loaded scheduler's, and the field of its value that
/// `word` names: MAP for a value that is one whole number, MAP.FIELD for a
/// field of one that is a struct, each further dotted name a field of the
/// one before. MAP is the map's name in the scheduler's source, matched by
/// as much of it as the kernel keeps.
pub fn field_named(word: &str, maps: &[Shape], btf: &Btf) -> Result<(usize, Field), String> {
    let (name, path) = word.split_once('.').unwrap_or((word, ""));
    let mut named = maps.iter().enumerate().filter(|(_, map)| map.name == kept(name));
    let Some((at, map)) = named.next() else {
        let mut has: Vec<&str> = maps.iter().map(|map| map.name.as_str()).collect();
        has.sort_unstable();
        has.dedup();
        return Err(match has.is_empty() {
            true => "the loaded scheduler holds no map that carries its types".into(),
            false => format!("the loaded scheduler has no map {name}: it has {}", has.join(", ")),
        });
    };
    if named.next().is_some() {
        return Err(format!("two of the loaded scheduler's maps read as {} in the kernel, which keeps {KEPT} characters of a name", map.name));
    }
    if !matches!(map.kind, bpf::ARRAY | bpf::PERCPU_ARRAY) {
        return Err(format!("{name} is {}, and PRISM reads an array and a per-CPU array", kind_said(map.kind)));
    }
    if map.value_type == 0 {
        return Err(format!("{name} carries no type for its value"));
    }
    let field = btf.field(map.value_type, path, name)?;
    if field.offset + field.size > map.value_size as usize {
        return Err(format!("{word} lies past the {} bytes of {name}'s value", map.value_size));
    }
    Ok((at, field))
}

/// The BTF object of the sched_ext scheduler attached now, by its id, with
/// the types it carries.
fn attached() -> Result<(u32, Btf), String> {
    let mut found: Vec<(u32, Btf)> = Vec::new();
    let mut unread = None;
    let mut link = 0;
    loop {
        link = match bpf::next(bpf::Ids::Links, link) {
            Ok(Some(next)) => next,
            Ok(None) => break,
            Err(e) => return Err(unasked("links", &e)),
        };
        // A link that went between the two calls, or one of another kind.
        let Ok(Some(map)) = bpf::link_map(link) else { continue };
        let Ok(map) = bpf::Map::open(map) else { continue };
        if map.kind() != STRUCT_OPS || map.btf_id() == 0 || found.iter().any(|(btf, _)| *btf == map.btf_id()) {
            continue;
        }
        match bpf::btf(map.btf_id()).map_err(|e| e.to_string()).and_then(|bytes| Btf::parse(&bytes)) {
            Ok(btf) if btf.struct_ops().iter().any(|(var, of)| *of == OPS && kept(var) == map.name()) => found.push((map.btf_id(), btf)),
            Ok(_) => {}
            Err(why) => unread = Some(format!("{}: {why}", map.name())),
        }
    }
    match (found.len(), unread) {
        (1, _) => Ok(found.remove(0)),
        (0, Some(why)) => Err(format!("the kernel holds no attached sched_ext scheduler PRISM can read the types of: {why}")),
        (0, None) => Err("the kernel holds no attached sched_ext scheduler".into()),
        _ => Err("two sched_ext schedulers are attached, and PRISM reads the maps of one".into()),
    }
}

/// Every map made of the program whose BTF object `btf` names, but the one
/// it is attached by.
fn maps_of(btf: u32) -> Result<Vec<bpf::Map>, String> {
    let mut maps = Vec::new();
    let mut id = 0;
    loop {
        id = match bpf::next(bpf::Ids::Maps, id) {
            Ok(Some(next)) => next,
            Ok(None) => return Ok(maps),
            Err(e) => return Err(unasked("maps", &e)),
        };
        // One that went between the two calls is no map of a scheduler
        // still attached.
        if let Ok(map) = bpf::Map::open(id)
            && map.btf_id() == btf
            && map.kind() != STRUCT_OPS
        {
            maps.push(map);
        }
    }
}

/// A map open to read, and the fields a run reads of each of its values.
struct Open {
    map: bpf::Map,
    per_cpu: bool,
    fields: Vec<(usize, Field)>,
}

/// The maps of the loaded scheduler a run reads, open.
pub struct Reader {
    maps: Vec<Open>,
    /// The CPUs the kernel holds possible, in its order: A per-CPU map's
    /// values lie in it.
    cpus: Vec<u32>,
    value: Vec<u8>,
}

/// The loaded scheduler's maps that `words` name, open to read, and each
/// word that names nothing to read, by its place among them, with why.
/// `possible` is the CPUs the kernel holds possible. Refused where the
/// kernel holds no one attached scheduler, or will not be asked.
pub fn open(words: &[String], possible: &[u32]) -> Result<(Reader, Vec<(usize, String)>), String> {
    let (id, btf) = attached()?;
    let maps = maps_of(id)?;
    let shapes: Vec<Shape> = maps
        .iter()
        .map(|map| Shape { name: map.name().to_string(), kind: map.kind(), value_size: map.value_size(), value_type: map.btf_value_type_id() })
        .collect();
    let mut unread = Vec::new();
    let mut read: BTreeMap<usize, Vec<(usize, Field)>> = BTreeMap::new();
    for (of, word) in words.iter().enumerate() {
        match field_named(word, &shapes, &btf) {
            Ok((at, _)) if maps[at].kind() == bpf::PERCPU_ARRAY && maps[at].values() != Some(possible.len()) => {
                unread.push((of, format!("{} keeps a value for each of {} CPUs, and the run counts {} possible", maps[at].name(), maps[at].values().unwrap_or(0), possible.len())));
            }
            Ok((at, field)) => read.entry(at).or_default().push((of, field)),
            Err(why) => unread.push((of, why)),
        }
    }
    let mut maps: Vec<Option<bpf::Map>> = maps.into_iter().map(Some).collect();
    let open = read
        .into_iter()
        .filter_map(|(at, fields)| {
            let map = maps[at].take()?;
            Some(Open { per_cpu: map.kind() == bpf::PERCPU_ARRAY, map, fields })
        })
        .collect();
    Ok((Reader { maps: open, cpus: possible.to_vec(), value: Vec::new() }, unread))
}

impl Reader {
    /// Whether it reads anything: No word named a field it could.
    pub fn is_empty(&self) -> bool {
        self.maps.is_empty()
    }

    /// Every number the run reads, as the maps hold them now: Each entry of
    /// each map in turn, and in a per-CPU map each possible CPU's value of
    /// it.
    pub fn read(&mut self) -> io::Result<Vec<Held>> {
        let mut held = Vec::new();
        for open in &self.maps {
            let values = open.map.values().unwrap_or(1).max(1);
            for key in 0..open.map.max_entries() {
                open.map.lookup(&key.to_ne_bytes(), &mut self.value)?;
                let each = (self.value.len() / values).max(1);
                for (slot, value) in self.value.chunks_exact(each).enumerate() {
                    let cpu = if open.per_cpu { self.cpus.get(slot).copied() } else { None };
                    for (of, field) in &open.fields {
                        if let Some(value) = field.read(value) {
                            held.push(Held { of: *of, key, cpu, value });
                        }
                    }
                }
            }
        }
        Ok(held)
    }
}
