//! The guest's image, in three kept parts. base holds what every cell
//! boots: The static first process, the workloads, the box's own montauk
//! and veristat, montauk.conf, the command line the first process starts
//! montauk by, and the programs its rig names. sched holds one scheduler:
//! Its binary, its BPF objects and sched.conf. kmod holds the scratch disk's drivers where an image kernel
//! ships them as modules. Each part sits under a key of every input whose
//! content lands in it, never under a name, so a changed input rebuilds
//! exactly the parts it reaches. A cell's image is its parts end to end:
//! The kernel unpacks each archive in turn, a later entry over an earlier.
//!
//! Every part is built on the host. What is compiled is compiled here, and
//! the shared libraries a bundled binary loads are the ones this box's own
//! loader resolves for it, so each is an input of the part it lands in.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use prism_core::child::Spawn;
use prism_core::montauk::Words;
use prism_core::tools::MONTAUK;
use prism_core::log;
use prism_core::user::{self, User};
use serde_json::{Map, Value, json};

use crate::boot::{self, Fault};
use crate::rig::{self, Rig};
use crate::{cpio, kernels, reason, recording, schedulers, sha256, slug};

/// The guest's first process.
pub const INIT: &str = include_str!("../guest/vmm-init.c");
/// The programs the guest's load phases run, each by its file's name.
pub const GUEST_WORKLOADS: [(&str, &str); 5] = [
    ("pand-affinity-churn.c", include_str!("../guest/pand-affinity-churn.c")),
    ("pand-idle-ping.c", include_str!("../guest/pand-idle-ping.c")),
    ("pand-io-flood.c", include_str!("../guest/pand-io-flood.c")),
    ("pand-lock-block.c", include_str!("../guest/pand-lock-block.c")),
    ("pand-strand-load.c", include_str!("../guest/pand-strand-load.c")),
];

pub const VERISTAT_URL: &str = "https://github.com/libbpf/veristat";
pub const VERISTAT_TAG: &str = "v0.5.1";
/// What the tag named when it was pinned: A tag that has moved is refused,
/// not followed.
pub const VERISTAT_COMMIT: &str = "ca3717b165522860a01e01ea67dd0e99c56e0faf";
/// glibc 2.43 made strchr and its kin keep a const, and libbpf builds with
/// -Werror, so the warnings that raises stay warnings.
const VERISTAT_CFLAGS: &str = "-Wno-error=discarded-qualifiers";

/// What the first process needs before it can mount /dev/vda as `fs`, a
/// file system PRISM makes: Any other reads as ext4, which a ticket's own
/// checks refuse ahead of this.
pub fn scratch_modules(fs: &str) -> [&'static str; 3] {
    ["virtio_pci", "virtio_blk", crate::guest::mkfs(fs).map_or("ext4", |made| made.fs)]
}

const BASE_DIRS: [&str; 10] = ["bin", "proc", "sys", "sys/fs/bpf", "dev", "tmp", "scratch", "etc/vmm", "usr/lib", "lib64"];
const CFLAGS: [&str; 5] = ["-O2", "-static", "-Wall", "-Wextra", "-pthread"];
const SYSTEM_LIB: &str = "/usr/lib";
/// What montauk loads at run time, which ldd cannot see, and whether a
/// guest is of use without it. With no libbpf montauk traces nothing, and a
/// cell's capture would be empty with nothing on its console to say why;
/// io_uring it does without, as it does on a box that has none.
const LOADED: [(&str, bool); 2] = [("libbpf.so.1", true), ("liburing.so.2", false)];
/// What names this build's steps in a part's key.
const RECIPE: &str = "host-1";
/// montauk as the first process starts it and waits for it, under
/// /etc/vmm.
pub const MONTAUK_CONF: &str = "montauk.conf";
/// The ring of a guest's trace: A 1 MiB ring drops most of the per-switch
/// stream on a busy guest.
const GUEST_RING: &str = "64M";
/// How often a guest's montauk writes a snapshot, in ms: What montauk's
/// comparison across runs reads.
const GUEST_SNAPSHOT_MS: u32 = 1000;

fn unkept(what: &Path, e: io::Error) -> Fault {
    Fault::Failed(format!("{}: {}", what.display(), reason(&e)))
}

