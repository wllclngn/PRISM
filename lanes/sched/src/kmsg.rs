use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;

use prism_core::Writes;
use prism_core::kmsg::{self, Event, Summary};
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
        Ok(kmsg::records(&String::from_utf8_lossy(&complete)).map(|(_, said)| said.to_string()).collect())
    }
}

/// The kernel log watched across a run for a scheduler's ejection.
pub struct Watch {
    log: KernelLog,
    messages: Vec<String>,
    crash: Option<String>,
    redact: bool,
}

impl Watch {
    pub fn open(path: &Path) -> io::Result<Watch> {
        Ok(Watch { log: KernelLog::open(path)?, messages: Vec::new(), crash: None, redact: false })
    }

    /// The watch, its crash under `redact` naming no task: The task a stall
    /// names hashed as montauk's --redact hashes a comm. The messages it
    /// keeps and saves stay as the kernel wrote them.
    pub fn redacting(mut self, redact: bool) -> Watch {
        self.redact = redact;
        self
    }

    fn told(&self, msg: String) -> String {
        if self.redact { kmsg::redact_task(&msg) } else { msg }
    }

    /// What reads ready once the kernel has logged past the last check.
    pub fn event(&self) -> BorrowedFd<'_> {
        self.log.event()
    }

    /// Read what the kernel logged since the last check: The first crash,
    /// once one is seen. A clean disable is no crash.
    pub fn check(&mut self) -> io::Result<Option<&str>> {
        for msg in self.log.read()? {
            if self.crash.is_none()
                && let Some(Event::Crash(m) | Event::Disabled { msg: m, fault: true }) = kmsg::classify(&msg)
            {
                self.crash = Some(self.told(m));
            }
            self.messages.push(msg);
        }
        Ok(self.crash.as_deref())
    }

    pub fn crash(&self) -> Option<&str> {
        self.crash.as_deref()
    }

    /// Read the rest, write every message to `path` (owned by `owner`) and
    /// say the summary in one line, or none when the kernel logged nothing.
    pub fn save(&mut self, path: &Path, ops: &str, owner: Option<&User>) -> io::Result<Summary> {
        self.check()?;
        let summary = kmsg::summary(&self.messages, ops);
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
