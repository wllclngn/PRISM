//! A guest: One machine a project's tests boot, written as a file in that
//! project's own tree. The file names the boot, Arch's cloud image with the
//! packages and steps that provision it, the machine, the disks that outlive
//! a run, whether the network is open in a run, the trees pushed in and what
//! comes back. A file may name a kernel in the image's place: It boots as it
//! is, nothing reaches into it, and what it says comes over its ports. This
//! module reads the file, holds it to a guest's rules and says what a boot
//! is made of: The steps of a provision and the digest that keys it,
//! cloud-init's seed, QEMU's command line and the words that reach the
//! guest over ssh. It starts nothing.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use prism_core::tools::quote;
use toml::{Table, Value};

use crate::sha256::Sha256;
use crate::{env_name, expand, mem_size, reason, tables, vfio};

/// The one image a guest boots: Arch's cloud image, as its mirror publishes
/// it with its checksum beside it.
pub const IMAGE_URL: &str = "https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2";
pub const IMAGE_FILE: &str = "Arch-Linux-x86_64-cloudimg.qcow2";
/// The image's own user, with sudo and no password: Who a provision's steps
/// run as, and a run's command where the file does not say root.
pub const ADMIN: &str = "arch";
/// The virtio port a guest says it is up on, and what it says there.
pub const READY_PORT: &str = "prism.ready";
pub const READY_WORD: &str = "up";
/// The file a boot's first serial port, the guest's console, is on the host.
pub const CONSOLE: &str = "console.log";
/// The file QEMU's own output goes to.
pub const QEMU_LOG: &str = "qemu.log";
/// The file a kernel's boot writes how it ended to.
pub const REAP: &str = "reap-reason";
/// What PRISM gives a kernel's command line ahead of the file's words: The
/// console on the first serial port.
pub const CONSOLE_ARG: &str = "console=ttyS0";
/// QEMU's name for the virtio-serial device a kernel guest's channels and
/// streams are ports of.
const CHANNELS: &str = "channels";
/// What the firewall's probe prints behind a firewall that refuses.
pub const REFUSED: &str = "errno 1";

const TOP_KEYS: [&str; 6] = ["name", "image", "kernel", "machine", "disk", "run"];
const IMAGE_KEYS: [&str; 4] = ["disk", "packages", "steps", "rebooted"];
const KERNEL_KEYS: [&str; 3] = ["image", "initramfs", "append"];
const MACHINE_KEYS: [&str; 9] = ["memory", "cpus", "sockets", "cores", "threads", "ports", "channels", "pin", "qemu"];
const DISK_KEYS: [&str; 6] = ["name", "size", "keep", "fresh", "fs", "iops"];
const RUN_KEYS: [&str; 9] = ["root", "network", "bound", "stall", "env", "into", "push", "pull", "qemu"];
/// What of [run] reaches into a guest, which one that boots a kernel has
/// none of.
const REACHES: [&str; 6] = ["root", "network", "env", "into", "push", "pull"];
/// The options PRISM gives the machine itself, which a file's own may not
/// give again.
const OWN_OPTIONS: [&str; 12] =
    ["-m", "-smp", "-cpu", "-enable-kvm", "-accel", "-serial", "-nic", "-netdev", "-net", "-display", "-daemonize", "-smbios"];
/// Those it gives a kernel's boot beside them.
const KERNEL_OPTIONS: [&str; 3] = ["-kernel", "-initrd", "-append"];

/// A file system the host makes on a disk: Its name in a guest's file, the
/// tool that makes it, that tool's words ahead of the disk's file and Arch's
/// package of the tool.
pub struct Mkfs {
    pub fs: &'static str,
    pub tool: &'static str,
    pub words: &'static [&'static str],
    pub package: &'static str,
}

const MKFS: [Mkfs; 2] = [
    Mkfs { fs: "ext4", tool: "mkfs.ext4", words: &["-F", "-q"], package: "e2fsprogs" },
    Mkfs { fs: "xfs", tool: "mkfs.xfs", words: &["-f", "-q"], package: "xfsprogs" },
];

/// What makes the file system `fs`, where PRISM makes it.
pub fn mkfs(fs: &str) -> Option<&'static Mkfs> {
    MKFS.iter().find(|made| made.fs == fs)
}
/// The variables PRISM sets for a run's command itself.
const OWN_ENV: [&str; 5] = ["PRISM_VM_GIT", "PRISM_VM_RUN", "PRISM_VM_SSH_KEY", "PRISM_VM_SSH_PORT", "PRISM_VM_SSH_USER"];
/// A serial port's file may not take the name of a file a boot writes.
const OWN_FILES: [&str; 2] = [CONSOLE, QEMU_LOG];
/// The serial ports a PC has, the console among them.
const SERIAL_PORTS: usize = 4;
/// Seconds a run's command gets where the file names no bound.
const BOUND: i64 = 3600;

/// The guest's own firewall, where the network is closed in a run: Every
/// packet the guest starts is dropped, and only ssh coming in, the replies
/// the host's own connections draw out and its address lease pass. QEMU's
/// restrict=on would cut the forwarded ssh port as well.
const FIREWALL: &str = "flush ruleset
table inet guard {
  chain input {
    type filter hook input priority 0; policy drop;
    iif \"lo\" accept
    ct state established,related accept
    ct state invalid drop
    udp sport 67 udp dport 68 accept
    tcp dport 22 accept
  }
  chain output {
    type filter hook output priority 0; policy drop;
    oif \"lo\" accept
    ct state established,related accept
    tcp sport 22 accept
    udp sport 68 udp dport 67 accept
  }
  chain forward {
    type filter hook forward priority 0; policy drop;
  }
}
";