fn name_of(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// What goes into a part: A file of the host's or text of PRISM's own.
enum Input {
    File(PathBuf),
    Text(Vec<u8>),
}

/// One part of the image, by everything that lands in it.
struct Part {
    name: &'static str,
    /// Each input by its place in the build's stage.
    staged: BTreeMap<String, Input>,
    /// What else decides its bytes.
    facts: Vec<(&'static str, String)>,
    /// What its record says beside its inputs.
    extra: Map<String, Value>,
}

impl Part {
    /// Every input by its hash, and what else decides the part.
    fn inputs(&self) -> Result<BTreeMap<String, String>, Fault> {
        let mut inputs = BTreeMap::new();
        for (rel, from) in &self.staged {
            let hash = match from {
                Input::File(path) => rig::hashed(path)?,
                Input::Text(text) => sha256::hex(text),
            };
            inputs.insert(rel.clone(), hash);
        }
        inputs.insert("part".into(), self.name.into());
        inputs.extend(self.facts.iter().map(|(name, value)| (name.to_string(), value.clone())));
        Ok(inputs)
    }

    /// The staged places under `head`, in order.
    fn under(&self, head: &str) -> Vec<String> {
        self.staged.keys().filter(|rel| rel.starts_with(head)).cloned().collect()
    }
}

/// The record beside a kept archive.
fn sidecar(image: &Path) -> PathBuf {
    image.with_extension("json")
}

fn digest_of(record: &Map<String, Value>) -> &str {
    record.get("digest").and_then(Value::as_str).unwrap_or_default()
}

/// Put the file at `from` at `to` with `mode`, `me`'s, under folders made
/// for it.
fn placed(from: &Path, to: &Path, mode: u32, me: &User) -> Result<(), Fault> {
    if let Some(above) = to.parent() {
        rig::folder(above, me)?;
    }
    fs::copy(from, to).map_err(|e| unkept(from, e))?;
    fs::set_permissions(to, fs::Permissions::from_mode(mode)).and_then(|()| user::give(to, Some(me))).map_err(|e| unkept(to, e))
}

fn put(to: &Path, bytes: &[u8], mode: u32, me: &User) -> Result<(), Fault> {
    if let Some(above) = to.parent() {
        rig::folder(above, me)?;
    }
    fs::write(to, bytes).and_then(|()| fs::set_permissions(to, fs::Permissions::from_mode(mode))).and_then(|()| user::give(to, Some(me))).map_err(|e| unkept(to, e))
}

/// `part` kept as `<prefix>-<key>.cpio`, built where it is not: Its inputs
/// staged, `assemble` laying the part's tree out of the stage, and the tree
/// packed. The staged copies are hashed again, so an input that changed
/// after it was keyed stops the build instead of landing under the wrong
/// key.
fn kept_part(part: &Part, prefix: &str, rig: &Rig, me: &User, assemble: impl FnOnce(&Path, &Path, &Path) -> Result<(), Fault>) -> Result<PathBuf, Fault> {
    let inputs = part.inputs()?;
    let key = rig::digest(&inputs.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect::<Vec<_>>());
    let out = rig.images().join(format!("{prefix}-{key}.cpio"));
    let side = sidecar(&out);
    if out.is_file() && digest_of(&rig::read_json(&side)) == key {
        return Ok(out);
    }
    let stage = rig.build.join("guest").join(format!("{}-{key}", part.name));
    let _ = fs::remove_dir_all(&stage);
    let (staged, root) = (stage.join("in"), stage.join("root"));
    rig::folder(&staged, me)?;
    rig::folder(&root, me)?;
    for (rel, from) in &part.staged {
        let at = staged.join(rel);
        match from {
            Input::File(src) => {
                placed(src, &at, 0o644, me)?;
                if rig::hashed(&at)? != inputs[rel] {
                    return Err(Fault::Failed(format!("{}: {} changed while the image was being built", part.name, src.display())));
                }
            }
            Input::Text(text) => put(&at, text, 0o644, me)?,
        }
    }
    let log_file = rig.logs.join(format!("guest-{}-{key}.log", part.name));
    rig::folder(&rig.logs, me)?;
    log::info(format!("guest {}: building {}, log {}", part.name, name_of(&out), log_file.display()));
    assemble(&staged, &root, &log_file)?;

    rig::folder(&rig.images(), me)?;
    let tmp = out.with_file_name(format!(".{}.tmp", name_of(&out)));
    let nodes: &[cpio::Node] = if part.name == "base" { &[cpio::CONSOLE] } else { &[] };
    let packed = File::create(&tmp).and_then(|file| {
        let mut file = BufWriter::new(file);
        cpio::pack(&root, nodes, &mut file)?;
        file.flush()
    });
    packed.and_then(|()| user::give(&tmp, Some(me))).and_then(|()| fs::rename(&tmp, &out)).map_err(|e| unkept(&out, e))?;
    let bytes = fs::metadata(&out).map_err(|e| unkept(&out, e))?.len();
    let mut record = Map::new();
    record.insert("part".into(), part.name.into());
    record.insert("digest".into(), key.into());
    record.insert("inputs".into(), json!(inputs));
    record.extend(part.extra.clone());
    record.insert("sha256".into(), rig::hashed(&out)?.into());
    record.insert("bytes".into(), bytes.into());
    record.insert("built".into(), log::stamp_utc(SystemTime::now()).into());
    rig::write_json(&side, &Value::Object(record), me).map_err(|e| unkept(&side, e))?;
    let _ = fs::remove_dir_all(&stage);
    log::info(format!("guest {}: {} ({bytes} bytes)", part.name, out.display()));
    Ok(out)
}

/// Where each shared library `binary` loads goes in the image and where it
/// sits on this box: What ldd resolves for it, the loader into lib64 and
/// the rest into usr/lib. One that cannot be found stops the build: The
/// guest would fail at exec, or run without it, with nothing on its console
/// to say why.
fn libraries(binary: &Path, me: &User) -> Result<Vec<(String, PathBuf)>, Fault> {
    let out = rig::captured(Spawn::new([OsStr::new("ldd"), binary.as_os_str()]).as_user(me), "ldd")?;
    let said = String::from_utf8_lossy(&out.stdout);
    let text = format!("{said}{}", String::from_utf8_lossy(&out.stderr));
    let name = name_of(binary);
    if text.contains("not a dynamic executable") || text.contains("statically linked") {
        return Ok(Vec::new());
    }
    if out.ended.code != Some(0) {
        return Err(Fault::Failed(format!("ldd {name} {}:\n{}", out.ended, text.trim_end())));
    }
    // A library missing outright is on stdout; a symbol version this box's
    // library lacks is on stderr.
    let missing: Vec<&str> = text.lines().filter(|line| line.contains("not found")).map(str::trim).collect();
    if !missing.is_empty() {
        return Err(Fault::Failed(format!("{name}: libraries or symbol versions this box lacks:\n  {}", missing.join("\n  "))));
    }
    let mut libs = Vec::new();
    for line in said.lines().map(str::trim) {
        let resolved = match line.split_once("=>") {
            Some((_, to)) => to.trim(),
            None => line,
        };
        let Some(path) = resolved.starts_with('/').then(|| resolved.split_whitespace().next()).flatten().map(Path::new) else { continue };
        if !path.is_file() {
            continue;
        }
        let file = name_of(path);
        let loader = file.contains("ld-linux") || path.parent().and_then(Path::file_name) == Some(OsStr::new("lib64"));
        libs.push((format!("{}/{file}", if loader { "lib64" } else { "usr/lib" }), path.to_path_buf()));
    }
    Ok(libs)
}

/// The C compiler's own name for itself and its static C library's hash:
/// Both land in what is compiled here.
fn compiler(me: &User) -> Result<(String, String), Fault> {
    let gcc = |word: &str| rig::said(Spawn::new(["gcc", word]).as_user(me));
    let version = gcc("--version").and_then(|text| text.lines().next().map(String::from));
    let Some(version) = version else {
        return Err(Fault::Setup("gcc is not on PATH: The guest's first process and its workloads are compiled here, Arch's package being gcc".into()));
    };
    let libc = gcc("-print-file-name=libc.a").map(PathBuf::from).filter(|path| path.is_file());
    let Some(libc) = libc else {
        return Err(Fault::Setup("gcc finds no static C library (libc.a): The guest's first process and its workloads are linked whole".into()));
    };
    Ok((version, rig::hashed(&libc)?))
}

/// What this box lacks to build a cell's image, each lack with its fix.
pub fn lacks(rig: &Rig, me: &User) -> Vec<String> {
    let mut lacks = Vec::new();
    lacks.extend(recording::lack());
    match compiler(me) {
        Err(Fault::Setup(why) | Fault::Failed(why)) => lacks.push(why),
        Ok(_) => {}
    }
    let mut tools = vec![("ldd", "glibc"), ("strip", "binutils")];
    // veristat's clone and build, where it is not kept from a build before.
    if !rig.tools().join("veristat").is_file() {
        tools.extend([("git", "git"), ("make", "make")]);
    }
    lacks.extend(tools.into_iter().filter_map(|(tool, package)| boot::off_path(tool, package)));
    let lib = Path::new(SYSTEM_LIB).join(LOADED[0].0);
    if !lib.is_file() {
        lacks.push(format!("{} is not there, and montauk loads it at run time: Install it, Arch's package being libbpf", lib.display()));
    }
    lacks
}

/// veristat's source at the pinned tag, cloned where it is not there as
/// pinned.
fn veristat_src(rig: &Rig, me: &User, log_file: &Path) -> Result<PathBuf, Fault> {
    let src = rig.build.join(format!("veristat-{VERISTAT_TAG}"));
    let head = |dir: &Path| rig::said(rig::git(dir, &["rev-parse", "HEAD"], me)).unwrap_or_default();
    if src.join(".git").exists() && src.join("libbpf/src/Makefile").is_file() && head(&src) == VERISTAT_COMMIT {
        return Ok(src);
    }
    let _ = fs::remove_dir_all(&src);
    let tmp = rig.build.join(format!(".veristat-{VERISTAT_TAG}.clone"));
    let _ = fs::remove_dir_all(&tmp);
    rig::folder(&rig.build, me)?;
    log::info(format!("veristat: cloning {VERISTAT_URL} {VERISTAT_TAG}"));
    let mut words = ["clone", "-q", "--depth", "1", "--branch", VERISTAT_TAG, "--recurse-submodules", "--shallow-submodules", VERISTAT_URL].map(OsStr::new).to_vec();
    words.push(tmp.as_os_str());
    rig::step(rig::git(&rig.build, &words, me), log_file, rig::FETCH, "veristat's clone")?;
    let found = head(&tmp);
    if found != VERISTAT_COMMIT {
        let _ = fs::remove_dir_all(&tmp);
        return Err(Fault::Failed(format!("veristat {VERISTAT_TAG} now resolves to {found}, pinned {VERISTAT_COMMIT}")));
    }
    fs::rename(&tmp, &src).map_err(|e| unkept(&src, e))?;
    Ok(src)
}

/// libbpf's veristat at the pinned tag, built here against the libbpf it
/// pins and kept under the rig's tools with its record: Taken again only
/// while the record's key and the binary's own hash still hold.
pub fn ensure_veristat(rig: &Rig, me: &User) -> Result<PathBuf, Fault> {
    let (out, side) = (rig.tools().join("veristat"), rig.tools().join("veristat.json"));
    let (cc, _) = compiler(me)?;
    let want = [("url", VERISTAT_URL), ("tag", VERISTAT_TAG), ("commit", VERISTAT_COMMIT), ("extra_cflags", VERISTAT_CFLAGS), ("recipe", RECIPE), ("cc", cc.as_str())];
    let key = rig::digest(&want);
    let record = rig::read_json(&side);
    let text = |field: &str| record.get(field).and_then(Value::as_str);
    if out.is_file() && text("key") == Some(key.as_str()) && text("sha256") == sha256::hex_of_file(&out).ok().as_deref() {
        return Ok(out);
    }
    let log_file = rig.logs.join(format!("veristat-{VERISTAT_TAG}.log"));
    rig::folder(&rig.logs, me)?;
    let src = veristat_src(rig, me, &log_file)?;
    let built = src.join("src/veristat");
    let _ = (fs::remove_dir_all(src.join("src/.output")), fs::remove_file(&built));
    log::info(format!("veristat: building {VERISTAT_TAG} ({}), log {}", &VERISTAT_COMMIT[..12], log_file.display()));
    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get());
    let (dir, jobs, flags) = (src.join("src"), format!("-j{jobs}"), format!("EXTRA_CFLAGS={VERISTAT_CFLAGS}"));
    let argv = [OsStr::new("make"), OsStr::new("-C"), dir.as_os_str(), OsStr::new(&jobs), OsStr::new(&flags)];
    rig::step(Spawn::new(argv).as_user(me), &log_file, rig::BUILD, "veristat's make")?;
    if !built.is_file() {
        return Err(Fault::Failed(format!("veristat's make left no binary, see {}", log_file.display())));
    }
    let bytes = fs::read(&built).map_err(|e| unkept(&built, e))?;
    rig::write_whole(&out, &bytes, me).and_then(|()| fs::set_permissions(&out, fs::Permissions::from_mode(0o755))).map_err(|e| unkept(&out, e))?;
    let mut kept: Map<String, Value> = want.iter().map(|(name, value)| (name.to_string(), Value::from(*value))).collect();
    kept.insert("key".into(), key.into());
    kept.insert("libbpf".into(), rig::said(rig::git(&src.join("libbpf"), &["rev-parse", "HEAD"], me)).unwrap_or_default().into());
    kept.insert("sha256".into(), sha256::hex(&bytes).into());
    kept.insert("built".into(), log::stamp_utc(SystemTime::now()).into());
    rig::write_json(&side, &Value::Object(kept), me).map_err(|e| unkept(&side, e))?;
    log::info(format!("veristat: {}", out.display()));
    Ok(out)
}

/// One C source compiled whole, with no library to find in the guest.
fn compiled(src: &Path, to: &Path, log_file: &Path, me: &User) -> Result<(), Fault> {
    let argv = CFLAGS.map(OsStr::new).into_iter().chain([OsStr::new("-o"), to.as_os_str(), src.as_os_str()]);
    rig::step(Spawn::new([OsStr::new("gcc")].into_iter().chain(argv)).as_user(me), log_file, rig::SMALL, &format!("gcc {}", name_of(src)))?;
    fs::set_permissions(to, fs::Permissions::from_mode(0o755)).map_err(|e| unkept(to, e))
}

/// The part every cell boots.
pub fn base_image(rig: &Rig, me: &User) -> Result<PathBuf, Fault> {
    let montauk = recording::montauk().map_err(Fault::Setup)?;
    let veristat = ensure_veristat(rig, me)?;
    let mut staged = BTreeMap::new();
    staged.insert("vmm-init.c".to_string(), Input::Text(INIT.into()));
    staged.insert(MONTAUK_CONF.to_string(), Input::Text(Words::guest(&format!("/bin/{MONTAUK}"), GUEST_RING, GUEST_SNAPSHOT_MS).into()));
    for (name, source) in GUEST_WORKLOADS {
        staged.insert(format!("workloads/{name}"), Input::Text(source.into()));
    }
    let mut libs = libraries(&montauk, me)?;
    for (soname, needed) in LOADED {
        let lib = Path::new(SYSTEM_LIB).join(soname);
        match (lib.is_file(), needed) {
            (true, _) => {
                libs.push((format!("usr/lib/{soname}"), lib.clone()));
                libs.extend(libraries(&lib, me)?);
            }
            (false, true) => return Err(Fault::Setup(format!("montauk loads {soname} at run time and {SYSTEM_LIB} has none: It would trace nothing in the guest"))),
            (false, false) => {}
        }
    }
    libs.extend(libraries(&veristat, me)?);
    // The rig's programs go in as they stand on the box, each under its
    // file's name beside the part's own.
    let mut in_bin: BTreeSet<String> = [MONTAUK, "veristat"].into_iter().chain(GUEST_WORKLOADS.iter().map(|(source, _)| source.trim_end_matches(".c"))).map(String::from).collect();
    for program in &rig.programs {
        let name = name_of(program);
        if name.is_empty() || !in_bin.insert(name.clone()) {
            return Err(Fault::Setup(format!("{}: every cell's image holds a program of that name already", program.display())));
        }
        libs.extend(libraries(program, me)?);
        staged.insert(format!("programs/{name}"), Input::File(program.clone()));
    }
    for (rel, lib) in libs {
        staged.entry(rel).or_insert(Input::File(lib));
    }
    staged.insert(MONTAUK.to_string(), Input::File(montauk.clone()));
    staged.insert("veristat".to_string(), Input::File(veristat.clone()));
    let (cc, libc) = compiler(me)?;
    let part = Part {
        name: "base",
        staged,
        facts: vec![("recipe", RECIPE.into()), ("cc", cc), ("libc.a", libc)],
        extra: rig::object(json!({"provenance": {"montauk": montauk.display().to_string(), "veristat": veristat.display().to_string(), "veristat_commit": VERISTAT_COMMIT}})),
    };
    let libs: Vec<String> = part.under("usr/lib/").into_iter().chain(part.under("lib64/")).collect();
    let (workloads, programs) = (part.under("workloads/"), part.under("programs/"));
    kept_part(&part, "base", rig, me, |staged, root, log_file| {
        for dir in BASE_DIRS {
            rig::folder(&root.join(dir), me)?;
        }
        compiled(&staged.join("vmm-init.c"), &root.join("init"), log_file, me)?;
        placed(&staged.join(MONTAUK_CONF), &root.join("etc/vmm").join(MONTAUK_CONF), 0o644, me)?;
        for src in &workloads {
            let stem = Path::new(src).file_stem().unwrap_or_default();
            compiled(&staged.join(src), &root.join("bin").join(stem), log_file, me)?;
        }
        for name in [MONTAUK, "veristat"] {
            let at = root.join("bin").join(name);
            placed(&staged.join(name), &at, 0o755, me)?;
            rig::step(Spawn::new([OsStr::new("strip"), OsStr::new("--strip-unneeded"), at.as_os_str()]).as_user(me), log_file, rig::SMALL, &format!("strip {name}"))?;
        }
        for rel in &programs {
            placed(&staged.join(rel), &root.join("bin").join(name_of(Path::new(rel))), 0o755, me)?;
        }
        libs.iter().try_for_each(|rel| placed(&staged.join(rel), &root.join(rel), 0o755, me))
    })
}

/// /etc/vmm/sched.conf: One key and its value a line, in the order the
/// first process reads them.
pub fn sched_conf(b: &schedulers::Built, binary: Option<&str>, objects: &[String]) -> Result<String, Fault> {
    let mut lines = vec![format!("kind={}", b.kind), format!("label={}", b.label)];
    lines.extend(binary.map(|binary| format!("binary=/bin/{binary}")));
    lines.extend(b.args.iter().map(|arg| format!("arg={arg}")));
    lines.push(format!("ops={}", b.ops));
    lines.extend(objects.iter().map(|object| format!("object=/obj/{object}")));
    lines.extend(b.presets.iter().map(|(name, _)| format!("preset={name}")));
    match lines.iter().find(|line| line.contains(['\n', '\r'])) {
        Some(bad) => Err(Fault::Setup(format!("scheduler {}: sched.conf value carries a newline: {bad:?}", b.label))),
        None => Ok(lines.join("\n") + "\n"),
    }
}

/// The part that holds one scheduler. Its binary goes in as it was built,
/// unstripped: Its bytes are the ones under test.
pub fn scheduler_image(b: &schedulers::Built, rig: &Rig, me: &User) -> Result<PathBuf, Fault> {
    let mut staged = BTreeMap::new();
    let (mut binary, mut objects) = (None, Vec::new());
    if b.kind != "none" {
        let Some(path) = &b.binary else {
            return Err(Fault::Setup(format!("scheduler {}: kind {} without a binary", b.label, b.kind)));
        };
        let name = slug(&name_of(path));
        staged.insert(format!("bin/{name}"), Input::File(path.clone()));
        for (i, object) in b.objects.iter().enumerate() {
            let mut name = slug(&name_of(object));
            if objects.contains(&name) {
                name = format!("{i}-{name}");
            }
            staged.insert(format!("obj/{name}"), Input::File(object.clone()));
            objects.push(name);
        }
        for (preset, text) in &b.presets {
            staged.insert(format!("presets/{preset}"), Input::Text(text.clone().into_bytes()));
        }
        for (rel, lib) in libraries(path, me)? {
            staged.entry(rel).or_insert(Input::File(lib));
        }
        binary = Some(name);
    }
    let conf = sched_conf(b, binary.as_deref(), &objects)?;
    staged.insert("sched.conf".to_string(), Input::Text(conf.clone().into_bytes()));
    let part = Part { name: "sched", staged, facts: vec![("recipe", RECIPE.into())], extra: rig::object(json!({"label": b.label, "sched.conf": conf})) };
    let rels: Vec<String> = part.staged.keys().cloned().collect();
    kept_part(&part, &format!("sched-{}", slug(&b.label)), rig, me, |staged, root, _| {
        rels.iter().try_for_each(|rel| match rel.as_str() {
            "sched.conf" => placed(&staged.join(rel), &root.join("etc/vmm/sched.conf"), 0o644, me),
            object if object.starts_with("obj/") => placed(&staged.join(rel), &root.join(rel), 0o644, me),
            preset if preset.starts_with("presets/") => placed(&staged.join(rel), &root.join("etc/vmm").join(rel), 0o644, me),
            _ => placed(&staged.join(rel), &root.join(rel), 0o755, me),
        })
    })
}

/// The name a module's file loads under.
fn modname(path: &str) -> String {
    let name = name_of(Path::new(path.trim()));
    match name.find(".ko") {
        Some(at) => name[..at].replace('-', "_"),
        None => name,
    }
}

fn lines(path: &Path) -> Vec<String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).lines().map(String::from).collect()).unwrap_or_default()
}

