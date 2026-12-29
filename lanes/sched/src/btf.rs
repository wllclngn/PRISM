//! A loaded program's BTF, as the kernel hands its bytes back: Each type by
//! its id and the names it carries, read far enough to find a whole number
//! in a map's value by the name of its field. Nothing here asks the kernel.

/// The header's magic, in this machine's byte order.
const MAGIC: u16 = 0xeb9f;
/// The header every kernel writes, and one that names a layout section too.
const HEADER: usize = 24;
const HEADER_WITH_LAYOUT: usize = 32;
/// A type's own record, ahead of what its kind adds.
const RECORD: usize = 12;
/// How many names one type may stand under, and how deep a member with no
/// name of its own may lie, before either is a loop.
const DEPTH: usize = 32;
/// The sections a program keeps what it hands the kernel to run by in.
const STRUCT_OPS: &str = ".struct_ops";

const INT: u32 = 1;
const PTR: u32 = 2;
const ARRAY: u32 = 3;
const STRUCT: u32 = 4;
const UNION: u32 = 5;
const ENUM: u32 = 6;
const TYPEDEF: u32 = 8;
const VOLATILE: u32 = 9;
const CONST: u32 = 10;
const RESTRICT: u32 = 11;
const VAR: u32 = 14;
const DATASEC: u32 = 15;
const FLOAT: u32 = 16;
const TYPE_TAG: u32 = 18;
const ENUM64: u32 = 19;

/// What follows each kind's record, by the kind's number: The bytes of its
/// one part and of each of its elements. A kind past these is stepped over
/// by the layout its own BTF carries, where it carries one.
const FOLLOWS: [(usize, usize); 23] = [
    (0, 0),
    (4, 0),
    (0, 0),
    (12, 0),
    (0, 12),
    (0, 12),
    (0, 8),
    (0, 0),
    (0, 0),
    (0, 0),
    (0, 0),
    (0, 0),
    (0, 0),
    (0, 8),
    (4, 0),
    (0, 12),
    (0, 0),
    (4, 0),
    (0, 0),
    (0, 12),
    (4, 4),
    (0, 4),
    (0, 12),
];

#[derive(Clone, Debug)]
enum Type {
    /// A whole number: Not `plain` where it is some bits of its bytes, as a
    /// bitfield's is.
    Int { size: u32, signed: bool, plain: bool },
    Enum { size: u32, signed: bool },
    Array { len: u32 },
    Composite { name: u32, union: bool, members: Vec<Member> },
    /// A typedef, a qualifier or a type tag: Another type under one more name.
    Alias { to: u32 },
    Var { name: u32, of: u32 },
    Section { name: u32, vars: Vec<u32> },
    Pointer,
    Float,
    /// What no value holds: A forward declaration, a function, a tag.
    Other,
}

#[derive(Clone, Debug)]
struct Member {
    name: u32,
    of: u32,
    /// The bit it starts at.
    bit: u32,
    /// The bits a bitfield takes: 0 for a whole member.
    width: u32,
}

/// A program's types.
#[derive(Clone, Debug)]
pub struct Btf {
    types: Vec<Type>,
    strings: Vec<u8>,
}

/// Where a whole number lies in a value: Its first byte, how many bytes it
/// takes and whether it is signed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub offset: usize,
    pub size: usize,
    pub signed: bool,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

/// The section the header names at `at`, by its offset past the header and
/// its length.
fn section(bytes: &[u8], header: usize, at: usize) -> Option<&[u8]> {
    let start = header.checked_add(word(bytes, at)? as usize)?;
    bytes.get(start..start.checked_add(word(bytes, at + 4)? as usize)?)
}

