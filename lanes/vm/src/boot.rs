//! A guest's life on the host. The published image is fetched once and used
//! only where its checksum holds, an image is provisioned from it once for
//! each digest of what goes into it, and every run boots a fresh overlay of
//! that under KVM as the invoking user, reaches it over ssh on one forwarded
//! port and removes it again. QEMU and everything else started here is a
//! child of PRISM's, so the exit guard and the journal's watcher end a guest
//! as they end any child, and a run's overlay goes on every way out. Nothing
//! here waits by asking again: A boot is up when the guest says so on a port
//! of its own, and every other wait is on a child's end.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use prism_core::child::{self, Child, Ended, NotReady, Output, Spawn};
use prism_core::guard::{self, Cleanup, Replay, Stage};
use prism_core::tree::{self, Frozen};
use prism_core::user::{self, User};
use prism_core::{log, paths, tools};
use toml::{Table, Value};

use crate::guest::{self, ADMIN, Boot, Guest};
use crate::kept::Kept;
use crate::recording::Recording;
use crate::{reason, rig, vfio};

/// How long a boot gets to say it is up.
const BOOT: Duration = Duration::from_secs(300);
/// How long one step of a provision gets.
const STEP: Duration = Duration::from_secs(3600);
/// How long a tree gets to go in, and a result to come back.
const CARRY: Duration = Duration::from_secs(600);
/// How long a guest gets to power off before QEMU is stopped.
const DOWN: Duration = Duration::from_secs(90);
/// How long the word to power off gets to reach the guest.
const SAID: Duration = Duration::from_secs(20);
/// How long a small command of the host's own gets.
const HOST: Duration = Duration::from_secs(120);
/// How long the image gets to come.
const FETCH: Duration = Duration::from_secs(3600);
/// How long QEMU gets to end on its stop signal.
pub(crate) const STOP: Duration = Duration::from_secs(5);
/// What a build wants free under the cache, and a run, in GiB.
const BUILD_ROOM: u64 = 10;
const RUN_ROOM: u64 = 4;
/// What the host keeps of its memory beside the guest's, in GiB.
const HOST_ROOM: u64 = 2;
pub(crate) const GIB: u64 = 1 << 30;

/// Why a form did not hold.
#[derive(Debug)]
pub enum Fault {
    /// The box, the file or the provision is not ready for it: Nothing was
    /// booted, and the fix is the caller's.
    Setup(String),
    /// A guest was started, and it or something in it failed.
    Failed(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Fault::Setup(why) | Fault::Failed(why) => f.write_str(why),
        }
    }
}

/// Where a guest's files sit on the host.
#[derive(Clone, Debug)]
pub struct Places {
    /// What is kept: The image, PRISM's key and each guest's provision.
    pub cache: PathBuf,
    /// What a boot leaves: Its folder of logs, serial ports and results.
    pub tmp: PathBuf,
}

impl Places {
    /// The places of the user whose home is `home`.
    pub fn for_home(home: &Path) -> Places {
        Places { cache: paths::vm_kept(home), tmp: paths::vm_tmp() }
    }

    /// The key that opens every guest to PRISM.
    pub fn key(&self) -> PathBuf {
        self.cache.join("id_ed25519")
    }

    /// The published image, kept once for every guest.
    pub fn image(&self) -> PathBuf {
        self.cache.join("image").join(guest::IMAGE_FILE)
    }

    /// The checksum the image was verified against.
    pub fn sums(&self) -> PathBuf {
        self.cache.join("image").join(format!("{}.SHA256", guest::IMAGE_FILE))
    }

    pub fn of(&self, g: &Guest) -> PathBuf {
        self.cache.join("guests").join(&g.name)
    }

    pub fn provisioned(&self, g: &Guest) -> PathBuf {
        self.of(g).join("provisioned.qcow2")
    }

    /// The record a finished provision is written last.
    pub fn ready(&self, g: &Guest) -> PathBuf {
        self.of(g).join("ready.toml")
    }

    /// What a finished provision holds: Its packages, each on a line with
    /// its version.
    pub fn packages(&self, g: &Guest) -> PathBuf {
        self.of(g).join("packages.txt")
    }

    /// The list of the provision before it, kept through a rebuild.
    pub fn packages_before(&self, g: &Guest) -> PathBuf {
        self.of(g).join("packages.before.txt")
    }

    /// The overlay a run boots: One at a time, under the box lock.
    pub fn overlay(&self, g: &Guest) -> PathBuf {
        self.of(g).join("run.qcow2")
    }

    /// The disks that outlive runs, in the file's order.
    pub fn kept(&self, g: &Guest) -> Vec<PathBuf> {
        g.disks.iter().map(|disk| self.of(g).join(format!("{}.qcow2", disk.name))).collect()
    }

    /// The disk the runs of `g` keep things on.
    pub fn disk(&self, g: &Guest) -> PathBuf {
        self.disks().join(format!("{}.ext4", g.name))
    }

    /// The folder of those disks, one a guest.
    pub fn disks(&self) -> PathBuf {
        self.cache.join("disks")
    }

    /// Where the runs of `project`'s old tree keep disks of their own: What a
    /// run of the folder built is not theirs to find.
    pub fn old_disks(&self, project: &str) -> PathBuf {
        self.cache.join("old").join(project)
    }
}

/// A child that did not start ahead of any boot, as a fault: Where PRISM is
/// exiting, the thread stops here.
pub(crate) fn unstarted(what: &str, e: &io::Error) -> Fault {
    guard::halt_if_exiting();
    Fault::Setup(format!("{what} did not start: {e}"))
}

/// A child that did not start beside a guest that is up.
pub(crate) fn undone(what: &str, e: &io::Error) -> Fault {
    guard::halt_if_exiting();
    Fault::Failed(format!("{what} did not start: {e}"))
}

/// What children print, in the log a line at a time as it comes.
struct Relay {
    writer: Option<io::PipeWriter>,
    lines: Option<JoinHandle<()>>,
}

impl Relay {
    fn start() -> io::Result<Relay> {
        let (reader, writer) = io::pipe()?;
        let lines = thread::Builder::new().name("prism-relay".into()).spawn(move || {
            for line in BufReader::new(reader).split(b'\n') {
                let Ok(line) = line else { break };
                log::raw(String::from_utf8_lossy(&line).trim_end_matches('\r'));
            }
        })?;
        Ok(Relay { writer: Some(writer), lines: Some(lines) })
    }

    /// One more end for a child to print to.
    fn sink(&self) -> io::Result<Output> {
        let writer = self.writer.as_ref().map(io::PipeWriter::try_clone).transpose()?;
        Ok(writer.map_or(Output::Null, |writer| Output::File(File::from(OwnedFd::from(writer)))))
    }

    /// Wait out what the children still had to say: Every one of them has
    /// ended, so the last end is this one's own.
    fn finish(mut self) {
        self.writer = None;
        if let Some(lines) = self.lines.take() {
            let _ = lines.join();
        }
    }
}

/// How a child the log relays ended.
struct Ran {
    ended: Ended,
    /// It ran past its bound and was stopped.
    timed_out: bool,
}

