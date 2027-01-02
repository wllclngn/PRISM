//! A ticket's kernels, each kept by what went into it. A git kernel is
//! fetched at its commit into the one repository the rig keeps, checked out
//! as a worktree and built out of tree on the host: x86_64_defconfig and
//! kvm_guest.config, with the rig's fragment and the ticket's own lines
//! merged over them. It sits under a key of the commit, the compiler, the
//! fragment, those lines and the build's environment, so a kernel built
//! once serves every ticket that names the same. An image kernel is a file
//! someone already has, booted as it is.
//!
//! A remote may refuse a fetch by SHA of a commit that is no branch's tip,
//! so a commit is asked for by its SHA from the kernel's own remote, then
//! from each mirror, then on its branch at a growing depth.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use prism_core::child::{self, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::log;
use prism_core::user::User;
use serde_json::{Map, Value, json};

use crate::boot::{self, Fault, GIB};
use crate::rig::{self, Rig};
use crate::{Kernel, reason, slug};

/// The rig's fragment, laid over x86_64_defconfig and kvm_guest.config for
/// every kernel built from source.
pub const FRAGMENT: &str = include_str!("../guest/kernel.config");
/// What a guest cannot boot or load a sched_ext scheduler without, so a
/// build that resolves one of them away stops.
pub const REQUIRED: [&str; 11] = [
    "CONFIG_SCHED_CLASS_EXT",
    "CONFIG_DEBUG_INFO_BTF",
    "CONFIG_BPF_SYSCALL",
    "CONFIG_BPF_JIT",
    "CONFIG_BLK_DEV_INITRD",
    "CONFIG_DEVTMPFS",
    "CONFIG_SERIAL_8250",
    "CONFIG_SERIAL_8250_CONSOLE",
    "CONFIG_VIRTIO_PCI",
    "CONFIG_VIRTIO_BLK",
    "CONFIG_EXT4_FS",
];
/// What names this build's steps in a kernel's key: A change to them is
/// another kernel.
const RECIPE: &str = "host-1";
/// The GiB one kernel's build has taken where it works, its objects and its
/// worktree together, and the GiB of memory left to its programs beside.
pub(crate) const ROOM: u64 = 15;
const PROGRAMS: u64 = 8;
/// The GiB the cache is left where a kernel is built on its disk.
pub(crate) const CACHE_ROOM: u64 = 5;

/// A kernel a cell can boot.
#[derive(Clone, Debug, PartialEq)]
pub struct Built {
    pub label: String,
    pub image: PathBuf,
    /// The release it names itself by.
    pub release: String,
    /// Its resolved config, where known.
    pub config: Option<PathBuf>,
    /// An image's modules directory.
    pub modules: Option<PathBuf>,
    /// What it was made from, as its record holds it.
    pub identity: Map<String, Value>,
}

/// The release a bzImage carries in its setup header: The 16-bit pointer at
/// 0x20E is an offset from 0x200. Empty where the file is no bzImage.
pub fn bzimage_release(path: &Path) -> String {
    let mut head = Vec::new();
    if fs::File::open(path).and_then(|file| file.take(0x8000).read_to_end(&mut head)).is_err() {
        return String::new();
    }
    if head.get(0x202..0x206) != Some(b"HdrS") {
        return String::new();
    }
    let at = usize::from(u16::from_le_bytes([head[0x20E], head[0x20F]])) + 0x200;
    let Some(raw) = head.get(at..) else { return String::new() };
    let raw = &raw[..raw.len().min(256)];
    let text = String::from_utf8_lossy(raw.split(|b| *b == 0).next().unwrap_or_default());
    text.split(' ').next().unwrap_or_default().to_string()
}

fn sha12(k: &Kernel) -> &str {
    &k.sha[..k.sha.len().min(12)]
}