impl Btf {
    /// The types in `bytes`, a program's BTF as the kernel returns it.
    pub fn parse(bytes: &[u8]) -> Result<Btf, String> {
        let cut = || "its BTF is cut short".to_string();
        let magic = bytes.get(..2).map(|m| u16::from_ne_bytes([m[0], m[1]])).ok_or_else(cut)?;
        if magic == MAGIC.swap_bytes() {
            return Err("its BTF is in the other byte order".into());
        }
        if magic != MAGIC {
            return Err("it is no BTF".into());
        }
        let header = word(bytes, 4).ok_or_else(cut)? as usize;
        if header < HEADER {
            return Err(cut());
        }
        let types = section(bytes, header, 8).ok_or_else(cut)?;
        let strings = section(bytes, header, 16).ok_or_else(cut)?;
        let carried: Vec<(usize, usize)> = match header >= HEADER_WITH_LAYOUT {
            true => section(bytes, header, 24).ok_or_else(cut)?.as_chunks::<4>().0.iter().map(|kind| (usize::from(kind[0]), usize::from(kind[1]))).collect(),
            false => Vec::new(),
        };
        let mut found = Vec::new();
        let mut at = 0;
        while at < types.len() {
            let (name, info, third) = match (word(types, at), word(types, at + 4), word(types, at + 8)) {
                (Some(name), Some(info), Some(third)) => (name, info, third),
                _ => return Err(cut()),
            };
            let (kind, vlen, flagged) = ((info >> 24) & 0x7f, (info & 0x00ff_ffff) as usize, info >> 31 == 1);
            let follows = FOLLOWS.get(kind as usize).or_else(|| carried.get(kind as usize)).filter(|_| kind != 0);
            let Some(&(one, each)) = follows else {
                return Err(format!("its BTF holds a type of kind {kind}, which PRISM does not know"));
            };
            let more = at + RECORD;
            let rest = each
                .checked_mul(vlen)
                .and_then(|elements| more.checked_add(one)?.checked_add(elements))
                .and_then(|end| types.get(more..end))
                .ok_or_else(cut)?;
            let part = |n: usize| word(rest, n * 4).ok_or_else(cut);
            found.push(match kind {
                INT => {
                    let said = part(0)?;
                    let (bits, shift) = (said & 0xff, (said >> 16) & 0xff);
                    Type::Int { size: third, signed: (said >> 24) & 1 == 1, plain: shift == 0 && bits == third.saturating_mul(8) }
                }
                PTR => Type::Pointer,
                ARRAY => Type::Array { len: part(2)? },
                STRUCT | UNION => {
                    let mut members = Vec::with_capacity(vlen);
                    for m in 0..vlen {
                        let (name, of, offset) = (part(m * 3)?, part(m * 3 + 1)?, part(m * 3 + 2)?);
                        let (bit, width) = if flagged { (offset & 0x00ff_ffff, offset >> 24) } else { (offset, 0) };
                        members.push(Member { name, of, bit, width });
                    }
                    Type::Composite { name, union: kind == UNION, members }
                }
                ENUM | ENUM64 => Type::Enum { size: third, signed: flagged },
                TYPEDEF | VOLATILE | CONST | RESTRICT | TYPE_TAG => Type::Alias { to: third },
                VAR => Type::Var { name, of: third },
                DATASEC => Type::Section { name, vars: (0..vlen).map(|v| part(v * 3)).collect::<Result<_, _>>()? },
                FLOAT => Type::Float,
                _ => Type::Other,
            });
            at = more + rest.len();
        }
        Ok(Btf { types: found, strings: strings.to_vec() })
    }

    /// The type `id` names: None for void, which is 0, and for an id the
    /// program does not hold.
    fn at(&self, id: u32) -> Option<&Type> {
        self.types.get((id as usize).checked_sub(1)?)
    }

    /// The type under every typedef and qualifier `id` stands for: None for
    /// void and for names that loop.
    fn under(&self, mut id: u32) -> Option<&Type> {
        for _ in 0..DEPTH {
            match self.at(id)? {
                Type::Alias { to } => id = *to,
                found => return Some(found),
            }
        }
        None
    }

    fn name(&self, at: u32) -> &str {
        let from = self.strings.get(at as usize..).unwrap_or_default();
        let end = from.iter().position(|byte| *byte == 0).unwrap_or(from.len());
        std::str::from_utf8(&from[..end]).unwrap_or_default()
    }