impl Ran {
    /// It exited 0 within its bound.
    fn held(&self) -> bool {
        !self.timed_out && self.ended.code == Some(0)
    }
}

/// Run `spawn` to its end or to `bound`, what it prints going to the log.
fn ran(spawn: Spawn, bound: Duration) -> io::Result<Ran> {
    let relay = Relay::start()?;
    let mut child = spawn.stdout(relay.sink()?).stderr(relay.sink()?).start()?;
    let timed_out = !child.ended_within(bound);
    let ended = if timed_out { child.stop() } else { child.wait()? };
    relay.finish();
    Ok(Ran { ended, timed_out })
}

/// Run a small command of the host's own as `me`: An error unless it exits
/// 0 within its bound.
pub(crate) fn host<S: AsRef<OsStr>>(argv: &[S], me: &User) -> Result<(), Fault> {
    let name = argv.first().map(|word| word.as_ref().to_string_lossy().into_owned()).unwrap_or_default();
    let ran = ran(Spawn::new(argv).as_user(me), HOST).map_err(|e| unstarted(&name, &e))?;
    guard::halt_if_exiting();
    match ran.ended.code {
        Some(0) if !ran.timed_out => Ok(()),
        _ => Err(Fault::Setup(format!("{name} {}", ran.ended))),
    }
}

/// What stat says, as `format` asks it, of the file system `path` is on,
/// read at its nearest folder that is there.
fn file_system(path: &Path, format: &str, me: &User) -> Option<String> {
    let at = path.ancestors().find(|folder| folder.exists())?;
    rig::said(Spawn::new([OsStr::new("stat"), OsStr::new("-f"), OsStr::new("-c"), OsStr::new(format), at.as_os_str()]).as_user(me))
}

/// The bytes free for `me` under `path`.
pub(crate) fn free_under(path: &Path, me: &User) -> Option<u64> {
    let said = file_system(path, "%a %S", me)?;
    let mut fields = said.split_whitespace().map(str::parse::<u64>);
    Some(fields.next()?.ok()?.saturating_mul(fields.next()?.ok()?))
}

/// The memory the box has to spare, where `path` is on a file system that is
/// memory, as /tmp often is: What is written there is taken from it.
pub(crate) fn memory_behind(path: &Path, me: &User) -> Option<u64> {
    (file_system(path, "%T", me)? == "tmpfs").then(|| meminfo("MemAvailable")).flatten()
}

/// The value of one line of /proc/meminfo, in bytes.
fn meminfo(key: &str) -> Option<u64> {
    let text = fs::read_to_string("/proc/meminfo").ok()?;
    let line = text.lines().find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    Some(line.split_whitespace().next()?.parse::<u64>().ok()?.saturating_mul(1024))
}

/// What a guest's provision is on this box.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provision {
    /// Built from what the file says now, every disk it was built beside
    /// still there.
    Fresh { digest: String, kernel: String },
    /// Built from something else, or left with less than it was built
    /// beside: Why.
    Stale(String),
    /// None finished.
    Absent,
}

impl Provision {
    /// Why no run of `g` can boot off it, with the form that builds it: None
    /// where it is built from what the file says now.
    pub fn lack(&self, g: &Guest) -> Option<String> {
        match self {
            Provision::Fresh { .. } => None,
            Provision::Absent => Some(format!("{} has no finished provision: {}", g.name, build_form(g))),
            Provision::Stale(why) => Some(format!("{}'s provision is stale, {why}: {}", g.name, build_form(g))),
        }
    }
}

/// The checksum a .SHA256 file names: Its first word, where that is one.
fn checksum(text: &str) -> Option<String> {
    let word = text.split_whitespace().next()?;
    (word.len() == 64 && word.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then(|| word.to_string())
}

/// PRISM's public key, where it has made one.
fn public_key(places: &Places) -> Option<String> {
    let text = fs::read_to_string(places.key().with_extension("pub")).ok()?;
    Some(text.trim().to_string()).filter(|key| !key.is_empty())
}

/// What `g`'s provision is: Read from its record and from the checksum and
/// the key on disk, with nothing hashed and nothing started.
pub fn provision(g: &Guest, places: &Places) -> Provision {
    let record = fs::read_to_string(places.ready(g)).ok().and_then(|text| text.parse::<Table>().ok());
    let field = |key: &str| match record.as_ref()?.get(key)? {
        Value::String(s) => Some(s.clone()),
        _ => None,
    };
    let (Some(have), true) = (field("digest"), places.provisioned(g).is_file()) else {
        return Provision::Absent;
    };
    let sha = fs::read_to_string(places.sums()).ok().and_then(|text| checksum(&text));
    let Some(want) = sha.zip(public_key(places)).map(|(sha, key)| g.digest(&sha, &key)) else {
        return Provision::Stale(format!("it was built as {have}, and the image or the key it was built with is gone"));
    };
    if want != have {
        return Provision::Stale(format!("it was built as {have}, and its file, the image and PRISM's key now make {want}"));
    }
    match g.disks.iter().zip(places.kept(g)).find(|(_, path)| !path.is_file()) {
        Some((disk, _)) => Provision::Stale(format!("its disk {} is gone", disk.name)),
        None => Provision::Fresh { digest: have, kernel: field("kernel").unwrap_or_default() },
    }
}

/// `tool` as a lack where it is not on PATH, its fix Arch's `package`.
pub(crate) fn off_path(tool: &str, package: &str) -> Option<String> {
    tools::on_path(tool).is_none().then(|| format!("{tool} is not on PATH: Install it, Arch's package being {package}"))
}

/// What this box lacks to run `g`'s machine, whatever it boots: KVM that
/// `me` opens, a CPU that virtualizes and the guest's memory beside the
/// host's own.
pub(crate) fn machine_lacks(g: &Guest, me: &User) -> Vec<String> {
    let mut lacks = Vec::new();
    match me.opens(Path::new("/dev/kvm")) {
        None => lacks.push("/dev/kvm is not there, and a guest runs under KVM alone: sudo modprobe kvm_amd, or kvm_intel on an Intel CPU".into()),
        Some(false) => lacks.push(format!("/dev/kvm is not {0}'s to open: sudo usermod -aG kvm {0}, then log in again", me.name)),
        Some(true) => {}
    }
    let flags = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let flags = flags.lines().find_map(|line| line.strip_prefix("flags")).unwrap_or_default();
    if !flags.split_whitespace().any(|flag| flag == "svm" || flag == "vmx") {
        lacks.push("the CPU offers no virtualization: Turn SVM or VT-x on in the firmware".into());
    }
    let wanted = guest::memory_bytes(&g.machine.memory).saturating_add(HOST_ROOM * GIB);
    if let Some(have) = meminfo("MemAvailable").filter(|have| *have < wanted) {
        lacks.push(format!(
            "{:.1} GiB of memory is available, and the guest takes {} beside the {HOST_ROOM} GiB the host keeps: Free {:.1} GiB",
            have as f64 / GIB as f64,
            g.machine.memory,
            (wanted - have) as f64 / GIB as f64
        ));
    }
    lacks
}

/// What this box lacks to boot `g`, each lack with its fix, so one pass says
/// all of them: Empty where it lacks nothing.
pub fn lacks(g: &Guest, places: &Places, me: &User) -> Vec<String> {
    let mut lacks = Vec::new();
    let tools = [
        ("qemu-system-x86_64", "qemu-system-x86"),
        ("qemu-img", "qemu-img"),
        ("ssh", "openssh"),
        ("ssh-keygen", "openssh"),
        ("curl", "curl"),
        ("git", "git"),
        ("tar", "tar"),
    ];
    let keeps = (!g.run.keep.is_empty()).then_some((guest::EXT4.tool, guest::EXT4.package));
    lacks.extend(tools.into_iter().chain(keeps).filter_map(|(tool, package)| off_path(tool, package)));
    lacks.extend(machine_lacks(g, me));
    let (room, what) = match provision(g, places) {
        Provision::Fresh { .. } => (RUN_ROOM, "a run's overlay"),
        _ => (BUILD_ROOM, "the image and its provision"),
    };
    if let Some(free) = free_under(&places.cache, me).filter(|free| *free < room * GIB) {
        lacks.push(format!(
            "{:.1} GiB is free under {}, and {what} wants {room}: Free the rest",
            free as f64 / GIB as f64,
            places.cache.display()
        ));
    }
    lacks
}

/// Those of `trees` that are not there to push, each said as a lack.
pub fn absent<'a>(trees: impl IntoIterator<Item = &'a PathBuf>) -> Vec<String> {
    let said = |tree: &PathBuf| fs::metadata(tree).err().map(|e| format!("{} is not there to push: {}", tree.display(), reason(&e)));
    trees.into_iter().filter_map(said).collect()
}

