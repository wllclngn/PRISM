//! What a guest's run reaches past its command, as a user runs it: The binary
//! itself over a guest whose network is its own and reaches nothing.
mod common;

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;

use common::booted::rooted;
use common::{PRISM, apart, program, text, vm};

/// A client in the guest: What each port of its own 127.0.0.1 answers it,
/// the first asked until it answers, as a server that is starting is.
const ASKS: &str = r#"import sys, time, urllib.request
def answer(port):
    return urllib.request.urlopen(f"http://127.0.0.1:{port}/said", timeout=5).read().decode().strip()
until = time.monotonic() + 10
for port in sys.argv[1:]:
    while True:
        try:
            print("|", answer(port))
        except OSError as e:
            if port == sys.argv[1] and time.monotonic() < until:
                time.sleep(0.05)
                continue
            print("|", e)
        break
"#;

/// montauk as it records: It attaches, and its capture is what it finds
/// served in the folder montauk looks in, read as it is told to stop.
const MONTAUK: &str = r#"#!/bin/sh
for word; do [ "$before" != --trace-out ] || out=$word; before=$word; done
[ -n "$out" ] || exit 0
at=${XDG_RUNTIME_DIR:-/run}/montauk/providers
trap 'cat "$at"/*.sock > "$out"; exit 0' INT
echo "[INFO]   eBPF trace attached" >&2
while :; do sleep 0.05; done
"#;

/// A built guest of the case's own, and its file.
fn built(name: &str) -> (PathBuf, String) {
    let dir = rooted(name, "name = \"case\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\nbound = 60\n");
    let file = dir.join("guest.toml").display().to_string();
    let out = vm(&dir, &["build", &file]);
    assert!(out.status.success(), "{}{}", text(&out.stdout), text(&out.stderr));
    (dir, file)
}

fn listens() -> (TcpListener, String) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    (listener, port)
}

/// What an arm holds beside the run answers the guest, another port of the
/// box's does not, and what served is gone with the run.
#[test]
fn a_guests_command_reaches_the_port_it_is_given_and_no_other() {
    let (dir, file) = built("reach-one");
    fs::write(dir.join("said"), "from this side\n").unwrap();
    let (_other, closed) = listens();
    let (free, port) = listens();
    drop(free);
    let serves = format!("python3 -I -m http.server --bind 127.0.0.1 --directory {} {port}", dir.display());
    let run = [PRISM, "vm", "run", "--reach", &port, &file, "python3", "-I", "-c", ASKS, &port, &closed];
    let out = apart(&dir, &[&["arm", "--background", &serves], &run[..]].concat()).output().unwrap();
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    let answers: Vec<&str> = said.lines().filter_map(|line| line.split_once("| ")).map(|(_, answer)| answer.trim_end()).collect();
    assert_eq!(answers, ["from this side", "<urlopen error [Errno 111] Connection refused>"], "{said}");
    assert!(said.contains(&format!("REACHES: port {port} of this box, at the guest's own 127.0.0.1:{port}")), "{said}");
    assert!(TcpStream::connect(format!("127.0.0.1:{port}")).is_err(), "what served there is gone with the run");
}

/// A port nothing listens on is said ahead of the command, which runs, and
/// one that is listened on is not.
#[test]
fn a_port_nothing_listens_on_is_said() {
    let (dir, file) = built("reach-none");
    let (listener, port) = listens();
    let warned = || {
        let out = vm(&dir, &["run", "--reach", &port, &file, "echo", "| ran"]);
        let said = text(&out.stdout);
        assert!(out.status.success() && said.contains("| ran"), "{said}{}", text(&out.stderr));
        said.contains(&format!("[WARN]   nothing listens on port {port} of this box"))
    };
    assert!(!warned());
    drop(listener);
    assert!(warned());
}

/// What a program in the guest serves montauk, at the path any program serves
/// a montauk of root's, is in the recording of the run.
#[test]
fn what_a_program_in_the_guest_serves_montauk_is_in_its_recording() {
    let (dir, file) = built("reach-montauk");
    program(&dir.join("bin/montauk"), MONTAUK);
    let out = dir.join("out");
    let serves = "mkdir -p /run/montauk/providers && echo 'dispatched 7' > /run/montauk/providers/sched.sock";
    let ran = vm(&dir, &["run", "--montauk", "--trace sh", "--out", out.to_str().unwrap(), &file, "sh", "-c", serves]);
    assert!(ran.status.success(), "{}{}", text(&ran.stdout), text(&ran.stderr));
    assert_eq!(fs::read_to_string(out.join("events.bin")).unwrap(), "dispatched 7\n", "{}", text(&ran.stdout));
}
