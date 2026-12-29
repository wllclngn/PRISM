//! A cell's run with stand-ins for what it starts: QEMU, which plays the
//! guest the case wrote, qemu-img, mkfs.ext4 and montauk. Each case that
//! boots runs this test binary again as a helper, the process that boots,
//! and reads the run's folder after.

mod common;

use std::fs;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};

use common::{MKFS, QEMU, QEMU_IMG, archive, as_helper, fixture, kept, printed, rig, role, said, signal, stand_in};
use prism_core::user::User;
use prism_core::{SIGKILL, SIGTERM, guard, journal};
use prism_vm::boot::Fault;
use prism_vm::cells::{self, Cell, Inside};
use prism_vm::image::INIT;
use prism_vm::{Ticket, guest, kernels, load_ticket, schedulers, sha256};
use serde_json::{Map, Value, json};

const KERNEL: &str = "k.7-3";
const SCHEDULER: &str = "stock";
const TICKET: &str = "sched-ext/scx#1";
const END: &[u8] = b"@@END\n";
/// A ticket's bench as a case's cell is given it: The lane reads neither
/// its file nor its words.
const BENCH: &str = "name = \"scale\"\n# as its file spells it, byte for byte\n";
const BENCH_WORDS: [&str; 4] = ["--cells", "ipc,burst", "--iterations", "2"];

/// montauk as a cell's run calls it: It keeps its words, and prints a
/// document that names the capture it was handed and its size, unless the
/// case has it fail or print no document.
const MONTAUK: &str = r#"#!/usr/bin/python3 -I
import json, os, sys
state = "@STATE@"
argv = sys.argv[1:]
with open(os.path.join(state, "montauk.log"), "a") as f:
    f.write(" ".join(argv) + "\n")
def there(name):
    return os.path.exists(os.path.join(state, name))
if there("montauk-fails"):
    sys.stderr.write("montauk: reading the capture\nmontauk: its header is no capture's\n")
    sys.exit(3)
if there("montauk-garbles"):
    print("no document at all")
    sys.exit(0)
with open(argv[1], "rb") as f:
    size = len(f.read())
print(json.dumps({"trace": {"path": argv[1], "events": size}, "reports": [{"name": "summary", "class": "summary", "verdict": "%d bytes read" % size, "offenders": []}]}))
"#;

/// The guest every case here boots: It keeps what the run's folder held as
/// it was set running and the image it booted, says a line on its console,
/// writes what the case left for each port, for the capture and for each
/// draw's port, and powers itself off unless the case holds it running.
const GUEST: &str = r#"
import shutil
folder = os.path.dirname(console)
shutil.copy(os.path.join(folder, "cell.json"), os.path.join(state, "cell-at-boot.json"))
shutil.copy(argv[argv.index("-initrd") + 1], os.path.join(state, "initrd-at-boot"))
kept("folder-at-boot", " ".join(sorted(os.listdir(folder))))
write(console, "Linux version 7.3.8-test\n")
for index, name in enumerate(["tty.bin", "channel.bin"]):
    try:
        with open(os.path.join(state, name), "rb") as f:
            data = f.read()
    except OSError:
        continue
    with open(ports[index], "ab") as f:
        f.write(data)
# The capture's file is QEMU's to make, and the guest's montauk streams to it.
capture = files("stream")[0]
kept("capture-at-boot", capture)
try:
    with open(os.path.join(state, "capture.bin"), "rb") as f:
        streamed = f.read()
except OSError:
    streamed = b""
with open(capture, "ab") as f:
    f.write(streamed)
# A draw PRISM records in the guest streams to the port it was given.
for index, port in enumerate(files("stream")[1:]):
    try:
        with open(os.path.join(state, "draw%d.bin" % index), "rb") as f:
            drawn = f.read()
    except OSError:
        continue
    with open(port, "ab") as f:
        f.write(drawn)
if os.path.exists(os.path.join(state, "holds")):
    while True:
        signal.pause()
shutdown("guest-shutdown")
"#;

/// A directory for one case: The stand-ins, the guest they play, a kernel,
/// an image and a ticket of one cell whose [run] goes on with `run`.
fn staged(name: &str, run: &str) -> PathBuf {
    let dir = fixture(&format!("vm-cells-{name}"));
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("qemu-img", QEMU_IMG), ("mkfs.ext4", MKFS), ("montauk", MONTAUK)] {
        stand_in(&dir, tool, body);
    }
    fs::write(dir.join("state/guest.py"), GUEST).unwrap();
    fs::create_dir_all(dir.join("boot")).unwrap();
    let image = dir.join("boot/vmlinuz");
    fs::write(&image, "the stand-in's kernel\n").unwrap();
    fs::write(dir.join("initrd.cpio"), "the cell's image\n").unwrap();
    let ticket = format!(
        "[ticket]\nid = \"{TICKET}\"\n[[kernel]]\nlabel = \"{KERNEL}\"\nkind = \"image\"\nimage = \"{}\"\n[[scheduler]]\nlabel = \"{SCHEDULER}\"\nkind = \"none\"\n[run]\nsmp = 2\nmem = \"1G\"\nphases = [\"attach\", \"strand\", \"detach\"]\n{run}\n",
        image.display()
    );
    fs::write(dir.join("ticket.toml"), ticket).unwrap();
    dir
}

fn ticket(dir: &Path) -> Ticket {
    load_ticket(&dir.join("ticket.toml"), Path::new("/nonexistent")).expect("the ticket holds")
}

fn object(v: Value) -> Map<String, Value> {
    v.as_object().cloned().expect("an object")
}