    /// The member `name` of `members` with the bit it starts at: One of a
    /// member with no name of its own is found as the compiler finds it.
    fn member<'a>(&'a self, members: &'a [Member], name: &str, depth: usize) -> Option<(u64, &'a Member)> {
        if let Some(member) = members.iter().find(|m| self.name(m.name) == name) {
            return Some((u64::from(member.bit), member));
        }
        if depth == DEPTH {
            return None;
        }
        members.iter().filter(|m| self.name(m.name).is_empty()).find_map(|m| {
            let Type::Composite { members, .. } = self.under(m.of)? else { return None };
            let (bit, found) = self.member(members, name, depth + 1)?;
            Some((u64::from(m.bit) + bit, found))
        })
    }

    /// The names `members` are found by, in their order.
    fn names<'a>(&'a self, members: &'a [Member], depth: usize, into: &mut Vec<&'a str>) {
        for m in members {
            match self.name(m.name) {
                "" => {
                    if let (true, Some(Type::Composite { members, .. })) = (depth < DEPTH, self.under(m.of)) {
                        self.names(members, depth + 1, into);
                    }
                }
                name => into.push(name),
            }
        }
    }

    fn fields(&self, members: &[Member]) -> String {
        let mut names = Vec::new();
        self.names(members, 0, &mut names);
        if names.is_empty() { "it has no field".into() } else { format!("it has {}", names.join(", ")) }
    }

    fn what(&self, ty: &Type) -> String {
        match ty {
            Type::Int { plain: false, .. } => "a bitfield".into(),
            Type::Int { .. } | Type::Enum { .. } => "a whole number".into(),
            Type::Array { len } => format!("an array of {len}"),
            Type::Composite { name, union, .. } => {
                let kind = if *union { "union" } else { "struct" };
                match self.name(*name) {
                    "" => format!("a {kind}"),
                    name => format!("a {kind} {name}"),
                }
            }
            Type::Pointer => "a pointer".into(),
            Type::Float => "a floating-point number".into(),
            Type::Alias { .. } | Type::Var { .. } | Type::Section { .. } | Type::Other => "no value of a kind PRISM reads".into(),
        }
    }

    /// The whole number `path` names in a value of type `id`, which the
    /// errors call `of`: Each of its dotted names a field of the struct or
    /// union before it, and no path at all the value itself.
    pub fn field(&self, id: u32, path: &str, of: &str) -> Result<Field, String> {
        let untyped = |said: &str| format!("{said} has no type PRISM can read");
        let mut said = of.to_string();
        let mut ty = self.under(id).ok_or_else(|| untyped(&said))?;
        let mut bit = 0u64;
        for name in path.split('.').filter(|_| !path.is_empty()) {
            let Type::Composite { members, .. } = ty else {
                return Err(format!("{said} is {}, with no field {name}", self.what(ty)));
            };
            let found = if name.is_empty() { None } else { self.member(members, name, 0) };
            let Some((at, member)) = found else {
                return Err(format!("{said} has no field '{name}': {}", self.fields(members)));
            };
            said = format!("{said}.{name}");
            if member.width != 0 {
                return Err(format!("{said} is a bitfield, which PRISM does not read"));
            }
            bit += at;
            ty = self.under(member.of).ok_or_else(|| untyped(&said))?;
        }
        let (size, signed) = match ty {
            Type::Int { size, signed, plain: true } | Type::Enum { size, signed } => (*size, *signed),
            Type::Composite { members, .. } => {
                return Err(format!("{said} is {}, and PRISM reads a field that is one whole number: {}", self.what(ty), self.fields(members)));
            }
            other => return Err(format!("{said} is {}, and PRISM reads a field that is one whole number", self.what(other))),
        };
        if !matches!(size, 1 | 2 | 4 | 8) || !bit.is_multiple_of(8) {
            return Err(format!("{said} is a number of {size} bytes at bit {bit}, and PRISM reads one of 1, 2, 4 or 8 whole bytes"));
        }
        Ok(Field { offset: (bit / 8) as usize, size: size as usize, signed })
    }

    /// Each variable a struct_ops section holds, by its name, with the name
    /// of the struct it is: What the program hands the kernel to run by.
    pub fn struct_ops(&self) -> Vec<(&str, &str)> {
        let mut found = Vec::new();
        for ty in &self.types {
            let Type::Section { name, vars } = ty else { continue };
            if !self.name(*name).starts_with(STRUCT_OPS) {
                continue;
            }
            for var in vars {
                if let Some(Type::Var { name, of }) = self.at(*var)
                    && let Some(Type::Composite { name: of, union: false, .. }) = self.under(*of)
                {
                    found.push((self.name(*name), self.name(*of)));
                }
            }
        }
        found
    }
}

impl Field {
    /// The number in `value`, in this machine's byte order: None where the
    /// value ends short of it.
    pub fn read(&self, value: &[u8]) -> Option<i128> {
        let bytes = value.get(self.offset..self.offset.checked_add(self.size)?)?;
        Some(match (bytes, self.signed) {
            (&[a], false) => i128::from(a),
            (&[a], true) => i128::from(i8::from_ne_bytes([a])),
            (&[a, b], false) => i128::from(u16::from_ne_bytes([a, b])),
            (&[a, b], true) => i128::from(i16::from_ne_bytes([a, b])),
            (&[a, b, c, d], false) => i128::from(u32::from_ne_bytes([a, b, c, d])),
            (&[a, b, c, d], true) => i128::from(i32::from_ne_bytes([a, b, c, d])),
            (wide, false) => i128::from(u64::from_ne_bytes(wide.try_into().ok()?)),
            (wide, true) => i128::from(i64::from_ne_bytes(wide.try_into().ok()?)),
        })
    }
}