/// Says whether the firewall is up: A datagram the guest sends is refused by
/// its own netfilter, so sendto fails with EPERM before any packet leaves,
/// where an open guest simply sends it. TCP cannot tell, since a SYN dropped
/// on its way out is sent again and connect times out either way.
pub const PROBE: &str = "python3 -c 'import socket
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.sendto(b\"x\", (\"192.0.2.1\", 9))
    print(\"sent\")
except OSError as e:
    print(\"errno\", e.errno)'";

/// The unit that says the guest is up: One line on PRISM's port once sshd
/// listens, on every boot.
const READY_UNIT: &str = "[Unit]
Description=Tell PRISM the guest is up
After=sshd.service dev-virtio\\x2dports-prism.ready.device
Requires=sshd.service
BindsTo=dev-virtio\\x2dports-prism.ready.device

[Service]
Type=oneshot
ExecStart=/bin/sh -c 'echo up > /dev/virtio-ports/prism.ready'

[Install]
WantedBy=multi-user.target
";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guest {
    /// What its images are kept under in PRISM's cache, and its hostname.
    pub name: String,
    /// The file it was read from.
    pub file: PathBuf,
    /// The image it boots and what a provision adds: Nothing of it where the
    /// guest boots a kernel.
    pub image: Image,
    /// The kernel it boots in the image's place.
    pub kernel: Option<Kernel>,
    pub machine: Machine,
    /// The disks after the first, each one that outlives runs and
    /// provisions: A kernel guest's, each one made for the run.
    pub disks: Vec<Disk>,
    pub run: Run,
}

/// A kernel booted as it is. Nothing reaches into such a guest: What it says
/// comes over its ports, and its run ends with QEMU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kernel {
    pub image: PathBuf,
    pub initramfs: Option<PathBuf>,
    /// The file's words of the kernel's command line, after PRISM's own.
    pub append: String,
}

/// The boot: Arch's cloud image and what a provision adds to it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Image {
    /// What its disk grows to, as qemu-img takes a size: Empty leaves the
    /// image's own.
    pub disk: String,
    pub packages: Vec<String>,
    /// Run in order on the first boot, as the image's own user.
    pub steps: Vec<String>,
    /// Run in order on the second boot, where the kernel an upgrade brought
    /// is the one that runs.
    pub rebooted: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Machine {
    /// As qemu's -m takes it.
    pub memory: String,
    pub cpus: i64,
    /// The topology, all three given or none.
    pub sockets: i64,
    pub cores: i64,
    pub threads: i64,
    /// The serial ports after the console, each the name of the file in the
    /// run's folder it is written to.
    pub ports: Vec<String>,
    /// A kernel guest's virtio-serial ports, each named as the guest names
    /// it and as the file in the run's folder it is written to.
    pub channels: Vec<String>,
    /// A kernel guest's virtio-serial ports whose files lie outside the
    /// run's folder, each as the guest names it with the file it is written
    /// to: What is too heavy to keep with a run. The file is its caller's
    /// to clear and to remove, and no key of a guest's file names one.
    pub streams: Vec<(String, PathBuf)>,
    /// Each vCPU of a kernel guest is held on a host CPU of its own before
    /// the guest runs.
    pub pin: bool,
    /// The machine's own options, in QEMU's words.
    pub qemu: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub name: String,
    /// What it is made at, where it is not there yet.
    pub size: String,
    /// Made for the run and removed with it, as a kernel guest's is, where
    /// an image's outlives its runs.
    pub fresh: bool,
    /// The file system the host makes on a fresh disk: Empty leaves it bare.
    pub fs: String,
    /// The operations a second a fresh disk is throttled to: 0 leaves it
    /// free.
    pub iops: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    /// The command starts as root, where it otherwise starts as the image's
    /// own user.
    pub root: bool,
    /// The network is open in a run, where the guest's own firewall
    /// otherwise refuses everything the guest starts.
    pub network: bool,
    /// Seconds the command gets, or a kernel's boot.
    pub bound: i64,
    /// Seconds no port's file of a kernel guest may go without growing once
    /// its console has started, before the guest is taken as frozen: 0
    /// never.
    pub stall: i64,
    pub env: Vec<(String, String)>,
    /// Where each tree lands, under its own name: Empty lands each at the
    /// path it has on the host.
    pub into: String,
    /// The trees pushed in, each a path on the host.
    pub push: Vec<PathBuf>,
    /// What comes back, each a path in the guest.
    pub pull: Vec<String>,
    /// The options a run's boot takes after the machine's own, in QEMU's
    /// words: A build's two boots take none of them.
    pub qemu: Vec<String>,
    /// The host's PCI devices those options give the guest, each by its
    /// address as sysfs writes it.
    pub given: Vec<String>,
}

/// One table of the file, each key one a guest has.
struct Section<'a> {
    table: &'a Table,
    at: &'a str,
}

impl<'a> Section<'a> {
    fn of(table: &'a Table, at: &'a str, known: &[&str]) -> Result<Section<'a>, String> {
        let mut extra: Vec<&str> = table.keys().map(String::as_str).filter(|k| !known.contains(k)).collect();
        extra.sort_unstable();
        if extra.is_empty() {
            return Ok(Section { table, at });
        }
        let keys = if extra.len() == 1 { "a key" } else { "keys" };
        Err(format!("{at} holds {keys} no guest has, {}: Its keys are {}", extra.join(", "), known.join(", ")))
    }

    fn wrong(&self, key: &str, v: &Value, kind: &str) -> String {
        format!("{} {key} = {v}: write it as {kind}", self.at)
    }

    fn text(&self, key: &str) -> Result<Option<String>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::String(s)) => Ok(Some(s.clone())),
            Some(v) => Err(self.wrong(key, v, "a string")),
        }
    }

    fn list(&self, key: &str) -> Result<Vec<String>, String> {
        match self.table.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| match v {
                    Value::String(s) => Ok(s.clone()),
                    _ => Err(self.wrong(key, v, "a string")),
                })
                .collect(),
            Some(v) => Err(self.wrong(key, v, "a list of strings")),
        }
    }

    fn int(&self, key: &str) -> Result<Option<i64>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::Integer(n)) => Ok(Some(*n)),
            Some(v) => Err(self.wrong(key, v, "a whole number")),
        }
    }

    fn flag(&self, key: &str) -> Result<Option<bool>, String> {
        match self.table.get(key) {
            None => Ok(None),
            Some(Value::Boolean(b)) => Ok(Some(*b)),
            Some(v) => Err(self.wrong(key, v, "true or false")),
        }
    }
}