/// What depmod wrote of a modules directory, and the order being laid.
struct Plan<'a> {
    dir: &'a Path,
    builtin: BTreeSet<String>,
    /// Each loadable module's file and the files it needs.
    deps: BTreeMap<String, (String, Vec<String>)>,
    /// What each module asks to have loaded ahead of it.
    soft: BTreeMap<String, Vec<String>>,
    aliases: BTreeMap<String, Vec<String>>,
    order: Vec<String>,
    placed: BTreeSet<String>,
}

impl Plan<'_> {
    /// The loadable module a soft dependency names, by its name or an
    /// exact alias: None where it is built in or not here, as modprobe
    /// passes one over.
    fn resolve(&self, entry: &str) -> Option<String> {
        let own = modname(entry).replace('-', "_");
        for name in std::iter::once(&own).chain(self.aliases.get(entry).into_iter().flatten()) {
            if self.builtin.contains(name) {
                return None;
            }
            if self.deps.contains_key(name) {
                return Some(name.clone());
            }
        }
        None
    }

    /// Lay `name` after everything it needs, `chain` being what led to it.
    fn visit(&mut self, name: &str, chain: &mut Vec<String>) -> Result<(), Fault> {
        if self.placed.contains(name) {
            return Ok(());
        }
        if chain.iter().any(|above| above == name) {
            return Err(Fault::Failed(format!("{}: dependency cycle {} -> {name}", self.dir.display(), chain.join(" -> "))));
        }
        let Some((rel, needs)) = self.deps.get(name).cloned() else {
            return Err(Fault::Failed(format!("{}: {} needs {name}, absent from modules.dep", self.dir.display(), chain.last().map_or("", String::as_str))));
        };
        chain.push(name.to_string());
        for entry in self.soft.get(name).cloned().unwrap_or_default() {
            if let Some(ahead) = self.resolve(&entry).filter(|ahead| !chain.contains(ahead)) {
                self.visit(&ahead, chain)?;
            }
        }
        for need in &needs {
            self.visit(&modname(need), chain)?;
        }
        chain.pop();
        self.placed.insert(name.to_string());
        self.order.push(rel);
        Ok(())
    }
}