/// What this box lacks for a run of `g` to give its guest the devices of the
/// host's its file names, each lack with its fix: What QEMU's vfio-pci asks
/// of each, and a locked-memory limit that takes the guest's memory. Empty
/// where the file names none.
pub fn given_lacks(g: &Guest, me: &User) -> Vec<String> {
    let Some(need) = g.locked() else { return Vec::new() };
    let mut lacks = vfio::lacks(Path::new("/"), &g.run.given, me);
    if let Ok((_, hard)) = child::locked_limit() {
        lacks.extend(vfio::limit_lack(need, hard, user::is_root(), &g.machine.memory, me));
    }
    lacks
}

/// The box held to what `g` asks of it, before anything is fetched or
/// booted, and to `more` that is lacking.
pub fn able(g: &Guest, places: &Places, me: &User, more: Vec<String>) -> Result<(), Fault> {
    let lacks = [lacks(g, places, me), more].concat();
    match lacks.is_empty() {
        true => Ok(()),
        false => Err(Fault::Setup(format!("this box cannot boot {}:\n{}", g.name, lacks.join("\n")))),
    }
}

/// The form that builds `g`, as a line to type.
fn build_form(g: &Guest) -> String {
    format!("prism vm build {}", tools::quote(&g.file.to_string_lossy()))
}

/// `g` held ready for a run on this box, each of `trees` there to push and
/// each device of the host's it gives its guest QEMU's to take: Its
/// provision's digest and kernel, or why nothing can boot.
pub fn bootable<'a>(g: &Guest, places: &Places, me: &User, trees: impl IntoIterator<Item = &'a PathBuf>) -> Result<(String, String), Fault> {
    able(g, places, me, [absent(trees), given_lacks(g, me)].concat())?;
    match provision(g, places) {
        Provision::Fresh { digest, kernel } => Ok((digest, kernel)),
        other => Err(Fault::Setup(other.lack(g).unwrap_or_default())),
    }
}

fn fetched(url: &str, into: &Path, me: &User) -> Result<(), Fault> {
    let argv: [&OsStr; 9] = [
        "curl".as_ref(),
        "-fsSL".as_ref(),
        "--retry".as_ref(),
        "3".as_ref(),
        "--connect-timeout".as_ref(),
        "20".as_ref(),
        "-o".as_ref(),
        into.as_os_str(),
        url.as_ref(),
    ];
    let ran = ran(Spawn::new(argv).as_user(me), FETCH).map_err(|e| unstarted("curl", &e))?;
    guard::halt_if_exiting();
    match ran.ended.code {
        Some(0) if !ran.timed_out => Ok(()),
        _ => Err(Fault::Setup(format!("{url} did not come: curl {}", ran.ended))),
    }
}

pub(crate) fn moved(from: &Path, to: &Path) -> Result<(), Fault> {
    fs::rename(from, to).map_err(|e| Fault::Setup(format!("{}: {}", to.display(), reason(&e))))
}

/// The published image on disk and verified: Its checksum. The image there
/// serves where it still matches the checksum kept beside it, and nothing is
/// fetched then. Otherwise the mirror's checksum comes first, and an image
/// that does not match it is discarded: One that cannot be checked is not
/// used.
pub fn fetch(places: &Places, me: &User) -> Result<String, Fault> {
    let (image, sums) = (places.image(), places.sums());
    let kept = fs::read_to_string(&sums).ok().and_then(|text| checksum(&text));
    if let Some(want) = kept.filter(|_| image.is_file()) {
        log::info(format!("verifying {}", image.display()));
        if rig::hashed(&image)? == want {
            return Ok(want);
        }
        log::warn("the image on disk no longer matches its checksum: Fetching it again");
    }
    let folder = image.parent().unwrap_or(Path::new("."));
    user::make_dirs(folder, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", folder.display(), reason(&e))))?;
    let (new_image, new_sums) = (folder.join(format!("{}.part", guest::IMAGE_FILE)), folder.join(format!("{}.SHA256.part", guest::IMAGE_FILE)));
    fetched(&format!("{}.SHA256", guest::IMAGE_URL), &new_sums, me)?;
    let named = fs::read_to_string(&new_sums).ok().and_then(|text| checksum(&text));
    let Some(want) = named else {
        let _ = fs::remove_file(&new_sums);
        return Err(Fault::Setup(format!("{}.SHA256 names no checksum, and an image that cannot be checked is not used", guest::IMAGE_URL)));
    };
    if !(image.is_file() && rig::hashed(&image)? == want) {
        log::info(format!("fetching {}", guest::IMAGE_URL));
        fetched(guest::IMAGE_URL, &new_image, me)?;
        if rig::hashed(&new_image)? != want {
            let _ = fs::remove_file(&new_image);
            let _ = fs::remove_file(&new_sums);
            return Err(Fault::Setup(format!("the image {} sent does not match its checksum: It is discarded", guest::IMAGE_URL)));
        }
        moved(&new_image, &image)?;
    }
    moved(&new_sums, &sums)?;
    log::info(format!("verified: {}", image.display()));
    Ok(want)
}

/// PRISM's key, made where there is none: Its public half.
fn key(places: &Places, me: &User) -> Result<String, Fault> {
    if let Some(public) = public_key(places).filter(|_| places.key().is_file()) {
        return Ok(public);
    }
    let key = places.key();
    user::make_dirs(&places.cache, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", places.cache.display(), reason(&e))))?;
    let _ = fs::remove_file(&key);
    let _ = fs::remove_file(key.with_extension("pub"));
    let argv: [&OsStr; 10] =
        ["ssh-keygen".as_ref(), "-q".as_ref(), "-t".as_ref(), "ed25519".as_ref(), "-N".as_ref(), "".as_ref(), "-C".as_ref(), "prism-vm".as_ref(), "-f".as_ref(), key.as_os_str()];
    host(&argv, me)?;
    public_key(places).ok_or_else(|| Fault::Setup(format!("ssh-keygen left no key at {}", key.display())))
}

/// cloud-init's NoCloud seed for a provision's boots, served to the guest at
/// the address QEMU's network gives the host.
struct Seed {
    port: u16,
    stop: Arc<AtomicBool>,
    serving: Option<JoinHandle<()>>,
}

impl Seed {
    fn start(g: &Guest, public_key: &str) -> io::Result<Seed> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        let files = [("/meta-data", g.meta_data()), ("/user-data", guest::user_data(public_key)), ("/vendor-data", String::new())];
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let serving = thread::Builder::new().name("prism-seed".into()).spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(stream) = stream {
                    let _ = served(stream, &files);
                }
            }
        })?;
        Ok(Seed { port, stop, serving: Some(serving) })
    }
}

