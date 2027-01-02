//! What the box lacks for a step, each lack with its fix where there is one
//! to name. It is read as the step's turn comes, since a step before it can
//! have mended it, and a step with a lack does not run.

use std::net::ToSocketAddrs;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use prism_core::paths;
use prism_core::tools;
use prism_core::user::User;

use crate::file::{Need, Project, Step};

/// What `step` of `project` needs and this box lacks for `me`, in the
/// file's order. `guest` says what a guest's file or a ticket lacks, by the
/// words prism vm check takes for it, which the vm lane reads.
pub fn unmet(project: &Project, step: &Step, me: &User, guest: &dyn Fn(&[String]) -> Vec<String>) -> Vec<String> {
    let path = path_of(project, step);
    step.needs
        .iter()
        .flat_map(|need| match need {
            Need::Program(program) => tools::found(program, path.as_deref()).is_none().then(|| program_lack(program)).into_iter().collect(),
            Need::Path(path) => (!path.exists()).then(|| format!("{} is not there", path.display())).into_iter().collect(),
            Need::Device(path) => device(path, me).into_iter().collect(),
            Need::Host(host) => {
                let resolves = (host.as_str(), 443).to_socket_addrs().is_ok_and(|mut found| found.next().is_some());
                (!resolves).then(|| format!("{host} does not resolve: The step reaches it over the network")).into_iter().collect()
            }
            Need::PipeWire => pipewire(me).into_iter().collect(),
            Need::Guest(words) => guest(words),
        })
        .collect()
}

/// The PATH the step starts with: Its own, its project's or PRISM's.
fn path_of(project: &Project, step: &Step) -> Option<std::ffi::OsString> {
    let set = |env: &[(String, String)]| env.iter().find(|(name, _)| name == "PATH").map(|(_, value)| value.clone().into());
    set(&step.env).or_else(|| set(&project.env)).or_else(|| std::env::var_os("PATH"))
}

fn program_lack(program: &str) -> String {
    match program.contains('/') {
        true => format!("{program} is no program that runs"),
        false => format!("{program} is not on PATH"),
    }
}

/// What keeps the device at `path` from `me`.
fn device(path: &Path, me: &User) -> Option<String> {
    let at = path.display();
    match me.opens(path) {
        Some(true) => None,
        Some(false) => Some(format!("{at} is not {}'s to read and write", me.name)),
        None => Some(format!("{at} is not there")),
    }
}

/// The user's PipeWire session, asked by its socket: A session that is up
/// takes the connection.
fn pipewire(me: &User) -> Option<String> {
    let run = std::env::var_os("XDG_RUNTIME_DIR").filter(|run| !run.is_empty()).map_or_else(|| paths::user_run(me.uid), PathBuf::from);
    let socket = run.join("pipewire-0");
    UnixStream::connect(&socket).err().map(|_| format!("no PipeWire session answers at {}", socket.display()))
}
