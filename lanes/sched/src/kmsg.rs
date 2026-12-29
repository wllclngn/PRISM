use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

use prism_core::Writes;
use prism_core::log;
use prism_core::user::{self, User};

pub const DEVICE: &str = "/dev/kmsg";

/// O_NONBLOCK on Linux, x86_64 and aarch64 alike.
const O_NONBLOCK: i32 = 0o4000;

/// The kernel log, read from where it stood when it was opened.
pub struct KernelLog {
    file: File,
    partial: Vec<u8>,
    /// The kernel's word of writes to a file that stands in for the device:
    /// The device says itself when it holds a record to read.
    writes: Option<Writes>,
}

impl KernelLog {
    /// Open the log at `path`, /dev/kmsg on the box, past every record
    /// already in it.
    pub fn open(path: &Path) -> io::Result<KernelLog> {
        let mut file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path)?;
        let writes = if file.metadata()?.file_type().is_char_device() { None } else { Some(Writes::to(&[path])?) };
        file.seek(SeekFrom::End(0))?;
        Ok(KernelLog { file, partial: Vec::new(), writes })
    }

    /// What reads ready once the kernel has logged past the last read, so a
    /// wait on it asks no clock.
    pub fn event(&self) -> BorrowedFd<'_> {
        self.writes.as_ref().map_or(self.file.as_fd(), Writes::event)
    }

    /// The messages logged since the last read, each without its record's
    /// prefix and continuation lines.
    pub fn read(&mut self) -> io::Result<Vec<String>> {
        if let Some(writes) = self.writes.as_mut() {
            writes.take();
        }
        let mut buf = [0u8; 8192];
        loop {
            match self.file.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => self.partial.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                // Records overwritten before they were read: The next read
                // returns the oldest one left.
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe => continue,
                Err(e) => return Err(e),
            }
        }
        let Some(end) = self.partial.iter().rposition(|&b| b == b'\n') else {
            return Ok(Vec::new());
        };
        let complete: Vec<u8> = self.partial.drain(..=end).collect();
        Ok(String::from_utf8_lossy(&complete)
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with(' '))
            .map(|line| line.split_once(';').map_or(line, |(_, msg)| msg).to_string())
            .collect())
    }
}

/// What a kernel message says about a sched_ext scheduler.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A stall the watchdog caught.
    Crash(String),
    /// sched_ext disabled its scheduler: `fault` when for a fault, not when
    /// unregistered from user space.
    Disabled { msg: String, fault: bool },
}

const CRASH: [&str; 2] = ["failed to run for", "runnable task stall"];
const FAULT: [&str; 3] = ["(runtime error)", "(timeout)", "errored"];

const PREFIX: &str = "sched_ext: ";
const STALLED: &str = "] failed to run for";

/// `msg` with the task a stall names, the kernel's `COMM[PID] failed to run
/// for`, hashed as montauk's --redact hashes a comm: comm# and the low 32
/// bits of FNV-1a 64 over the name's first 16 bytes. A message that names no
/// stalled task stands.
pub fn redact_task(msg: &str) -> String {
    let Some(end) = msg.find(STALLED) else { return msg.to_string() };
    let Some(open) = msg[..end].rfind('[') else { return msg.to_string() };
    let head = &msg[..open];
    // The kernel writes "sched_ext: OPS: COMM[PID] failed to run for", and an
    // ops name holds no ": ", so the name begins past the ops name's.
    let start = head
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.find(": "))
        .map_or_else(|| head.rfind(' ').map_or(0, |i| i + 1), |i| PREFIX.len() + i + 2);
    let hash = msg[start..open]
        .bytes()
        .take(16)
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    format!("{}comm#{:08x}{}", &msg[..start], hash as u32, &msg[open..])
}

pub fn classify(msg: &str) -> Option<Event> {
    if CRASH.iter().any(|p| msg.contains(p)) {
        return Some(Event::Crash(msg.trim().to_string()));
    }
    if msg.contains("disabled") && msg.contains("sched_ext") {
        let fault = FAULT.iter().any(|m| msg.contains(m));
        return Some(Event::Disabled { msg: msg.trim().to_string(), fault });
    }
    None
}

/// The kernel log watched across a run for a scheduler's ejection.
pub struct Watch {
    log: KernelLog,
    messages: Vec<String>,
    crash: Option<String>,
    disable: Option<String>,
    redact: bool,
}