/// Each scratch module with its state, then the files to load for them.
pub type ModulePlan = (Vec<(&'static str, &'static str)>, Vec<PathBuf>);

/// Each module's state under `moddir` (builtin, module or missing) that a
/// scratch disk of `fs` needs, and the files to load for them, every
/// dependency first. What is built in
/// comes from modules.builtin, what loads and what it needs from
/// modules.dep, and the order is a walk depth first, so it holds whatever
/// order depmod listed a module's needs in.
///
/// A module's softdep "pre:" entries load ahead of it as well: The guest
/// has no modprobe, so nothing else would. ext4 and jbd2 on older kernels
/// name crc32c that way, which a metadata_csum filesystem cannot mount
/// without.
pub fn module_plan(moddir: &Path, fs: &str) -> Result<ModulePlan, Fault> {
    let mut plan = Plan {
        dir: moddir,
        builtin: lines(&moddir.join("modules.builtin")).iter().filter(|line| !line.trim().is_empty()).map(|line| modname(line)).collect(),
        deps: BTreeMap::new(),
        soft: BTreeMap::new(),
        aliases: BTreeMap::new(),
        order: Vec::new(),
        placed: BTreeSet::new(),
    };
    for line in lines(&moddir.join("modules.dep")) {
        if let Some((module, needs)) = line.split_once(':') {
            plan.deps.insert(modname(module), (module.trim().to_string(), needs.split_whitespace().map(String::from).collect()));
        }
    }
    for line in lines(&moddir.join("modules.softdep")) {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.len() < 3 || words[0] != "softdep" {
            continue;
        }
        let ahead = plan.soft.entry(modname(words[1])).or_default();
        let mut section = "";
        for word in &words[2..] {
            match *word {
                "pre:" | "post:" => section = word,
                entry if section == "pre:" => ahead.push(entry.to_string()),
                _ => {}
            }
        }
    }
    for line in lines(&moddir.join("modules.alias")) {
        if let ["alias", alias, module] = line.split_whitespace().collect::<Vec<_>>()[..] {
            plan.aliases.entry(alias.to_string()).or_default().push(modname(module));
        }
    }
    let mut states = Vec::new();
    for module in scratch_modules(fs) {
        states.push((
            module,
            if plan.builtin.contains(module) {
                "builtin"
            } else if plan.deps.contains_key(module) {
                plan.visit(module, &mut Vec::new())?;
                "module"
            } else {
                "missing"
            },
        ));
    }
    Ok((states, plan.order.iter().map(|rel| moddir.join(rel)).collect()))
}