/// The table `name` of `raw`, where it has one.
fn table<'a>(raw: &'a Table, name: &str) -> Result<Option<&'a Table>, String> {
    match raw.get(name) {
        None => Ok(None),
        Some(Value::Table(t)) => Ok(Some(t)),
        Some(_) => Err(format!("{name} is a table, written under [{name}]")),
    }
}

/// A size as qemu-img takes one: Digits, then K, M, G or T.
fn size(s: &str) -> bool {
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    digits > 0 && s.len() == digits + 1 && "KMGT".contains(&s[digits..])
}

/// A name PRISM makes a file or a host of: Letters, digits and dashes, with
/// a letter or a digit at each end.
fn plain(s: &str) -> bool {
    let edge = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric());
    s.len() <= 63 && edge(s.chars().next()) && edge(s.chars().next_back()) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// A package's name, which reaches the guest's shell as it is written.
fn package(s: &str) -> bool {
    !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || "@._+-".contains(c))
}

/// The bytes of a size qemu's -m takes, a bare number being megabytes.
pub fn memory_bytes(memory: &str) -> u64 {
    let digits = memory.bytes().take_while(u8::is_ascii_digit).count();
    let count: u64 = memory[..digits].parse().unwrap_or(u64::MAX);
    let shift = match memory[digits..].chars().next().map(|c| c.to_ascii_uppercase()) {
        Some('K') => 10,
        Some('G') => 30,
        Some('T') => 40,
        _ => 20,
    };
    count.saturating_mul(1 << shift)
}

/// The guest file at `path`, held to every rule a guest keeps, each path in
/// it that opens with ~ under `home` and each that is relative under the
/// file's own folder.
pub fn load(path: &Path, home: &Path) -> Result<Guest, String> {
    let at = path.display();
    let bytes = fs::read(path).map_err(|e| format!("guest {at}: {}", reason(&e)))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("guest {at} is not valid TOML: {e}"))?;
    let file = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    parse(&text, &file, home).map_err(|e| format!("guest {at}: {e}"))
}

/// Whether the file at `path` names a kernel to boot: Not so for one that
/// cannot be read, which the form it was given to says.
pub fn boots_kernel(path: &Path) -> bool {
    let raw = fs::read_to_string(path).ok().and_then(|text| text.parse::<Table>().ok());
    raw.is_some_and(|raw| matches!(raw.get("kernel"), Some(Value::Table(_))))
}

/// The guest `text` writes, as the file at `file` would.
pub fn parse(text: &str, file: &Path, home: &Path) -> Result<Guest, String> {
    let raw: Table = toml::from_str(text).map_err(|e| format!("It is not valid TOML: {}", e.to_string().trim_end()))?;
    // A ticket's kernels are a list of tables, and a guest's is one.
    if ["ticket", "scheduler", "expect"].iter().any(|key| raw.contains_key(*key)) || matches!(raw.get("kernel"), Some(Value::Array(_))) {
        return Err("It is a ticket, and this form boots a guest file".into());
    }
    let top = Section::of(&raw, "The file", &TOP_KEYS)?;
    let name = top.text("name")?.ok_or("No name is given: name = \"...\" is what its images are kept under and its hostname")?;
    if !plain(&name) {
        return Err(format!("name = \"{name}\": A name is letters, digits and dashes, 63 at most, with no dash at either end"));
    }
    let dir = file.parent().unwrap_or(Path::new("."));
    let kernel = table(&raw, "kernel")?.map(|raw| kernel_of(raw, dir, home)).transpose()?;
    let image = match (table(&raw, "image")?, &kernel) {
        (Some(_), Some(_)) => return Err("[image] and [kernel] are both given: A guest boots one of the two".into()),
        (Some(raw), None) => image_of(raw)?,
        (None, Some(_)) => Image::default(),
        (None, None) => return Err("No [image] is given, and no [kernel]: One of the two is what boots".into()),
    };
    let boots = kernel.is_some();
    let machine = machine_of(table(&raw, "machine")?.ok_or("No [machine] is given: Its memory and its CPUs")?, boots)?;
    let disks = tables(&raw, "disk")?.into_iter().map(|raw| disk_of(raw, boots)).collect::<Result<Vec<_>, _>>()?;
    for (i, disk) in disks.iter().enumerate() {
        if disks[..i].iter().any(|other| other.name == disk.name) {
            return Err(format!("Two disks are named {}", disk.name));
        }
    }
    let empty = Table::new();
    let run = run_of(table(&raw, "run")?.unwrap_or(&empty), dir, home, boots)?;
    if let Some(port) = machine.ports.iter().find(|port| run.pull.iter().any(|path| path.rsplit('/').next() == Some(port.as_str()))) {
        return Err(format!("[run] pull and [machine] ports both write {port} in the run's folder"));
    }
    Ok(Guest { name, file: file.to_path_buf(), image, kernel, machine, disks, run })
}

