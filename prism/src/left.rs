//! What a run left behind: The processes that stand as it ends and did not
//! as it began, with no program over them but the box's first process or a
//! systemd. An arm says it as its command ends, a bench as its last cell
//! does and a suite as its last step does. What is alive at either moment
//! is montauk's to say, and which of it a run left is the capture lane's
//! rule. PRISM ends none of it: What a command leaves in its own group its
//! stop ends, and nothing outside that group is the run's for certain.

use std::path::Path;
use std::sync::Once;

use prism_capture::left::{Alive, LeftBehind, alive_now, left_behind};
use prism_core::boxlock;
use prism_core::guard;
use prism_core::log;
use prism_core::tools;

use crate::json::Json;
use crate::plan;

/// How many processes a line names before it counts the rest.
const NAMED: usize = 8;

/// What montauk read alive as a run began: Nothing, said once, where it
/// read none.
pub struct Stood(Option<Vec<Alive>>);

fn read() -> Option<Vec<Alive>> {
    static SAID: Once = Once::new();
    let alive = tools::montauk("It says what is alive").and_then(|montauk| alive_now(montauk.as_os_str()));
    alive.inspect_err(|e| SAID.call_once(|| log::warn(format!("what the run left behind is unread, which takes montauk 9.2.0 or later: {e}")))).ok()
}

impl Stood {
    pub fn now() -> Stood {
        Stood(read())
    }

    /// What the run left behind from this reading to now, the runs that
    /// wait for the box at `lock` aside: None where either reading is
    /// missing. A thread that asks montauk while PRISM exits halts, and the
    /// report an exit owes is written on the thread the exit runs on, so
    /// none is read there.
    pub fn until_now(&self, lock: &Path) -> Option<Vec<LeftBehind>> {
        let before = self.0.as_ref()?;
        if guard::exiting() {
            return None;
        }
        let after = read()?;
        Some(left_behind(before, &after, std::process::id(), &boxlock::waiters(lock)))
    }
}

/// What a run left behind as a line says it.
pub fn said(left: &[LeftBehind]) -> String {
    let one = |l: &LeftBehind| {
        let does = match l.process.state.as_str() {
            "R" => "running".to_string(),
            "S" => "asleep".to_string(),
            "T" => "stopped".to_string(),
            state => format!("in state {state}"),
        };
        let under = l.under.as_deref().unwrap_or("nothing alive");
        let below = if l.below == 0 { String::new() } else { format!(", with {} under it", l.below) };
        format!("{} (pid {}), {does} under {under} for {}{below}", l.process.name, l.process.pid, plan::length(l.process.age_s))
    };
    let mut each: Vec<String> = left.iter().take(NAMED).map(one).collect();
    if left.len() > NAMED {
        each.push(format!("{} more", left.len() - NAMED));
    }
    if each.is_empty() { "none".to_string() } else { each.join("; ") }
}

/// Say what a run left behind as it ends: A warning where anything is.
pub fn say(left: &[LeftBehind]) {
    let line = format!("LEFT BEHIND: {}", said(left));
    if left.is_empty() { log::info(line) } else { log::warn(line) }
}

/// What a document holds of what a run left behind: Each process, or null
/// where it is unread.
pub fn fields(left: Option<&[LeftBehind]>) -> [(&'static str, Json); 1] {
    let one = |l: &LeftBehind| {
        Json::obj([
            ("pid", Json::Int(i64::from(l.process.pid))),
            ("name", Json::str(&l.process.name)),
            ("cmd", Json::str(&l.process.cmd)),
            ("state", Json::str(&l.process.state)),
            ("age_s", Json::Num(l.process.age_s)),
            ("under", Json::opt_str(l.under.clone())),
            ("below", Json::Int(l.below as i64)),
        ])
    };
    [("left", left.map_or(Json::Null, |left| Json::Arr(left.iter().map(one).collect())))]
}