/// What unpacks a module's file where it is packed, and Arch's package for
/// it.
fn unpacker(name: &str) -> Option<(&'static [&'static str], &'static str)> {
    match name.rsplit('.').next() {
        Some("zst") => Some((&["zstd", "-dcq"], "zstd")),
        Some("xz") => Some((&["xz", "-dc"], "xz")),
        Some("gz") => Some((&["gzip", "-dc"], "gzip")),
        _ => None,
    }
}

/// What this box lacks to put the modules under `moddir` of a scratch disk
/// of `fs` in an image: The tool that unpacks each, and a directory whose
/// modules do not resolve.
pub fn module_lacks(moddir: &Path, fs: &str) -> Vec<String> {
    let files = match module_plan(moddir, fs) {
        Ok((_, files)) => files,
        Err(Fault::Setup(why) | Fault::Failed(why)) => return vec![why],
    };
    let mut lacks = Vec::new();
    for (words, package) in files.iter().filter_map(|file| unpacker(&name_of(file))) {
        if let Some(lack) = boot::off_path(words[0], package).filter(|lack| !lacks.contains(lack)) {
            lacks.push(lack);
        }
    }
    lacks
}

/// A module's bytes as the kernel loads them: Out of whatever its file is
/// packed in.
fn unpacked(path: &Path, me: &User) -> Result<Vec<u8>, Fault> {
    let name = name_of(path);
    let Some((tool, _)) = unpacker(&name) else {
        return fs::read(path).map_err(|e| unkept(path, e));
    };
    let argv = tool.iter().map(OsStr::new).chain([path.as_os_str()]);
    let out = rig::captured(Spawn::new(argv).as_user(me), tool[0])?;
    match out.ended.code {
        Some(0) => Ok(out.stdout),
        _ => Err(Fault::Failed(format!("{name}: {} {}: {}", tool[0], out.ended, String::from_utf8_lossy(&out.stderr).trim()))),
    }
}