impl Drop for Seed {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // The thread waits on the next connection: One of PRISM's own ends
        // that wait.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(serving) = self.serving.take() {
            let _ = serving.join();
        }
    }
}

/// Answer one request for a file of the seed.
fn served(mut stream: TcpStream, files: &[(&str, String)]) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    while !request.windows(4).any(|end| end == b"\r\n\r\n") && request.len() < 8192 {
        match stream.read(&mut chunk)? {
            0 => break,
            n => request.extend_from_slice(&chunk[..n]),
        }
    }
    let request = String::from_utf8_lossy(&request);
    let asked = request.split_whitespace().nth(1).unwrap_or_default();
    let (status, body) = match files.iter().find(|(name, _)| *name == asked) {
        Some((_, body)) => ("200 OK", body.as_str()),
        None => ("404 Not Found", ""),
    };
    write!(stream, "HTTP/1.0 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
}

/// A file that holds `bytes`, for a child's stdin.
fn holding(bytes: &[u8]) -> io::Result<File> {
    let mut file = tools::unnamed()?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// The last thing QEMU said, as the end of a line.
pub(crate) fn last(tail: &str) -> String {
    tail.trim().lines().last().map(|line| format!(": {line}")).unwrap_or_default()
}

/// A guest that is up.
pub(crate) struct Up<'a> {
    qemu: Child,
    me: &'a User,
    key: PathBuf,
    port: u16,
}

/// Whether anything on this box listens on the TCP port `port`, by the
/// kernel's own lists: A connection made to find out would be the server's
/// first.
fn listened_on(port: u16) -> bool {
    let at = format!(":{port:04X}");
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|list| fs::read_to_string(list).ok()).any(|list| {
        list.lines().any(|line| {
            let words: Vec<&str> = line.split_whitespace().take(4).collect();
            matches!(words[..], [_, own, _, "0A"] if own.ends_with(&at))
        })
    })
}

/// What a boot is for.
#[derive(Clone, Copy)]
enum For<'a> {
    /// One of a provision's two: The first takes cloud-init's seed, on the
    /// port this names.
    Build { seed: Option<u16> },
    /// A run, which takes the file's [run] options and the memory they have
    /// QEMU lock, and the disk it keeps things on where it has one.
    Run { keep: Option<&'a Path> },
}

/// Boot `disk` and wait for the guest to say it is up: QEMU as `me`, its
/// console and serial ports in `folder`.
fn boot<'a>(g: &Guest, places: &Places, me: &'a User, disk: &Path, folder: &Path, what: For) -> Result<Up<'a>, Fault> {
    user::make_dirs(folder, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", folder.display(), reason(&e))))?;
    let (mut ours, theirs) = UnixStream::pair().map_err(|e| Fault::Setup(format!("no port for the guest to say it is up on: {e}")))?;
    let theirs = OwnedFd::from(theirs);
    let port = TcpListener::bind(("127.0.0.1", 0))
        .and_then(|listener| listener.local_addr())
        .map_err(|e| Fault::Setup(format!("no port to forward to the guest's ssh: {e}")))?
        .port();
    let kept = places.kept(g);
    let (run, seed_port, keep) = match what {
        For::Build { seed } => (false, seed, None),
        For::Run { keep } => (true, None, keep),
    };
    let argv = g.qemu(&Boot { disk, kept: &kept, keep, folder, ssh_port: port, ready_fd: theirs.as_raw_fd(), seed_port, run });
    log::debug(argv.iter().map(|word| word.to_string_lossy()).collect::<Vec<_>>().join(" "));
    let own = folder.join(guest::QEMU_LOG);
    let mut qemu = Spawn::new(&argv).as_user(me).keep(theirs).stdout(Output::Path(own.clone())).stderr(Output::Path(own)).stop_bound(STOP);
    if let Some(bytes) = g.locked().filter(|_| run) {
        log::info(format!("QEMU may lock {:.1} GiB, the guest's memory and what a device of the host's pins beside it", bytes as f64 / GIB as f64));
        qemu = qemu.locked(bytes);
    }
    let start = Instant::now();
    let mut qemu = qemu.start().map_err(|e| unstarted("QEMU", &e))?;
    let console = folder.join(guest::CONSOLE);
    let never = |why: String| Fault::Failed(format!("{why}; its console is {}", console.display()));
    match qemu.ready_on(ours.as_fd(), BOOT) {
        Ok(()) => {}
        Err(NotReady::Interrupted) => guard::halt(),
        Err(NotReady::Exited { ended, tail }) => return Err(never(format!("QEMU {ended} before the guest was up{}", last(&tail)))),
        Err(NotReady::Timeout { .. }) => {
            qemu.stop();
            return Err(never(format!("the guest did not say it was up within {} s", BOOT.as_secs())));
        }
    }
    let mut word = [0u8; 16];
    let _ = ours.set_read_timeout(Some(STOP));
    if !ours.read(&mut word).is_ok_and(|n| n > 0) {
        // The port closed with nothing said on it: QEMU is ending, and gets
        // the moment its own end takes, so that end is not told as a stop.
        qemu.ended_within(STOP);
        let tail = qemu.tail(30);
        let ended = qemu.stop();
        guard::halt_if_exiting();
        return Err(never(format!("QEMU {ended} before the guest was up{}", last(&tail))));
    }
    log::info(format!("guest up in {:.1} s, ssh on 127.0.0.1:{port}", start.elapsed().as_secs_f64()));
    Ok(Up { qemu, me, key: places.key(), port })
}