fn kernel_of(raw: &Table, dir: &Path, home: &Path) -> Result<Kernel, String> {
    let s = Section::of(raw, "[kernel]", &KERNEL_KEYS)?;
    let path = |key: &str| match s.text(key)?.map(|text| expand(&text, home)) {
        Some(path) if path.is_empty() => Err(format!("[kernel] {key} is an empty path")),
        Some(path) => Ok(Some(dir.join(path))),
        None => Ok(None),
    };
    let image = path("image")?.ok_or("[kernel] gives no image: The kernel that boots, such as image = \"bzImage\"")?;
    Ok(Kernel { image, initramfs: path("initramfs")?, append: s.text("append")?.unwrap_or_default().trim().to_string() })
}

/// Names as a sentence lists them: a, b and c.
fn listed(names: &[&str]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => names.concat(),
    }
}

fn image_of(raw: &Table) -> Result<Image, String> {
    let s = Section::of(raw, "[image]", &IMAGE_KEYS)?;
    let image = Image {
        disk: s.text("disk")?.unwrap_or_default(),
        packages: s.list("packages")?,
        steps: s.list("steps")?,
        rebooted: s.list("rebooted")?,
    };
    if !image.disk.is_empty() && !size(&image.disk) {
        return Err(format!("[image] disk = \"{}\": A size is digits and one of K, M, G or T, such as 30G", image.disk));
    }
    if let Some(bad) = image.packages.iter().find(|p| !package(p)) {
        return Err(format!("[image] packages holds \"{bad}\", which is no package's name"));
    }
    if image.steps.iter().chain(&image.rebooted).any(|step| step.trim().is_empty()) {
        return Err("[image] holds an empty step".into());
    }
    Ok(image)
}

/// The machine `raw` writes, of a guest that boots a `kernel` or an image.
fn machine_of(raw: &Table, kernel: bool) -> Result<Machine, String> {
    let s = Section::of(raw, "[machine]", &MACHINE_KEYS)?;
    let m = Machine {
        memory: s.text("memory")?.ok_or("[machine] gives no memory: Write it as qemu's -m takes it, such as memory = \"8G\"")?,
        cpus: s.int("cpus")?.ok_or("[machine] gives no cpus")?,
        sockets: s.int("sockets")?.unwrap_or(0),
        cores: s.int("cores")?.unwrap_or(0),
        threads: s.int("threads")?.unwrap_or(0),
        ports: s.list("ports")?,
        channels: s.list("channels")?,
        streams: Vec::new(),
        pin: s.flag("pin")?.unwrap_or(false),
        qemu: s.list("qemu")?,
    };
    if !kernel && (raw.contains_key("channels") || raw.contains_key("pin")) {
        return Err("[machine] channels and pin go with a [kernel]: An image's guest is reached over ssh, and its vCPUs are the host's to place".into());
    }
    if !mem_size(&m.memory) {
        return Err(format!("[machine] memory = \"{}\": Write it as qemu's -m takes it, such as 8G or 8192M", m.memory));
    }
    if m.cpus < 1 {
        return Err(format!("[machine] cpus = {}: A guest has one CPU or more", m.cpus));
    }
    let shape = [m.sockets, m.cores, m.threads];
    if shape != [0, 0, 0] {
        if shape.iter().any(|&n| n < 1) {
            return Err("[machine] gives part of a topology: sockets, cores and threads go together, each 1 or more".into());
        }
        if m.sockets.checked_mul(m.cores).and_then(|n| n.checked_mul(m.threads)) != Some(m.cpus) {
            return Err(format!(
                "[machine] cpus = {} is not {} sockets of {} cores of {} threads",
                m.cpus, m.sockets, m.cores, m.threads
            ));
        }
    }
    if m.ports.len() >= SERIAL_PORTS {
        return Err(format!("[machine] ports names {} serial ports: A PC has {SERIAL_PORTS}, and the first is the console", m.ports.len()));
    }
    let own: Vec<&str> = OWN_FILES.iter().copied().chain(kernel.then_some(REAP)).collect();
    let written = || m.ports.iter().map(|port| ("ports", port)).chain(m.channels.iter().map(|channel| ("channels", channel)));
    for (i, (key, file)) in written().enumerate() {
        let named = !file.is_empty() && !file.starts_with('.') && file.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if !named || own.contains(&file.as_str()) || written().take(i).any(|(_, other)| other == file) {
            return Err(format!(
                "[machine] {key} holds \"{file}\": Each is the name of a file of its own in the run's folder, and {} are the boot's",
                listed(&own)
            ));
        }
    }
    if let Some(net) = m.qemu.iter().find(|word| kernel && ["-nic", "-netdev", "-net"].contains(&word.as_str())) {
        return Err(format!("[machine] qemu holds {net}: Nothing reaches into a guest that boots a kernel, and it has no network"));
    }
    let given: Vec<&str> = OWN_OPTIONS.iter().copied().chain(KERNEL_OPTIONS.iter().copied().filter(|_| kernel)).collect();
    if let Some(own) = m.qemu.iter().find(|word| given.contains(&word.as_str())) {
        return Err(format!("[machine] qemu holds {own}, which PRISM gives the machine itself: {}", given.join(", ")));
    }
    if !matches!(vfio::devices(&m.qemu), Ok(devices) if devices.is_empty()) {
        let place = match kernel {
            true => "PRISM gives one to the run of an [image] alone",
            false => "Its place is [run] qemu, which a run takes and a build's two boots do not",
        };
        return Err(format!("[machine] qemu gives the guest a device of the host's: {place}"));
    }
    Ok(m)
}