/// The part that holds an image kernel's modules for a scratch disk of
/// `fs`: None where it has no modules directory or needs none of them
/// loaded.
pub fn kernel_image(k: &kernels::Built, fs: &str, rig: &Rig, me: &User) -> Result<Option<PathBuf>, Fault> {
    let Some(moddir) = &k.modules else { return Ok(None) };
    let named = name_of(moddir);
    if !k.release.is_empty() && k.release != named {
        log::warn(format!("{}: image release {} but modules dir {named}; its modules will not load", k.label, k.release));
    }
    let (states, files) = module_plan(moddir, fs)?;
    let summary = states.iter().map(|(module, state)| format!("{module}={state}")).collect::<Vec<_>>().join(" ");
    for (module, _) in states.iter().filter(|(_, state)| *state == "missing") {
        log::warn(format!("{}: {module} is neither built in nor a module under {}", k.label, moddir.display()));
    }
    if files.is_empty() {
        log::info(format!("{}: {summary}; no modules to load", k.label));
        return Ok(None);
    }
    let names: Vec<String> = files.iter().map(|file| name_of(file)).collect();
    log::info(format!("{}: {summary}; loading {}", k.label, names.join(" ")));
    let mut staged: BTreeMap<String, Input> = names.iter().zip(&files).map(|(name, file)| (format!("modules/{name}"), Input::File(file.clone()))).collect();
    staged.insert("modules.order".to_string(), Input::Text(names.iter().map(|name| format!("{name}\n")).collect::<String>().into_bytes()));
    let plan: Map<String, Value> = states.iter().map(|(module, state)| (module.to_string(), Value::from(*state))).collect();
    let part = Part {
        name: "kmod",
        staged,
        facts: vec![("recipe", RECIPE.into())],
        extra: rig::object(json!({"label": k.label, "modules_dir": moddir.display().to_string(), "plan": plan, "order": names})),
    };
    let built = kept_part(&part, &format!("kmod-{}", slug(&k.label)), rig, me, |staged, root, _| {
        let into = root.join("lib/modules/vmm");
        let mut order = String::new();
        for name in &names {
            let bytes = unpacked(&staged.join("modules").join(name), me)?;
            if !bytes.starts_with(b"\x7fELF") {
                return Err(Fault::Failed(format!("{name}: not an ELF module after decompression")));
            }
            let ko = &name[..name.find(".ko").map_or(name.len(), |at| at + 3)];
            put(&into.join(ko), &bytes, 0o644, me)?;
            order.push_str(&format!("{ko}\n"));
        }
        put(&root.join("etc/vmm/modules.order"), order.as_bytes(), 0o644, me)
    })?;
    Ok(Some(built))
}

