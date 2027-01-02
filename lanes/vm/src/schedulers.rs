//! A ticket's schedulers, each kept by what went into it. A cargo scheduler
//! is built from source: A pinned commit written out of its repository blob
//! by blob, so the user's repository and working tree are never touched and
//! no attribute of the repository's can make the tree built differ from the
//! commit's, or a directory built as it stands. A binary scheduler is an
//! executable someone already has, beside the BPF objects veristat should
//! check. none is the kernel's own.
//!
//! A cargo scheduler's BPF objects are no files on disk: libbpf-cargo
//! compiles each into a generated skeleton as an array of bytes. Every one
//! the build produced is read out, and only those whose bytes sit verbatim
//! in the built binary are kept, so veristat checks exactly what the
//! scheduler loads.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prism_core::child::{Output, Spawn};
use prism_core::guard;
use prism_core::log::{self, Level};
use prism_core::tools::GIT_REDIRECT;
use prism_core::user::{self, User};
use serde_json::{Map, Value, json};

use crate::boot::Fault;
use crate::presets::{self, Preset};
use crate::rig::{self, Rig, object};
use crate::{Scheduler, reason, sha256, slug};

/// What a kept cargo target was last built with.
const TARGET_FACTS: &str = ".prism.json";
/// The environment that changes what cargo produces, keyed into a commit's
/// build: Each a name or the head of one.
const KEY_ENV: [&str; 5] = ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC", "CARGO_PROFILE_", "CARGO_BUILD_"];
const EM_BPF: u16 = 247;
/// What names this build's steps in a scheduler's key.
const RECIPE: &str = "host-1";

/// A scheduler a cell can load.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub label: String,
    /// cargo, binary or none.
    pub kind: String,
    /// The executable on the host: None for the kernel's own.
    pub binary: Option<PathBuf>,
    /// The BPF objects veristat checks: For cargo, exactly the bytes the
    /// binary carries.
    pub objects: Vec<PathBuf>,
    /// The constants veristat verifies them under beside a bare pass, each
    /// preset's name and the text its -G reads.
    pub presets: Vec<(String, String)>,
    pub args: Vec<String>,
    pub ops: String,
    /// What it was made from, as its record holds it.
    pub identity: Map<String, Value>,
}

/// One BPF object a build left: Its name, its bytes and where it was read.
type Object = (String, Vec<u8>, PathBuf);

fn failed(label: &str, what: impl std::fmt::Display) -> Fault {
    Fault::Failed(format!("{label}: {what}"))
}


/// Whether `head` opens a BPF object: An ELF whose machine is BPF.
pub fn is_bpf(head: &[u8]) -> bool {
    if head.len() < 20 || &head[..4] != b"\x7fELF" {
        return false;
    }
    let machine = [head[18], head[19]];
    (if head[5] == 1 { u16::from_le_bytes(machine) } else { u16::from_be_bytes(machine) }) == EM_BPF
}

/// A place in a skeleton's text.
struct Scan<'a> {
    text: &'a [u8],
    at: usize,
}

impl<'a> Scan<'a> {
    /// Past any whitespace: How much there was.
    fn space(&mut self) -> usize {
        let from = self.at;
        while self.text.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
        self.at - from
    }

    fn eat(&mut self, word: &[u8]) -> bool {
        let there = self.text[self.at..].starts_with(word);
        if there {
            self.at += word.len();
        }
        there
    }

    /// A run of the bytes `of` holds, where there is one.
    fn run(&mut self, of: impl Fn(u8) -> bool) -> Option<&'a [u8]> {
        let from = self.at;
        while self.text.get(self.at).is_some_and(|b| of(*b)) {
            self.at += 1;
        }
        (self.at > from).then(|| &self.text[from..self.at])
    }

    fn name(&mut self) -> Option<&'a [u8]> {
        self.run(|b| b.is_ascii_alphanumeric() || b == b'_')
    }
}

fn find(text: &[u8], word: &[u8], from: usize) -> Option<usize> {
    text.get(from..)?.windows(word.len()).position(|w| w == word).map(|at| from + at)
}

/// Whether `needle` sits verbatim in `hay`.
fn within(hay: &[u8], needle: &[u8]) -> bool {
    let head = &needle[..needle.len().min(16)];
    let mut from = 0;
    while let Some(at) = find(hay, head, from) {
        if hay[at..].starts_with(needle) {
            return true;
        }
        from = at + 1;
    }
    false
}

/// An array of bytes a skeleton declares at `at`, past its keyword: Its
/// name, its bytes and where it closes. libbpf-cargo writes
/// `static DATA: [u8; N] = [...]` from 0.23 on and
/// `const DATA: &[u8] = &[...]` before.
fn declared(text: &[u8], at: usize) -> Option<(&[u8], Vec<u8>, usize)> {
    let mut scan = Scan { text, at };
    if scan.space() == 0 {
        return None;
    }
    let name = scan.name()?;
    scan.space();
    if !scan.eat(b":") {
        return None;
    }
    scan.space();
    let size = if scan.eat(b"[u8;") {
        scan.space();
        let size = std::str::from_utf8(scan.run(|b| b.is_ascii_digit())?).ok()?.parse::<usize>().ok()?;
        scan.space();
        if !scan.eat(b"]") {
            return None;
        }
        Some(size)
    } else if scan.eat(b"&") {
        if scan.eat(b"'static") && scan.space() == 0 {
            return None;
        }
        if !scan.eat(b"[u8]") {
            return None;
        }
        None
    } else {
        return None;
    };
    scan.space();
    if !scan.eat(b"=") {
        return None;
    }
    scan.space();
    scan.eat(b"&");
    if !scan.eat(b"[") {
        return None;
    }
    let end = find(text, b"]", scan.at)?;
    let bytes = text[scan.at..end]
        .split(|b| *b == b',')
        .map(|item| item.trim_ascii())
        .filter(|item| !item.is_empty())
        .map(|item| std::str::from_utf8(item).ok()?.parse::<u8>().ok())
        .collect::<Option<Vec<u8>>>()?;
    (size.is_none_or(|size| size == bytes.len()) && is_bpf(&bytes)).then_some((name, bytes, end))
}