impl Up<'_> {
    /// `command` in the guest, as the image's own user.
    pub(crate) fn ssh(&self, command: &str) -> Spawn {
        self.reaching(None, command)
    }

    /// The same with the port `reach` of this box's in the guest's reach for
    /// as long as it runs.
    fn reaching(&self, reach: Option<u16>, command: &str) -> Spawn {
        let mut argv = guest::ssh(&self.key, self.port, reach, false);
        argv.push(command.into());
        Spawn::new(argv).as_user(self.me)
    }

    /// See that the port `reach` of this box's can be had in the guest, ahead
    /// of the command that is to have it: Where the guest's own is taken, ssh
    /// ends with no command started.
    fn can_reach(&self, reach: u16) -> Result<(), Fault> {
        let out = self.reaching(Some(reach), "true").output().map_err(|e| undone("ssh", &e))?;
        guard::halt_if_exiting();
        if out.ended.code != Some(0) {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(Fault::Failed(format!("port {reach} of this box cannot be had in the guest: ssh {}{}", out.ended, last(&why))));
        }
        log::info(format!("REACHES: port {reach} of this box, at the guest's own 127.0.0.1:{reach}"));
        if !listened_on(reach) {
            log::warn(format!("nothing listens on port {reach} of this box"));
        }
        Ok(())
    }

    /// Run one step in the guest with its lines in the log: An error unless
    /// it exits 0 within `bound`.
    fn step(&mut self, step: &str, bound: Duration) -> Result<(), Fault> {
        let name = guest::said(step);
        log::info(&name);
        let ran = ran(self.ssh(step), bound).map_err(|e| undone("ssh", &e))?;
        guard::halt_if_exiting();
        match ran.ended.code {
            _ if ran.timed_out => Err(Fault::Failed(format!("a step ran past its {} s and was stopped: {name}", bound.as_secs()))),
            Some(0) => Ok(()),
            _ => Err(Fault::Failed(format!("a step {}: {name}", ran.ended))),
        }
    }

    /// What `command` prints in the guest.
    pub(crate) fn ask(&mut self, command: &str) -> Result<String, Fault> {
        Ok(String::from_utf8_lossy(&self.answer(command, None)?).trim().to_string())
    }

    /// The same byte for byte, `given` on the command's stdin where there is
    /// any.
    pub(crate) fn answer(&mut self, command: &str, given: Option<&[u8]>) -> Result<Vec<u8>, Fault> {
        let ssh = self.ssh(command);
        let asked = || match given {
            Some(bytes) => ssh.stdin(holding(bytes)?).output(),
            None => ssh.output(),
        };
        let out = asked().map_err(|e| undone("ssh", &e))?;
        guard::halt_if_exiting();
        if out.ended.code != Some(0) {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(Fault::Failed(format!("the guest did not answer {}: ssh {}{}", guest::said(command), out.ended, last(&why))));
        }
        Ok(out.stdout)
    }

    /// Pack what `argv` names on the host, `listed` on its stdin, and have
    /// `unpack` take it in the guest.
    pub(crate) fn carry_in(&mut self, argv: &[OsString], listed: &[u8], unpack: &str) -> Result<(), Fault> {
        let piped = || -> io::Result<(Child, Child, Relay)> {
            let relay = Relay::start()?;
            let (reader, writer) = io::pipe()?;
            let packer = Spawn::new(argv)
                .as_user(self.me)
                .stdin(holding(listed)?)
                .stdout(Output::File(File::from(OwnedFd::from(writer))))
                .stderr(relay.sink()?)
                .start()?;
            let unpacker = self.ssh(unpack).stdin(File::from(OwnedFd::from(reader))).stdout(relay.sink()?).stderr(relay.sink()?).start()?;
            Ok((packer, unpacker, relay))
        };
        let (mut packer, mut unpacker, relay) = piped().map_err(|e| undone("the push", &e))?;
        let in_time = unpacker.ended_within(CARRY);
        let (there, here) = if in_time { (unpacker.wait(), packer.wait()) } else { (Ok(unpacker.stop()), Ok(packer.stop())) };
        relay.finish();
        guard::halt_if_exiting();
        match (there, here) {
            _ if !in_time => Err(Fault::Failed(format!("it did not go in within {} s", CARRY.as_secs()))),
            (Ok(there), Ok(here)) if there.code == Some(0) && here.code == Some(0) => Ok(()),
            (Ok(there), Ok(here)) => Err(Fault::Failed(format!("it did not go in: tar {here} here, and ssh {there}"))),
            (Err(e), _) | (_, Err(e)) => Err(Fault::Failed(format!("it did not go in: {e}"))),
        }
    }

    /// Bring `path` of the guest back into `folder` under its own name:
    /// Where it landed, None where the guest holds nothing there or it did
    /// not come. A result that does not come back fails no run.
    pub(crate) fn carry_out(&mut self, path: &str, folder: &Path) -> Option<PathBuf> {
        let there = self.ssh(&guest::holds(path)).output().ok()?;
        guard::halt_if_exiting();
        if there.ended.code != Some(0) {
            log::info(format!("nothing at {path} in the guest"));
            return None;
        }
        let piped = || -> io::Result<(Child, Child, Relay)> {
            let relay = Relay::start()?;
            let (reader, writer) = io::pipe()?;
            let packer = self.ssh(&guest::pack(path)).stdout(Output::File(File::from(OwnedFd::from(writer)))).stderr(relay.sink()?).start()?;
            let argv: [&OsStr; 5] = ["tar".as_ref(), "--no-same-owner".as_ref(), "-xf".as_ref(), "-".as_ref(), "-C".as_ref()];
            let unpacker = Spawn::new(argv.iter().copied().chain([folder.as_os_str()]))
                .as_user(self.me)
                .stdin(File::from(OwnedFd::from(reader)))
                .stdout(relay.sink()?)
                .stderr(relay.sink()?)
                .start()?;
            Ok((packer, unpacker, relay))
        };
        let (mut packer, mut unpacker, relay) = piped().ok()?;
        let in_time = packer.ended_within(CARRY);
        let (there, here) = if in_time { (packer.wait().ok()?, unpacker.wait().ok()?) } else { (packer.stop(), unpacker.stop()) };
        relay.finish();
        guard::halt_if_exiting();
        let landed = folder.join(path.rsplit('/').next().unwrap_or_default());
        match (there.code, here.code) {
            (Some(0), Some(0)) if in_time => log::info(format!("{path} came back to {}", landed.display())),
            // The guest's tar exits 1 where a file changed as it was read, a
            // capture still being written among them: What it read came,
            // and the tar here took all of it.
            (Some(1), Some(0)) if in_time => log::warn(format!("{path} came back to {}, a file in it changing as it was read", landed.display())),
            _ => {
                log::warn(format!("{path} did not come back: ssh {there}, and tar {here} here"));
                return None;
            }
        }
        Some(landed)
    }

    /// Bring the guest's journal of this boot into `folder`: Where it
    /// landed, None where none of it came. What came of one cut short is
    /// kept, and a journal that does not come back fails no run.
    fn journal(&mut self, folder: &Path) -> Option<PathBuf> {
        let kept = folder.join(guest::JOURNAL_FILE);
        let _ = fs::remove_file(&kept);
        let relay = Relay::start().ok()?;
        let mut asked = self.ssh(guest::JOURNAL).stdout(Output::Path(kept.clone())).stderr(relay.sink().ok()?).start().ok()?;
        let in_time = asked.ended_within(CARRY);
        let ended = if in_time { asked.wait().ok()? } else { asked.stop() };
        relay.finish();
        guard::halt_if_exiting();
        let whole = in_time && ended.code == Some(0);
        if !fs::metadata(&kept).is_ok_and(|meta| meta.len() > 0) {
            log::warn(format!("the guest's journal did not come back: ssh {ended}"));
            let _ = fs::remove_file(&kept);
            return None;
        }
        match whole {
            true => log::info(format!("the guest's journal of this boot is {}", kept.display())),
            false => log::warn(format!("the guest's journal came back cut short, ssh {ended}: {}", kept.display())),
        }
        Some(kept)
    }

    /// Power the guest off and wait for QEMU to end with it, so what the
    /// guest wrote to a disk that outlives the boot is whole: QEMU is
    /// stopped past the bound.
    fn down(mut self) {
        if self.qemu.running() {
            // Nothing it prints is kept: ssh says the connection closed under
            // it, which is what was asked for.
            if let Ok(mut said) = self.ssh("sudo systemctl poweroff").stdout(Output::Null).stderr(Output::Null).start() {
                said.ended_within(SAID);
                said.stop();
            }
            guard::halt_if_exiting();
            if !self.qemu.ended_within(DOWN) {
                log::warn(format!("the guest did not power off within {} s: Stopping QEMU", DOWN.as_secs()));
            }
        }
        let ended = self.qemu.stop();
        guard::halt_if_exiting();
        log::debug(format!("QEMU {ended}"));
    }
}