/// The disk `raw` writes: One that outlives its runs, or a `kernel` guest's,
/// made for the run.
fn disk_of(raw: &Table, kernel: bool) -> Result<Disk, String> {
    let s = Section::of(raw, "[[disk]]", &DISK_KEYS)?;
    let name = s.text("name")?.ok_or("[[disk]] gives no name")?;
    if !plain(&name) || ["provisioned", "run"].contains(&name.as_str()) {
        return Err(format!("[[disk]] name = \"{name}\": A name is letters, digits and dashes, and provisioned and run are the guest's own disks"));
    }
    let at = format!("[[disk]] {name}");
    let disk_size = s.text("size")?.ok_or_else(|| format!("{at} gives no size"))?;
    if !size(&disk_size) {
        return Err(format!("{at} size = \"{disk_size}\": A size is digits and one of K, M, G or T, such as 40G"));
    }
    let (keep, fresh, fs, iops) = (s.flag("keep")?, s.flag("fresh")?, s.text("fs")?, s.int("iops")?);
    if !kernel {
        if keep != Some(true) {
            return Err(format!("{at}: A second disk is one that outlives runs and provisions, said with keep = true"));
        }
        if fresh.is_some() || fs.is_some() || iops.is_some() {
            return Err(format!("{at}: fresh, fs and iops go with a [kernel]'s disk, and an image's second disk outlives its runs"));
        }
        return Ok(Disk { name, size: disk_size, fresh: false, fs: String::new(), iops: 0 });
    }
    if fresh != Some(true) || keep.is_some() {
        return Err(format!("{at}: A kernel guest's disk is made for the run and removed with it, said with fresh = true"));
    }
    if let Some(other) = fs.as_deref().filter(|fs| mkfs(fs).is_none()) {
        return Err(format!("{at} fs = \"{other}\": The file systems PRISM makes on a disk are {}", listed(&MKFS.map(|made| made.fs))));
    }
    if let Some(n) = iops.filter(|n| *n < 1) {
        return Err(format!("{at} iops = {n}: The operations a second it is throttled to, 1 or more"));
    }
    Ok(Disk { name, size: disk_size, fresh: true, fs: fs.unwrap_or_default(), iops: iops.unwrap_or(0) })
}

/// The run `raw` writes: A command's in an image's guest, or the boot of a
/// `kernel`, which nothing reaches into.
fn run_of(raw: &Table, dir: &Path, home: &Path, kernel: bool) -> Result<Run, String> {
    let s = Section::of(raw, "[run]", &RUN_KEYS)?;
    let reaching: Vec<&str> = REACHES.iter().copied().filter(|key| kernel && raw.contains_key(*key)).collect();
    if !reaching.is_empty() {
        return Err(format!("[run] names {}: Nothing reaches into a guest that boots a kernel, and its [run] names bound and stall alone", listed(&reaching)));
    }
    if kernel && raw.contains_key("qemu") {
        return Err("[run] qemu goes with an [image]: Every boot of a kernel takes [machine] qemu".into());
    }
    let qemu = s.list("qemu")?;
    if let Some(own) = qemu.iter().find(|word| OWN_OPTIONS.contains(&word.as_str())) {
        return Err(format!("[run] qemu holds {own}, which PRISM gives the machine itself: {}", OWN_OPTIONS.join(", ")));
    }
    let given = vfio::devices(&qemu).map_err(|why| format!("[run] qemu holds {why}"))?;
    let stall = s.int("stall")?;
    if !kernel && stall.is_some() {
        return Err("[run] stall goes with a [kernel]: An image's run ends with its command".into());
    }
    if let Some(n) = stall.filter(|n| *n < 1) {
        return Err(format!("[run] stall = {n}: The seconds no port's file may go without growing, 1 or more"));
    }
    let mut env = Vec::new();
    match raw.get("env") {
        None => {}
        Some(Value::Table(pairs)) => {
            for (key, value) in pairs {
                let Value::String(value) = value else {
                    return Err(s.wrong(&format!("env.{key}"), value, "a string"));
                };
                if !env_name(key) || OWN_ENV.contains(&key.as_str()) {
                    return Err(format!("[run] env names {key}: A variable's name is letters, digits and _, and PRISM sets {} itself", OWN_ENV.join(", ")));
                }
                env.push((key.clone(), value.clone()));
            }
        }
        Some(v) => return Err(s.wrong("env", v, "a table of strings, as in env = { NAME = \"value\" }")),
    }
    env.sort();
    let run = Run {
        root: s.flag("root")?.unwrap_or(false),
        network: s.flag("network")?.unwrap_or(false),
        bound: s.int("bound")?.unwrap_or(BOUND),
        stall: stall.unwrap_or(0),
        env,
        into: s.text("into")?.unwrap_or_default().trim_end_matches('/').to_string(),
        push: s
            .list("push")?
            .iter()
            .map(|tree| match expand(tree, home) {
                path if path.is_empty() => Err("[run] push holds an empty path".to_string()),
                path => Ok(dir.join(path)),
            })
            .collect::<Result<_, _>>()?,
        pull: s.list("pull")?.iter().map(|path| path.trim_end_matches('/').to_string()).collect(),
        qemu,
        given,
    };
    if run.bound < 1 {
        let whose = if kernel { "boot" } else { "command" };
        return Err(format!("[run] bound = {}: The seconds the {whose} gets, 1 or more", run.bound));
    }
    if !run.into.is_empty() && !run.into.starts_with('/') {
        return Err(format!("[run] into = \"{}\": A folder in the guest, from its root", run.into));
    }
    for (i, path) in run.pull.iter().enumerate() {
        let name = path.rsplit('/').next().unwrap_or_default();
        if !path.starts_with('/') || name.is_empty() || name == "." || name == ".." {
            return Err(format!("[run] pull holds \"{path}\": A path in the guest, from its root"));
        }
        if run.pull[..i].iter().any(|other| other.rsplit('/').next() == Some(name)) || OWN_FILES.contains(&name) {
            return Err(format!("[run] pull holds two things that land as {name} in the run's folder"));
        }
    }
    Ok(run)
}