/// What the case's builds would have made: The kernel, the scheduler and
/// the image's record.
fn built(dir: &Path) -> (kernels::Built, schedulers::Built, Map<String, Value>) {
    let image = dir.join("boot/vmlinuz");
    let kernel = kernels::Built {
        label: KERNEL.into(),
        release: "7.3.8-test".into(),
        config: None,
        modules: None,
        identity: object(json!({"label": KERNEL, "kind": "image", "image": image, "image_sha256": "ab".repeat(32), "release": "7.3.8-test", "modules": null})),
        image,
    };
    let scheduler = schedulers::Built {
        label: SCHEDULER.into(),
        kind: "none".into(),
        binary: None,
        objects: Vec::new(),
        presets: Vec::new(),
        args: Vec::new(),
        ops: String::new(),
        identity: object(json!({"label": SCHEDULER, "kind": "none", "source": "the kernel's own"})),
    };
    (kernel, scheduler, object(json!({"sha256": "cd".repeat(32), "parts": ["base", "sched"]})))
}

fn kv(key: &str, value: &str) -> Vec<u8> {
    format!("@@KV {key}={value}\n").into_bytes()
}

fn sent(name: &str, body: &[u8], flag: &str) -> Vec<u8> {
    let mut out = format!("@@FILE {name} {} {flag}\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out.push(b'\n');
    out
}

/// The run's folder a helper printed.
fn run_dir(out: &str) -> PathBuf {
    PathBuf::from(said(out, "DIR "))
}

fn cell_json(run: &Path) -> Value {
    serde_json::from_slice(&fs::read(run.join("cell.json")).expect("cell.json is there")).expect("cell.json is JSON")
}

/// Whether `name` is a run's folder name for `rep`: The second it was
/// made in, in UTC.
fn stamped(name: &str, rep: i64) -> bool {
    let Some(stamp) = name.strip_suffix(&format!("-rep{rep}")) else { return false };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    stamp.len() == 16 && digits(&stamp[..8]) && &stamp[8..9] == "-" && digits(&stamp[9..15]) && &stamp[15..] == "Z"
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let me = User::invoking().expect("the invoking user");
    let rig = rig(&dir);
    let t = ticket(&dir);
    let (kernel, scheduler, identity) = built(&dir);
    let initrd = dir.join("initrd.cpio");
    let rep = std::env::var("PRISM_TEST_REP").ok().and_then(|rep| rep.parse().ok()).unwrap_or(0);
    if role == "taken" {
        // The second this run would be named by and the one after are both
        // taken already.
        let root = cells::root(&t, KERNEL, SCHEDULER, &rig);
        let now = SystemTime::now();
        for at in [now, now + Duration::from_secs(1)] {
            let taken = root.join(format!("{}-rep{rep}", prism_vm::rig::stamp(at)));
            fs::create_dir_all(&taken).unwrap();
            println!("TAKEN {}", taken.display());
        }
    } else if !["run", "bench", "odd-word"].contains(&role.as_str()) {
        panic!("unknown role {role}");
    }
    // The pass is laid on the disk the captures are on, as PRISM lays one.
    let inside = |words: Vec<String>, draws| Inside { text: BENCH.into(), words, draws, passes: rig.logs.join("passes/a-run") };
    let inside = match role.as_str() {
        "bench" => Some(inside(BENCH_WORDS.map(String::from).to_vec(), 2)),
        "odd-word" => Some(inside(vec!["--cells".into(), "two\nlines".into()], 0)),
        _ => None,
    };
    let cell = Cell { kernel: &kernel, scheduler: &scheduler, initrd: &initrd, initrd_identity: &identity, rep, inside: inside.as_ref() };
    match cells::run(&t, &cell, &rig, &me) {
        Ok(ran) => {
            let rec = &ran.records;
            println!("RAN {}", ran.reason);
            println!("SECONDS {:?}", ran.seconds);
            println!("DIR {}", ran.dir.display());
            println!("RECORDS complete={} truncated={} kv={} files={}", rec.complete, rec.truncated, rec.kvs, rec.files.len());
        }
        Err(Fault::Setup(why)) => println!("SETUP {}", why.replace('\n', " | ")),
        Err(Fault::Failed(why)) => println!("FAILED {}", why.replace('\n', " | ")),
    }
}

#[test]
fn the_machine_a_cell_boots_is_the_tickets() {
    let dir = staged("machine", "");
    let (kernel, initrd) = (dir.join("boot/vmlinuz"), dir.join("initrd.cpio"));
    let mut t = ticket(&dir);
    // The capture is a stream of the machine's, its file the one given.
    let capture = dir.join("captures/a-cell.bin");
    let stream = [("vmm.capture".to_string(), capture.clone())];
    let g = cells::guest(&t, &kernel, &initrd, "k__s__rep0", &capture).expect("the ticket's machine");
    let m = &g.machine;
    assert_eq!((g.name.as_str(), g.file.to_str().unwrap()), ("k__s__rep0", t.source.as_str()));
    assert_eq!((m.memory.as_str(), m.cpus, m.sockets, m.cores, m.threads), ("1024M", 2, 1, 1, 2), "one socket, its two CPUs one core's threads");
    assert_eq!((m.ports.as_slice(), m.channels.as_slice()), (["results-tty.bin".to_string()].as_slice(), ["vmm.results".to_string()].as_slice()));
    assert_eq!(m.streams, stream);
    assert!(!m.pin && m.qemu.is_empty(), "one node takes no word of its own: {:?}", m.qemu);
    let k = g.kernel.as_ref().expect("it boots a kernel");
    assert_eq!((k.image.as_path(), k.initramfs.as_deref()), (kernel.as_path(), Some(initrd.as_path())));
    assert_eq!(k.append, "loglevel=6 panic=5 printk.devkmsg=on log_buf_len=16M vmm.cell=k__s__rep0 vmm.duration=20 vmm.phases=attach,strand,detach vmm.trace=pand-");
    assert_eq!(g.disks.len(), 1);
    let d = &g.disks[0];
    assert_eq!((d.name.as_str(), d.size.as_str(), d.fresh, d.fs.as_str(), d.iops), ("scratch", "2G", true, "ext4", 0));
    assert_eq!((g.run.bound, g.run.stall, g.run.root, g.run.network), (1800, 180, false, false), "the ticket's bound and stall, with no network");

    // Several nodes: A socket each, the memory shared out with the last
    // taking what does not divide, and each socket's CPUs its node's.
    t.run.smp = 12;
    t.run.threads = 2;
    t.run.numa = 3;
    t.run.mem = "4099M".into();
    t.run.pin_vcpus = true;
    t.run.timeout = 900;
    t.run.stall_s = 0;
    let g = cells::guest(&t, &kernel, &initrd, "a cell/named so", &capture).expect("the ticket's machine");
    let m = &g.machine;
    assert_eq!((m.memory.as_str(), m.cpus, m.sockets, m.cores, m.threads, m.pin), ("4099M", 12, 3, 2, 2, true));
    let node = |n: usize, size: usize| ["-object".to_string(), format!("memory-backend-ram,id=mem{n},size={size}M"), "-numa".into(), format!("node,nodeid={n},memdev=mem{n}"), "-numa".into(), format!("cpu,node-id={n},socket-id={n}")];
    assert_eq!(m.qemu, [node(0, 1366), node(1, 1366), node(2, 1367)].concat());
    assert_eq!(m.streams, stream);
    assert!(g.kernel.as_ref().unwrap().append.ends_with(" vmm.cell=a-cell-named-so vmm.duration=20 vmm.phases=attach,strand,detach vmm.trace=pand-"), "{}", g.kernel.as_ref().unwrap().append);
    assert_eq!((g.run.bound, g.run.stall), (900, 0));

    // Sockets the ticket names: More of them than nodes, so one node holds
    // several last-level caches, and each node's are its own.
    t.run.numa = 1;
    t.run.sockets = 2;
    let g = cells::guest(&t, &kernel, &initrd, "c", &capture).expect("the ticket's machine");
    let m = &g.machine;
    assert_eq!((m.cpus, m.sockets, m.cores, m.threads), (12, 2, 3, 2), "two sockets of three cores in the one node");
    assert!(m.qemu.is_empty(), "and one node still takes no word: {:?}", m.qemu);
    t.run.numa = 2;
    t.run.sockets = 6;
    let g = cells::guest(&t, &kernel, &initrd, "c", &capture).expect("the ticket's machine");
    let m = &g.machine;
    assert_eq!((m.sockets, m.cores, m.threads), (6, 1, 2));
    let node = |n: usize, size: usize, sockets: [usize; 3]| {
        let mut words = vec!["-object".to_string(), format!("memory-backend-ram,id=mem{n},size={size}M"), "-numa".into(), format!("node,nodeid={n},memdev=mem{n}")];
        words.extend(sockets.iter().flat_map(|socket| ["-numa".to_string(), format!("cpu,node-id={n},socket-id={socket}")]));
        words
    };
    assert_eq!(m.qemu, [node(0, 2049, [0, 1, 2]), node(1, 2050, [3, 4, 5])].concat(), "a node's sockets are the next of them in turn");
    t.run.numa = 3;
    t.run.sockets = 0;

    // The kernel's own words follow PRISM's on its line, and the scratch
    // disk is the file system and the throttle the ticket names, the first
    // process told which it mounts.
    t.run.append = "nohz_full=1-11 rcu_nocbs=1-11".into();
    t.run.scratch_fs = "xfs".into();
    t.run.scratch_iops = 50;
    let g = cells::guest(&t, &kernel, &initrd, "c", &capture).expect("the ticket's machine");
    let line = &g.kernel.as_ref().unwrap().append;
    assert!(line.ends_with(" vmm.cell=c vmm.duration=20 vmm.phases=attach,strand,detach vmm.trace=pand- vmm.scratch=xfs nohz_full=1-11 rcu_nocbs=1-11"), "{line}");
    let d = &g.disks[0];
    assert_eq!((d.name.as_str(), d.size.as_str(), d.fresh, d.fs.as_str(), d.iops), ("scratch", "2G", true, "xfs", 50));
    // Each word of PRISM's own on that line is one the first process reads,
    // the hold on a scheduler's load among them where there is one.
    t.run.attach_hold_s = 12;
    let own = cells::words(&t, "c");
    assert_eq!(own, "vmm.cell=c vmm.duration=20 vmm.phases=attach,strand,detach vmm.trace=pand- vmm.scratch=xfs vmm.attach_hold=12");
    for word in own.split(' ') {
        let key = word.split_once('=').expect("a word is KEY=VALUE").0.strip_prefix("vmm.").expect("PRISM's own words are vmm.'s");
        assert!(INIT.contains(&format!("cmdline_get(\"{key}\", ")), "the first process reads vmm.{key}");
    }

    // What PRISM does not boot is refused before anything is made.
    t.run.mem = "2M".into();
    match cells::guest(&t, &kernel, &initrd, "c", &capture) {
        Err(Fault::Setup(why)) => assert_eq!(why, format!("{TICKET}: [run] mem 2M cannot be split over 3 NUMA nodes")),
        other => panic!("a megabyte a node at least: {:?}", other.map(|g| g.machine.memory)),
    }
    t.run.mem = "4G".into();
    t.run.kvm = false;
    match cells::guest(&t, &kernel, &initrd, "c", &capture) {
        Err(Fault::Setup(why)) => assert_eq!(why, format!("{TICKET}: [run] kvm = false asks for TCG, and PRISM boots every guest under KVM")),
        other => panic!("no TCG: {:?}", other.map(|g| g.machine.memory)),
    }

    // A cell's capture has a file of its own with PRISM's heavy captures,
    // named as the guest's first process is told its cell.
    assert_eq!(cells::capture_file(&t, &rig(&dir), "k/7 3__s__rep0"), dir.join("rig/logs/captures/sched-ext-scx-1/k-7-3__s__rep0.bin"));
}

#[test]
fn a_cell_boots_its_kernel_and_image_and_keeps_what_the_guest_sent() {
    let dir = staged("virtio", "");
    // A file whose bytes read as records, which the records' count passes
    // over, and the capture the guest's montauk streams beside them.
    let odd = b"\x00\x01@@KV not=a record\n@@END\n\xff".to_vec();
    let events = b"the guest montauk's capture, as it streamed it".to_vec();
    let kmsg = "6,1,100,-;Linux version 7.3.8-test\n";
    let mut stream = b"[    0.000000] the kernel's own words on the port\n".to_vec();
    for part in [
        kv("uname.release", "7.3.8-test"),
        kv("phase.attach.result", "ok"),
        sent("sched.log", &odd, "full"),
        sent("kmsg.txt", kmsg.as_bytes(), "tail"),
        sent("a name/with a slash", b"x", "full"),
        kv("phase.detach.result", "ok"),
        END.to_vec(),
    ] {
        stream.extend(part);
    }
    fs::write(dir.join("state/channel.bin"), &stream).unwrap();
    fs::write(dir.join("state/tty.bin"), "the kernel's console on ttyS1 too\n").unwrap();
    fs::write(dir.join("state/capture.bin"), &events).unwrap();
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "RAN "), "clean-exit", "{out}");
    assert_eq!(said(&out, "RECORDS "), "complete=true truncated=false kv=3 files=3", "{out}");
    let seconds: f64 = said(&out, "SECONDS ").parse().unwrap();

    // The run's folder is the cell's, under the ticket's, named by the
    // second it was made in and its rep.
    let run = run_dir(&out);
    let rig = rig(&dir);
    assert_eq!(run.parent().unwrap(), dir.join("rig/cache/tickets/sched-ext-scx-1/runs/k.7-3__stock"));
    assert_eq!(run.parent().unwrap(), cells::root(&ticket(&dir), KERNEL, SCHEDULER, &rig));
    let name = run.file_name().unwrap().to_str().unwrap();
    assert!(stamped(name, 0), "{name}");

    // What the guest said, each port's in its file: The records under one
    // name, the other port's file kept beside them since it is not empty.
    let read = |name: &str| fs::read(run.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(read(guest::CONSOLE), b"Linux version 7.3.8-test\n");
    assert_eq!(read(cells::RESULTS), stream);
    assert_eq!(read("results-tty.bin"), b"the kernel's console on ttyS1 too\n");
    assert!(!run.join("vmm.results").exists(), "the port's file is the records' now");
    assert_eq!(String::from_utf8(read(guest::REAP)).unwrap(), format!("clean-exit {seconds:.1}\n"));
    assert!(run.join(guest::QEMU_LOG).is_file());
    assert!(!run.join("bench.toml").exists() && cell_json(&run).get("bench").is_none(), "a ticket with no bench leaves nothing of one");
    assert_eq!(fs::read(dir.join("state/initrd-at-boot")).unwrap(), b"the cell's image\n", "and its guest boots the kept image as it is");
    assert_eq!(read("files/sched.log"), odd);
    assert_eq!(read("files/kmsg.txt"), kmsg.as_bytes());
    assert_eq!(read("files/a-name-with-a-slash"), b"x", "a sent name never steps out of the folder");

    // The effective ticket is beside the run, and reads as a ticket.
    let spec = load_ticket(&run.join("spec.toml"), Path::new("/nonexistent")).expect("spec.toml is a ticket");
    assert_eq!((spec.id.as_str(), spec.run.smp, spec.run.mem.as_str(), spec.run.phases.join(",")), (TICKET, 2, "1G", "attach,strand,detach".to_string()));

    // cell.json was there before the guest ran, naming what went into the
    // run and nothing of its end.
    let before: Value = serde_json::from_slice(&fs::read(dir.join("state/cell-at-boot.json")).unwrap()).unwrap();
    assert_eq!(kept(&dir, "folder-at-boot").len(), 1);
    let there: Vec<String> = kept(&dir, "folder-at-boot")[0].split(' ').map(String::from).collect();
    assert!(there.contains(&"cell.json".to_string()) && there.contains(&"spec.toml".to_string()), "{there:?}");
    assert_eq!((&before["reason"], &before["seconds"]), (&json!("running"), &json!(0.0)));
    assert!(before.get("qemu").is_none() && before.get("records").is_none() && before.get("wall_seconds").is_none(), "{before:#}");

    let cell = cell_json(&run);
    let words = "vmm.cell=k.7-3__stock__rep0 vmm.duration=20 vmm.phases=attach,strand,detach vmm.trace=pand-";
    for (key, want) in [("ticket", json!(TICKET)), ("cell", json!("k.7-3__stock__rep0")), ("kernel", json!(KERNEL)), ("scheduler", json!(SCHEDULER)), ("rep", json!(0)), ("cmdline", json!(words))] {
        assert_eq!(cell[key], want, "{key}");
        assert_eq!(before[key], want, "{key} before the boot");
    }
    assert!(stamped(&format!("{}-rep0", cell["started"].as_str().unwrap()), 0), "{}", cell["started"]);
    assert_eq!(
        cell["run"],
json!({"smp": 2, "threads": 2, "sockets": 1, "numa": 1, "mem": "1G", "duration": 20, "reps": 1, "phases": ["attach", "strand", "detach"], "attach_hold_s": 0, "timeout": 1800, "stall_s": 180, "pin_vcpus": false, "kvm": true, "append": "", "scratch": {"fs": "ext4", "iops": 0}})
    );
    let (kernel, _, identity) = built(&dir);
    assert_eq!(cell["kernel_identity"], Value::Object(kernel.identity.clone()), "the build's record, which names the image and the release itself");
    assert_eq!(cell["scheduler_identity"], json!({"label": SCHEDULER, "kind": "none", "source": "the kernel's own", "binary": null, "objects": [], "args": [], "ops": ""}));
    assert_eq!(cell["initrd"], json!(dir.join("initrd.cpio")));
    assert_eq!(cell["initrd_identity"], Value::Object(identity));
    let montauk = dir.join("bin/montauk");
    assert_eq!(cell["analyzer"], json!({"path": montauk, "sha256": sha256::hex_of_file(&montauk).unwrap()}), "the montauk that analyzes is named by its bytes");
    assert_eq!(before["analyzer"], cell["analyzer"]);

    // And how it ended, once it had.
    assert_eq!((&cell["reason"], &cell["seconds"]), (&json!("clean-exit"), &json!(seconds)));
    assert!(cell["wall_seconds"].as_f64().unwrap() >= seconds, "the wall holds the disk's making too: {}", cell["wall_seconds"]);
    assert_eq!(
        cell["records"],
        json!({"complete": true, "truncated": false, "kv": 3, "files": {
            "sched.log": {"bytes": odd.len(), "flag": "full"}, "kmsg.txt": {"bytes": kmsg.len(), "flag": "tail"}, "a name/with a slash": {"bytes": 1, "flag": "full"}}})
    );
    assert_eq!(cell["qemu"]["results_channel"], "virtio");

    // QEMU's words: The ticket's machine on the kernel and the image, the
    // records' two ports and the capture's, and a scratch disk made for the
    // run and gone with it.
    let argv = kept(&dir, "qemu.argv");
    assert_eq!(argv.len(), 1, "one boot: {argv:#?}");
    let seen: Vec<&str> = argv[0].split('\x1f').collect();
    let recorded: Vec<&str> = cell["qemu"]["argv"].as_array().unwrap().iter().map(|word| word.as_str().unwrap()).collect();
    assert!(recorded.ends_with(&seen) && recorded.len() <= seen.len() + 1, "QEMU's words are kept as it was started: {recorded:#?}");
    assert_eq!(seen[..9], ["-machine", "q35", "-enable-kvm", "-cpu", "host", "-m", "1024M", "-smp", "2,sockets=1,cores=1,threads=2"]);
    let disk = dir.join("rig/cache/guests/k.7-3__stock__rep0/scratch.raw");
    let at = |file: &str| run.join(file).display().to_string();
    let capture = cells::capture_file(&ticket(&dir), &rig, "k.7-3__stock__rep0");
    assert_eq!(capture, dir.join("rig/logs/captures/sched-ext-scx-1/k.7-3__stock__rep0.bin"), "with the heavy captures, in no run's folder");
    for word in [
        format!("id=disk0,file={},format=raw,if=none,cache=none,aio=native", disk.display()),
        "virtio-blk-pci,drive=disk0,iothread=io0,num-queues=2".to_string(),
        format!("file,id=console,path={}", at("console.log")),
        format!("file,id=port0,path={}", at("results-tty.bin")),
        format!("file,id=channel0,path={}", at("vmm.results")),
        "virtserialport,bus=channels.0,chardev=channel0,name=vmm.results".to_string(),
        format!("file,id=stream0,path={}", capture.display()),
        "virtserialport,bus=channels.0,chardev=stream0,name=vmm.capture".to_string(),
    ] {
        assert!(seen.contains(&word.as_str()), "{word} in {seen:#?}");
    }
    let image = dir.join("boot/vmlinuz");
    let initrd = dir.join("initrd.cpio");
    assert_eq!(
        seen[seen.len() - 6..],
        ["-kernel", image.to_str().unwrap(), "-initrd", initrd.to_str().unwrap(), "-append", &format!("console=ttyS0 loglevel=6 panic=5 printk.devkmsg=on log_buf_len=16M {words}")]
    );
    assert_eq!(kept(&dir, "qemu-img.log"), [format!("create -q -f raw -o preallocation=falloc {} 2G", disk.display())]);
    assert_eq!(kept(&dir, "mkfs.log"), [format!("mkfs.ext4 -F -q {}", disk.display())]);
    assert_eq!(kept(&dir, "disks.seen"), ["True"]);
    assert!(!disk.parent().unwrap().exists(), "the disk and its folder go with the run");

    // The capture the guest's montauk streamed is analyzed by this box's
    // montauk where QEMU wrote it, its document kept as montauk printed it
    // and its size beside what ran; and then it is gone.
    assert_eq!(kept(&dir, "capture-at-boot"), [capture.display().to_string()]);
    assert_eq!(kept(&dir, "montauk.log"), [format!("--analyze {} --json", capture.display())]);
    assert_eq!(cell["analyze"]["argv"], json!([montauk, "--analyze", capture, "--json"]));
    assert_eq!((&cell["analyze"]["rc"], &cell["analyze"]["capture_bytes"]), (&json!(0), &json!(events.len())));
    assert!(!capture.exists() && !run.join("files/events.bin").exists(), "no capture is kept, in the folder or out of it");
    assert!(cell["analyze"]["seconds"].is_number() && cell.get("analyze_error").is_none(), "{cell:#}");
    let analysis: Value = serde_json::from_slice(&read("analyze.json")).unwrap();
    assert_eq!(analysis["trace"], json!({"path": capture, "events": events.len()}));
    assert!(!run.join("analyze.json.part").exists() && !run.join("analyze.err").exists(), "nothing of the analysis is left half made");

    // The folder reads again as the run it was.
    let again = cells::load(&run);
    assert_eq!((again.ticket.as_str(), again.kernel.as_str(), again.scheduler.as_str(), again.rep), (TICKET, KERNEL, SCHEDULER, 0));
    assert_eq!((again.reason.as_str(), again.seconds, again.dir.as_path()), ("clean-exit", seconds, run.as_path()));
    assert!(again.records.complete && again.records.kvs == 3 && again.records.get("uname.release") == "7.3.8-test");
    assert_eq!(Value::Object(again.cell), cell);
    assert_eq!(cells::dirs(&ticket(&dir), &rig), [vec![run]]);
}