/// Every option a config's text sets: CONFIG_X to its value, and one that
/// is not set to n.
pub fn options(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines().map(str::trim) {
        if let Some((name, value)) = line.split_once('=').filter(|_| line.starts_with("CONFIG_")) {
            out.insert(name.to_string(), value.to_string());
        } else if let Some(name) = line.strip_prefix("# ").and_then(|rest| rest.strip_suffix(" is not set")).filter(|name| name.starts_with("CONFIG_")) {
            out.insert(name.to_string(), "n".into());
        }
    }
    out
}

/// What the resolved config holds against what was asked of it: Each
/// difference as a line, and the required options that are not y. An
/// option the fragment names that this kernel's Kconfig no longer has
/// resolves absent, which stops the build only for a required one.
pub fn config_check(wanted: &str, resolved: &str) -> (Vec<String>, Vec<String>) {
    let (want, got) = (options(wanted), options(resolved));
    let held = |name: &str| got.get(name).map_or("absent", String::as_str);
    let (mut lines, mut fatal) = (Vec::new(), Vec::new());
    for (name, value) in &want {
        if held(name) == value {
            continue;
        }
        lines.push(format!("{name}: wanted {value}, resolved {}", held(name)));
        if REQUIRED.contains(&name.as_str()) {
            fatal.push(name.clone());
        }
    }
    for name in REQUIRED {
        if held(name) != "y" && !fatal.iter().any(|f| f == name) {
            fatal.push(name.to_string());
            lines.push(format!("{name}: required =y, resolved {}", held(name)));
        }
    }
    (lines, fatal)
}

/// The fragment a build of `k` merges: The rig's, then the ticket's lines.
fn fragment(k: &Kernel) -> String {
    FRAGMENT.to_string() + &k.config.iter().map(|line| format!("{line}\n")).collect::<String>()
}

/// The key `k` is kept under.
pub fn key(k: &Kernel) -> String {
    let (extra, env) = (k.config.join("\n"), k.env.join("\n"));
    let fragment = crate::sha256::hex(FRAGMENT.as_bytes());
    let mut parts = vec![("sha", k.sha.as_str()), ("cc", k.cc.as_str()), ("extra", extra.as_str()), ("fragment", fragment.as_str()), ("recipe", RECIPE)];
    // Keyed only where set, so a kernel built with no environment of its
    // own keeps its key when another gains one.
    if !k.env.is_empty() {
        parts.push(("env", env.as_str()));
    }
    rig::digest(&parts)
}

/// What a kernel's build may fill of a folder with `free` bytes: Where the
/// folder is memory, no more than the box has to spare with the build's own
/// programs beside it.
pub fn fills(free: u64, memory: Option<u64>) -> u64 {
    memory.map_or(free, |spare| free.min(spare.saturating_sub(PROGRAMS * GIB)))
}

/// The bytes a kernel's build may fill under `path`. A /tmp that is memory
/// has a quota for each user too, under its size.
pub(crate) fn room(path: &Path, me: &User) -> Option<u64> {
    let free = boot::free_under(path, me)?;
    let Some(spare) = boot::memory_behind(path, me) else { return Some(free) };
    let left = path.ancestors().find(|folder| folder.exists()).and_then(|at| me.quota_left(at));
    Some(fills(left.map_or(free, |left| free.min(left)), Some(spare)))
}

/// Where a kernel is built: In the build folder, and aside where that has no
/// room for one and the cache's disk has.
pub(crate) fn works_in(rig: &Rig, me: &User) -> PathBuf {
    let short = |path: &Path, least: u64| room(path, me).is_some_and(|room| room < least * GIB);
    let aside = rig.aside();
    if short(&rig.build, ROOM) && !short(&aside, ROOM + CACHE_ROOM) { aside } else { rig.build.clone() }
}

/// A build beside the cache, held to go with all it holds however the run
/// ends: No boot clears a disk, as one clears /tmp.
fn going(k: &Kernel, aside: &Path) -> Result<Cleanup, Fault> {
    let gone = aside.to_path_buf();
    let undo = move || {
        if let Err(e) = fs::remove_dir_all(&gone)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log::warn(format!("{} was not removed: {}", gone.display(), reason(&e)));
        }
    };
    let replay = [Replay::Remove { path: aside.to_path_buf() }];
    guard::register_with(Stage::Final, "a kernel's build", &replay, undo).map_err(|e| boot::unstarted(&k.label, &e))
}

