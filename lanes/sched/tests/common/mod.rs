#![allow(dead_code, unused_imports)]

#[path = "../../../../core/tests/common/mod.rs"]
mod shared;

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::time::Duration;

use prism_sched::{LoadSpec, SchedExt};
pub use shared::{Ends, SEEN, as_helper, fixture, group_runs, program, role, seen_after, signal, until_ready, wait_for};

/// A sched_ext tree as the kernel lays it out, holding no scheduler.
pub fn fake_sched_ext(dir: &Path) -> SchedExt {
    let root = dir.join("sched_ext");
    fs::create_dir_all(root.join("root")).unwrap();
    fs::write(root.join("state"), "enabled\n").unwrap();
    fs::write(root.join("root/ops"), "").unwrap();
    fs::write(
        root.join("root/events"),
        "SCX_EV_SELECT_CPU_FALLBACK 3\nSCX_EV_DISPATCH_LOCAL_DSQ_OFFLINE 0\nnot a counter\nSCX_EV_BYPASS_DURATION 12345\n",
    )
    .unwrap();
    SchedExt::at(root)
}

pub fn set_ops(sx: &SchedExt, ops: &str) {
    fs::write(sx.root().join("root/ops"), ops).unwrap();
}

/// A scheduler that registers as `ops` once started, and unregisters and
/// exits 0 on SIGINT or SIGTERM, as a sched_ext scheduler does.
pub const STUB: &str = "trap 'printf \"\" > \"$1/root/ops\"; exit 0' INT TERM
echo 'stub: starting' >&2
echo 'stub: out'
printf '%s\\n' \"$2\" > \"$1/root/ops\"
while :; do sleep 0.05; done";

/// A scheduler that registers and then ignores its stop signals.
pub const STUBBORN: &str = "trap '' INT TERM
printf '%s\\n' \"$2\" > \"$1/root/ops\"
while :; do sleep 0.05; done";

/// A scheduler that fails before it registers.
pub const FAILS: &str = "echo 'probe: no BPF here' >&2; echo 'probe: giving up' >&2; exit 1";

pub fn stub_argv(script: &str, sx: &SchedExt, ops: &str) -> Vec<OsString> {
    vec![
        "sh".into(),
        "-c".into(),
        script.into(),
        "stub".into(),
        sx.root().as_os_str().to_owned(),
        ops.into(),
    ]
}

pub fn spec(argv: Vec<OsString>, dir: &Path) -> LoadSpec {
    LoadSpec {
        settle: Duration::ZERO,
        activate: Duration::from_secs(5),
        stale: Duration::from_millis(300),
        stop_bound: Duration::from_millis(500),
        ..LoadSpec::new(argv, dir.join("out/sched.stdout"), dir.join("sched.stderr"))
    }
}

/// The kinds of BTF type a case writes, by the kernel's numbers for them.
pub const PTR: u32 = 2;
pub const ARRAY: u32 = 3;
pub const STRUCT: u32 = 4;
pub const UNION: u32 = 5;
pub const ENUM: u32 = 6;
pub const TYPEDEF: u32 = 8;
pub const VOLATILE: u32 = 9;
pub const CONST: u32 = 10;
pub const VAR: u32 = 14;
pub const DATASEC: u32 = 15;
pub const FLOAT: u32 = 16;

/// A BTF object written a type at a time, as a compiler writes one: Each
/// type's id is its place among them, the first 1.
pub struct Built {
    types: Vec<u8>,
    strings: Vec<u8>,
    count: u32,
}

impl Built {
    pub fn new() -> Built {
        Built { types: Vec::new(), strings: vec![0], count: 0 }
    }

    fn name(&mut self, name: &str) -> u32 {
        if name.is_empty() {
            return 0;
        }
        let at = self.strings.len() as u32;
        self.strings.extend_from_slice(name.as_bytes());
        self.strings.push(0);
        at
    }

    /// One type of `kind`, its record's third word `third` and `rest` what
    /// its kind adds, and its id.
    pub fn kind(&mut self, kind: u32, name: &str, flagged: bool, vlen: u32, third: u32, rest: &[u32]) -> u32 {
        let name = self.name(name);
        let info = (u32::from(flagged) << 31) | (kind << 24) | vlen;
        for word in [name, info, third].iter().chain(rest) {
            self.types.extend_from_slice(&word.to_ne_bytes());
        }
        self.count += 1;
        self.count
    }

    /// A whole number of `size` bytes.
    pub fn int(&mut self, name: &str, size: u32, signed: bool) -> u32 {
        self.kind(1, name, false, 0, size, &[(u32::from(signed) << 24) | (size * 8)])
    }

    /// A typedef or a qualifier over `to`.
    pub fn alias(&mut self, kind: u32, name: &str, to: u32) -> u32 {
        self.kind(kind, name, false, 0, to, &[])
    }

    /// A struct or a union of `members`, each a name, a type and the byte
    /// it starts at.
    pub fn composite(&mut self, kind: u32, name: &str, size: u32, members: &[(&str, u32, u32)]) -> u32 {
        let mut rest = Vec::new();
        for (name, of, at) in members {
            rest.extend([self.name(name), *of, at * 8]);
        }
        self.kind(kind, name, false, members.len() as u32, size, &rest)
    }

    /// A struct whose members say their own widths, as a compiler writes
    /// one with a bitfield in it: Each a name, a type, the bit it starts at
    /// and the bits it takes, 0 for a whole member.
    pub fn packed(&mut self, name: &str, size: u32, members: &[(&str, u32, u32, u32)]) -> u32 {
        let mut rest = Vec::new();
        for (name, of, bit, width) in members {
            rest.extend([self.name(name), *of, (width << 24) | bit]);
        }
        self.kind(STRUCT, name, true, members.len() as u32, size, &rest)
    }

    /// The object's bytes, under the header every kernel writes.
    pub fn bytes(&self) -> Vec<u8> {
        let (types, strings) = (self.types.len() as u32, self.strings.len() as u32);
        let mut out = 0xeb9f_u16.to_ne_bytes().to_vec();
        out.extend_from_slice(&[1, 0]);
        for word in [24, 0, types, types, strings] {
            out.extend_from_slice(&word.to_ne_bytes());
        }
        out.extend_from_slice(&self.types);
        out.extend_from_slice(&self.strings);
        out
    }

    /// The object's bytes under the newer header, which names a layout
    /// section too: `layout` says what follows each kind, by its number.
    pub fn bytes_with_layout(&self, layout: &[(u8, u8)]) -> Vec<u8> {
        let (types, strings) = (self.types.len() as u32, self.strings.len() as u32);
        let mut out = 0xeb9f_u16.to_ne_bytes().to_vec();
        out.extend_from_slice(&[1, 0]);
        for word in [32, 0, types, types, strings, types + strings, layout.len() as u32 * 4] {
            out.extend_from_slice(&word.to_ne_bytes());
        }
        out.extend_from_slice(&self.types);
        out.extend_from_slice(&self.strings);
        for (one, each) in layout {
            out.extend_from_slice(&[*one, *each, 0, 0]);
        }
        out
    }
}