#[test]
fn the_records_come_over_the_serial_port_where_the_kernel_has_no_virtio_console() {
    let dir = staged("serial", "");
    // A stream cut inside a file: What arrived whole before it stands.
    let mut stream = kv("uname.release", "7.3.8-test");
    stream.extend(sent("sched.log", b"the scheduler's words\n", "full"));
    stream.extend(b"@@FILE kmsg.txt 4096 full\nonly the start of it");
    fs::write(dir.join("state/tty.bin"), &stream).unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_REP", "4");
    let out = printed(helper);
    assert_eq!(said(&out, "RAN "), "clean-exit", "{out}");
    assert_eq!(said(&out, "RECORDS "), "complete=false truncated=true kv=1 files=1", "{out}");
    let run = run_dir(&out);
    assert!(stamped(run.file_name().unwrap().to_str().unwrap(), 4), "{}", run.display());
    assert_eq!(fs::read(run.join(cells::RESULTS)).unwrap(), stream);
    assert!(!run.join("results-tty.bin").exists() && !run.join("vmm.results").exists(), "one file holds the records, and an empty port's is not kept");
    let cell = cell_json(&run);
    assert_eq!(cell["qemu"]["results_channel"], "ttyS1");
    assert_eq!((&cell["rep"], &cell["cell"]), (&json!(4), &json!("k.7-3__stock__rep4")));
    assert_eq!(cell["records"], json!({"complete": false, "truncated": true, "kv": 1, "files": {"sched.log": {"bytes": 22, "flag": "full"}}}));

    // Such a kernel gives the guest's montauk no port to stream to: The
    // capture's file is empty, nothing reads it and it is gone as any is.
    assert!(kept(&dir, "montauk.log").is_empty(), "this box's montauk has nothing to read");
    assert!(!run.join("analyze.json").exists() && cell.get("analyze").is_none() && cell.get("analyze_error").is_none(), "{cell:#}");
    assert!(!cells::capture_file(&ticket(&dir), &rig(&dir), "k.7-3__stock__rep4").exists());
    assert_eq!(cells::load(&run).rep, 4);
}