/// Where `k`, built, is kept.
pub fn kept_at(k: &Kernel, rig: &Rig) -> PathBuf {
    rig.kernels().join(format!("{}-{}-{}", slug(&k.label), sha12(k), key(k)))
}

fn image(k: &Kernel) -> Result<Built, Fault> {
    let image = PathBuf::from(&k.image);
    let modules = (!k.modules.is_empty()).then(|| PathBuf::from(&k.modules));
    let release = bzimage_release(&image);
    let identity = json!({
        "label": k.label,
        "kind": "image",
        "image": k.image,
        "image_sha256": rig::hashed(&image)?,
        "release": release,
        "modules": modules.as_ref().map(|dir| dir.display().to_string()),
    });
    let config = modules.as_ref().map(|dir| dir.join("build/.config")).filter(|config| config.is_file());
    let Value::Object(identity) = identity else { unreachable!("an object") };
    Ok(Built { label: k.label.clone(), image, release, config, modules, identity })
}

/// `k` as it is kept, where it is: An image is read as it stands.
pub fn cached(k: &Kernel, rig: &Rig) -> Result<Option<Built>, Fault> {
    if k.kind == "image" {
        return image(k).map(Some);
    }
    let dir = kept_at(k, rig);
    let identity = rig::read_json(&dir.join("identity.json"));
    let held = dir.join("bzImage").is_file() && identity.get("key").and_then(Value::as_str) == Some(key(k).as_str());
    Ok(held.then(|| Built {
        label: k.label.clone(),
        image: dir.join("bzImage"),
        release: identity.get("release").and_then(Value::as_str).unwrap_or_default().to_string(),
        config: Some(dir.join("config")),
        modules: None,
        identity,
    }))
}

fn have(k: &Kernel, rig: &Rig, me: &User) -> bool {
    rig::holds(rig::git(&rig.linux(), &["cat-file", "-e", &format!("{}^{{commit}}", k.sha)], me))
}

/// The commit of `k` in the rig's repository, fetched where it is not: By
/// its SHA from the kernel's own remote and each mirror, then on its branch
/// at a growing depth.
fn fetched(k: &Kernel, rig: &Rig, me: &User, log_file: &Path) -> Result<(), Fault> {
    let repo = rig.linux();
    if !repo.is_dir() {
        rig::folder(&rig.build, me)?;
        rig::step(rig::git(&rig.build, &["init".as_ref(), "-q".as_ref(), repo.as_os_str()], me), log_file, rig::SMALL, "git init")?;
    }
    if have(k, rig, me) {
        return Ok(());
    }
    let mut tried = Vec::new();
    for url in std::iter::once(&k.url).chain(&k.mirrors) {
        log::info(format!("{}: fetching {} from {url}", k.label, sha12(k)));
        let why = rig::stepped(rig::git(&repo, &["fetch", "-q", "--depth=1", url, &k.sha], me), log_file, rig::FETCH, "git fetch")?;
        if why.is_none() && have(k, rig, me) {
            return Ok(());
        }
        let last = child::tail(log_file, 1);
        tried.push(format!("{url}: {}", if last.trim().is_empty() { why.unwrap_or_else(|| "the commit did not come".into()) } else { last.trim().to_string() }));
    }
    if !k.branch.is_empty() {
        for depth in [200, 2000] {
            log::info(format!("{}: fetching {} at depth {depth} from {}", k.label, k.branch, k.url));
            let words = ["fetch".to_string(), "-q".into(), format!("--depth={depth}"), k.url.clone(), k.branch.clone()];
            let why = rig::stepped(rig::git(&repo, &words, me), log_file, rig::FETCH, "git fetch")?;
            if why.is_none() && have(k, rig, me) {
                return Ok(());
            }
            tried.push(format!("{} {}@{depth}: not reachable", k.url, k.branch));
        }
    }
    Err(Fault::Failed(format!("{}: commit {} not fetchable:\n  {}", k.label, k.sha, tried.join("\n  "))))
}