/// What a finished provision is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Built {
    pub digest: String,
    pub kernel: String,
    /// It was on disk already, built from what the file says now.
    pub fresh: bool,
}

/// `g`'s image, fetched, verified and provisioned: Nothing is booted where
/// the provision on disk is built from what the file says now. Otherwise the
/// image boots twice. The first boot takes cloud-init's seed, installs what
/// the image lacks and runs the file's steps; the second is the boot every
/// run will be, proves the guest comes up by itself, behind its firewall
/// where it has one, and runs the file's steps for it, on the kernel an
/// upgrade brought. The record that makes the provision usable is written
/// last, so one that was cut short is never booted. The packages the second
/// boot holds are listed beside it, an upgrade taking the day's, and the
/// list of the provision before it is kept through the rebuild.
pub fn build(g: &Guest, places: &Places, me: &User) -> Result<Built, Fault> {
    let fresh = || match provision(g, places) {
        Provision::Fresh { digest, kernel } => Some(Built { digest, kernel, fresh: true }),
        _ => None,
    };
    if let Some(built) = fresh() {
        return Ok(built);
    }
    able(g, places, me, Vec::new())?;
    let sha = fetch(places, me)?;
    let public = key(places, me)?;
    // A provision whose image's checksum alone was gone is whole again.
    if let Some(built) = fresh() {
        return Ok(built);
    }
    let digest = g.digest(&sha, &public);
    let unmade = |path: &Path, e: &io::Error| Fault::Setup(format!("{}: {}", path.display(), reason(e)));
    let (home, disk, record) = (places.of(g), places.provisioned(g), places.ready(g));
    user::make_dirs(&home, Some(me)).map_err(|e| unmade(&home, &e))?;
    let _ = fs::remove_file(&record);
    let _ = fs::remove_file(&disk);
    let (base, format): (&OsStr, &OsStr) = ("-b".as_ref(), "-F".as_ref());
    let create: [&OsStr; 5] = ["qemu-img".as_ref(), "create".as_ref(), "-q".as_ref(), "-f".as_ref(), "qcow2".as_ref()];
    let image = places.image();
    host(&[&create[..], &[base, image.as_os_str(), format, "qcow2".as_ref(), disk.as_os_str()]].concat(), me)?;
    if !g.image.disk.is_empty() {
        let resize: [&OsStr; 5] = ["qemu-img".as_ref(), "resize".as_ref(), "-q".as_ref(), disk.as_os_str(), g.image.disk.as_ref()];
        host(&resize, me)?;
    }
    for (kept, path) in g.disks.iter().zip(places.kept(g)) {
        if !path.is_file() {
            host(&[&create[..], &[path.as_os_str(), kept.size.as_ref()]].concat(), me)?;
        }
    }
    let folder = places.tmp.join(&g.name).join(format!("build-{}", log::stamp()));
    let plan = g.plan();
    {
        log::section(&g.name, "first boot");
        let seed = Seed::start(g, &public).map_err(|e| Fault::Setup(format!("cloud-init's seed is not served: {e}")))?;
        let mut up = boot(g, places, me, &disk, &folder.join("first"), For::Build { seed: Some(seed.port) })?;
        for step in &plan.first {
            up.step(&step.replace("{digest}", &digest), STEP)?;
        }
        up.down();
    }
    log::section(&g.name, "second boot");
    let mut up = boot(g, places, me, &disk, &folder.join("second"), For::Build { seed: None })?;
    for step in &plan.second {
        up.step(&step.replace("{digest}", &digest), STEP)?;
    }
    let kernel = up.ask("uname -r")?;
    let packages = up.ask(guest::PACKAGES)?;
    up.down();
    let (list, before) = (places.packages(g), places.packages_before(g));
    let apart = match fs::read_to_string(&list) {
        Ok(was) => {
            fs::rename(&list, &before).map_err(|e| unmade(&before, &e))?;
            Some(guest::packages_apart(&was, &packages))
        }
        Err(_) => None,
    };
    fs::write(&list, format!("{packages}\n")).and_then(|()| user::give(&list, Some(me))).map_err(|e| unmade(&list, &e))?;
    let count = packages.lines().count();
    match apart {
        Some(apart) => log::info(format!("PACKAGES: {count}, in {}; {apart} differ from the provision before it, {}", list.display(), before.display())),
        None => log::info(format!("PACKAGES: {count}, in {}", list.display())),
    }
    let text = format!("digest = \"{digest}\"\nkernel = \"{}\"\n", kernel.replace(['"', '\\'], ""));
    fs::write(&record, text).and_then(|()| user::give(&record, Some(me))).map_err(|e| unmade(&record, &e))?;
    Ok(Built { digest, kernel, fresh: false })
}

/// How a tree goes in.
pub(crate) enum Kind {
    /// As git saw it when the run was sent: What it tracks and what it does
    /// not yet, less what it ignores, so uncommitted work is what the guest
    /// runs.
    Git(Frozen),
    /// Everything under a folder git ignores or does not know, such as a
    /// build's: It may be of any size, so it goes as it stands at the push.
    Whole,
    /// One file, as it stood when the run was sent: The folder its copy is
    /// in.
    Lone(PathBuf),
}

pub(crate) struct Tree {
    pub(crate) source: PathBuf,
    pub(crate) lands: String,
    pub(crate) kind: Kind,
}