#[test]
fn a_ticket_s_bench_boots_in_an_image_of_the_run_s_own_and_its_pass_is_laid_as_the_guest_kept_it() {
    let dir = staged("bench", "");
    let pass = br#"{"machine": {"cpus": 2}, "cells": []}"#.to_vec();
    let series = b"12\n15\n\x00\xff".to_vec();
    let mut stream = Vec::new();
    for part in [
        kv("phase.bench.result", "ok"),
        sent("bench/pass.json", &pass, "full"),
        sent("bench/ipc/1/pipe wake.txt", &series, "full"),
        sent("bench/ipc/draw/montauk.log", b"eBPF trace attached\n", "full"),
        // The end alone of a file past its cap, and names that are no path
        // beneath the pass: None is written anywhere.
        sent("bench/ipc/2/long.txt", b"the end of it", "tail"),
        sent("bench/../cell.json", b"{}", "full"),
        sent("bench//etc/passwd", b"x", "full"),
        sent("bench/", b"x", "full"),
        sent("phase-bench.log", b"what PRISM said in the guest\n", "full"),
        END.to_vec(),
    ] {
        stream.extend(part);
    }
    fs::write(dir.join("state/channel.bin"), &stream).unwrap();
    // The first draw recorded, and the second streamed nothing.
    let events = b"the first draw's events, as the guest's montauk streamed them".to_vec();
    fs::write(dir.join("state/draw0.bin"), &events).unwrap();
    let out = printed(as_helper("bench", &dir));
    assert_eq!(said(&out, "RAN "), "clean-exit", "{out}");
    let run = run_dir(&out);
    let rig = rig(&dir);
    let id = "k.7-3__stock__rep0";
    let capture = cells::capture_file(&ticket(&dir), &rig, id);
    let (image, draws) = (capture.with_extension("initrd.cpio"), [capture.with_extension("draw0.bin"), capture.with_extension("draw1.bin")]);

    // QEMU's words: The image is the run's own, and each draw has a port
    // the guest's first process finds by its name.
    let argv = kept(&dir, "qemu.argv");
    let seen: Vec<&str> = argv[0].split('\x1f').collect();
    let at = seen.iter().position(|word| *word == "-initrd").expect("an image");
    assert_eq!(seen[at + 1], image.to_str().unwrap(), "with the heavy captures, in no run's folder");
    for (n, file) in draws.iter().enumerate() {
        for word in [format!("file,id=stream{},path={}", n + 1, file.display()), format!("virtserialport,bus=channels.0,chardev=stream{},name={}{n}", n + 1, cells::DRAW)] {
            assert!(seen.contains(&word.as_str()), "{word} in {seen:#?}");
        }
    }
    assert!(INIT.contains(&format!("#define DRAW_PORT     \"{}\"", cells::DRAW)), "the first process looks for the ports by the name the lane gives them");

    // The image the guest booted is the kept one, then, from the fourth
    // byte the kernel takes a further archive at, the bench's file and the
    // words PRISM is started with, one a line, where the first process
    // reads them.
    let booted = fs::read(dir.join("state/initrd-at-boot")).unwrap();
    let whole = fs::read(dir.join("initrd.cpio")).unwrap();
    assert_eq!(whole.len() % 4, 1, "the case's image ends off a fourth byte");
    assert!(booted.starts_with(&whole) && booted[whole.len()..whole.len() + 3] == [0; 3], "the kept image, padded");
    let (laid, taken) = archive(&booted[whole.len() + 3..]);
    assert_eq!(whole.len() + 3 + taken, booted.len(), "and nothing after the bench's archive");
    let entries: Vec<(&str, u32, &[u8])> = laid.iter().map(|entry| (entry.name.as_str(), entry.mode, entry.body.as_slice())).collect();
    assert_eq!(entries, [(cells::BENCH_FILE, 0o100644, BENCH.as_bytes()), (cells::BENCH_WORDS, 0o100644, &b"--cells\nipc,burst\n--iterations\n2\n"[..])]);
    for path in [cells::BENCH_FILE, cells::BENCH_WORDS] {
        assert!(INIT.contains(&format!("\"/{path}\"")), "the first process reads /{path}");
    }
    assert_eq!(fs::read(dir.join("initrd.cpio")).unwrap(), b"the cell's image\n", "the kept image is as it was");

    // The bench's file is beside the run, and the run's record says the
    // words and what was laid.
    assert_eq!(fs::read_to_string(run.join("bench.toml")).unwrap(), BENCH);
    let there: Vec<String> = kept(&dir, "folder-at-boot")[0].split(' ').map(String::from).collect();
    assert!(there.contains(&"bench.toml".to_string()), "before the guest ran: {there:?}");
    let cell = cell_json(&run);
    let pass_dir = dir.join("rig/logs/passes/a-run").join(id);
    assert_eq!(cell["initrd"], json!(dir.join("initrd.cpio")), "the image the run's own was made of");
    assert_eq!(
        cell["bench"],
        json!({"words": BENCH_WORDS, "laid": {"pass": pass_dir, "files": 3, "captures": [{"draw": 0, "bytes": events.len()}], "tails": ["ipc/2/long.txt"], "outside": ["bench/../cell.json", "bench//etc/passwd", "bench/"]}})
    );

    // The pass lies as the guest kept it, each file at its path, the
    // draw's capture beside them; and no file of it is among the run's.
    let read = |path: &str| fs::read(pass_dir.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!(read("pass.json"), pass);
    assert_eq!(read("ipc/1/pipe wake.txt"), series, "byte for byte");
    assert_eq!(read("ipc/draw/montauk.log"), b"eBPF trace attached\n");
    assert_eq!(fs::read(cells::draw_capture(&pass_dir, 0)).unwrap(), events);
    assert!(!cells::draw_capture(&pass_dir, 1).exists(), "a draw that streamed nothing left no capture");
    assert!(!pass_dir.join("ipc/2").exists() && !dir.join("rig/logs/passes/a-run/cell.json").exists() && !pass_dir.join("etc").exists(), "what came short or stepped outside is written nowhere");
    let mut files: Vec<String> = fs::read_dir(run.join("files")).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    files.sort();
    assert_eq!(files, ["phase-bench.log"], "the pass's files are no part of the run's folder");
    assert_eq!(cell["records"]["files"].as_object().unwrap().len(), 8, "though each record that arrived is counted there");

    // Nothing of the run is left with the captures.
    for gone in [&capture, &image, &draws[0], &draws[1]] {
        assert!(!gone.exists(), "{} is gone with the run", gone.display());
    }

    // A word that is no one line starts nothing: The run is recorded as
    // one whose guest never ran.
    let odd = staged("bench-odd", "");
    let out = printed(as_helper("odd-word", &odd));
    assert_eq!(said(&out, "SETUP "), r#"the bench's word "two\nlines" is no one line to start PRISM with in the guest"#, "{out}");
    assert!(kept(&odd, "qemu.argv").is_empty(), "nothing booted: {out}");
    let found = cells::dirs(&ticket(&odd), &common::rig(&odd));
    assert_eq!(cell_json(&found[0][0])["reason"], cells::UNSTARTED);
    let left = cells::capture_file(&ticket(&odd), &common::rig(&odd), id).with_extension("initrd.cpio");
    assert!(!left.exists(), "and no image of the run's is left: {}", left.display());
}

/// A cell whose guest runs until it is stopped: The helper and the
/// capture's file, once the guest's montauk has streamed to it.
fn streaming(name: &str) -> (std::process::Child, PathBuf) {
    let dir = staged(name, "");
    let capture = cells::capture_file(&ticket(&dir), &rig(&dir), "k.7-3__stock__rep0");
    fs::write(dir.join("state/capture.bin"), "what was streamed before the end").unwrap();
    fs::write(dir.join("state/holds"), "").unwrap();
    let mut helper = as_helper("run", &dir);
    helper.stdout(Stdio::piped());
    let helper = helper.spawn().unwrap();
    let streamed = common::wait_for(Duration::from_secs(20), Duration::from_millis(20), || fs::metadata(&capture).is_ok_and(|meta| meta.len() > 0));
    assert!(streamed, "the guest's montauk streams");
    (helper, capture)
}

#[test]
fn a_capture_is_gone_however_the_run_ends() {
    // What an earlier run of the cell left in the capture's place is no
    // part of this one's: The guest streamed nothing, so nothing is read.
    let dir = staged("stale", "");
    let capture = cells::capture_file(&ticket(&dir), &rig(&dir), "k.7-3__stock__rep0");
    fs::create_dir_all(capture.parent().unwrap()).unwrap();
    fs::write(&capture, "a capture an earlier run was stopped on").unwrap();
    fs::write(dir.join("state/channel.bin"), END).unwrap();
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "RAN "), "clean-exit", "{out}");
    assert!(kept(&dir, "montauk.log").is_empty() && cell_json(&run_dir(&out)).get("analyze").is_none(), "{out}");
    assert!(!capture.exists());

    // A PRISM stopped while the guest runs removes what the guest's montauk
    // had streamed until then.
    let (mut helper, capture) = streaming("stopped");
    signal(helper.id(), "TERM");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGTERM), "it dies by the signal, its cleanup run");
    assert!(!capture.exists(), "the capture is removed");

    // One killed outright is cleaned up after by its watcher, which holds
    // the helper's stdout until it has.
    let (mut helper, capture) = streaming("killed");
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    let mut rest = String::new();
    helper.stdout.take().unwrap().read_to_string(&mut rest).unwrap();
    assert!(rest.contains(&format!("the cell's capture: rm -f {}", capture.display())), "{rest}");
    assert!(!capture.exists(), "the capture is removed");
}