/// The name a skeleton gives the object it builds from the array at `at`,
/// past `ObjectSkeletonConfigBuilder::new(`: The array's name and the
/// object's.
fn named(text: &[u8], at: usize) -> Option<(&[u8], &[u8])> {
    let mut scan = Scan { text, at };
    scan.space();
    scan.eat(b"&");
    let array = scan.name()?;
    scan.space();
    if !scan.eat(b")") {
        return None;
    }
    // The first quote past it is the name's own, or the skeleton names
    // nothing here.
    let quote = find(text, b"\"", scan.at)?;
    if !text[scan.at..quote].ends_with(b".name(") {
        return None;
    }
    let close = find(text, b"\"", quote + 1)?;
    (close > quote + 1 && text[close + 1..].starts_with(b")")).then(|| (array, &text[quote + 1..close]))
}

/// Every BPF object the skeleton `text` carries, each by the name the
/// skeleton gives it or by the file's.
pub fn skeleton_objects(text: &[u8], file: &str) -> Vec<(String, Vec<u8>)> {
    let builder: &[u8] = b"ObjectSkeletonConfigBuilder::new(";
    let mut names = BTreeMap::new();
    let mut from = 0;
    while let Some(at) = find(text, builder, from) {
        from = at + builder.len();
        if let Some((array, name)) = named(text, from) {
            names.insert(array, String::from_utf8_lossy(name).into_owned());
        }
    }
    let words: [&[u8]; 2] = [b"static", b"const"];
    // Where each keyword next stands: Looked for again only once the scan
    // is past it, so a long array is read through once.
    let mut next = words.map(|word| find(text, word, 0));
    let mut found = Vec::new();
    let mut from = 0;
    loop {
        for (next, word) in next.iter_mut().zip(words) {
            if next.is_some_and(|at| at < from) {
                *next = find(text, word, from);
            }
        }
        let Some((at, word)) = next.iter().zip(words).filter_map(|(at, word)| Some(((*at)?, word))).min() else { break };
        from = at + word.len();
        if let Some((array, bytes, end)) = declared(text, from) {
            let stem = names.get(array).cloned().unwrap_or_else(|| {
                let stem = file.split('.').next().unwrap_or_default();
                stem.strip_suffix("_skel").unwrap_or(stem).to_string()
            });
            found.push((format!("{}.bpf.o", stem.strip_suffix("_bpf").unwrap_or(&stem)), bytes));
            from = end;
        }
    }
    found
}

fn walked(dir: &Path, into: &mut Vec<PathBuf>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for item in read.flatten() {
        let path = item.path();
        match item.file_type() {
            Ok(kind) if kind.is_dir() => {
                into.push(path.clone());
                walked(&path, into);
            }
            Ok(_) => into.push(path),
            Err(_) => {}
        }
    }
}

/// Everything under `dir`, folders and links among them, in path order.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut all = Vec::new();
    walked(dir, &mut all);
    all.sort();
    all
}