/// The steps of a provision, each what runs in the guest as the image's own
/// user: Those of the first boot, and those of the second.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub first: Vec<String>,
    pub second: Vec<String>,
}

/// What a line of the log names a step by: Its first line, cut where it is
/// long.
pub fn said(step: &str) -> String {
    let line = step.trim().lines().next().unwrap_or_default();
    match line.char_indices().nth(100) {
        Some((cut, _)) => format!("{}...", &line[..cut]),
        None => line.to_string(),
    }
}

/// cloud-init's user-data for a provision's boots: The key that opens the
/// image's own user to PRISM, and the unit that says the guest is up.
pub fn user_data(public_key: &str) -> String {
    let unit: String = READY_UNIT.lines().map(|line| format!("      {line}\n")).collect();
    format!(
        "#cloud-config\nssh_authorized_keys:\n  - {public_key}\nwrite_files:\n  - path: /etc/systemd/system/prism-ready.service\n    content: |\n{unit}runcmd:\n  - systemctl daemon-reload\n  - systemctl enable prism-ready.service\n  - systemctl start sshd.service\n  - systemctl start prism-ready.service\n"
    )
}

/// What says whether `path` of the guest holds anything, by its status.
pub fn holds(path: &str) -> String {
    format!("sudo test -e {}", quote(path))
}

/// What packs `path` of the guest to stdout, whoever owns it, under its own
/// name.
pub fn pack(path: &str) -> String {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let folder = if folder.is_empty() { "/" } else { folder };
    format!("sudo tar -C {} -cf - {}", quote(folder), quote(name))
}

/// What lists the guest's packages, each on a line with its version.
pub const PACKAGES: &str = "pacman -Q";

/// How many packages two of `PACKAGES`'s lists do not hold alike: One in a
/// single list, or in both at two versions.
pub fn packages_apart(before: &str, after: &str) -> usize {
    fn listed(text: &str) -> BTreeMap<&str, &str> {
        text.lines().filter_map(|line| line.trim().split_once(' ')).collect()
    }
    let (before, after) = (listed(before), listed(after));
    before.iter().filter(|(name, version)| after.get(*name) != Some(*version)).count() + after.keys().filter(|name| !before.contains_key(*name)).count()
}

/// What prints the guest's journal of the boot it is in, what journald still
/// holds unwritten put down first.
pub const JOURNAL: &str = "sudo journalctl --sync >/dev/null 2>&1; sudo journalctl --boot --no-pager --output=short-precise";
/// The file a run that did not hold keeps its guest's journal in.
pub const JOURNAL_FILE: &str = "journal.txt";

/// The words that reach the guest as its image's own user: ssh by PRISM's
/// key on the forwarded port, with nothing of the user's own configuration
/// and no host key kept, since every boot is a new host there. With
/// `terminal` it is a session to type in.
pub fn ssh(key: &Path, port: u16, terminal: bool) -> Vec<OsString> {
    let mut words: Vec<OsString> = vec!["ssh".into(), "-F".into(), "/dev/null".into(), "-i".into(), key.into(), "-p".into(), port.to_string().into()];
    let options = [
        "StrictHostKeyChecking=no",
        "UserKnownHostsFile=/dev/null",
        "LogLevel=ERROR",
        "ConnectTimeout=10",
        "IdentitiesOnly=yes",
        "ServerAliveInterval=15",
        "ServerAliveCountMax=4",
    ];
    for option in options {
        words.extend(["-o".into(), option.into()]);
    }
    if terminal {
        words.push("-t".into());
    } else {
        words.extend(["-o".into(), "BatchMode=yes".into()]);
    }
    words.push(format!("{ADMIN}@127.0.0.1").into());
    words
}

/// What one boot is made of beyond the guest's file.
pub struct Boot<'a> {
    /// The disk it boots and writes.
    pub disk: &'a Path,
    /// The files of the disks that outlive runs, in the file's order.
    pub kept: &'a [PathBuf],
    /// Where the console, the serial ports and QEMU's own output land, and
    /// what {run} names in the file's own options.
    pub folder: &'a Path,
    /// The host's port that reaches the guest's sshd.
    pub ssh_port: u16,
    /// The descriptor QEMU inherits for the guest to say it is up on.
    pub ready_fd: i32,
    /// The port cloud-init's seed is served on, for a provision's boots.
    pub seed_port: Option<u16>,
    /// A run's boot, which takes the file's [run] options after its
    /// machine's: A provision's two take none.
    pub run: bool,
}

/// What a kernel's boot is made of beyond the guest's file.
pub struct KernelBoot<'a> {
    /// The files of the disks made for the run, in the file's order.
    pub disks: &'a [PathBuf],
    /// Where the console, the ports and QEMU's own output land, and what
    /// {run} names in the file's own options.
    pub folder: &'a Path,
    /// The descriptor QEMU inherits for its monitor.
    pub monitor_fd: i32,
}

/// A path inside one of QEMU's comma-separated options.
fn comma(path: &Path) -> String {
    path.to_string_lossy().replace(',', ",,")
}

impl Guest {
    /// The packages a provision installs: The file's, and the firewall's
    /// where the network is closed in a run.
    pub fn packages(&self) -> Vec<String> {
        let mut packages = self.image.packages.clone();
        if !self.run.network && !packages.iter().any(|p| p == "nftables") {
            packages.push("nftables".into());
        }
        packages
    }