#[test]
fn an_analysis_that_fails_leaves_its_reason_and_no_document() {
    for (switch, want) in [("montauk-fails", "montauk: reading the capture\nmontauk: its header is no capture's"), ("montauk-garbles", "exited 0, no JSON on stdout")] {
        let dir = staged(switch, "");
        fs::write(dir.join("state/channel.bin"), END).unwrap();
        fs::write(dir.join("state/capture.bin"), "a capture").unwrap();
        fs::write(dir.join("state").join(switch), "").unwrap();
        let out = printed(as_helper("run", &dir));
        assert_eq!(said(&out, "RAN "), "clean-exit", "the run is whole though its analysis is not: {out}");
        let run = run_dir(&out);
        let cell = cell_json(&run);
        assert_eq!(cell["analyze_error"], want, "{switch}");
        assert_eq!(cell["analyze"]["rc"], if switch == "montauk-fails" { 3 } else { 0 }, "{switch}");
        let left: Vec<String> = fs::read_dir(&run).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| name.starts_with("analyze")).collect();
        assert!(left.is_empty(), "{switch}: {left:?}");
        assert_eq!(cell["analyze"]["capture_bytes"], 9, "{switch}: how much there was to read is kept");
        assert!(!cells::capture_file(&ticket(&dir), &rig(&dir), "k.7-3__stock__rep0").exists(), "{switch}: and the capture is gone all the same");
    }
}