/// A cell's image: `base` and the parts `k`, `s` and a scratch disk of `fs`
/// need end to end, and what it is made of.
pub fn initramfs(base: &Path, k: &kernels::Built, s: &schedulers::Built, fs: &str, rig: &Rig, me: &User) -> Result<(PathBuf, Map<String, Value>), Fault> {
    let mut parts = vec![("base", base.to_path_buf()), ("sched", scheduler_image(s, rig, me)?)];
    parts.extend(kernel_image(k, fs, rig, me)?.map(|kmod| ("kmod", kmod)));
    let mut of_parts = Map::new();
    of_parts.insert("kmod".to_string(), Value::Null);
    let mut digests = Vec::new();
    for (name, path) in &parts {
        let record = rig::read_json(&sidecar(path));
        let digest = digest_of(&record).to_string();
        of_parts.insert(name.to_string(), json!({"file": name_of(path), "digest": digest, "sha256": record.get("sha256"), "inputs": record.get("inputs").cloned().unwrap_or_else(|| json!({}))}));
        digests.push((*name, digest));
    }
    let key = rig::digest(&digests.iter().map(|(name, digest)| (*name, digest.as_str())).collect::<Vec<_>>());
    let out = rig.images().join(format!("initrd-{key}.cpio"));
    let side = sidecar(&out);
    let kept = out.is_file() && digest_of(&rig::read_json(&side)) == key;
    if !kept {
        let tmp = out.with_file_name(format!(".{}.tmp", name_of(&out)));
        let joined = File::create(&tmp).and_then(|mut whole| parts.iter().try_for_each(|(_, path)| File::open(path).and_then(|mut part| io::copy(&mut part, &mut whole)).map(drop)));
        joined.and_then(|()| user::give(&tmp, Some(me))).and_then(|()| fs::rename(&tmp, &out)).map_err(|e| unkept(&out, e))?;
    }
    let sha256 = rig::hashed(&out)?;
    if !kept {
        let names: Vec<String> = parts.iter().map(|(_, path)| name_of(path)).collect();
        let record = json!({"digest": key, "parts": names, "sha256": sha256, "built": log::stamp_utc(SystemTime::now())});
        rig::write_json(&side, &record, me).map_err(|e| unkept(&side, e))?;
    }
    let bytes = fs::metadata(&out).map_err(|e| unkept(&out, e))?.len();
    let identity = rig::object(json!({"digest": key, "file": name_of(&out), "sha256": sha256, "bytes": bytes, "parts": of_parts}));
    Ok((out, identity))
}