/// The trees a run pushes, taken as it is sent, ahead of its wait for the
/// box: What is written to them while it waits is no part of it.
pub struct Sent {
    trees: Vec<Tree>,
    /// The commit of the first.
    git: String,
}

impl Sent {
    /// Take the trees of `g`'s file and then `more`, each with where it lands.
    /// The copies stand in a folder under `parent` that goes as PRISM's run
    /// ends.
    pub fn take(g: &Guest, me: &User, more: &[PathBuf], parent: &Path) -> Result<Sent, Fault> {
        let mut trees: Vec<Tree> = Vec::new();
        let mut copies = None;
        for path in g.run.push.iter().chain(more) {
            let source = fs::canonicalize(path).map_err(|e| Fault::Setup(format!("{} is not there to push: {}", path.display(), reason(&e))))?;
            let lands = g.lands(&source).map_err(Fault::Setup)?;
            if let Some(other) = trees.iter().find(|tree| tree.lands == lands) {
                return Err(Fault::Setup(format!("{} and {} both land at {lands} in the guest", other.source.display(), source.display())));
            }
            let tracked = || rig::said(rig::git(&source, &["rev-parse", "--is-inside-work-tree"], me)).as_deref() == Some("true");
            // check-ignore exits 0 for a path git ignores and 1 for one it
            // does not.
            let ignored = || rig::holds(rig::git(&source, &["check-ignore", "-q", "."], me));
            let lone = !source.is_dir();
            if !lone && (!tracked() || ignored()) {
                log::info(format!("{} goes in as it stands when the box is this run's: git sees no folder there", source.display()));
                trees.push(Tree { source, lands, kind: Kind::Whole });
                continue;
            }
            let held = match &copies {
                Some(dir) => dir,
                None => copies.insert(tree::passing(parent, me).map_err(Fault::Setup)?.0),
            };
            let at = held.join(trees.len().to_string());
            let kind = match lone {
                true => lone_copy(&source, at, me).map(Kind::Lone),
                false => Frozen::take(&source, at, me).map(Kind::Git),
            };
            trees.push(Tree { source, lands, kind: kind.map_err(Fault::Setup)? });
        }
        let git = trees.first().map_or_else(|| "unknown".to_string(), |tree| commit(&tree.source, me));
        Ok(Sent { trees, git })
    }

    /// The trees that go in as they stand at the push.
    fn live(&self) -> impl Iterator<Item = &PathBuf> {
        self.trees.iter().filter(|tree| matches!(tree.kind, Kind::Whole)).map(|tree| &tree.source)
    }
}

/// Copy the file at `source` into the folder `at`, made for it.
fn lone_copy(source: &Path, at: PathBuf, me: &User) -> Result<PathBuf, String> {
    let failed = |e: io::Error| format!("{}: {}", source.display(), reason(&e));
    if !fs::metadata(source).map_err(failed)?.is_file() {
        return Err(format!("{} is no folder and no file", source.display()));
    }
    tree::copied(source, &at.join(source.file_name().unwrap_or_default())).and_then(|()| user::give_tree(&at, Some(me))).map_err(failed)?;
    log::info(format!("TAKEN: {} as it stands now", source.display()));
    Ok(at)
}

/// The commit of the tree at `tree` as its log lines name it, with -dirty
/// where the tree holds a change: unknown outside a checkout.
fn commit(tree: &Path, me: &User) -> String {
    let Some(head) = rig::said(rig::git(tree, &["rev-parse", "--short", "HEAD"], me)) else {
        return "unknown".into();
    };
    match rig::said(rig::git(tree, &["status", "--porcelain", "--", "."], me)) {
        Some(changes) if !changes.is_empty() => format!("{head}-dirty"),
        _ => head,
    }
}

/// Push `tree` whole into the guest.
fn push(up: &mut Up, g: &Guest, tree: &Tree) -> Result<(), Fault> {
    log::info(format!("pushing {} to {}", tree.source.display(), tree.lands));
    let (from, names) = match &tree.kind {
        Kind::Git(copy) => (&copy.at, copy.names.iter().flat_map(|name| name.as_os_str().as_bytes().iter().copied().chain([0])).collect()),
        Kind::Whole => (&tree.source, b".".to_vec()),
        Kind::Lone(folder) => (folder, tree.source.file_name().unwrap_or_default().as_bytes().to_vec()),
    };
    let argv = ["tar".into(), "-C".into(), from.into(), "--null".into(), "-T".into(), "-".into(), "-cf".into(), "-".into()];
    let went = up.carry_in(&argv, &names, &g.unpack(&tree.lands, matches!(tree.kind, Kind::Lone(_))));
    went.map_err(|why| Fault::Failed(format!("{}: {why}", tree.source.display())))
}

/// What a run is asked beyond its guest's file.
pub struct Ask<'a> {
    /// The command: Started in the guest, or on the host beside it.
    pub command: &'a [String],
    /// On the host beside the guest, with the guest's doors in its
    /// environment.
    pub beside: bool,
    /// The trees that go in ahead of it.
    pub push: &'a Sent,
    /// The one port of this box's that a command in the guest reaches, at
    /// the guest's own 127.0.0.1.
    pub reach: Option<u16>,
    /// The run's folder, where the caller names one.
    pub out: Option<&'a Path>,
    /// montauk's own words for a recording of the command, made in the
    /// guest: None for a run that records nothing.
    pub montauk: Option<&'a [String]>,
    /// What that montauk takes in its environment beside what a recording
    /// sets itself, each a name and its value.
    pub armed: &'a [(String, String)],
}

/// How a run went.
#[derive(Clone, Debug)]
pub struct Outcome {
    /// How the command ended.
    pub ended: Ended,
    /// It ran past the file's bound and was stopped.
    pub timed_out: bool,
    /// The guest went down under it.
    pub guest_down: bool,
    /// The run's folder: The console, the serial ports and what came back.
    pub folder: PathBuf,
    /// What came back, each where it landed.
    pub pulled: Vec<PathBuf>,
    /// The guest's recording of the command, where one was asked for and
    /// came back.
    pub recording: Option<PathBuf>,
    /// The guest's journal of the boot, kept where the command did not hold
    /// and the guest was still up to give it.
    pub journal: Option<PathBuf>,
}

impl Outcome {
    /// The command exited 0 within its bound.
    pub fn held(&self) -> bool {
        !self.timed_out && self.ended.code == Some(0)
    }
}