#[test]
fn a_guest_that_never_ran_is_recorded_as_one_and_its_fault_returned() {
    let dir = staged("dies", "");
    fs::write(dir.join("state/plays"), "dies").unwrap();
    let out = printed(as_helper("run", &dir));
    let why = said(&out, "FAILED ");
    assert!(why.contains("the stand-in cannot open its kernel"), "QEMU's own last line: {out}");
    let rig = rig(&dir);
    let found = cells::dirs(&ticket(&dir), &rig);
    assert_eq!((found.len(), found[0].len()), (1, 1), "the run has its folder all the same: {found:?}");
    let run = &found[0][0];
    let cell = cell_json(run);
    assert_eq!(cell["reason"], cells::UNSTARTED);
    assert!(cell["error"].as_str().unwrap().contains("the stand-in cannot open its kernel"), "{}", cell["error"]);
    assert!(cell["wall_seconds"].is_number() && cell.get("records").is_none() && cell.get("qemu").is_none(), "{cell:#}");
    assert!(!dir.join("rig/cache/guests").join("k.7-3__stock__rep0").exists(), "its disk is gone as any run's");
    let again = cells::load(run);
    assert_eq!((again.reason.as_str(), again.seconds, again.records.complete), (cells::UNSTARTED, 0.0, false));
}