    /// The steps of its provision. The first boot waits out cloud-init,
    /// installs what the image lacks, runs the file's steps, raises the
    /// firewall for the boots after it and turns cloud-init off. The second
    /// proves the firewall where there is one and runs the file's steps for
    /// it. An install is a whole upgrade, the keyring first: The image is
    /// kept, and an upgrade's packages are signed by keys newer than an old
    /// image's. A firewall raised at boot keeps the image's sshd from
    /// starting unless systemd-time-wait-sync is masked: sshd is ordered
    /// after a time sync the firewall refuses.
    pub fn plan(&self) -> Plan {
        let mut first = vec!["sudo cloud-init status --wait >/dev/null; test $? -ne 1".to_string()];
        let packages = self.packages().join(" ");
        if !packages.is_empty() {
            first.push(format!(
                "pacman -Q {packages} >/dev/null 2>&1 || {{ sudo pacman -Sy --noconfirm --needed archlinux-keyring && sudo pacman -Su --noconfirm --needed {packages}; }}"
            ));
        }
        first.extend(self.image.steps.iter().cloned());
        let mut second = Vec::new();
        if !self.run.network {
            first.push(format!("sudo tee /etc/nftables.conf >/dev/null <<'NFT'\n{FIREWALL}NFT"));
            first.push(
                "sudo systemctl mask systemd-time-wait-sync.service >/dev/null 2>&1 && sudo systemctl enable nftables.service >/dev/null 2>&1".into(),
            );
            second.push(format!(
                "said=$({PROBE}); test \"$said\" = '{REFUSED}' || {{ echo \"the firewall refuses nothing the guest sends: $said\" >&2; exit 1; }}"
            ));
        }
        first.push("sudo touch /etc/cloud/cloud-init.disabled".into());
        second.extend(self.image.rebooted.iter().cloned());
        Plan { first, second }
    }

    /// What its provision is keyed by: Everything that goes into the image,
    /// the published image by its checksum, PRISM's key, the disk's size,
    /// the disks its steps find beside it and every step as it is written,
    /// so a change to any of them makes the provision on disk a stale one.
    pub fn digest(&self, image_sha: &str, public_key: &str) -> String {
        let plan = self.plan();
        let mut hash = Sha256::default();
        let mut put = |tag: &str, value: &str| hash.update(format!("{tag} {} {value}\n", value.len()).as_bytes());
        put("form", "1");
        put("image", image_sha);
        put("name", &self.name);
        put("disk", &self.image.disk);
        put("seed", &user_data(public_key));
        for disk in &self.disks {
            put("kept", &disk.name);
        }
        for step in &plan.first {
            put("first", step);
        }
        for step in &plan.second {
            put("second", step);
        }
        hash.hex()[..16].to_string()
    }

    /// cloud-init's meta-data for a provision's boots.
    pub fn meta_data(&self) -> String {
        format!("instance-id: prism-{0}\nlocal-hostname: {0}\n", self.name)
    }

    /// QEMU's command line for one boot: KVM with the host's CPU, the disks,
    /// one forwarded port for ssh and nothing shared, the console and each
    /// further serial port in a file of the run's folder, PRISM's port for
    /// the guest to say it is up on, and then the file's own options, a
    /// run's after the machine's where the boot is a run's.
    pub fn qemu(&self, boot: &Boot) -> Vec<OsString> {
        let m = &self.machine;
        let own: Vec<&String> = m.qemu.iter().chain(self.run.qemu.iter().filter(|_| boot.run)).collect();
        let mut words: Vec<String> = ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", &m.memory, "-smp", &self.smp()].map(String::from).to_vec();
        for disk in std::iter::once(boot.disk).chain(boot.kept.iter().map(PathBuf::as_path)) {
            words.extend(["-drive".into(), format!("file={},if=virtio,format=qcow2", comma(disk))]);
        }
        words.extend(["-nic".into(), format!("user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:{}-:22", boot.ssh_port)]);
        words.extend(["-display".into(), "none".into()]);
        if !own.iter().any(|word| word.as_str() == "-vga") {
            words.extend(["-vga".into(), "none".into()]);
        }
        words.extend(self.serials(boot.folder));
        words.extend(["-device".into(), "virtio-serial-pci".into()]);
        words.extend(["-chardev".into(), format!("socket,id=ready,fd={}", boot.ready_fd)]);
        words.extend(["-device".into(), format!("virtserialport,chardev=ready,name={READY_PORT}")]);
        words.push("-no-reboot".into());
        if let Some(port) = boot.seed_port {
            words.extend(["-smbios".into(), format!("type=1,serial=ds=nocloud;s=http://10.0.2.2:{port}/")]);
        }
        let folder = boot.folder.to_string_lossy();
        words.extend(own.iter().map(|word| word.replace("{run}", &folder)));
        words.into_iter().map(OsString::from).collect()
    }

    /// The bytes a run's QEMU locks: The guest's memory and a margin, where
    /// the run gives the guest a device of the host's, which pins all of it.
    /// None where it gives none.
    pub fn locked(&self) -> Option<u64> {
        (!self.run.given.is_empty()).then(|| memory_bytes(&self.machine.memory).saturating_add(vfio::MARGIN))
    }

    /// QEMU's -smp: The CPUs, in the file's topology where it gives one.
    fn smp(&self) -> String {
        let m = &self.machine;
        match m.sockets {
            0 => m.cpus.to_string(),
            _ => format!("{},sockets={},cores={},threads={}", m.cpus, m.sockets, m.cores, m.threads),
        }
    }

    /// QEMU's words for the serial ports: The console, then each of the
    /// file's, every one a file in `folder`.
    fn serials(&self, folder: &Path) -> Vec<String> {
        let ports = self.machine.ports.iter().enumerate().map(|(i, port)| (format!("port{i}"), port.as_str()));
        std::iter::once(("console".to_string(), CONSOLE))
            .chain(ports)
            .flat_map(|(id, file)| ["-chardev".into(), format!("file,id={id},path={}", comma(&folder.join(file))), "-serial".into(), format!("chardev:{id}")])
            .collect()
    }

