//! A guest's command recorded where it runs: The box's own montauk goes in
//! ahead of the command, starts as root on the guest's own libraries, which
//! it finds its probes' places by, and is stopped once the command has
//! ended. Its capture comes back with the run's results.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use prism_core::changes::Changes;
use prism_core::child::{Child, NotReady, Output};
use prism_core::guard;
use prism_core::log;
use prism_core::tools::{on_path, quote};

use crate::boot::{self, Fault, Up};

/// Where montauk and what it writes lie in the guest. The path of its own
/// socket is under here, and one past 107 bytes does not bind.
const AT: &str = "/var/tmp/prism-montauk";
/// Its capture's name, there and in the run's folder.
pub const CAPTURE: &str = "events.bin";
/// What it printed, in the run's folder.
pub const LOG: &str = "montauk.log";
/// How long montauk gets to attach: One whose trace cannot start ends by
/// itself well inside this.
const ATTACH: Duration = Duration::from_secs(60);
/// How long it gets to write out what it still holds.
const WRITES: Duration = Duration::from_secs(180);

/// What montauk prints once its trace has attached, whatever else it makes
/// then: Every process that starts from there on is followed.
const ATTACHED: &str = "eBPF trace attached";

/// Why `words` record no guest's command: None where they do.
pub fn refused(words: &[String]) -> Option<String> {
    let given = |flag: &str| words.iter().any(|word| word.split('=').next() == Some(flag));
    if !given("--trace") {
        return Some("--montauk takes montauk's own words for a trace, --trace PATTERN among them".into());
    }
    given("--trace-out").then(|| format!("--montauk takes no --trace-out: The capture comes back as {CAPTURE} in the run's folder"))
}

/// What this box lacks to record in a guest, with its fix.
pub fn lack() -> Option<String> {
    on_path("montauk").is_none().then(|| "montauk is not on PATH: The guest records with the box's own".to_string())
}

/// montauk at work in a guest.
pub(crate) struct Recording {
    montauk: Child,
}

impl Recording {
    /// Start montauk in the guest with `words`, its own, and `armed` in its
    /// environment, what it prints kept in `folder`: Back once it has attached, so the command is followed
    /// from its first process. One that does not attach is no recording, and
    /// the run ends ahead of its command.
    pub(crate) fn start(up: &mut Up, words: &[String], armed: &[(String, String)], folder: &Path) -> Result<Recording, Fault> {
        let Some(montauk) = on_path("montauk") else { return Err(Fault::Setup(lack().unwrap_or_default())) };
        log::info(format!("montauk records in the guest: {}", words.join(" ")));
        // The file itself where the name is a link, under no folder of the host's.
        let pack = ["tar", "-P", "-h", "--transform", "s,.*/,,", "-cf", "-"].into_iter().map(OsString::from).chain([montauk.into()]);
        up.carry_in(&pack.collect::<Vec<_>>(), &format!("sudo mkdir -p {AT}/run/montauk/providers && sudo tar --no-same-owner -xf - -C {AT}"))
            .map_err(|e| Fault::Failed(format!("montauk: {e}")))?;
        let words: Vec<String> = words.iter().map(|word| quote(word)).collect();
        let own = format!("echo $$ >{AT}/pid; exec {AT}/montauk {} --trace-out {AT}/{CAPTURE}", words.join(" "));
        let armed: String = armed.iter().map(|(name, value)| format!(" {name}={}", quote(value))).collect();
        let kept = folder.join(LOG);
        // What a run before this one left there is no word of this one.
        let before = fs::read(&kept).map_or(0, |said| said.len());
        let mut told = Changes::within(folder);
        let session = up.ssh(&format!("sudo env XDG_RUNTIME_DIR={AT}/run{armed} sh -c {}", quote(&own)));
        let mut montauk = session.stdout(Output::Path(kept.clone())).stderr(Output::Path(kept.clone())).start().map_err(|e| boot::undone("ssh", &e))?;
        // What it prints lands in the run's folder as it comes, and the
        // kernel tells of each write there.
        let attached = || {
            let said = fs::read(&kept).unwrap_or_default();
            said.get(before..).is_some_and(|new| new.windows(ATTACHED.len()).any(|part| part == ATTACHED.as_bytes()))
        };
        let why = match montauk.ready_as(&mut told, ATTACH, attached) {
            Ok(()) => None,
            Err(NotReady::Interrupted) => guard::halt(),
            Err(NotReady::Exited { ended, tail }) => Some(format!("montauk {ended} before it attached{}", boot::last(&tail))),
            Err(NotReady::Timeout { tail }) => Some(format!("montauk did not attach within {} s{}", ATTACH.as_secs(), boot::last(&tail))),
        };
        guard::halt_if_exiting();
        match why {
            None => Ok(Recording { montauk }),
            Some(why) => {
                montauk.stop();
                Err(Fault::Failed(format!("{why}; what it said is {}", kept.display())))
            }
        }
    }

    /// Stop montauk, which writes out what it still holds, and bring its
    /// capture back into `folder`: Where it landed, None where it did not. A
    /// capture that does not come back whole is said and fails no run.
    pub(crate) fn finish(mut self, up: &mut Up, folder: &Path) -> Option<PathBuf> {
        let at_work = self.montauk.running();
        if at_work && let Err(e) = up.ask(&format!("sudo kill -INT $(cat {AT}/pid)")) {
            log::warn(format!("montauk was not told to stop: {e}"));
        }
        let in_time = self.montauk.ended_within(WRITES);
        let ended = self.montauk.stop();
        guard::halt_if_exiting();
        let printed = folder.join(LOG);
        if !at_work {
            log::warn(format!("montauk {ended} ahead of the command's end, so its capture stops there: {}", printed.display()));
        } else if !in_time {
            log::warn(format!("montauk did not write out what it held within {} s, so its capture is cut short", WRITES.as_secs()));
        } else if ended.code != Some(0) {
            log::warn(format!("montauk {ended} on its stop, so its capture is not whole: {}", printed.display()));
        }
        up.carry_out(&format!("{AT}/{CAPTURE}"), folder)
    }
}