#[test]
fn a_run_made_in_a_second_already_taken_waits_for_the_next() {
    let dir = staged("taken", "");
    fs::write(dir.join("state/channel.bin"), END).unwrap();
    let out = printed(as_helper("taken", &dir));
    let taken: Vec<PathBuf> = common::all_said(&out, "TAKEN ").into_iter().map(PathBuf::from).collect();
    let run = run_dir(&out);
    assert_eq!(taken.len(), 2, "{out}");
    assert!(taken.iter().all(|other| *other < run), "its name is past every one before it: {out}");
    assert!(run.join("cell.json").is_file() && taken.iter().all(|other| !other.join("cell.json").exists()), "and no run writes into another's folder");
    let found = cells::dirs(&ticket(&dir), &rig(&dir));
    assert_eq!(found, [vec![taken[0].clone(), taken[1].clone(), run]], "oldest first");
}

#[test]
fn a_folder_reads_as_the_run_it_was_however_far_the_host_got() {
    let dir = staged("left", "");
    let rig = rig(&dir);
    let t = ticket(&dir);
    let root = cells::root(&t, KERNEL, SCHEDULER, &rig);
    let make = |name: &str, cell: Option<Value>, reaped: Option<&str>| {
        let run = root.join(name);
        fs::create_dir_all(&run).unwrap();
        if let Some(cell) = cell {
            fs::write(run.join("cell.json"), cell.to_string()).unwrap();
        }
        if let Some(reaped) = reaped {
            fs::write(run.join(guest::REAP), reaped).unwrap();
        }
        run
    };
    // The host was stopped after the boot ended and before it wrote the
    // cell's end: The boot's own word stands.
    let running = json!({"ticket": TICKET, "kernel": KERNEL, "scheduler": SCHEDULER, "rep": 2, "reason": "running", "seconds": 0.0});
    let reaped = make("20261222-010203Z-rep2", Some(running.clone()), Some("stall 12.5\n"));
    let ran = cells::load(&reaped);
    assert_eq!((ran.reason.as_str(), ran.seconds, ran.rep), ("stall", 12.5, 2));
    // Stopped mid-boot, with no word at all, or one that is no word.
    let unreaped = make("20261222-010204Z-rep3", Some(running), None);
    assert_eq!((cells::load(&unreaped).reason.as_str(), cells::load(&unreaped).seconds), ("interrupted", 0.0));
    let garbled = make("20261222-010205Z-rep0", Some(json!({"reason": ""})), Some("clean-exit\n"));
    assert_eq!(cells::load(&garbled).reason, "interrupted");
    // A folder with no cell.json is named by where it lies.
    let bare = make("20261222-010206Z-rep7", None, Some("clean-exit 31.0\n"));
    fs::write(bare.join(cells::RESULTS), [kv("uname.release", "7.3.8-test"), END.to_vec()].concat()).unwrap();
    let ran = cells::load(&bare);
    assert_eq!((ran.ticket.as_str(), ran.kernel.as_str(), ran.scheduler.as_str(), ran.rep), ("sched-ext-scx-1", KERNEL, SCHEDULER, 7));
    assert_eq!((ran.reason.as_str(), ran.seconds, ran.records.complete, ran.records.get("uname.release")), ("clean-exit", 31.0, true, "7.3.8-test"));

    // A rep is the digits a folder's name ends on, and nothing else is one.
    for (name, rep) in [("20261222-010203Z-rep12", 12), ("x-rep0", 0), ("x-rep-3", 0), ("x-rep", 0), ("x-rep1a", 0), ("rep5", 0), ("a-rep2-rep9", 9), ("x", 0)] {
        assert_eq!(cells::rep_named(Path::new("/runs").join(name).as_path()), rep, "{name}");
    }
    assert_eq!(cells::cell_id("a kernel/7", "sched: b", 3), "a-kernel-7__sched-b__rep3");

    // Each cell's runs are its folders, oldest first, and a file is none.
    fs::write(root.join("20261222-000000Z-rep0"), "a file, no run").unwrap();
    assert_eq!(cells::dirs(&t, &rig), [vec![reaped, unreaped, garbled, bare]]);
    assert_eq!(cells::ticket_dir(&t, &rig), dir.join("rig/cache/tickets/sched-ext-scx-1"));
}
