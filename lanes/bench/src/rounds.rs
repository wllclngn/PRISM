//! A pass in rounds as its folder keeps it. The manifest names each round's
//! prom and all that a read of the rounds asks of their bench, and is
//! written again as each round ends: A pass that is stopped leaves the
//! rounds it finished, and its reads are made from them alone.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Bench;
use crate::report;
use crate::results::ArmResult;

/// The manifest's file in a pass's folder.
pub const MANIFEST: &str = "manifest.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub bench: String,
    /// The arms in field order, each as a prom labels it.
    pub arms: Vec<String>,
    pub rounds: Vec<Round>,
    /// The metrics that are what an iteration keeps of its recordings and no
    /// reading of the bench: No round is read by one.
    pub kept: Vec<String>,
    /// The metric a draw's completeness is read as, where the bench reads
    /// it.
    pub completeness: Option<String>,
    /// The metrics montauk read of a draw's capture, which pair only where
    /// two captures stand at like completeness.
    pub captured: Vec<String>,
}

/// One round: The arms in the order they ran and the prom it wrote.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Round {
    /// From 1.
    pub round: usize,
    pub order: Vec<String>,
    pub prom: PathBuf,
}

impl Manifest {
    /// The manifest of a pass of `bench` between `arms` that has finished no
    /// round, `completeness` the field of a capture that says how whole it
    /// is. `arms` names each as the command line does, which is all there is
    /// to go by until one has loaded.
    pub fn of(bench: &Bench, arms: Vec<String>, completeness: &str) -> Manifest {
        let (completeness, captured) = report::captured(bench, completeness);
        Manifest { bench: bench.name.clone(), arms, rounds: Vec::new(), kept: report::kept_families(bench).to_vec(), completeness, captured }
    }

    /// Take iteration `k` as a round, its arms by their places in the order
    /// they ran: In its place, whether or not a width before had it. `ran`
    /// is the field at one width, and an arm that came up there is named
    /// from here on as its rows are, by the scheduler the kernel named
    /// whatever the file it was started from is called.
    pub fn took(&mut self, k: usize, order: &[usize], ran: &[ArmResult], prom: &Path) {
        for (arm, result) in self.arms.iter_mut().zip(ran).filter(|(_, result)| result.ran()) {
            *arm = result.label();
        }
        let order = order.iter().map(|arm| self.arms[*arm].clone()).collect();
        self.rounds.retain(|held| held.round != k + 1);
        let at = self.rounds.partition_point(|held| held.round < k + 1);
        self.rounds.insert(at, Round { round: k + 1, order, prom: prom.to_path_buf() });
    }

    /// The manifest of the pass whose folder is `dir`.
    pub fn read(dir: &Path) -> Result<Manifest, String> {
        let path = dir.join(MANIFEST);
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{} is no manifest of a pass in rounds: {e}", path.display()))
    }

    /// As its file holds it.
    pub fn text(&self) -> String {
        format!("{}\n", serde_json::to_string(self).unwrap_or_default())
    }
}