    /// The files of the run's folder a kernel's boot writes what the guest
    /// says to: The console first, then each port and each channel.
    pub fn written(&self) -> Vec<&str> {
        let m = &self.machine;
        std::iter::once(CONSOLE).chain(m.ports.iter().map(String::as_str)).chain(m.channels.iter().map(String::as_str)).collect()
    }

    /// QEMU's command line for the boot of `kernel`: KVM with the host's
    /// CPU, on a q35 unless the file names a machine, with no device PRISM
    /// or the file does not name, started stopped with its monitor on the
    /// descriptor PRISM hands it. Each disk is on virtio-blk past the
    /// host's cache, with an I/O thread of its own and a queue a vCPU; the
    /// console, each port and each channel is a file of the run's folder,
    /// and each stream the file it names; then the kernel with its words,
    /// and the file's own options.
    pub fn kernel_qemu(&self, kernel: &Kernel, boot: &KernelBoot) -> Vec<OsString> {
        let m = &self.machine;
        let mut words: Vec<String> = vec!["qemu-system-x86_64".into()];
        if !m.qemu.iter().any(|word| word == "-machine" || word == "-M") {
            words.extend(["-machine".into(), "q35".into()]);
        }
        words.extend(["-enable-kvm", "-cpu", "host", "-m", &m.memory, "-smp", &self.smp(), "-nodefaults", "-display", "none", "-no-reboot", "-S"].map(String::from));
        // -qmp is the monitor's option on every QEMU: 11.1 deprecates -mon.
        words.extend(["-chardev".into(), format!("socket,id=monitor,fd={}", boot.monitor_fd), "-qmp".into(), "chardev:monitor".into()]);
        for (i, (disk, file)) in self.disks.iter().zip(boot.disks).enumerate() {
            let throttle = match disk.iops {
                0 => String::new(),
                n => format!(",throttling.iops-total={n}"),
            };
            words.extend([
                "-object".into(),
                format!("iothread,id=io{i}"),
                "-drive".into(),
                format!("id=disk{i},file={},format=raw,if=none,cache=none,aio=native{throttle}", comma(file)),
                "-device".into(),
                format!("virtio-blk-pci,drive=disk{i},iothread=io{i},num-queues={}", m.cpus),
            ]);
        }
        words.extend(self.serials(boot.folder));
        if !m.channels.is_empty() || !m.streams.is_empty() {
            words.extend(["-device".into(), format!("virtio-serial-pci,id={CHANNELS}")]);
        }
        for (i, channel) in m.channels.iter().enumerate() {
            words.extend([
                "-chardev".into(),
                format!("file,id=channel{i},path={}", comma(&boot.folder.join(channel))),
                "-device".into(),
                format!("virtserialport,bus={CHANNELS}.0,chardev=channel{i},name={channel}"),
            ]);
        }
        for (i, (name, file)) in m.streams.iter().enumerate() {
            words.extend([
                "-chardev".into(),
                format!("file,id=stream{i},path={}", comma(file)),
                "-device".into(),
                format!("virtserialport,bus={CHANNELS}.0,chardev=stream{i},name={name}"),
            ]);
        }
        words.extend(["-kernel".into(), kernel.image.to_string_lossy().into_owned()]);
        if let Some(initramfs) = &kernel.initramfs {
            words.extend(["-initrd".into(), initramfs.to_string_lossy().into_owned()]);
        }
        words.extend(["-append".into(), format!("{CONSOLE_ARG} {}", kernel.append).trim_end().to_string()]);
        let folder = boot.folder.to_string_lossy();
        words.extend(m.qemu.iter().map(|word| word.replace("{run}", &folder)));
        words.into_iter().map(OsString::from).collect()
    }

    /// Where the tree at `source` lands in the guest: Under the folder the
    /// file names, by its own name, or at the path it has on the host.
    pub fn lands(&self, source: &Path) -> Result<String, String> {
        let whole = source.to_str().ok_or_else(|| format!("{} is not UTF-8, and a guest's path is", source.display()))?;
        if self.run.into.is_empty() {
            return Ok(whole.to_string());
        }
        match source.file_name().and_then(|name| name.to_str()) {
            Some(name) => Ok(format!("{}/{name}", self.run.into)),
            None => Err(format!("{whole} has no name to land under {}", self.run.into)),
        }
    }

    /// What unpacks a tree's archive, read on stdin, at `lands`: Its files
    /// owned by whoever the run's command starts as. A lone file's archive
    /// unpacks into the folder it lands in.
    pub fn unpack(&self, lands: &str, lone: bool) -> String {
        let folder = match lone {
            true => lands.rsplit_once('/').map_or("/", |(folder, _)| if folder.is_empty() { "/" } else { folder }),
            false => lands,
        };
        let mut line = format!("sudo mkdir -p {0} && sudo tar --no-same-owner -xf - -C {0}", quote(folder));
        if !self.run.root {
            let whole = if lone { "" } else { "-R " };
            line.push_str(&format!(" && sudo chown {whole}{ADMIN}: {}", quote(lands)));
        }
        line
    }

    /// The run's command as the guest's shell takes it: Started in `start`,
    /// as root where the file says so, with the file's variables and the
    /// pushed tree's commit in its environment.
    pub fn command(&self, words: &[String], start: Option<&str>, git: &str) -> String {
        let mut line = start.map(|dir| format!("cd {} && ", quote(dir))).unwrap_or_default();
        if self.run.root {
            line.push_str("sudo ");
        }
        line.push_str("env");
        let own = ("PRISM_VM_GIT".to_string(), git.to_string());
        for (key, value) in self.run.env.iter().chain(std::iter::once(&own)) {
            line.push(' ');
            line.push_str(&quote(&format!("{key}={value}")));
        }
        for word in words {
            line.push(' ');
            line.push_str(&quote(word));
        }
        line
    }
}