/// A run's kernel messages, counted as the run's report gives them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub messages: usize,
    /// Those naming sched_ext, the scheduler or a kernel fault.
    pub relevant: usize,
    pub crashes: usize,
    pub zero_slices: usize,
    pub panics: usize,
}

impl Watch {
    pub fn open(path: &Path) -> io::Result<Watch> {
        Ok(Watch { log: KernelLog::open(path)?, messages: Vec::new(), crash: None, disable: None, redact: false })
    }

    /// The watch, its crash under `redact` naming no task: The task a stall
    /// names hashed as montauk's --redact hashes a comm. The messages it
    /// keeps and saves stay as the kernel wrote them.
    pub fn redacting(mut self, redact: bool) -> Watch {
        self.redact = redact;
        self
    }

    fn told(&self, msg: String) -> String {
        if self.redact { redact_task(&msg) } else { msg }
    }

    /// What reads ready once the kernel has logged past the last check.
    pub fn event(&self) -> BorrowedFd<'_> {
        self.log.event()
    }

    /// Read what the kernel logged since the last check: The first crash,
    /// once one is seen. A clean disable is kept and is no crash.
    pub fn check(&mut self) -> io::Result<Option<&str>> {
        for msg in self.log.read()? {
            if self.crash.is_none() {
                match classify(&msg) {
                    Some(Event::Crash(m)) => self.crash = Some(self.told(m)),
                    Some(Event::Disabled { msg: m, fault }) => {
                        if fault {
                            self.crash = Some(self.told(m.clone()));
                        }
                        self.disable = Some(m);
                    }
                    None => {}
                }
            }
            self.messages.push(msg);
        }
        Ok(self.crash.as_deref())
    }

    pub fn crash(&self) -> Option<&str> {
        self.crash.as_deref()
    }

    pub fn disable(&self) -> Option<&str> {
        self.disable.as_deref()
    }

    pub fn messages(&self) -> &[String] {
        &self.messages
    }

    /// The messages counted for the scheduler the kernel named, `ops`.
    pub fn summary(&self, ops: &str) -> Summary {
        let keywords = ["sched_ext", ops, "non-existent DSQ", "zero slice", "panic", "BUG:", "RIP:", "Oops", "Call Trace"];
        let relevant: Vec<&String> = self
            .messages
            .iter()
            .filter(|m| keywords.iter().any(|k| !k.is_empty() && m.contains(k)))
            .collect();
        let count = |pats: &[&str]| relevant.iter().filter(|m| pats.iter().any(|p| m.contains(p))).count();
        Summary {
            messages: self.messages.len(),
            relevant: relevant.len(),
            crashes: count(&["non-existent DSQ", "runtime error"]),
            zero_slices: count(&["zero slice"]),
            panics: count(&["panic", "BUG:", "RIP:"]),
        }
    }

    /// Read the rest, write every message to `path` (owned by `owner`) and
    /// say the summary in one line, or none when the kernel logged nothing.
    pub fn save(&mut self, path: &Path, ops: &str, owner: Option<&User>) -> io::Result<Summary> {
        self.check()?;
        let summary = self.summary(ops);
        if self.messages.is_empty() {
            log::info("dmesg: no new kernel messages");
            return Ok(summary);
        }
        let mut file = user::append_file(path, owner)?;
        file.write_all((self.messages.join("\n") + "\n").as_bytes())?;
        if summary.panics > 0 {
            log::error(format!("dmesg: KERNEL PANIC/BUG, see {}", path.display()));
        }
        if summary.crashes > 0 {
            log::warn(format!("dmesg: {} scheduler crash(es)", summary.crashes));
        }
        if summary.zero_slices > 0 {
            log::warn(format!("dmesg: {} zero-slice warning(s)", summary.zero_slices));
        }
        log::info(format!("dmesg: {} messages ({})", summary.messages, path.display()));
        Ok(summary)
    }
}

/// The marker montauk's digest leads with when a scheduler was ejected: The
/// scheduler, why it went, and the phase and the width it went in.
pub fn ejected_marker(scheduler: &str, reason: &str, phase: &str, cores: usize) -> String {
    format!(
        "montauk_scx_ejected{{scheduler=\"{}\",reason=\"{}\",phase=\"{}\",cores=\"{cores}\"}} 1",
        label_safe(scheduler),
        label_safe(reason),
        label_safe(phase)
    )
}

/// A Prometheus label value with no backslash, quote or newline, bounded.
fn label_safe(s: &str) -> String {
    s.replace('\\', " ").replace('"', "'").replace('\n', " ").trim().chars().take(160).collect()
}
