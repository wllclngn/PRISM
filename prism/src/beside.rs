//! What else ran beside PRISM's work: The share of one CPU everything
//! outside PRISM took between two moments of a run, and the programs behind
//! it. A bench reads it beside each timed pass, an arm beside its command
//! and a suite beside its steps. What runs on the box at one moment is
//! montauk's to say.

use std::sync::Once;

use prism_bench as pb;
use prism_core::guard;
use prism_core::log;
use prism_core::{Processes, Spent};

use crate::json::Json;

/// How many processes montauk ranks as a draw begins, and how many programs
/// are named for what they took beside PRISM's work, with the CPU share one
/// takes to count as busy beside either.
pub const RANKED: usize = 5;
pub const BUSY_PCT: f64 = 1.0;

/// The CPU time taken on the box and by each process on it at one moment,
/// one edge of what else runs: Nothing, said once, where the kernel's cgroup
/// tree gives no CPU time.
pub struct Edge(Option<(Spent, Processes)>);

/// What everything outside PRISM took between two moments.
pub struct Beside {
    /// Its share of one CPU, in percent.
    pub share: f64,
    /// The programs that took the most of it, the busiest first, each with
    /// its own share of one CPU.
    pub busy: Vec<(String, f64)>,
}

impl Edge {
    pub fn now() -> Edge {
        static SAID: Once = Once::new();
        match Spent::now() {
            // The programs behind a share are read at the two moments it is.
            Ok(spent) => Edge(Some((spent, Processes::now()))),
            Err(e) => {
                SAID.call_once(|| log::warn(format!("what else runs on the box is unread: {e}")));
                Edge(None)
            }
        }
    }

    /// What else took the CPUs from this edge to now: None where either is
    /// unread. `title` heads the warning where the programs go unnamed.
    pub fn until_now(&self, title: &str) -> Option<Beside> {
        let (spent, ran) = self.0.as_ref()?;
        let Edge(Some((now, run))) = Edge::now() else { return None };
        let share = spent.until(&now).others_pct();
        // A thread that asks sublimation while PRISM exits halts, and the
        // report an exit owes is written on the thread the exit runs on:
        // The share stands there with no program named.
        if guard::exiting() {
            return Some(Beside { share, busy: Vec::new() });
        }
        let took: Vec<(String, f64)> = ran.until(&run).into_iter().map(|t| (t.name, t.pct)).collect();
        let busy = pb::busiest(&took, BUSY_PCT, RANKED).unwrap_or_else(|e| {
            log::warn(format!("{title}: what ran beside it goes unnamed: {e}"));
            Vec::new()
        });
        Some(Beside { share, busy })
    }
}

impl Beside {
    /// As an arm and a suite's report say it.
    pub fn said(&self) -> String {
        format!("{:.1}% of one CPU{}", self.share, named(&self.busy))
    }
}

/// The programs of `busy` as a line lists them after their share: Nothing
/// where none is named.
pub fn named(busy: &[(String, f64)]) -> String {
    let each: Vec<String> = busy.iter().map(|(name, pct)| format!("{name} {pct:.0}%")).collect();
    if each.is_empty() { String::new() } else { format!(" ({})", each.join(", ")) }
}

/// What ran beside a draw, a timed iteration or a run as a document names
/// it: Each program by its name, null in a bench that redacts, with its
/// share of one CPU.
pub fn json(busy: &[(String, f64)]) -> Json {
    let one = |(comm, pct): &(String, f64)| Json::obj([("comm", Json::opt_str(Some(comm.clone()).filter(|c| !c.is_empty()))), ("cpu_pct", Json::Num(*pct))]);
    Json::Arr(busy.iter().map(one).collect())
}

/// What a document holds of `beside`: Its share, null where it is unread,
/// and its programs.
pub fn fields(beside: Option<&Beside>) -> [(&'static str, Json); 2] {
    [("other_work_pct", beside.map_or(Json::Null, |b| Json::Num(b.share))), ("beside", json(beside.map_or(&[], |b| b.busy.as_slice())))]
}