/// The worktree of `k`'s commit under `work`, made afresh unless one stands
/// at it.
fn worktree(k: &Kernel, rig: &Rig, work: &Path, me: &User, log_file: &Path) -> Result<PathBuf, Fault> {
    let (repo, tree) = (rig.linux(), work.join(format!("src-{}", sha12(k))));
    if tree.is_dir() {
        if rig::said(rig::git(&tree, &["rev-parse", "HEAD"], me)).as_deref() == Some(k.sha.as_str()) {
            return Ok(tree);
        }
        let _ = rig::stepped(rig::git(&repo, &["worktree".as_ref(), "remove".as_ref(), "--force".as_ref(), tree.as_os_str()], me), log_file, rig::SMALL, "git worktree");
        let _ = fs::remove_dir_all(&tree);
    }
    rig::step(rig::git(&repo, &["worktree", "prune"], me), log_file, rig::SMALL, "git worktree prune")?;
    let add = ["worktree".as_ref(), "add".as_ref(), "--detach".as_ref(), "--force".as_ref(), tree.as_os_str(), k.sha.as_ref()];
    rig::step(rig::git(&repo, &add, me), log_file, rig::FETCH, "git worktree add")?;
    Ok(tree)
}

fn copied(from: &Path, to: &Path) -> Result<(), Fault> {
    fs::copy(from, to).map(drop).map_err(|e| Fault::Failed(format!("{} to {}: {}", from.display(), to.display(), reason(&e))))
}

/// Configure and build the kernel at `src` in `obj`, and leave its bzImage,
/// config, release and config check in `stage`.
fn made(k: &Kernel, src: &Path, obj: &Path, stage: &Path, me: &User, log_file: &Path) -> Result<(), Fault> {
    let jobs = std::thread::available_parallelism().map_or(1, usize::from);
    let make = |target: &str| {
        let mut words = vec!["make".into(), "-C".into(), src.as_os_str().to_owned(), format!("O={}", obj.display()).into(), format!("-j{jobs}").into()];
        words.extend((k.cc == "clang").then(|| "LLVM=1".into()));
        words.push(target.into());
        let spawn = k.env.iter().filter_map(|pair| pair.split_once('=')).fold(Spawn::new(&words).as_user(me), |spawn, (name, value)| spawn.env(name, value));
        rig::step(spawn, log_file, rig::BUILD, &format!("{}: make {target}", k.label))
    };
    make("x86_64_defconfig")?;
    make("kvm_guest.config")?;
    let (config, frag) = (obj.join(".config"), stage.join("kernel.config"));
    let merge = [src.join("scripts/kconfig/merge_config.sh").into_os_string(), "-m".into(), "-O".into(), obj.into(), config.clone().into(), frag.clone().into()];
    rig::step(Spawn::new(&merge).as_user(me).cwd(obj), log_file, rig::SMALL, &format!("{}: merge_config.sh", k.label))?;
    let named = [
        src.join("scripts/config").into_os_string(),
        "--file".into(),
        config.clone().into(),
        "--set-str".into(),
        "LOCALVERSION".into(),
        format!("-vmm-{}", sha12(k)).into(),
        "--disable".into(),
        "LOCALVERSION_AUTO".into(),
    ];
    rig::step(Spawn::new(&named).as_user(me), log_file, rig::SMALL, &format!("{}: scripts/config", k.label))?;
    make("olddefconfig")?;

    let read = |path: &Path| fs::read_to_string(path).map_err(|e| Fault::Failed(format!("{}: {}", path.display(), reason(&e))));
    let (lines, fatal) = config_check(&read(&frag)?, &read(&config)?);
    let check = lines.iter().map(|line| format!("{line}\n")).collect::<String>();
    rig::write_whole(&stage.join("config-check.txt"), check.as_bytes(), me).map_err(|e| Fault::Failed(format!("config-check.txt: {}", reason(&e))))?;
    for line in &lines {
        log::info(format!("{}: config: {line}", k.label));
    }
    if !fatal.is_empty() {
        return Err(Fault::Failed(format!("{}: required options unresolved: {}", k.label, fatal.join(", "))));
    }

    make("bzImage")?;
    copied(&obj.join("arch/x86/boot/bzImage"), &stage.join("bzImage"))?;
    copied(&config, &stage.join("config"))?;
    copied(&obj.join("include/config/kernel.release"), &stage.join("release"))
}

