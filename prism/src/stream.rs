//! The silent stream a bench plays for the whole of its run: pw-cat playing
//! zeros into the invoking user's PipeWire session, as that user, under the
//! node name the bench gives it. It holds once montauk reads its node, which
//! proves a session to play into, a montauk that carries PipeWire's collector
//! and that montauk reaching the session from where PRISM runs.

use std::ffi::OsString;
use std::fs::{self, File};
use std::os::unix::fs::FileTypeExt;
use std::path::PathBuf;
use std::time::Duration;

use prism_capture as pc;
use prism_core::SIGTERM;
use prism_core::child::{Child, NotReady, Output, Spawn};
use prism_core::guard;
use prism_core::paths;
use prism_core::tools;
use prism_core::user::User;

/// The rate the stream plays at, and the period it asks for: 1,024 frames is
/// a stock session's default quantum, the 21.3 ms period a player that asks
/// for nothing runs at.
pub const RATE: u32 = 48_000;
pub const QUANTUM: u32 = 1024;

/// How long montauk gets to read the stream's node, asked every STEP.
const UP: Duration = Duration::from_secs(10);
const STEP: Duration = Duration::from_millis(200);
/// How long pw-cat gets to end on SIGTERM before SIGKILL.
const STOP_BOUND: Duration = Duration::from_secs(5);

/// What starts the stream, and starts it again.
pub struct Spec {
    pub node: String,
    /// montauk, which reads the node.
    pub montauk: Option<PathBuf>,
    pub user: User,
    /// Where pw-cat's stderr goes.
    pub log: PathBuf,
}

pub struct Stream {
    child: Child,
    /// The node that clocks it.
    pub driver: String,
}

impl Spec {
    /// What a montauk the run starts takes to read the session the stream
    /// plays into.
    pub fn remote(&self) -> Vec<(OsString, OsString)> {
        vec![("MONTAUK_PIPEWIRE_REMOTE".into(), self.socket().into_os_string())]
    }

    fn socket(&self) -> PathBuf {
        paths::user_run(self.user.uid).join("pipewire-0")
    }

    /// The stream, once montauk reads its node: Otherwise why there is none,
    /// with nothing left running.
    pub fn start(&self) -> Result<Stream, String> {
        let pw_cat = tools::on_path("pw-cat").ok_or("pw-cat is not on PATH")?;
        let montauk = self.montauk.as_deref().ok_or("no montauk is on PATH to read the stream's node")?;
        let socket = self.socket();
        if !fs::metadata(&socket).is_ok_and(|m| m.file_type().is_socket()) {
            return Err(format!("{} has no PipeWire session: {} is no socket", self.user.name, socket.display()));
        }
        let zero = File::open("/dev/zero").map_err(|e| format!("/dev/zero: {e}"))?;
        let (rate, quantum, props) = (RATE.to_string(), QUANTUM.to_string(), format!("{{ node.name = {} }}", self.node));
        let mut argv: Vec<OsString> = vec![pw_cat.into_os_string()];
        let words = ["-p", "-a", "--rate", &rate, "--channels", "2", "--format", "s16", "--volume", "0", "--latency", &quantum, "-P", &props, "-"];
        argv.extend(words.iter().map(OsString::from));
        let spawn = Spawn::new(&argv)
            .as_user(&self.user)
            .stdin(zero)
            .stdout(Output::Null)
            .stderr(Output::Path(self.log.clone()))
            .stop_signal(SIGTERM)
            .stop_bound(STOP_BOUND);
        let mut child = match spawn.start() {
            Ok(child) => child,
            Err(_) if guard::exiting() => guard::halt(),
            Err(e) => return Err(format!("pw-cat did not start: {e}")),
        };
        let env = self.remote();
        let mut session = false;
        let mut driver = String::new();
        let read = child.ready(UP, STEP, || match pc::pipewire_nodes(montauk.as_os_str(), &env) {
            Ok(Some(nodes)) => {
                session = true;
                nodes.into_iter().find(|n| n.name == self.node).map(|n| driver = n.driver).is_some()
            }
            _ => false,
        });
        match read {
            Ok(()) => Ok(Stream { child, driver }),
            Err(NotReady::Interrupted) => guard::halt(),
            Err(NotReady::Exited { ended, tail }) => {
                let said = tail.trim().lines().last().map_or_else(String::new, |l| format!(": {l}"));
                Err(format!("pw-cat {ended}{said}"))
            }
            Err(NotReady::Timeout { .. }) => {
                child.stop();
                Err(match session {
                    true => format!("montauk read the session and never the node {}", self.node),
                    false => format!(
                        "montauk reads no PipeWire node: It predates its PipeWire collector, was built without PipeWire's headers or cannot reach {}'s session",
                        self.user.name
                    ),
                })
            }
        }
    }
}

impl Stream {
    pub fn alive(&mut self) -> bool {
        self.child.running()
    }

    pub fn stop(mut self) {
        self.child.stop();
    }
}