/// Every BPF object a build script left under `out_dir`: The arrays of its
/// generated skeletons and the BPF objects written out as files.
pub fn candidates(out_dir: &Path) -> Vec<Object> {
    let mut found = Vec::new();
    for path in tree(out_dir) {
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        if path.extension() == Some(OsStr::new("rs")) {
            let Ok(text) = fs::read(&path) else { continue };
            if find(&text, b"[u8", 0).is_some() {
                found.extend(skeleton_objects(&text, &name).into_iter().map(|(object, bytes)| (object, bytes, path.clone())));
            }
            continue;
        }
        let mut head = [0u8; 20];
        if !File::open(&path).and_then(|mut file| file.read_exact(&mut head)).is_ok_and(|()| is_bpf(&head)) {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else { continue };
        let object = if name.ends_with(".bpf.o") { name } else { format!("{}.bpf.o", path.file_stem().unwrap_or_default().to_string_lossy()) };
        found.push((object, bytes, path));
    }
    found
}

/// Each provenance pin of `pins` held against the file under `root`: An
/// error naming every one that does not match.
fn pins_checked(label: &str, root: &Path, pins: &[(String, String)]) -> Result<Vec<Value>, Fault> {
    let (mut out, mut bad) = (Vec::new(), Vec::new());
    for (rel, want) in pins {
        let path = root.join(rel);
        let got = path.is_file().then(|| sha256::hex_of_file(&path).ok()).flatten();
        out.push(json!({"path": rel, "sha256": want, "ok": got.as_deref() == Some(want.as_str())}));
        if got.as_deref() != Some(want.as_str()) {
            bad.push(format!("{rel}: pinned {want}, found {}", got.as_deref().unwrap_or("no such file")));
        }
    }
    match bad.is_empty() {
        true => Ok(out),
        false => Err(failed(label, format!("provenance pins do not match {}:\n  {}", root.display(), bad.join("\n  ")))),
    }
}

/// rustc and cargo as the project's own directory resolves them, where a
/// toolchain file can choose another, and the clang libbpf-cargo compiles
/// BPF with.
fn toolchain(dir: &Path, me: &User) -> BTreeMap<String, String> {
    [("rustc", ["rustc", "-V"]), ("cargo", ["cargo", "-V"]), ("clang", ["clang", "--version"])]
        .into_iter()
        .map(|(name, argv)| {
            let version = match rig::captured(Spawn::new(argv).as_user(me).cwd(dir), name) {
                Err(_) => "absent".to_string(),
                Ok(out) => match (out.ended.code, String::from_utf8_lossy(&out.stdout).trim().lines().next()) {
                    (Some(0), Some(line)) => line.to_string(),
                    (code, _) => format!("rc={}", code.unwrap_or(-1)),
                },
            };
            (name.to_string(), version)
        })
        .collect()
}

/// A target directory for one source tree, never shared: Cargo's hash for a
/// root package does not depend on where the tree lives and its freshness
/// is a comparison of times, so two trees in one target can each be handed
/// the other's artifacts, a build script's output among them.
fn target(rig: &Rig, name: &str) -> PathBuf {
    rig.build.join("schedulers").join(format!("target-{name}"))
}

/// The host's files a build script reads without telling cargo, each by
/// its content: Null for one that is not there.
fn file_inputs(s: &Scheduler) -> Map<String, Value> {
    s.inputs.iter().map(|path| (path.clone(), sha256::hex_of_file(Path::new(path)).map_or(Value::Null, Value::String))).collect()
}

/// A kept target is built in again only while what cargo cannot see still
/// holds: libbpf-cargo declares no dependency on clang, and a build script
/// may read files of the host's it never names.
fn target_held(label: &str, target: &Path, facts: &Value) {
    if target.is_dir() && Value::Object(rig::read_json(&target.join(TARGET_FACTS))) != *facts {
        log::warn(format!("{label}: {} was built with another clang or other inputs, starting it fresh", target.display()));
        let _ = fs::remove_dir_all(target);
    }
}

/// What a cargo build's environment holds beyond PRISM's own, and without.
fn cargo_env(target: &Path, ceiling: Option<&Path>) -> BTreeMap<OsString, OsString> {
    let mut env: BTreeMap<OsString, OsString> = std::env::vars_os().filter(|(name, _)| !GIT_REDIRECT.iter().any(|gone| name == gone)).collect();
    env.insert("CARGO_TARGET_DIR".into(), target.into());
    env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    if let Some(ceiling) = ceiling {
        env.insert("GIT_CEILING_DIRECTORIES".into(), ceiling.into());
    }
    env
}

fn in_env(spawn: Spawn, env: &BTreeMap<OsString, OsString>) -> Spawn {
    let spawn = GIT_REDIRECT.into_iter().filter(|name| !env.contains_key(OsStr::new(name))).fold(spawn, Spawn::env_remove);
    env.iter().fold(spawn, |spawn, (name, value)| spawn.env(name, value))
}

/// cargo's build of `s` in `dir`: What it said of each thing it made, and
/// the build's log.
fn cargo(s: &Scheduler, dir: &Path, env: &BTreeMap<OsString, OsString>, locked: bool, rig: &Rig, me: &User) -> Result<(Vec<Value>, PathBuf), Fault> {
    let mut argv = vec!["cargo", "build", "--release", "--message-format=json-render-diagnostics", "--bin", &s.binary];
    if !s.package.is_empty() {
        argv.extend(["-p", &s.package]);
    }
    argv.extend(locked.then_some("--locked"));
    let build_log = rig.logs.join(format!("cargo-{}.log", slug(&s.label)));
    let said = rig.build.join("schedulers").join(format!(".{}.messages", slug(&s.label)));
    rig::folder(&rig.logs, me)?;
    rig::folder(&rig.build.join("schedulers"), me)?;
    log::info(format!("{}: cargo build in {}, log {}", s.label, dir.display(), build_log.display()));
    let unwritten = |e: std::io::Error| failed(&s.label, format!("{}: {}", build_log.display(), reason(&e)));
    let mut file = user::append_file(&build_log, Some(me)).map_err(unwritten)?;
    let start = file.seek(SeekFrom::End(0)).map_err(unwritten)?;
    let line = log::render(&log::clock(), Level::Info, &format!("{} (cwd {})", argv.join(" "), dir.display()));
    file.write_all(line.as_bytes()).map_err(unwritten)?;
    drop(file);
    let _ = fs::remove_file(&said);
    let spawn = in_env(Spawn::new(&argv).as_user(me).cwd(dir), env).stdout(Output::Path(said.clone())).stderr(Output::Path(build_log.clone()));
    let mut child = spawn.start().map_err(|e| crate::boot::unstarted("cargo", &e))?;
    let timed_out = !child.ended_within(rig::BUILD);
    let ended = if timed_out { child.stop() } else { child.wait().map_err(|e| failed(&s.label, e))? };
    guard::halt_if_exiting();
    if timed_out || ended.code != Some(0) {
        let mut errors = String::new();
        if let Ok(mut file) = File::open(&build_log) {
            let mut text = Vec::new();
            let _ = file.seek(SeekFrom::Start(start)).and_then(|_| file.read_to_end(&mut text));
            for line in String::from_utf8_lossy(&text).lines().filter(|line| line.starts_with("error")).take(4) {
                errors.push_str(&format!("\n  {line}"));
            }
        }
        let hint = if locked { "; --locked was in effect and Cargo.lock was not rewritten" } else { "" };
        let _ = fs::remove_file(&said);
        return Err(failed(&s.label, format!("cargo build {ended}{hint}, see {}{errors}", build_log.display())));
    }
    let text = fs::read(&said).map_err(|e| failed(&s.label, format!("{}: {}", said.display(), reason(&e))))?;
    let _ = fs::remove_file(&said);
    let messages = text.split(|b| *b == b'\n').filter(|line| line.starts_with(b"{")).filter_map(|line| serde_json::from_slice(line).ok()).collect();
    Ok((messages, build_log))
}

/// What a build made, read from cargo's own words.
struct Collected {
    binary: PathBuf,
    /// The binary's bytes.
    blob: Vec<u8>,
    /// The objects the binary carries.
    kept: Vec<Object>,
    /// The build's own facts, for the record.
    info: Map<String, Value>,
}

impl Collected {
    /// The bytes of each object the binary carries.
    fn carried(&self) -> Vec<&[u8]> {
        self.kept.iter().map(|(_, bytes, _)| bytes.as_slice()).collect()
    }
}

/// From cargo's own messages: The binary, the objects it carries and the
/// build scripts' facts. Only this build's out directories are read, so a
/// skeleton an earlier configuration left is never taken.
fn collected(s: &Scheduler, messages: &[Value], env: &BTreeMap<OsString, OsString>) -> Result<Collected, Fault> {
    let is = |m: &Value, reason: &str| m.get("reason").and_then(Value::as_str) == Some(reason);
    let made = messages.iter().rfind(|m| is(m, "compiler-artifact") && m["executable"].is_string() && m["target"]["name"] == s.binary.as_str());
    let Some(made) = made else {
        return Err(failed(&s.label, format!("cargo produced no binary named '{}'", s.binary)));
    };
    let (binary, package) = (PathBuf::from(made["executable"].as_str().unwrap_or_default()), made["package_id"].clone());
    let blob = fs::read(&binary).map_err(|e| failed(&s.label, format!("{}: {}", binary.display(), reason(&e))))?;
    let scripts: Vec<&Value> = messages.iter().filter(|m| is(m, "build-script-executed")).collect();

    let (mut found, mut seen, mut names) = (Vec::<Object>::new(), BTreeSet::new(), BTreeSet::new());
    for script in &scripts {
        let out = PathBuf::from(script["out_dir"].as_str().unwrap_or_default());
        if !out.is_dir() {
            continue;
        }
        for (mut name, bytes, src) in candidates(&out) {
            if !seen.insert(sha256::hex(&bytes)) {
                continue;
            }
            let base = name.strip_suffix(".bpf.o").unwrap_or(&name).to_string();
            let mut n = 2;
            while names.contains(&name) {
                name = format!("{base}-{n}.bpf.o");
                n += 1;
            }
            names.insert(name.clone());
            found.push((name, bytes, src));
        }
    }
    if found.is_empty() {
        return Err(failed(&s.label, "no BPF object in any build script output of this build"));
    }
    let count = found.len();
    let kept: Vec<Object> = found.into_iter().filter(|(_, bytes, _)| within(&blob, bytes)).collect();
    if kept.is_empty() {
        return Err(failed(&s.label, format!("{count} BPF object(s) found in build outputs, none embedded verbatim in {}", binary.display())));
    }

    let own = scripts.iter().find(|m| m["package_id"] == package);
    let build_env: Map<String, Value> = own
        .and_then(|m| m["env"].as_array())
        .map(|pairs| pairs.iter().filter_map(|pair| Some((pair.get(0)?.as_str()?.to_string(), pair.get(1)?.clone()))).collect())
        .unwrap_or_default();
    let mut watched = BTreeSet::new();
    for script in &scripts {
        let said = Path::new(script["out_dir"].as_str().unwrap_or_default()).parent().map(|dir| dir.join("output"));
        let text = said.and_then(|path| fs::read(path).ok()).unwrap_or_default();
        for line in String::from_utf8_lossy(&text).lines() {
            if let Some(name) = ["cargo::rerun-if-env-changed=", "cargo:rerun-if-env-changed="].into_iter().find_map(|head| line.strip_prefix(head)) {
                watched.insert(name.trim().to_string());
            }
        }
    }
    // The variables the build scripts said they read, as this build saw
    // them: A kept build is taken again only while they still hold.
    let env_inputs: Map<String, Value> =
        watched.into_iter().map(|name| (name.clone(), env.get(OsStr::new(&name)).map_or(Value::Null, |v| Value::String(v.to_string_lossy().into_owned())))).collect();
    let build_id = build_env.iter().find(|(name, _)| name.contains("BUILD_ID")).map_or(Value::Null, |(_, v)| v.clone());
    let info = object(json!({"package_id": package, "build_env": build_env, "build_id": build_id, "env_inputs": env_inputs, "candidates": count}));
    Ok(Collected { binary, blob, kept, info })
}

fn object_records(kept: &[Object], target: &Path) -> Vec<Value> {
    kept.iter()
        .map(|(name, bytes, src)| {
            let source = src.strip_prefix(target).unwrap_or(src).display().to_string();
            json!({"name": name, "size": bytes.len(), "sha256": sha256::hex(bytes), "source": source})
        })
        .collect()
}

fn built(s: &Scheduler, dir: &Path, identity: Map<String, Value>) -> Built {
    let objects = identity.get("objects").and_then(Value::as_array).map(|all| all.iter().filter_map(|o| Some(dir.join(o.get("name")?.as_str()?))).collect());
    let presets = presets::recorded(&identity);
    Built { label: s.label.clone(), kind: "cargo".into(), binary: Some(dir.join(&s.binary)), objects: objects.unwrap_or_default(), presets, args: s.args.clone(), ops: s.ops.clone(), identity }
}

/// The presets `s` names under `root`, for the objects given, laid in its
/// record: A build with none says nothing of them.
fn preset(s: &Scheduler, root: &Path, objects: &[&[u8]], identity: &mut Map<String, Value>) -> Result<(), Fault> {
    if s.presets.is_empty() {
        return Ok(());
    }
    let read = presets::presets_under(root, &s.presets, objects).map_err(|why| Fault::Setup(format!("{}: {why}", s.label)))?;
    for p in read.iter().filter(|p| !p.left_out.is_empty()) {
        log::info(format!("{}: preset {} leaves out {}: A loader sizes that map, and veristat sizes none", s.label, p.name, p.left_out.join(", ")));
    }
    identity.insert("presets".into(), read.iter().map(Preset::record).collect());
    Ok(())
}

/// Keep a build at `dir`: The binary, each object it carries, the lock the
/// build resolved and its record, put in place whole.
fn stored(s: &Scheduler, dir: &Path, made: &Collected, identity: Map<String, Value>, lock: Option<&Path>, me: &User) -> Result<Built, Fault> {
    let stage = dir.with_file_name(format!(".{}.build", dir.file_name().unwrap_or_default().to_string_lossy()));
    let _ = fs::remove_dir_all(&stage);
    rig::folder(&stage, me)?;
    let unkept = |what: &Path, e: std::io::Error| failed(&s.label, format!("{}: {}", what.display(), reason(&e)));
    let kept_binary = stage.join(&s.binary);
    fs::copy(&made.binary, &kept_binary).map_err(|e| unkept(&kept_binary, e))?;
    for (name, bytes, _) in &made.kept {
        fs::write(stage.join(name), bytes).map_err(|e| unkept(&stage.join(name), e))?;
    }
    if let Some(lock) = lock {
        fs::copy(lock, stage.join("Cargo.lock")).map_err(|e| unkept(lock, e))?;
    }
    rig::write_json(&stage.join("identity.json"), &Value::Object(identity.clone()), me).map_err(|e| unkept(&stage, e))?;
    user::give_tree(&stage, Some(me)).map_err(|e| unkept(&stage, e))?;
    let _ = fs::remove_dir_all(dir);
    fs::rename(&stage, dir).map_err(|e| unkept(dir, e))?;
    let names: Vec<String> = made.kept.iter().map(|(name, bytes, _)| format!("{name} ({} bytes)", bytes.len())).collect();
    log::info(format!("{}: {} at {} [{}]", s.label, identity.get("provenance").and_then(Value::as_str).unwrap_or_default(), dir.display(), names.join(", ")));
    Ok(built(s, dir, identity))
}

/// The build kept at `dir` under `key`, where every file of it still holds
/// its record and nothing its build read has changed.
fn cached(s: &Scheduler, dir: &Path, key: &str, env: &BTreeMap<OsString, OsString>) -> Option<Built> {
    let identity = rig::read_json(&dir.join("identity.json"));
    if identity.get("key").and_then(Value::as_str) != Some(key) {
        return None;
    }
    let mut files = vec![(dir.join(&s.binary), identity.get("binary_sha256").and_then(Value::as_str).unwrap_or_default().to_string())];
    for o in identity.get("objects").and_then(Value::as_array).into_iter().flatten() {
        files.push((dir.join(o["name"].as_str().unwrap_or_default()), o["sha256"].as_str().unwrap_or_default().to_string()));
    }
    if files.iter().any(|(path, want)| !path.is_file() || sha256::hex_of_file(path).ok().as_deref() != Some(want.as_str())) {
        log::warn(format!("{}: the build kept in {} does not match its record, rebuilding", s.label, dir.display()));
        return None;
    }
    let empty = Map::new();
    let read = |field: &str| identity.get(field).and_then(Value::as_object).unwrap_or(&empty).clone();
    let mut changed: Vec<String> =
        read("env_inputs").into_iter().filter(|(name, was)| env.get(OsStr::new(name)).map(|v| v.to_string_lossy().into_owned()).as_deref() != was.as_str()).map(|(name, _)| name).collect();
    let before = read("file_inputs");
    changed.extend(file_inputs(s).into_iter().filter(|(path, now)| before.get(path).unwrap_or(&Value::Null) != now).map(|(path, _)| path));
    if !changed.is_empty() {
        log::warn(format!("{}: build inputs changed ({}), rebuilding", s.label, changed.join(", ")));
        return None;
    }
    log::info(format!("{}: kept at {}", s.label, dir.display()));
    Some(built(s, dir, identity))
}

/// `path` as a tree names it: No leading or trailing slash, and nothing
/// for the tree's own root.
pub(crate) fn norm(path: &str) -> String {
    path.split('/').filter(|part| !part.is_empty() && *part != ".").collect::<Vec<_>>().join("/")
}

fn has(repo: &Path, commit: &str, me: &User) -> bool {
    repo.is_dir() && rig::holds(rig::git(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")], me))
}

/// The directory cargo takes as the workspace's root at the commit: `path`
/// itself or the nearest folder above it whose Cargo.toml has [workspace].
/// A member builds only where the whole workspace is written out.
fn cargo_root(repo: &Path, commit: &str, path: &str, me: &User) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    for n in (0..=parts.len()).rev() {
        let dir = parts[..n].join("/");
        let file = format!("{commit}:{}Cargo.toml", if dir.is_empty() { String::new() } else { format!("{dir}/") });
        let Ok(out) = rig::captured(rig::git(repo, &["show", &file], me), "git show") else { continue };
        if out.ended.code != Some(0) {
            continue;
        }
        if toml::from_str::<toml::Table>(&String::from_utf8_lossy(&out.stdout)).is_ok_and(|table| table.contains_key("workspace")) {
            return dir;
        }
    }
    path.to_string()
}

/// The repository holding `s`'s commit: The ticket's own where it has it,
/// else a bare clone of the ticket's remote under the cache, the commit
/// fetched by its SHA from the remote and each mirror, then on its branch.
/// The user's repository is never written.
fn source_repo(s: &Scheduler, rig: &Rig, me: &User, log_file: &Path) -> Result<PathBuf, Fault> {
    if !s.repo.is_empty() && has(Path::new(&s.repo), &s.commit, me) {
        return Ok(PathBuf::from(&s.repo));
    }
    if s.url.is_empty() {
        return Err(failed(&s.label, format!("commit {} not in {}; name a url to fetch it from", s.commit, s.repo)));
    }
    let name = s.url.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(name);
    let clone = rig.repos().join(format!("{}-{}", slug(name), rig::digest(&[("url", &s.url)])));
    if !clone.is_dir() {
        rig::folder(&rig.repos(), me)?;
        rig::step(rig::git(&rig.repos(), &["init".as_ref(), "-q".as_ref(), "--bare".as_ref(), clone.as_os_str()], me), log_file, rig::SMALL, "git init")?;
    }
    if has(&clone, &s.commit, me) {
        return Ok(clone);
    }
    let short = &s.commit[..s.commit.len().min(12)];
    let mut fetches: Vec<(&str, &str, u32)> = std::iter::once(&s.url).chain(&s.mirrors).map(|url| (url.as_str(), s.commit.as_str(), 1)).collect();
    if !s.branch.is_empty() {
        fetches.extend([200, 2000].map(|depth| (s.url.as_str(), s.branch.as_str(), depth)));
    }
    let mut tried = Vec::new();
    for (url, what, depth) in fetches {
        let shown = if what == s.commit { short } else { what };
        log::info(format!("{}: fetching {shown} at depth {depth} from {url} into {}", s.label, clone.display()));
        let why = rig::stepped(rig::git(&clone, &["fetch", "-q", &format!("--depth={depth}"), url, what], me), log_file, rig::FETCH, "git fetch")?;
        if why.is_none() && has(&clone, &s.commit, me) {
            // A ref keeps a later gc from pruning a commit fetched by its
            // SHA alone.
            rig::step(rig::git(&clone, &["update-ref", &format!("refs/prism/{}", s.commit), &s.commit], me), log_file, rig::SMALL, "git update-ref")?;
            return Ok(clone);
        }
        let last = prism_core::child::tail(log_file, 1);
        tried.push(format!("{url} {shown}@{depth}: {}", if why.is_none() || last.trim().is_empty() { "commit not reachable" } else { last.trim() }));
    }
    Err(failed(&s.label, format!("commit {} not fetchable:\n  {}", s.commit, tried.join("\n  "))))
}

/// One file of a commit's tree.
struct Blob {
    path: PathBuf,
    /// A link, whose content is where it points.
    link: bool,
    runs: bool,
    oid: String,
}

/// Write the workspace root `root` of `s`'s commit out afresh, each blob
/// read from the repository by its own name: The folder, the tree's name
/// and how many files it holds. Every file and folder carries the commit's
/// time, so the same commit written out again is the same to cargo.
fn exported(s: &Scheduler, repo: &Path, root: &str, rig: &Rig, me: &User, log_file: &Path) -> Result<(PathBuf, String, usize), Fault> {
    let treeish = format!("{}:{root}", s.commit);
    let unread = |what: &str| failed(&s.label, format!("git {what} of {treeish} in {} did not hold", repo.display()));
    let tree_name = rig::said(rig::git(repo, &["rev-parse", &treeish], me)).ok_or_else(|| unread("rev-parse"))?;
    let work = rig.build.join("schedulers");
    let dest = work.join(format!("src-{}-{}", slug(&s.label), &s.commit[..s.commit.len().min(12)]));
    let _ = fs::remove_dir_all(&dest);
    rig::folder(&dest, me)?;

    let listed = rig::captured(rig::git(repo, &["ls-tree", "-r", "-z", &tree_name], me), "git ls-tree")?;
    if listed.ended.code != Some(0) {
        return Err(unread("ls-tree"));
    }
    let mut blobs = Vec::new();
    for entry in listed.stdout.split(|b| *b == 0).filter(|entry| !entry.is_empty()) {
        let Some(tab) = entry.iter().position(|b| *b == b'\t') else { return Err(unread("ls-tree")) };
        let meta = String::from_utf8_lossy(&entry[..tab]).into_owned();
        let path = PathBuf::from(OsString::from_vec(entry[tab + 1..].to_vec()));
        let mut fields = meta.split(' ');
        let (Some(mode), Some(kind), Some(oid)) = (fields.next(), fields.next(), fields.next()) else { return Err(unread("ls-tree")) };
        if path.components().any(|part| !matches!(part, Component::Normal(_))) {
            return Err(failed(&s.label, format!("{treeish} names {}, which is no path under it", path.display())));
        }
        match kind {
            "blob" => blobs.push(Blob { path, link: mode == "120000", runs: mode == "100755", oid: oid.to_string() }),
            // Another repository's commit: An empty folder, as an archive
            // of the tree leaves one.
            _ => rig::folder(&dest.join(&path), me)?,
        }
    }

    let (asked, answered) = (work.join(format!(".{}.oids", slug(&s.label))), work.join(format!(".{}.blobs", slug(&s.label))));
    let unwritten = |path: &Path, e: std::io::Error| failed(&s.label, format!("{}: {}", path.display(), reason(&e)));
    fs::write(&asked, blobs.iter().map(|blob| format!("{}\n", blob.oid)).collect::<String>()).map_err(|e| unwritten(&asked, e))?;
    let _ = fs::remove_file(&answered);
    let reads = File::open(&asked).map_err(|e| unwritten(&asked, e))?;
    let batch = rig::git(repo, &["cat-file", "--batch"], me).stdin(reads).stdout(Output::Path(answered.clone())).stderr(Output::Path(log_file.to_path_buf()));
    let mut child = batch.start().map_err(|e| crate::boot::unstarted("git cat-file", &e))?;
    let ended = if child.ended_within(rig::FETCH) { child.wait().map_err(|e| failed(&s.label, e))? } else { child.stop() };
    guard::halt_if_exiting();
    if ended.code != Some(0) {
        return Err(failed(&s.label, format!("git cat-file of {treeish} {ended}, see {}", log_file.display())));
    }
    let mut stream = BufReader::new(File::open(&answered).map_err(|e| unwritten(&answered, e))?);
    for blob in &blobs {
        let mut head = String::new();
        stream.read_line(&mut head).map_err(|e| unwritten(&answered, e))?;
        let size = match head.trim_end().split(' ').collect::<Vec<_>>()[..] {
            [oid, "blob", size] if oid == blob.oid => size.parse::<u64>().ok(),
            _ => None,
        };
        let Some(size) = size else {
            return Err(failed(&s.label, format!("{}: the repository answered '{}' for {}", blob.path.display(), head.trim_end(), blob.oid)));
        };
        let mut body = Vec::new();
        let read = (&mut stream).take(size + 1).read_to_end(&mut body).map_err(|e| unwritten(&answered, e))?;
        if read as u64 != size + 1 || body.pop() != Some(b'\n') {
            return Err(failed(&s.label, format!("{}: the repository's answer ends short", blob.path.display())));
        }
        let at = dest.join(&blob.path);
        if let Some(above) = at.parent() {
            fs::create_dir_all(above).map_err(|e| unwritten(above, e))?;
        }
        if blob.link {
            symlink(OsStr::from_bytes(&body), &at).map_err(|e| unwritten(&at, e))?;
        } else {
            fs::write(&at, &body).map_err(|e| unwritten(&at, e))?;
            fs::set_permissions(&at, fs::Permissions::from_mode(if blob.runs { 0o755 } else { 0o644 })).map_err(|e| unwritten(&at, e))?;
        }
    }
    let _ = (fs::remove_file(&asked), fs::remove_file(&answered));

    let when = rig::said(rig::git(repo, &["show", "-s", "--format=%ct", &s.commit], me)).and_then(|secs| secs.parse::<u64>().ok()).ok_or_else(|| unread("show"))?;
    let when = UNIX_EPOCH + Duration::from_secs(when);
    for path in tree(&dest).into_iter().chain([dest.clone()]) {
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_symlink()) {
            File::open(&path).and_then(|file| file.set_modified(when)).map_err(|e| unwritten(&path, e))?;
        }
    }
    user::give_tree(&dest, Some(me)).map_err(|e| unwritten(&dest, e))?;
    Ok((dest, tree_name, blobs.len()))
}

/// The key a commit's build is kept under.
fn commit_key(s: &Scheduler, path: &str, tools: &BTreeMap<String, String>) -> String {
    let pins = serde_json::to_string(&s.sha256).unwrap_or_default();
    let env: BTreeMap<String, String> = std::env::vars_os()
        .map(|(name, value)| (name.to_string_lossy().into_owned(), value.to_string_lossy().into_owned()))
        .filter(|(name, _)| KEY_ENV.iter().any(|head| name.starts_with(head)))
        .collect();
    let env = serde_json::to_string(&env).unwrap_or_default();
    let mut parts =
        vec![("commit", s.commit.as_str()), ("path", path), ("package", s.package.as_str()), ("binary", s.binary.as_str()), ("pins", pins.as_str()), ("recipe", RECIPE), ("env", env.as_str())];
    let named = s.presets.join(",");
    if !named.is_empty() {
        parts.push(("presets", &named));
    }
    parts.extend(tools.iter().map(|(name, version)| (name.as_str(), version.as_str())));
    rig::digest(&parts)
}

fn commit(s: &Scheduler, rig: &Rig, me: &User, keep_build: bool) -> Result<Built, Fault> {
    let log_file = rig.logs.join(format!("cargo-{}.log", slug(&s.label)));
    rig::folder(&rig.logs, me)?;
    rig::folder(&rig.build.join("schedulers"), me)?;
    let path = norm(&s.path);
    let repo = source_repo(s, rig, me, &log_file)?;
    let root = cargo_root(&repo, &s.commit, &path, me);
    let (dest, tree_name, files) = exported(s, &repo, &root, rig, me, &log_file)?;
    let below = path[root.len()..].trim_start_matches('/');
    let project = if below.is_empty() { dest.clone() } else { dest.join(below) };
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let target = target(rig, name.strip_prefix("src-").unwrap_or(&name));
    let made = (|| {
        let pins = pins_checked(&s.label, &project, &s.sha256)?;
        let tools = toolchain(&project, me);
        // No .git in what was written out and none reachable above it: A
        // build script that asks git for a build's name gets the answer a
        // tree with no repository earns.
        let env = cargo_env(&target, dest.parent());
        let key = commit_key(s, &path, &tools);
        let dir = rig.schedulers().join(format!("{}-{key}", slug(&s.label)));
        if let Some(hit) = cached(s, &dir, &key, &env) {
            return Ok(hit);
        }
        let facts = json!({"toolchain": tools, "inputs": file_inputs(s)});
        target_held(&s.label, &target, &facts);
        let lock = dest.join("Cargo.lock");
        let in_tree = lock.is_file();
        if !in_tree {
            log::warn(format!("{}: {} carries no Cargo.lock; dependencies resolve at build time and the lock cargo writes is recorded", s.label, &s.commit[..s.commit.len().min(12)]));
        }
        let (messages, build_log) = cargo(s, &project, &env, in_tree, rig, me)?;
        let made = collected(s, &messages, &env)?;
        let inputs = file_inputs(s);
        rig::write_json(&target.join(TARGET_FACTS), &json!({"toolchain": tools, "inputs": inputs}), me).map_err(|e| failed(&s.label, reason(&e)))?;
        let origin = if !s.repo.is_empty() && repo == Path::new(&s.repo) { repo.display().to_string() } else { s.url.clone() };
        let pinned = if pins.is_empty() { String::new() } else { format!(", {} pin(s) ok", pins.len()) };
        let mut identity = made_record(s, &made, &target, &pins, &tools, &inputs, &build_log);
        identity.extend(object(json!({
            "source": "commit",
            "key": key,
            "provenance": format!("{origin} at {}, {}{pinned}", &s.commit[..s.commit.len().min(12)], if path.is_empty() { "." } else { &path }),
            "repo": repo.display().to_string(),
            "url": s.url,
            "commit": s.commit,
            "path": path,
            "workspace_root": root,
            "tree": tree_name,
            "tree_files": files,
            "cargo_lock": {"in_tree": in_tree, "locked": in_tree, "sha256": sha256::hex_of_file(&lock).ok()},
        })));
        preset(s, &project, &made.carried(), &mut identity)?;
        // The lock this build resolved is kept beside it: With none in the
        // tree it is the one record of which dependencies went in.
        stored(s, &dir, &made, identity, lock.is_file().then_some(lock.as_path()), me)
    })();
    if !keep_build {
        // The result is kept by its key: The build folder holds one
        // commit's build at a time.
        let _ = (fs::remove_dir_all(&dest), fs::remove_dir_all(&target));
    }
    made
}

/// What the record of a cargo build says of what it made, wherever its
/// source was.
fn made_record(s: &Scheduler, made: &Collected, target: &Path, pins: &[Value], tools: &BTreeMap<String, String>, inputs: &Map<String, Value>, log: &Path) -> Map<String, Value> {
    let mut record = object(json!({
        "label": s.label,
        "kind": "cargo",
        "pins": pins,
        "package": s.package,
        "binary": s.binary,
        "binary_size": made.blob.len(),
        "binary_sha256": sha256::hex(&made.blob),
        "objects": object_records(&made.kept, target),
        "toolchain": tools,
        "file_inputs": inputs,
        "log": log.display().to_string(),
        "built": log::stamp_utc(SystemTime::now()),
    }));
    record.extend(made.info.clone());
    record
}

/// What a build must leave as it found it: git's own word on the tree under
/// `root`, or each file's size and time where no repository holds it.
fn tree_state(root: &Path, in_git: bool, me: &User) -> Value {
    if !in_git {
        let files: Vec<Value> = tree(root)
            .iter()
            .filter_map(|path| {
                let meta = fs::symlink_metadata(path).ok()?;
                Some(json!([path.strip_prefix(root).unwrap_or(path).display().to_string(), meta.size(), meta.mtime() * 1_000_000_000 + meta.mtime_nsec()]))
            })
            .collect();
        return json!({"files": files});
    }
    let printed = |words: &[&str]| rig::captured(rig::git(root, words, me), "git").map(|out| out.stdout).unwrap_or_default();
    let status = printed(&["status", "--porcelain", "--", "."]);
    let diff = printed(&["diff", "HEAD", "--no-ext-diff", "--no-textconv", "--no-color", "--", "."]);
    json!({"status": String::from_utf8_lossy(&status).lines().collect::<Vec<_>>(), "diff_sha256": sha256::hex(&diff)})
}

fn worktree(s: &Scheduler, rig: &Rig, me: &User) -> Result<Built, Fault> {
    let project = Path::new(&s.worktree).join(norm(&s.path));
    let project = fs::canonicalize(&project).unwrap_or(project);
    if !project.join("Cargo.toml").is_file() {
        return Err(failed(&s.label, format!("no Cargo.toml in {}", project.display())));
    }
    let located = rig::captured(Spawn::new(["cargo", "locate-project", "--workspace", "--message-format", "plain"]).as_user(me).cwd(&project), "cargo")?;
    if located.ended.code != Some(0) {
        return Err(failed(&s.label, format!("cargo locate-project in {}: {}", project.display(), String::from_utf8_lossy(&located.stderr).trim())));
    }
    let root = PathBuf::from(String::from_utf8_lossy(&located.stdout).trim());
    let root = root.parent().map(Path::to_path_buf).unwrap_or(root);
    let lock = root.join("Cargo.lock");
    if !lock.is_file() {
        return Err(failed(&s.label, format!("{} has no Cargo.lock and cargo would write one into the tree; add a lock there or build the scheduler from a commit", root.display())));
    }
    let pins = pins_checked(&s.label, &project, &s.sha256)?;
    let top = rig::said(rig::git(&project, &["rev-parse", "--show-toplevel"], me));
    let tools = toolchain(&project, me);
    // Keyed by the tree's own path and kept, so its next build is
    // incremental.
    let dir_name = project.file_name().unwrap_or_default().to_string_lossy();
    let target = target(rig, &format!("{}-{}", slug(&dir_name), rig::digest(&[("dir", &project.display().to_string())])));
    let env = cargo_env(&target, None);
    let lock_sha = rig::hashed(&lock)?;
    target_held(&s.label, &target, &json!({"toolchain": tools, "inputs": file_inputs(s)}));

    let before = tree_state(&root, top.is_some(), me);
    let (messages, build_log) = cargo(s, &project, &env, true, rig, me)?;
    let after = tree_state(&root, top.is_some(), me);
    if after != before || rig::hashed(&lock)? != lock_sha {
        let lines = |state: &Value| -> BTreeSet<String> { state["status"].as_array().into_iter().flatten().filter_map(|line| line.as_str().map(String::from)).collect() };
        let (was, is) = (lines(&before), lines(&after));
        let gone: String = was.difference(&is).map(|line| format!("\n  - {line}")).collect();
        let new: String = is.difference(&was).map(|line| format!("\n  + {line}")).collect();
        return Err(failed(&s.label, format!("the build changed {}{gone}{new}", root.display())));
    }

    let made = collected(s, &messages, &env)?;
    let inputs = file_inputs(s);
    rig::write_json(&target.join(TARGET_FACTS), &json!({"toolchain": tools, "inputs": inputs}), me).map_err(|e| failed(&s.label, reason(&e)))?;
    let binary_sha = sha256::hex(&made.blob);
    let mut identity = made_record(s, &made, &target, &pins, &tools, &inputs, &build_log);
    identity.extend(object(json!({
        "source": "worktree",
        "key": binary_sha[..16],
        "dir": project.display().to_string(),
        "workspace_root": root.display().to_string(),
        "cargo_lock": {"in_tree": true, "locked": true, "sha256": lock_sha},
        "tree_unchanged": true,
    })));
    preset(s, &project, &made.carried(), &mut identity)?;
    match &top {
        None => identity.extend(object(json!({"repo": null, "head": null, "dirty": null, "diff_sha256": null, "provenance": format!("worktree {} (not in git)", project.display())}))),
        Some(top) => {
            let head = rig::said(rig::git(&project, &["rev-parse", "HEAD"], me)).unwrap_or_default();
            let dirty = before["status"].as_array().is_some_and(|lines| !lines.is_empty());
            let diff = before["diff_sha256"].as_str().unwrap_or_default();
            let state = if dirty { format!(", dirty, diff {}", &diff[..diff.len().min(12)]) } else { ", clean".to_string() };
            identity.extend(object(json!({
                "repo": top,
                "head": head,
                "dirty": dirty,
                "status": before["status"],
                "diff_sha256": diff,
                "provenance": format!("worktree {} on {}{state}", project.display(), &head[..head.len().min(12)]),
            })));
        }
    }
    stored(s, &rig.schedulers().join(format!("{}-{}", slug(&s.label), &binary_sha[..16])), &made, identity, None, me)
}

fn binary(s: &Scheduler) -> Result<Built, Fault> {
    let path = PathBuf::from(&s.binary);
    if !path.is_file() {
        return Err(Fault::Setup(format!("{}: binary {} not found", s.label, path.display())));
    }
    let pins = pins_checked(&s.label, path.parent().unwrap_or(Path::new("/")), &s.sha256)?;
    let mut objects = Vec::new();
    for object in s.objects.iter().map(PathBuf::from) {
        if !object.is_file() {
            return Err(Fault::Setup(format!("{}: object {} not found", s.label, object.display())));
        }
        let mut head = [0u8; 20];
        if !File::open(&object).and_then(|mut file| file.read_exact(&mut head)).is_ok_and(|()| is_bpf(&head)) {
            return Err(failed(&s.label, format!("{} is not a BPF ELF object", object.display())));
        }
        objects.push(json!({
            "name": object.file_name().unwrap_or_default().to_string_lossy(),
            "path": object.display().to_string(),
            "size": fs::metadata(&object).map_or(0, |meta| meta.len()),
            "sha256": rig::hashed(&object)?,
        }));
    }
    let binary_sha = rig::hashed(&path)?;
    let mut identity = object(json!({
        "label": s.label,
        "kind": "binary",
        "source": "binary",
        "provenance": format!("binary {} {}", path.display(), &binary_sha[..12]),
        "binary": path.display().to_string(),
        "binary_size": fs::metadata(&path).map_or(0, |meta| meta.len()),
        "binary_sha256": binary_sha,
        "objects": objects,
        "pins": pins,
    }));
    let bytes: Vec<Vec<u8>> = if s.presets.is_empty() { Vec::new() } else { s.objects.iter().map(|object| fs::read(object).unwrap_or_default()).collect() };
    preset(s, Path::new("/"), &bytes.iter().map(Vec::as_slice).collect::<Vec<_>>(), &mut identity)?;
    let presets = presets::recorded(&identity);
    Ok(Built { label: s.label.clone(), kind: "binary".into(), binary: Some(path), objects: s.objects.iter().map(PathBuf::from).collect(), presets, args: s.args.clone(), ops: s.ops.clone(), identity })
}

/// `s`, built where it is not kept. A commit's export and its target go
/// once the build is kept unless `keep_build`.
pub fn ensure(s: &Scheduler, rig: &Rig, me: &User, keep_build: bool) -> Result<Built, Fault> {
    match s.kind.as_str() {
        "none" => Ok(Built {
            label: s.label.clone(),
            kind: "none".into(),
            binary: None,
            objects: Vec::new(),
            presets: Vec::new(),
            args: s.args.clone(),
            ops: s.ops.clone(),
            identity: object(json!({"label": s.label, "kind": "none", "source": "none", "provenance": "none: the kernel's own scheduler"})),
        }),
        "binary" => binary(s),
        "cargo" if !s.worktree.is_empty() => worktree(s, rig, me),
        "cargo" => commit(s, rig, me, keep_build),
        other => Err(Fault::Setup(format!("{}: unknown scheduler kind '{other}'", s.label))),
    }
}