/// `k`, built where it is not kept: Fetched, built on the host and kept
/// under its key. The build's objects and its worktree go once it is kept
/// unless `keep_build`, so one kernel's stand at a time.
pub fn ensure(k: &Kernel, rig: &Rig, me: &User, keep_build: bool) -> Result<Built, Fault> {
    if let Some(hit) = cached(k, rig)? {
        return Ok(hit);
    }
    let log_file = rig.logs.join(format!("kbuild-{}-{}.log", slug(&k.label), sha12(k)));
    rig::folder(&rig.logs, me)?;
    fetched(k, rig, me, &log_file)?;
    let work = works_in(rig, me);
    let aside = work != rig.build;
    if aside {
        log::info(format!("{}: {} has no room for a kernel's build, which works under {}", k.label, rig.build.display(), work.display()));
    }
    let going = if aside && !keep_build { Some(going(k, &work)?) } else { None };
    let src = worktree(k, rig, &work, me, &log_file)?;
    let obj = work.join(format!("obj-{}", sha12(k)));
    rig::folder(&obj, me)?;
    let dir = kept_at(k, rig);
    let stage = dir.with_file_name(format!(".{}.build", dir.file_name().unwrap_or_default().to_string_lossy()));
    let _ = fs::remove_dir_all(&stage);
    rig::folder(&stage, me)?;
    let unwritten = |what: &str, e: std::io::Error| Fault::Failed(format!("{}: {what}: {}", k.label, reason(&e)));
    rig::write_whole(&stage.join("kernel.config"), fragment(k).as_bytes(), me).map_err(|e| unwritten("kernel.config", e))?;
    let with = std::iter::once(k.cc.as_str()).chain(k.env.iter().map(String::as_str)).collect::<Vec<_>>().join(" ");
    log::info(format!("{}: building {} ({with}), log {}", k.label, sha12(k), log_file.display()));
    made(k, &src, &obj, &stage, me, &log_file)?;

    let release = fs::read_to_string(stage.join("release")).map_err(|e| unwritten("release", e))?.trim().to_string();
    let compiler = rig::said(Spawn::new([k.cc.as_str(), "--version"]).as_user(me)).and_then(|text| text.lines().next().map(String::from)).unwrap_or_default();
    let identity = json!({
        "label": k.label,
        "kind": "git",
        "url": k.url,
        "sha": k.sha,
        "cc": k.cc,
        "compiler": compiler,
        "config_extra": k.config,
        "env": k.env,
        "key": key(k),
        "release": release,
        "bzimage_sha256": rig::hashed(&stage.join("bzImage"))?,
    });
    rig::write_json(&stage.join("identity.json"), &identity, me).map_err(|e| unwritten("identity.json", e))?;
    let _ = fs::remove_dir_all(&dir);
    fs::rename(&stage, &dir).map_err(|e| unwritten("its place in the cache", e))?;
    if !keep_build {
        let _ = fs::remove_dir_all(&obj);
        let _ = rig::stepped(rig::git(&rig.linux(), &["worktree".as_ref(), "remove".as_ref(), "--force".as_ref(), src.as_os_str()], me), &log_file, rig::SMALL, "git worktree");
    }
    if let Some(cleanup) = going {
        guard::undo_now(cleanup);
    }
    log::info(format!("{}: {release} at {}", k.label, dir.join("bzImage").display()));
    let Value::Object(identity) = identity else { unreachable!("an object") };
    Ok(Built { label: k.label.clone(), image: dir.join("bzImage"), release, config: Some(dir.join("config")), modules: None, identity })
}
