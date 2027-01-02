//! The kernel's log as PRISM reads it: A record's form, what a message says
//! of a sched_ext scheduler, and what the kernel prints when something is
//! wrong with it. The box's log is watched at its device and a guest's comes
//! back as a file, and both are read here.

/// A record of /dev/kmsg past its head, with the microseconds the head
/// stamps it at: None for a line that opens no record.
pub fn record(line: &str) -> Option<(u64, &str)> {
    let digits = |text: &'_ str| -> Option<usize> {
        let n = text.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then_some(n)
    };
    let level = digits(line)?;
    let rest = line[level..].strip_prefix(',')?;
    let rest = rest[digits(rest)?..].strip_prefix(',')?;
    let stamp = digits(rest)?;
    let (_, said) = rest[stamp..].strip_prefix(',')?.split_once(';')?;
    Some((rest[..stamp].parse().ok()?, said))
}

/// Each record `text` holds, in its order: The microseconds its head stamps
/// it at, and its message. A line with no head is its own message, and the
/// lines that carry a record on are left out.
pub fn records(text: &str) -> impl Iterator<Item = (Option<u64>, &str)> {
    text.lines().filter(|line| !line.is_empty() && !line.starts_with(' ')).map(|line| match record(line) {
        Some((micros, said)) => (Some(micros), said),
        None => (None, line),
    })
}

/// The log's records that name sched_ext, each at the seconds it was
/// logged.
pub fn sched_ext_lines(text: &str) -> Vec<String> {
    let said = |(micros, said): (Option<u64>, &str)| match micros {
        Some(micros) => format!("[{:12.6}] {said}", micros as f64 / 1e6),
        None => said.to_string(),
    };
    records(text).filter(|(_, said)| said.contains(SCHED_EXT)).map(said).collect()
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

const SCHED_EXT: &str = "sched_ext";
const CRASH: [&str; 2] = ["failed to run for", "runnable task stall"];
const FAULT: [&str; 3] = ["(runtime error)", "(timeout)", "errored"];

const PREFIX: &str = "sched_ext: ";
const STALLED: &str = "] failed to run for";

pub fn classify(msg: &str) -> Option<Event> {
    if CRASH.iter().any(|p| msg.contains(p)) {
        return Some(Event::Crash(msg.trim().to_string()));
    }
    if msg.contains("disabled") && msg.contains(SCHED_EXT) {
        let fault = FAULT.iter().any(|m| msg.contains(m));
        return Some(Event::Disabled { msg: msg.trim().to_string(), fault });
    }
    None
}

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

/// `messages` counted for the scheduler the kernel named, `ops`.
pub fn summary(messages: &[String], ops: &str) -> Summary {
    let keywords = [SCHED_EXT, ops, "non-existent DSQ", "zero slice", "panic", "BUG:", "RIP:", "Oops", "Call Trace"];
    let relevant: Vec<&String> = messages.iter().filter(|m| keywords.iter().any(|k| !k.is_empty() && m.contains(k))).collect();
    let count = |pats: &[&str]| relevant.iter().filter(|m| pats.iter().any(|p| m.contains(p))).count();
    Summary {
        messages: messages.len(),
        relevant: relevant.len(),
        crashes: count(&["non-existent DSQ", "runtime error"]),
        zero_slices: count(&["zero slice"]),
        panics: count(&["panic", "BUG:", "RIP:"]),
    }
}

/// What the kernel prints as it gives up.
pub const PANIC: &str = "Kernel panic - not syncing";

/// What a lockdep report's WARNING: goes on with.
const LOCKDEP: [&str; 8] = ["possible circular", "possible recursive", "possible irq", "inconsistent lock", "suspicious RCU", "bad unlock", "held lock", "lock held"];

/// How many times a text holds one thing.
pub type Counted = fn(&str) -> usize;

/// What the kernel prints when something is wrong with it, each by how
/// many times a text holds it.
pub const SIGNATURES: [(&str, Counted); 8] = [
    ("WARNING", |text| text.matches("WARNING:").count()),
    ("BUG", |text| text.matches("BUG:").count()),
    ("Oops", oopses),
    ("lockdep", lockdeps),
    ("RCU stall", rcu_stalls),
    ("soft lockup", |text| text.matches("soft lockup").count()),
    ("hard LOCKUP", |text| text.matches("hard LOCKUP").count()),
    ("Kernel panic", |text| text.matches(PANIC).count()),
];

/// Whether `c` is a character of a name, as the kernel writes one.
fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Oops as a word of its own.
fn oopses(text: &str) -> usize {
    let alone = |(at, found): &(usize, &str)| !text[..*at].chars().next_back().is_some_and(word) && !text[at + found.len()..].chars().next().is_some_and(word);
    text.match_indices("Oops").filter(alone).count()
}

fn lockdeps(text: &str) -> usize {
    text.match_indices("WARNING: ").filter(|(at, found)| LOCKDEP.iter().any(|kind| text[at + found.len()..].starts_with(kind))).count()
}

/// rcu_NAME detected stall, or self-detected.
fn rcu_stalls(text: &str) -> usize {
    let (mut count, mut from) = (0, 0);
    while let Some(at) = text[from..].find("rcu_").map(|at| from + at) {
        let rest = &text[at + 4..];
        let named: usize = rest.chars().take_while(|c| word(*c)).map(char::len_utf8).sum();
        let said = rest[named..].strip_prefix(' ').filter(|_| named > 0).map(|said| said.strip_prefix("self-").unwrap_or(said));
        match said.and_then(|said| said.strip_prefix("detected stall")) {
            Some(after) => {
                count += 1;
                from = text.len() - after.len();
            }
            None => from = at + 4,
        }
    }
    count
}