/// A fresh boot of `g`'s provision: The guest, the disk its run keeps things
/// on where it keeps any, the folder its boot writes and what removes its
/// overlay.
fn fresh<'a>(g: &Guest, places: &Places, me: &'a User, push: &Sent, out: Option<&Path>) -> Result<(Up<'a>, Option<Kept>, PathBuf, Cleanup), Fault> {
    let (digest, kernel) = bootable(g, places, me, push.live())?;
    log::info(format!("GUEST: {}, provision {digest}, kernel {kernel}", g.name));
    let folder = out.map_or_else(|| places.tmp.join(&g.name).join(log::stamp()), Path::to_path_buf);
    user::make_dirs(&folder, Some(me)).map_err(|e| Fault::Setup(format!("{}: {}", folder.display(), reason(&e))))?;
    let folder = fs::canonicalize(&folder).unwrap_or(folder);
    log::info(format!("FOLDER: {}", folder.display()));
    let kept = Kept::of(g, places, me)?;
    let overlay = places.overlay(g);
    let _ = fs::remove_file(&overlay);
    let gone = overlay.clone();
    let replay = [Replay::Run { argv: vec!["rm".into(), "-f".into(), overlay.clone().into()], bound: STOP }];
    let undo = move || {
        let _ = fs::remove_file(&gone);
    };
    let cleanup = guard::register_with(Stage::Host, "the run's overlay", &replay, undo).map_err(|e| unstarted("the run", &e))?;
    let (base, format): (&OsStr, &OsStr) = ("-b".as_ref(), "-F".as_ref());
    let provisioned = places.provisioned(g);
    let create: [&OsStr; 10] = [
        "qemu-img".as_ref(),
        "create".as_ref(),
        "-q".as_ref(),
        "-f".as_ref(),
        "qcow2".as_ref(),
        base,
        provisioned.as_os_str(),
        format,
        "qcow2".as_ref(),
        overlay.as_os_str(),
    ];
    log::section(&g.name, "boot");
    let what = For::Run { keep: kept.as_ref().map(|kept| kept.file.as_path()) };
    let up = host(&create, me).and_then(|()| boot(g, places, me, &overlay, &folder, what));
    match up {
        Ok(up) => Ok((up, kept, folder, cleanup)),
        Err(e) => {
            guard::undo_now(cleanup);
            Err(e)
        }
    }
}

/// List what `g`'s provision holds where no list is beside its record, as
/// beside one built before PRISM kept them: A fresh overlay holds what its
/// provision does. A list that is not made fails no run.
fn listed(up: &mut Up, g: &Guest, places: &Places, me: &User) {
    let list = places.packages(g);
    if list.exists() {
        return;
    }
    let made = up.ask(guest::PACKAGES).map_err(|e| e.to_string()).and_then(|packages| {
        fs::write(&list, format!("{packages}\n")).and_then(|()| user::give(&list, Some(me))).map_err(|e| format!("{}: {}", list.display(), reason(&e)))?;
        Ok(packages.lines().count())
    });
    match made {
        Ok(count) => log::info(format!("PACKAGES: {count}, in {}", list.display())),
        Err(why) => log::warn(format!("the provision's packages are not listed: {why}")),
    }
}

/// What a guest that is up gets ahead of its command: The proof of its
/// firewall where its network is closed, then what its runs keep and each
/// tree, and the port it is to reach. A lone file goes in whole at every run.
fn readied(up: &mut Up, g: &Guest, trees: &[Tree], kept: Option<&Kept>, reach: Option<u16>) -> Result<(), Fault> {
    if !g.run.network {
        match up.ask(guest::PROBE)? {
            said if said == guest::REFUSED => log::info("the guest's own firewall refuses what the guest sends"),
            said => return Err(Fault::Failed(format!("the guest's firewall is not up ({said}): {}", build_form(g)))),
        }
    }
    let (by_change, whole): (Vec<&Tree>, Vec<&Tree>) = trees.iter().partition(|tree| kept.is_some() && !matches!(tree.kind, Kind::Lone(_)));
    if let Some(kept) = kept {
        kept.stand(up, g, &by_change)?;
    }
    whole.into_iter().try_for_each(|tree| push(up, g, tree))?;
    reach.map_or(Ok(()), |reach| up.can_reach(reach))
}

/// Run a command in a fresh boot of `g`, or on the host beside one. The
/// command's lines come to the log as it prints them, and what the file names
/// comes back from a failed run as from a passed one. A failed run's guest
/// gives its journal too, which would go with the guest. A recording is under
/// way before the command starts. An error is a run that never reached its
/// command.
pub fn run(g: &Guest, places: &Places, me: &User, ask: &Ask) -> Result<Outcome, Fault> {
    let Sent { trees, git } = ask.push;
    let (mut up, kept, folder, cleanup) = fresh(g, places, me, ask.push, ask.out)?;
    listed(&mut up, g, places, me);
    let recorder = readied(&mut up, g, trees, kept.as_ref(), ask.reach).and_then(|()| ask.montauk.map(|words| Recording::start(&mut up, words, ask.armed, &folder)).transpose());
    let recorder = match recorder {
        Ok(recorder) => recorder,
        Err(e) => {
            up.down();
            guard::undo_now(cleanup);
            return Err(e);
        }
    };
    let bound = Duration::from_secs(g.run.bound.unsigned_abs());
    log::section(&g.name, "run");
    let command = match ask.beside {
        false => up.reaching(ask.reach, &g.command(ask.command, trees.first().map(|tree| tree.lands.as_str()), git)),
        true => Spawn::new(ask.command)
            .as_user(me)
            .env("PRISM_VM_SSH_PORT", up.port.to_string())
            .env("PRISM_VM_SSH_KEY", &up.key)
            .env("PRISM_VM_SSH_USER", ADMIN)
            .env("PRISM_VM_RUN", &folder)
            .env("PRISM_VM_GIT", git),
    };
    let ran = ran(command, bound);
    guard::halt_if_exiting();
    log::section(&g.name, "down");
    let guest_down = !up.qemu.running();
    let (mut pulled, mut journal, mut recording) = (Vec::new(), None, None);
    if guest_down {
        log::error(format!("the guest went down under the command; its console is {}", folder.join(guest::CONSOLE).display()));
    } else {
        recording = recorder.and_then(|recorder| recorder.finish(&mut up, &folder));
        pulled.extend(g.run.pull.iter().filter_map(|path| up.carry_out(path, &folder)));
        if ran.as_ref().is_ok_and(|ran| !ran.held()) {
            journal = up.journal(&folder);
        }
    }
    up.down();
    guard::undo_now(cleanup);
    let ran = ran.map_err(|e| Fault::Failed(format!("the command did not start: {e}")))?;
    Ok(Outcome { ended: ran.ended, timed_out: ran.timed_out, guest_down, folder, pulled, recording, journal })
}

/// A fresh boot of `g`, `push` in it as a run puts it, and a session in it,
/// as the image's own user, on the terminal PRISM holds, which reaches the
/// port `reach` of this box's as a run's command does.
pub fn shell(g: &Guest, places: &Places, me: &User, push: &Sent, reach: Option<u16>) -> Result<(), Fault> {
    let (mut up, kept, _, cleanup) = fresh(g, places, me, push, None)?;
    if let Err(e) = readied(&mut up, g, &push.trees, kept.as_ref(), reach) {
        up.down();
        guard::undo_now(cleanup);
        return Err(e);
    }
    let session = Spawn::new(guest::ssh(&up.key, up.port, reach, true)).as_user(me).terminal().run();
    guard::halt_if_exiting();
    up.down();
    guard::undo_now(cleanup);
    session.map(|_| ()).map_err(|e| Fault::Failed(format!("ssh did not start: {e}")))
}
