//! prism vm: The one doorway to a QEMU guest, and a ticket's command line.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use prism_capture::Envelope;
use prism_capture::compare as pc;
use prism_core::line::Asks;
use prism_core::log::{self, Level};
use prism_core::paths;
use prism_core::tools::{self, SUBLIMATION};
use prism_core::user::{self, User};
use prism_records::Layout;
use prism_vm::boot::{self, Ask, Fault, Places, Provision, Sent};
use prism_vm::guest::{self, Guest};
use prism_vm::report::{self, Judged};
use prism_vm::rig::{self, Rig};
use prism_vm::{Overrides, Ticket, kernel, matrix, recording, slug};
use prism_work::Staged;

use crate::guests::{Given, Written};
use crate::json::Json;
use crate::words::{self, Flag, Forms};
use crate::{Ends, Stop};

const USAGE_HEAD: &str = "usage: prism vm FORM [OPTIONS] GUEST.toml [CMD...]
       prism vm FORM TICKET [OPTIONS]

  The one doorway to a QEMU guest. A guest is a file in its project's tree: Arch's cloud image
  with the packages and steps that provision it, the machine, the trees pushed in and what comes
  back. Each boot is KVM as the invoking user, under the box lock, and a child PRISM ends on any
  exit of its own.

forms:
  check GUEST.toml            what this box lacks for a run of the guest, each lack with its
                              fix, a provision to build among them
  build GUEST.toml            the image fetched and verified, then the guest provisioned over two
                              boots; nothing boots where the provision is built from what the
                              file says now. Its packages are listed beside it in packages.txt,
                              and the list of the provision before it kept in
                              packages.before.txt
  run GUEST.toml CMD...       a fresh overlay of the provision booted, the trees pushed in as git
                              sees them, CMD run inside with its lines as it prints them, what
                              the file names brought back and the guest powered off; a CMD that
                              fails leaves the guest's journal in the run's folder, journal.txt
  drive GUEST.toml CMD...     as run, with CMD started on the host beside the guest, and in its
                              environment PRISM_VM_SSH_PORT, PRISM_VM_SSH_KEY, PRISM_VM_SSH_USER,
                              PRISM_VM_GIT and PRISM_VM_RUN, the run's folder
  shell GUEST.toml            a fresh overlay booted, the trees pushed in and a session in it

  A guest whose file names a [kernel] in the image's place boots that kernel as it is, and
  nothing reaches into it: run takes no CMD and waits the boot out, check names what the boot
  lacks, build has nothing to provision, and drive and shell refuse it. Its run holds where the
  guest powers itself off within its bound. How the boot ended is one word, in reap-reason in
  the run's folder with the seconds it took: clean-exit; a word of QEMU's own where QEMU exited
  0 on anything else, such as guest-reset for a guest that panicked and reset; qemu-rcN where
  QEMU exited N; timeout past the bound; and stall for a guest stopped as frozen.

options, ahead of GUEST.toml, every word after it being CMD's own:";

const USAGE_TICKET: &str = "
the guest file:
  name = \"NAME\"               what its images are kept under, and its hostname
  [image]                     disk = \"30G\", what the image's disk grows to; packages = [...];
                              steps = [...], run on the first boot as the image's user, arch;
                              rebooted = [...], run on the second, on the kernel an upgrade
                              brought; {digest} in a step is the provision's
  [machine]                   memory = \"8G\" and cpus = N; sockets, cores and threads, all three
                              or none; ports = [\"NAME\"], each a serial port after the console
                              and a file in the run's folder; qemu = [...], the machine's own
                              options, {run} standing for the run's folder
  [[disk]]                    name, size and keep = true: A further disk, which outlives runs
  [run]                       root = true starts CMD as root; network = true leaves the network
                              open, where the guest's own firewall otherwise refuses what the
                              guest sends; bound = SECS, 3600 unless given; env = { NAME = \"v\" };
                              into = \"/opt\" lands each tree there under its own name, each at
                              its host path otherwise; push = [...], the trees; keep = [...],
                              the guest's folders that are kept from run to run, a build's
                              among them, on a disk PRISM makes: With any, each tree is kept
                              too, and a push sends what changed since the one before it;
                              pull = [...], the guest's paths that come back to the run's folder;
                              qemu = [...], the options run, drive and shell give QEMU after
                              the machine's own and a build's two boots never take, {run}
                              as there. A -device vfio-pci,host=ADDR among them gives the
                              guest a PCI device of the host's: check names what QEMU lacks
                              to take it, PRISM binding nothing, and QEMU may lock the
                              guest's memory and 1 GiB beside it, a limit PRISM raises
                              where the hard one allows or it runs as root
  [kernel]                    in [image]'s place: image = \"PATH\", the kernel that boots;
                              initramfs = \"PATH\"; append = \"...\", its words after PRISM's own
                              console=ttyS0. With it [machine] takes channels = [\"NAME\"], each
                              a virtio-serial port of that name and a file in the run's folder,
                              and pin = true, each vCPU held on a host CPU of its own before the
                              guest runs; a [[disk]] is name, size and fresh = true, made for
                              the run and removed with it, fs = \"ext4\" or \"xfs\" made on it by
                              the host and iops = N its throttle; and [run] is bound = SECS and
                              stall = SECS, the seconds no port's file may go without growing,
                              once the console has started, before the guest is stopped as
                              frozen

  A ticket: Each kernel it names booted with each of its schedulers loaded, every
  pairing one cell held to what the ticket expects of it. TICKET is a ticket file, or - with
  --ticket-id for a matrix the --kernel and --scheduler flags give whole. A cell boots on the
  kernel's guest above: Its kernel and its scheduler built on this box, the scheduler in the
  image beside PRISM's own first process and this box's montauk, veristat run over the exact
  objects the binary loads, and what the guest sends kept in the run's folder under
  ~/.cache/prism/vm/tickets. The image holds PRISM's workloads too, on PATH as
  prism-probe, prism-work, prism-game and prism-load, the programs a bench runs on the box.

  A ticket that names a bench, by --bench or a [bench] table, runs its cells in every guest: As
  the phase bench, in the six load phases' place, by PRISM's own binary in the image and under
  whatever scheduler the cell attached. The guest runs the cells and reads nothing. What it kept
  comes back to the box, each recorded draw's capture by a port of its own, and is read here as
  a pass of the box's is, by sublimation and this box's montauk. Each kernel's schedulers are
  the arms of one run of the bench: Its report and a .prom an iteration under ~/.cache/prism, as
  prism bench leaves them, and each arm's recordings under /tmp/prism. A scheduler the ticket
  loads is the arm OPS (LABEL), the kernel's own is eevdf, and every row carries the kernel's
  label and the guest's sockets, cores and threads as kernel and topology, so a guest's rows
  pool with the box's only where prism compare is told --drop-label kernel --drop-label
  topology. The report's head says the machine each guest's kernel showed, its last-level
  caches among it. A cell's counters are not read in a guest, a draw that drains takes 3 CPUs
  as it does on the box, and a bench that calibrates, grades the loads it makes, plays a stream
  or installs a montauk runs on the box alone.

a ticket's forms, check, build and run taking one in a guest file's place:
  show TICKET                 the effective ticket, then each cell's merged expectation as
                              comments, so the whole still reads as a ticket
  check TICKET                what this box lacks to build and run the matrix, each lack with
                              its fix
  build TICKET                every kernel, scheduler and image the cells boot, each built
                              where it is not kept from a build before. One kernel takes 15 GiB
                              while it builds: Under /tmp, or under ~/.cache/prism where /tmp,
                              or the memory it is made of, has not the room
  run TICKET                  build, then every cell booted, each of its reps in turn, and the
                              report
  report TICKET               the recorded runs judged again against the ticket as it stands,
                              with nothing booted: report.txt and summary.md in the ticket's
                              folder, a narrowed matrix's under a name of its own. A kernel's
                              schedulers that left recordings of load are compared in it as
                              prism compare reads them, a group a scheduler and a run a rep,
                              a series a pid or a tid keys left out, and the whole comparison
                              is kept beside it, compare-KERNEL.json

a ticket may also say:
  [ticket]                    ci = { workflow = \"URL\", jobs = [\"JOB\"] } holds it to the kernels a
                              GitHub workflow's jobs run on, each git kernel by its url and ref
                              against the url and tag of the jobs' matrices: check names what
                              has drifted, and build and run refuse a ticket that has
  [[scheduler]]               presets = [\"DIR\"], bpftool's dumps of the constants a real load
                              set, each a file or a folder's every .json, under the crate for
                              a cargo build: veristat runs bare and once more under each, as
                              sched_ext's CI does, and a program that fails under one is named
                              PROG under PRESET
  [bench]                     name = \"NAME\", a bench PRISM carries or a bench file's path, with
                              cells = [...], iterations = N, probes = [...], maps = [...] and
                              trace = false, each as its option below
  [run]                       sockets = N, as --sockets; attach_hold_s = N, which holds the thread
                              that loads a scheduler still for N seconds in its load, every
                              other thread of its program running on; and sysrq_after_ms = N, how
                              long after a scheduler's attach the phase sysrq puts it out: At
                              once unless given, and where the phases between took longer
  [[expect]]                  exit = \"0\", how the scheduler's program ends, however it was
                              ended: A status, nonzero for any but 0, or a signal, sig6

a ticket's options:";

const USAGE_TAIL: &str = "
exit status: 0 when every part held: check where a run can go ahead, build where the guest is
provisioned, run and drive where CMD exited 0, a kernel's run where its guest powered itself
off, and a ticket's run and report where every cell matches what the ticket expects and its
bench held in every guest. 1 where one did not: A lack, a guest that failed at its boot or in a
step of its build, a CMD that exited otherwise or ran past its bound, a kernel's boot that ended
any other way, a ticket's build that failed, a cell that does not match, did not finish or has
no run, and a bench with an arm that did not hold.
2 where nothing was booted: A usage error, a file or a ticket that breaks one of its rules, a
box that cannot boot the guest or build the ticket, or a guest with no provision built from
what its file says now. 2 is run's and drive's end too where the guest failed ahead of CMD, so
that 1 is always CMD's own. 77 where what the run was to go after did not pass. A CMD's own 77 or
78, a test's word that nothing ran and that it passed with a part it could not run, is what
run and drive end with too.";

/// The forms that take a guest file.
const GUEST_FORMS: [&str; 5] = ["check", "build", "run", "drive", "shell"];
/// The forms that take a ticket: check, build and run take one in a guest
/// file's place.
const TICKET_FORMS: [&str; 5] = ["show", "check", "build", "run", "report"];

struct Opts {
    sub: String,
    ticket: String,
    /// What the ticket's file holds, read once.
    file: Result<Vec<u8>, String>,
    ticket_id: Option<String>,
    kernels: Vec<String>,
    schedulers: Vec<String>,
    over: Overrides,
    keep_build: bool,
    /// Whether the run a ticket's bench would make is said in the run's
    /// place.
    plan: bool,
    json: bool,
    line: Asks,
    floor: Level,
}

/// What a form that takes a guest file is asked.
#[derive(Default)]
struct Asked {
    form: String,
    file: PathBuf,
    command: Vec<String>,
    push: Vec<PathBuf>,
    /// The folders of the guest kept beside its file's.
    keep: Vec<String>,
    /// The one port of this box's the guest reaches.
    reach: Option<u16>,
    out: Option<PathBuf>,
    montauk: Option<Vec<String>>,
    /// What --probes puts in the environment of the recording's montauk.
    armed: Vec<(String, String)>,
    json: bool,
    line: Asks,
    floor: Level,
}

/// The forms that run a command beside or in a guest.
const RUNS: Forms = &["run", "drive"];
/// A guest file's forms that take a place in the line.
const STARTS: Forms = &["build", "run", "drive", "shell"];
/// A ticket's forms that build.
const BUILDS: Forms = &["build", "run"];

/// Every option of a guest file's forms, in the usage text's order, with
/// the forms that take it: None for one every form takes.
const GUEST: &[Flag<Asked, Forms>] = &[
    Flag::valued(&["--push"], &["run", "drive", "shell"], |a, v| words::add(&mut a.push, PathBuf::from(v)), "      --push PATH             one more tree to push, after the file's; repeatable. A folder goes
                              in as git sees it, uncommitted work included, and a file alone,
                              each as it stands when the command is sent, whatever is written
                              there while it waits for the box. One git ignores or does not
                              know, such as a build's, goes in whole, as it stands at the push
                              (run, drive, shell)"),
    Flag::valued(&["--keep"], &["run", "drive", "shell"], |a, v| guest::kept_folder(&v).map(|folder| a.keep.push(folder)).map_err(|why| format!("--keep {why}")), "      --keep PATH             one more folder of the guest kept from run to run, as [run] keep
                              says; repeatable (run, drive, shell)"),
    Flag::valued(&["--reach"], &["run", "shell"], |a, v| words::set(&mut a.reach, port(&v)?), "      --reach PORT            the guest reaches port PORT of this box at its own 127.0.0.1:PORT,
                              and nothing else of it; prism arm --background starts what serves
                              there and ends it with the run (run, shell)"),
    Flag::valued(&["--out"], RUNS, |a, v| words::set(&mut a.out, PathBuf::from(v)), "      --out DIR               the run's folder, in place of /tmp/prism/vm/NAME/STAMP (run, drive)"),
    Flag::valued(&["--montauk"], RUNS, montauk, "      --montauk ARGS          CMD recorded in the guest by this box's montauk, from ahead of CMD's
                              start to its end: ARGS is montauk's own, --trace PATTERN among it,
                              as in '--trace make --trace-syscall-set'. The capture comes back as
                              events.bin in the run's folder, what montauk printed beside it as
                              montauk.log (run, drive)"),
    Flag::valued(&["--probes"], RUNS, |a, v| prism_capture::probe_sets(&v).map(|sets| a.armed = prism_capture::probe_env(&sets)).map_err(|e| format!("--probes: {e}")), "      --probes LIST           montauk's probe sets --montauk's recording arms: storm, resched,
                              dsq and placed (run, drive)"),
    Flag::alone(&["--json"], RUNS, |a| a.json = true, "      --json                  the log on stderr, and one document on stdout where the run
                              reached CMD, or a kernel's guest ran (run, drive)"),
    Flag::valued(&["--after"], STARTS, |a, v| words::line(&mut a.line, "--after", v), "      --after LIST, --job NAME, --later
                              the run's place in the line for the box, as prism --help says; a
                              ticket's too (build, run, drive, shell)"),
    Flag::valued(&["--job"], STARTS, |a, v| words::line(&mut a.line, "--job", v), ""),
    Flag::alone(&["--later"], STARTS, |a| a.line.later = true, ""),
    Flag::alone(&["-q", "--quiet"], &[], |a| a.floor = Level::Warn, "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], &[], |a| a.floor = Level::Debug, "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], &[], "  -h, --help                  this text"),
];

/// Every option of a ticket's forms, as GUEST holds a guest file's, and
/// after them the line's, which the usage text says with a guest file's.
const TICKET: &[Flag<Opts, Forms>] = &[
    Flag::alone(&["--keep-build"], BUILDS, |o| o.keep_build = true, "      --keep-build            a kernel's worktree and objects stay once it is built (build, run)"),
    Flag::alone(&["--json"], &["run", "report"], |o| o.json = true, "      --json                  the log on stderr, and one document on stdout: Each cell's
                              verdict, with its verifier counts, and where a run read a bench
                              each kernel's report and metrics (run, report)"),
    Flag::valued(&["--ticket-id"], &[], |o, v| words::set(&mut o.ticket_id, v), "      --ticket-id ID          the ticket's id for -, or a new id for a ticket file"),
    Flag::valued(&["--kernel"], &[], |o, v| words::add(&mut o.kernels, v), "      --kernel SPEC           a kernel, replacing the ticket's of its label or joining the
                              matrix; repeatable: LABEL=git:URL@SHA[#REF] with mirror=,
                              config=, env=, cc= and note=; LABEL=image:PATH with modules=
                              and note=; or LABEL=running, the kernel this box runs, with
                              note=, each option after a comma and no value holding one. A
                              ticket's [[kernel]] says the same as kind = \"running\""),
    Flag::valued(&["--scheduler"], &[], |o, v| words::add(&mut o.schedulers, v), "      --scheduler SPEC        a scheduler, as --kernel: LABEL=cargo:DIR, a worktree as it
                              stands, or LABEL=cargo:REPO@COMMIT[:SUBDIR], REPO a remote or a
                              local repository, with bin=, pkg=, ops=, ref=, note=, arg=,
                              sha256=RELPATH:HEX, mirror=, input= and preset=;
                              LABEL=binary:PATH with obj=, arg=, ops=, note=, sha256= and
                              preset=; or LABEL=none, the kernel's own, with arg=, ops= and
                              note="),
    Flag::valued(&["--only-kernel"], &[], |o, v| more(&mut o.over.only_kernels, &v), "      --only-kernel LIST      the matrix narrowed to these kernel labels; repeatable"),
    Flag::valued(&["--only-scheduler"], &[], |o, v| more(&mut o.over.only_schedulers, &v), "      --only-scheduler LIST   the matrix narrowed to these scheduler labels; repeatable"),
    Flag::valued(&["--reps"], &[], |o, v| words::set(&mut o.over.reps, count("--reps", &v)?), "      --reps N                runs of each cell: 1 with a bench, whose iterations are its runs"),
    Flag::valued(&["--duration"], &[], |o, v| words::set(&mut o.over.duration, count("--duration", &v)?), "      --duration SECS         seconds a load phase holds for"),
    Flag::valued(&["--smp"], &[], |o, v| words::set(&mut o.over.smp, count("--smp", &v)?), "      --smp N                 the guest's CPUs"),
    Flag::valued(&["--threads"], &[], |o, v| words::set(&mut o.over.threads, count("--threads", &v)?), "      --threads N             SMT threads a guest core"),
    Flag::valued(&["--sockets"], &[], |o, v| words::set(&mut o.over.sockets, count("--sockets", &v)?), "      --sockets N             the guest's sockets, one a NUMA node unless given and a multiple
                              of --numa: The way to more last-level caches than nodes"),
    Flag::valued(&["--numa"], &[], |o, v| words::set(&mut o.over.numa, count("--numa", &v)?), "      --numa N                the guest's NUMA nodes"),
    Flag::valued(&["--mem"], &[], |o, v| words::set(&mut o.over.mem, v), "      --mem SIZE              the guest's memory as qemu's -m takes it, such as 4G or 4096M"),
    Flag::valued(&["--phases"], &[], |o, v| words::set(&mut o.over.phases, labels(&v)), "      --phases LIST           these of the guest's phases: veristat, attach, strand, ioflood,
                              idleping, lockblock, affinity, mixed and detach. Four more run
                              only where named, each a CPU hotplug beside the scheduler:
                              narrow, the upper half of the CPUs offline ahead of the attach;
                              offline, one down under load for the duration and no less than
                              12 s, then back; flap, one down and back over and over while
                              the detach runs; and widen, every CPU back after the detach.
                              Two more end the scheduler in detach's place, and hold where the
                              kernel gives that as its reason and the scheduler's program then
                              leaves by itself: stall, a real-time thread over one of its tasks
                              on one CPU until the kernel's own watchdog puts it out; and
                              sysrq, SysRq-S, the clean way out. bench is a ticket's bench, and
                              stands wherever the ticket names one"),
    Flag::valued(&["--bench"], &[], |o, v| words::set(&mut o.over.bench, v), "      --bench NAME            the bench whose cells run in each guest: One PRISM carries, or a
                              bench file's path"),
    Flag::valued(&["--cells"], &[], |o, v| words::set(&mut o.over.bench_cells, labels(&v)), "      --cells LIST            these of the bench's cells"),
    Flag::valued(&["--iterations"], &[], |o, v| words::set(&mut o.over.bench_iterations, count("--iterations", &v)?), "      --iterations N          timed runs of each cell in one boot, the bench's own unless given"),
    Flag::valued(&["--probes"], &[], |o, v| words::set(&mut o.over.bench_probes, labels(&v)), "      --probes LIST           montauk's probe sets each draw arms beside its cell's own"),
    Flag::valued(&["--maps"], &[], |o, v| words::set(&mut o.over.bench_maps, labels(&v)), "      --maps LIST             fields of the scheduler's BPF maps, each MAP or MAP.FIELD, read
                              in the guest once a second over each run, beside its cell's own"),
    Flag::alone(&["--no-trace"], &[], |o| o.over.bench_trace = Some(false), "      --no-trace              no recorded draw"),
    Flag::alone(&["--plan"], &["run"], |o| o.plan = true, "      --plan                  the run the ticket's bench would make, with nothing built or
                              booted: Each boot's pass as prism bench --plan counts one arm at
                              the guest's width, beside the bound --timeout gives the cell;
                              with --json, one document (run)"),
    Flag::valued(&["--timeout"], &[], |o, v| words::set(&mut o.over.timeout, count("--timeout", &v)?), "      --timeout SECS          wall seconds for one cell, its boot included"),
    Flag::valued(&["--stall"], &[], |o, v| words::set(&mut o.over.stall_s, count("--stall", &v)?), "      --stall SECS            seconds without output on any port that reap a guest: 0 never,
                              else at least 60"),
    Flag::alone(&["--pin-vcpus"], &[], |o| o.over.pin_vcpus = Some(true), "      --pin-vcpus             each vCPU on a host CPU of its own"),
    Flag::alone(&["-q", "--quiet"], &[], |o| o.floor = Level::Warn, "  -q, --quiet                 warnings and errors only"),
    Flag::alone(&["-v", "--verbose"], &[], |o| o.floor = Level::Debug, "  -v, --verbose               debug lines too"),
    Flag::help(&["-h", "--help"], &[], "  -h, --help                  this text"),
    Flag::valued(&["--after"], BUILDS, |o, v| words::line(&mut o.line, "--after", v), ""),
    Flag::valued(&["--job"], BUILDS, |o, v| words::line(&mut o.line, "--job", v), ""),
    Flag::alone(&["--later"], BUILDS, |o| o.line.later = true, ""),
];

fn montauk(a: &mut Asked, given: String) -> Result<(), String> {
    let words = prism_arms::split(&given).map_err(|e| format!("--montauk: {e}"))?;
    match recording::words_refusal(&words) {
        Some(why) => Err(why),
        None => words::set(&mut a.montauk, words),
    }
}

/// The labels of a LIST, split at its commas.
fn labels(value: &str) -> Vec<String> {
    value.split(',').filter(|x| !x.is_empty()).map(String::from).collect()
}

/// A repeatable LIST's labels, after the ones given before it.
fn more(into: &mut Vec<String>, value: &str) -> Result<(), String> {
    into.extend(labels(value));
    Ok(())
}

/// A port of this box's for a guest to reach. One below 1024 is root's to
/// open, and the guest's end is opened by its image's own user.
fn port(v: &str) -> Result<u16, String> {
    v.parse().ok().filter(|port| *port >= 1024).ok_or_else(|| format!("--reach {v}: a port from 1024 to 65535"))
}

fn count(flag: &str, v: &str) -> Result<i64, String> {
    v.parse().map_err(|_| format!("{flag} {v}: a whole number"))
}

fn usage() -> String {
    format!("{USAGE_HEAD}\n{}\n{USAGE_TICKET}\n{}\n{USAGE_TAIL}", words::lines(GUEST), words::lines(TICKET))
}

/// The words after `prism vm`, read as a ticket's form reads them: The
/// form, the word in the TICKET's place wherever the reading reached one,
/// and what the form is asked.
struct Read {
    form: String,
    ticket: Option<String>,
    asked: Result<Option<Opts>, String>,
}

/// One word of a ticket's command line read into `o`, with the value an
/// option takes after it: The option, where the word gives one.
fn word(text: &str, rest: &mut std::slice::Iter<'_, OsString>, o: &mut Opts, ticket: &mut Option<String>) -> Result<Option<&'static Flag<Opts, Forms>>, String> {
    if let Some(flag) = words::read(TICKET, text, rest, o)? {
        return Ok(Some(flag));
    }
    let (name, written) = words::option(text);
    // A guest file's own, read with its value so the word after it is
    // still the one in the TICKET's place.
    if let Some(guest) = words::flag(GUEST, name) {
        if guest.reads_value() {
            words::value(name, written, rest)?;
        }
        return Err(format!("{name} goes with a guest file, not a ticket"));
    }
    match name {
        f if f.starts_with('-') && f != "-" => return Err(format!("unknown option {f}")),
        w if o.sub.is_empty() => o.sub = w.to_string(),
        w if ticket.is_none() => *ticket = Some(w.to_string()),
        w => return Err(format!("unexpected argument {w}")),
    }
    Ok(None)
}

/// Every word read as a ticket's form reads it. A word that cannot be is
/// passed over once its refusal is kept, so the word in the TICKET's place
/// is found wherever it stands: It is what says whose form this is.
fn parse(args: &[OsString]) -> Read {
    let mut o = Opts {
        sub: String::new(),
        ticket: String::new(),
        file: Ok(Vec::new()),
        ticket_id: None,
        kernels: Vec::new(),
        schedulers: Vec::new(),
        over: Overrides::default(),
        keep_build: false,
        plan: false,
        json: false,
        line: Asks::default(),
        floor: Level::Info,
    };
    let (mut ticket, mut wrong, mut help) = (None, None, false);
    let mut given = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let read = match arg.to_str() {
            Some(text) => word(text, &mut rest, &mut o, &mut ticket),
            None => Err(format!("{} is not UTF-8", arg.to_string_lossy())),
        };
        match read {
            Ok(Some(flag)) if flag.helps() && wrong.is_none() => {
                help = true;
                break;
            }
            Ok(Some(flag)) => given.push(flag),
            Ok(None) => {}
            Err(e) => {
                wrong.get_or_insert(e);
            }
        }
    }
    let form = o.sub.clone();
    let sub = form.as_str();
    let asked = match (wrong, ticket.clone(), given.iter().find_map(|flag| flag.refused(sub))) {
        (Some(e), ..) => Err(e),
        _ if help => Ok(None),
        _ if sub.is_empty() => Err("no subcommand given".into()),
        _ if !TICKET_FORMS.contains(&sub) => Err(format!("unknown subcommand {sub}")),
        (None, None, _) => Err(format!("{sub} takes a TICKET: a ticket file, or - with --ticket-id")),
        (None, Some(_), Some(refusal)) => Err(refusal),
        (None, Some(_), None) if o.plan && (o.keep_build || o.line.given().is_some()) => Err(format!("--plan runs nothing, and {} is a run's", if o.keep_build { "--keep-build" } else { o.line.given().unwrap_or_default() })),
        (None, Some(t), None) => {
            o.ticket = t;
            Ok(Some(o))
        }
    };
    Read { form, ticket, asked }
}

/// What `form` is asked: Its options, which come ahead of the guest file,
/// the file, and every word after it as the command's own. An option the
/// form does not take is refused where it stands, its value unread.
fn parse_guest(form: &str, args: &[OsString]) -> Result<Option<Asked>, String> {
    let runs = RUNS.contains(&form);
    let mut a = Asked { form: form.to_string(), ..Asked::default() };
    let said = |arg: &OsString| arg.to_str().map(String::from).ok_or_else(|| format!("{} is not UTF-8", arg.to_string_lossy()));
    let mut args = args.iter();
    let mut file = None;
    while let Some(arg) = args.next() {
        let text = said(arg)?;
        let (name, written) = words::option(&text);
        match words::flag(GUEST, name) {
            Some(flag) if flag.helps() => return Ok(None),
            Some(flag) => match flag.refused(form) {
                Some(refusal) => return Err(refusal),
                None => flag.take(written, &mut args, &mut a)?,
            },
            None if name.starts_with('-') => return Err(format!("unknown option {name}")),
            None => {
                file = Some(PathBuf::from(&text));
                break;
            }
        }
    }
    if !a.armed.is_empty() && a.montauk.is_none() {
        return Err("--probes arms the recording --montauk makes, and this run names none".into());
    }
    a.file = file.ok_or_else(|| format!("{form} takes a guest file: prism vm {form} [OPTIONS] GUEST.toml{}", if runs { " CMD..." } else { "" }))?;
    a.command = args.map(said).collect::<Result<_, _>>()?;
    // A file that names a kernel has no command to take: Its run is the
    // boot, and the forms that reach into a guest refuse it once it is read.
    let boots = guest::boots_kernel(&a.file);
    match (runs, a.command.is_empty()) {
        (true, true) if !boots => Err(format!("{form} takes the command to run, after the guest file")),
        (true, false) if boots && form == "run" => Err(format!("run takes no command with a guest that boots a kernel: {} is one", a.command[0])),
        (false, false) => Err(format!("{form} takes no command: {} is one", a.command[0])),
        _ => Ok(Some(a)),
    }
}

/// prism vm.
pub fn run(args: &[OsString]) -> Ends {
    // PRISM's own word to itself inside a ticket's guest.
    if args.first().is_some_and(|first| first == "inside") {
        return crate::inside::run(&args[1..]);
    }
    let read = parse(args);
    let form = read.form.as_str();
    // The file in the TICKET's place is read here and nowhere after: Its
    // bytes say whose form this is and are the ticket where it is one, and
    // a pipe gives them one time.
    let file = read.ticket.as_deref().filter(|named| *named != "-").map(|named| prism_vm::read_ticket(Path::new(named)));
    // check, build and run are a ticket's where the word after them names
    // one, and a guest file's otherwise.
    let ticket = read.ticket.as_deref() == Some("-") || matches!(&file, Some(Ok(bytes)) if prism_vm::is_ticket(bytes));
    if GUEST_FORMS.contains(&form) && !(TICKET_FORMS.contains(&form) && ticket) {
        // Every word after a guest file is its command's own, so its form
        // is where the reading starts.
        return match args.first().and_then(|first| first.to_str()) {
            Some(first) if first == form => guest_form(form, &args[1..]),
            _ => {
                let _ = writeln!(io::stderr(), "prism vm: {form} comes first and its options after it, as in prism vm {form} [OPTIONS] GUEST.toml\n\n{}", usage());
                Ok(2)
            }
        };
    }
    let mut o = words::asked("prism vm", &usage(), read.asked)?;
    if let Some(file) = file {
        o.file = file;
    }
    if o.sub != "show" && !o.plan {
        return ticket_form(&o);
    }
    // stdout carries the ticket alone, or the plan.
    log::to_stderr();
    log::set_floor(o.floor);
    let me = crate::invoking()?;
    let said = effective(&o, &me.home).and_then(|t| match o.plan {
        false => {
            let mut out = io::stdout().lock();
            let _ = out.write_all(prism_vm::shown(&t).as_bytes());
            let _ = out.flush();
            Ok(())
        }
        true => match Given::of(&t, &Rig::of(&me.home))? {
            Some(given) => {
                given.show(&t, o.json);
                Ok(())
            }
            None => Err("--plan says the run a ticket's bench would make, and this ticket names none: Add --bench NAME".to_string()),
        },
    });
    said.map(|()| 0).map_err(crate::setup_error)
}

/// The ticket the command line gives: Its file, or a new one for -, with
/// every flag laid over it.
fn effective(o: &Opts, home: &Path) -> Result<Ticket, String> {
    let id = o.ticket_id.as_deref().filter(|id| !id.is_empty());
    let t = match (o.ticket.as_str(), id) {
        ("-", Some(id)) => Ticket::new(id),
        ("-", None) => return Err("TICKET - needs --ticket-id".into()),
        (path, id) => {
            let mut t = prism_vm::ticket_of(o.file.as_ref().map_err(String::clone)?, Path::new(path), home)?;
            if let Some(id) = id {
                t.id = id.to_string();
            }
            t
        }
    };
    let mut over = o.over.clone();
    over.kernels = o.kernels.iter().map(|a| prism_vm::parse_kernel(a, home)).collect::<Result<_, _>>()?;
    over.schedulers = o.schedulers.iter().map(|a| prism_vm::parse_scheduler(a, home)).collect::<Result<_, _>>()?;
    prism_vm::overlaid(t, &over)
}

/// A form on a ticket that builds, boots or judges. Whatever it starts is a
/// child under the exit guard, which the form's own exit runs.
fn ticket_form(o: &Opts) -> Ends {
    let _guard = crate::open(o.json, Some(o.floor), Some(&o.line));
    crate::end(ticket_served(o))
}

fn ticket_served(o: &Opts) -> Ends {
    crate::intro(&format!("vm {}", o.sub), None);
    let me = crate::invoking()?;
    // A ticket that breaks a rule is refused with nothing written.
    let t = effective(o, &me.home).map_err(crate::setup_error)?;
    // Recorded runs are held to the ticket's programs as they stand, and a
    // program that is not there holds none of them.
    if o.sub == "report"
        && let Some(gone) = prism_vm::unbuilt(&t).into_iter().next()
    {
        return Err(crate::setup_error(gone));
    }
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return Err(crate::setup_error(why));
    }
    if let Err(e) = log::start("prism-vm", &layout.tmp, o.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    let mut rig = Rig::of(&me.home);
    let builds = matches!(o.sub.as_str(), "build" | "run");
    // Every cell's image carries PRISM's workloads as the box runs them.
    if builds {
        rig.programs = Staged::stage(&paths::workloads()).map_err(|e| crate::setup_error(format!("the workloads did not stage: {e}")))?.all();
    }
    // A ticket's bench is read ahead of anything built: One that no guest
    // takes is refused with nothing written.
    let given = match o.sub.as_str() {
        "report" => None,
        _ => Given::of(&t, &rig).map_err(crate::setup_error)?,
    };
    // Its cells are run in the guest by PRISM itself, as this binary stands.
    if builds && given.is_some() {
        rig.programs.push(own_binary().map_err(crate::setup_error)?);
    }
    let cells = t.cells().len();
    log::info(format!("TICKET: {}, {} kernels by {} schedulers, {cells} cells of {} reps", t.id, t.kernels.len(), t.schedulers.len(), t.run.reps));
    if let Some(given) = &given {
        log::info(format!("BENCH: {}", given.said()));
    }
    let ends = match o.sub.as_str() {
        "check" => Ok(ticket_check(&t, &rig, &me)),
        "build" => ticket_build(o, &t, &rig, &me).map(|_| 0),
        "run" => ticket_run(o, &t, &rig, &me, &layout, given.as_ref()),
        _ => Ok(ticket_report(o, &t, &rig, &me, 0, None)),
    };
    log::finish();
    ends
}

/// PRISM's own binary as a cell's image takes it: Under the name the
/// guest's first process starts it by.
fn own_binary() -> Result<PathBuf, String> {
    let own = std::env::current_exe().map_err(|e| format!("PRISM's own binary, which a ticket's bench runs in the guest: {e}"))?;
    match own.file_name().is_some_and(|name| name == "prism") {
        true => Ok(own),
        false => Err(format!("a ticket's bench is run in the guest by PRISM's own binary as prism, and this one is {}", own.display())),
    }
}

fn ticket_check(t: &Ticket, rig: &Rig, me: &User) -> i32 {
    for short in matrix::tight(t, rig, me) {
        log::warn(format!("TIGHT: {short}"));
    }
    lacking(&matrix::lacks(t, rig, me), format!("{} can be built and run on this box", t.id))
}

/// Each lack named, or `clear` said where the box lacks nothing: Whether it
/// lacks something, as an exit code.
fn lacking(lacks: &[String], clear: String) -> i32 {
    for lack in lacks {
        log::error(format!("LACK: {lack}"));
    }
    if lacks.is_empty() {
        log::info(clear);
    }
    i32::from(!lacks.is_empty())
}

/// Everything the ticket's cells boot, built under the box lock, which the
/// caller holds on with.
fn ticket_build(o: &Opts, t: &Ticket, rig: &Rig, me: &User) -> Result<(matrix::Built, Option<prism_core::boxlock::BoxLock>), Stop> {
    // What can be refused is refused before the wait on the box.
    matrix::able(t, rig, me).map_err(|e| fault(&e))?;
    let lock = crate::take_box(me)?;
    let built = matrix::build(t, rig, me, o.keep_build).map_err(|e| fault(&e))?;
    log::blank();
    log::info(format!("{}: {} kernels, {} schedulers and {} images are ready", t.id, built.kernels.len(), built.schedulers.len(), built.initrds.len()));
    Ok((built, lock))
}

/// A ticket's run: 0 where every cell matches what the ticket expects of
/// it, 1 where one does not or could not run or the build failed, and 2
/// where the box cannot build the ticket.
fn ticket_run(o: &Opts, t: &Ticket, rig: &Rig, me: &User, layout: &Layout, given: Option<&Given>) -> Ends {
    let (built, lock) = ticket_build(o, t, rig, me)?;
    let unrun = matrix::run(t, &built, rig, me, given.map(Given::inside), &captured);
    // A bench's passes are read with the box still held: montauk reads
    // each draw's capture whole.
    let bench = given.map(|given| (given.name(), given.read(t, &built, layout, me)));
    drop(lock);
    Ok(ticket_report(o, t, rig, me, unrun, bench.as_ref().map(|(name, written)| (*name, written))))
}

/// The words a narrowed matrix's report is named and headed by: Nothing
/// for the whole matrix.
fn narrowed(o: &Opts) -> (String, String) {
    let (kernels, schedulers) = (&o.over.only_kernels, &o.over.only_schedulers);
    if kernels.is_empty() && schedulers.is_empty() {
        return (String::new(), String::new());
    }
    let or_all = |labels: &[String], between: &str| if labels.is_empty() { "all".to_string() } else { labels.join(between) };
    (
        format!("{}__{}", slug(&or_all(kernels, "+")), slug(&or_all(schedulers, "+"))),
        format!("kernels {} and schedulers {}", or_all(kernels, ", "), or_all(schedulers, ", ")),
    )
}

fn cell_json(c: &Judged) -> Json {
    let e = c.judged();
    let programs = e.map(|e| e.veristat.programs.as_slice()).unwrap_or_default();
    let program = |p: &report::Program| {
        Json::obj([("file", Json::str(&p.file)), ("prog", Json::str(&p.prog)), ("preset", Json::opt_str(Some(p.preset.clone()).filter(|p| !p.is_empty()))), ("verdict", Json::str(&p.verdict)), ("insns", Json::str(&p.insns)), ("states", Json::str(&p.states)), ("peak_states", Json::str(&p.peak_states))])
    };
    Json::obj([
        ("kernel", Json::str(&c.kernel)),
        ("scheduler", Json::str(&c.scheduler)),
        ("verdict", Json::str(c.verdict)),
        ("reps", Json::str(report::reps(c))),
        ("reaped", Json::opt_str(e.map(|e| e.reason.as_str()))),
        ("veristat", Json::str(report::phase_cell(e, "veristat"))),
        ("attach", Json::str(report::phase_cell(e, "attach"))),
        ("phases", Json::str(report::phase_cell(e, "phases"))),
        ("detach", Json::str(report::phase_cell(e, "detach"))),
        ("notes", Json::str(report::cell_notes(c))),
        ("dir", Json::opt_str(e.map(|e| e.dir.to_string_lossy()))),
        ("programs", Json::Arr(programs.iter().map(program).collect())),
    ])
}

/// montauk's envelope at `at`, a run's analysis as this box's montauk
/// printed it, in the plain values the guests' report takes: None where
/// there is none, or none that reads.
fn captured(at: &Path) -> Option<report::Captured> {
    let envelope = Envelope::parse(&fs::read(at).ok()?).ok()?;
    let count = |field: &str| envelope.trace(field).map_or(0, |n| n as u64);
    let offender = |o: &prism_capture::Offender| report::Offender { sev: o.sev, kind: o.kind.clone(), id: o.id.clone(), metric: o.metric.clone(), value: o.value };
    let found = |r: &prism_capture::Report| report::Found { name: r.name.clone(), class: r.class.clone(), verdict: r.verdict.clone(), offenders: r.offenders.iter().map(offender).collect() };
    Some(report::Captured { events: count("events"), kept: envelope.trace("capture_completeness"), dropped: count("dropped_events"), reports: envelope.reports.iter().map(found).collect() })
}

/// One kernel's schedulers compared on their recordings as prism compare
/// reads them, a group a scheduler and a run a rep, with the whole
/// comparison kept beside the report: montauk's version and commit are the
/// recorder's and no series', so they stay out of every cell, and a series
/// a pid or a tid keys stays out whole, since a boot's pids name other
/// processes in the next.
fn across(t: &Ticket, tag: &str, rig: &Rig, me: &User, r: &report::Recorded) -> report::Across {
    let schedulers = r.schedulers.iter().map(|(name, runs)| (name.clone(), runs.len())).collect();
    let mut out = report::Across { kernel: r.kernel.clone(), schedulers, ..report::Across::default() };
    let read = || -> Result<(pc::Compared, usize, Vec<[String; 7]>), String> {
        let montauk = tools::montauk("The comparison reads its rows")?;
        if tools::on_path(SUBLIMATION).is_none() {
            return Err(format!("{SUBLIMATION} is not on PATH"));
        }
        let paths: Vec<PathBuf> = r.schedulers.iter().flat_map(|(_, runs)| runs.iter().cloned()).collect();
        let ask = pc::Ask {
            axis: pc::Axis::Group(r.schedulers.clone()),
            drop: vec!["version".to_string(), "commit".to_string()],
            pairs: Some(pc::Pairs::All),
            ..pc::Ask::by("group")
        };
        let (rows, left_out) = pc::without(pc::rows(montauk.as_os_str(), &paths, None)?, &report::OF_ONE_BOOT);
        let c = pc::compared(&rows, &ask)?;
        let under = pc::pairs_under(&c, report::UNDER_P)?;
        Ok((c, left_out, under))
    };
    let (c, left_out, under) = match read() {
        Ok(read) => read,
        Err(e) => {
            log::warn(format!("{}: its schedulers are not compared: {e}", r.kernel));
            out.error = e.lines().next().unwrap_or_default().to_string();
            return out;
        }
    };
    let series = || c.metrics.iter().flat_map(|m| &m.cells);
    out.metrics = c.metrics.len();
    out.series = series().count();
    out.compared = series().filter(|cell| cell.groups.len() > 1).count();
    out.left_out = left_out;
    out.pairs = series().map(|cell| cell.pairs.len()).sum();
    out.under = under;
    out.said = c.warnings.clone();
    let at = report::compared_file(t, tag, &r.kernel, rig);
    match rig::write_whole(&at, format!("{}\n", pc::document(&c)).as_bytes(), me) {
        Ok(()) => {
            log::info(format!("COMPARED: {}", at.display()));
            out.whole = Some(at);
        }
        Err(e) => log::warn(format!("{}: {e}", at.display())),
    }
    out
}

/// The report over what the ticket's runs hold: 0 where every cell is a
/// match, none could not run and the ticket's bench, where this run read
/// one, held in every guest.
fn ticket_report(o: &Opts, t: &Ticket, rig: &Rig, me: &User, unrun: usize, bench: Option<(&str, &Written)>) -> i32 {
    let (tag, note) = narrowed(o);
    let written = match report::build(t, &tag, &note, rig, me, &captured, &|r| across(t, &tag, rig, me, r)) {
        Ok(written) => written,
        Err(e) => {
            log::error(format!("the report is not written: {e}"));
            return 1;
        }
    };
    log::report(&written.overview);
    log::info(format!("REPORT: {}", written.text.display()));
    log::info(format!("SUMMARY: {}", written.summary.display()));
    if let Some((name, _)) = bench.filter(|(_, read)| !read.held) {
        log::error(format!("the bench {name} did not hold in every guest: Its reports say where"));
    }
    let held = unrun == 0 && written.all_match() && bench.is_none_or(|(_, read)| read.held);
    if o.json {
        crate::print_json(Json::obj([
            ("ticket", Json::str(&t.id)),
            ("source", Json::str(&t.source)),
            ("cells", Json::Arr(written.cells.iter().map(cell_json).collect())),
            ("unrun", Json::Int(i64::try_from(unrun).unwrap_or(i64::MAX))),
            ("report", Json::str(written.text.to_string_lossy())),
            ("summary", Json::str(written.summary.to_string_lossy())),
            ("bench", bench.map_or(Json::Null, |(name, read)| read.json(name))),
            ("held", Json::Bool(held)),
        ]));
    }
    i32::from(!held)
}

/// A form that takes a guest file: Its exit code. Whatever it starts is a
/// child under the exit guard, which the form's own exit runs.
fn guest_form(form: &str, args: &[OsString]) -> Ends {
    let asked = words::asked("prism vm", &usage(), parse_guest(form, args))?;
    let _guard = crate::open(asked.json, Some(asked.floor), Some(&asked.line));
    crate::end(served(&asked))
}

fn served(a: &Asked) -> Ends {
    crate::intro(&format!("vm {}", a.form), None);
    let me = crate::invoking()?;
    // A file that breaks a rule is refused with nothing written.
    let mut g = guest::guest_at(&a.file, &me.home).map_err(crate::setup_error)?;
    g.run.keep.extend(a.keep.iter().cloned());
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return Err(crate::setup_error(why));
    }
    if let Err(e) = log::start("prism-vm", &layout.tmp, a.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    let places = Places::for_home(&me.home);
    let ends = match (a.form.as_str(), g.kernel.is_some()) {
        ("check", false) => Ok(check(&g, &places, &me)),
        ("build", false) => build(&g, &places, &me),
        ("shell", false) => shell(a, &g, &places, &me),
        (_, false) => command(a, &g, &places, &me),
        ("check", true) => Ok(kernel_check(&g, &places, &me)),
        ("build", true) => {
            log::info(format!("{} boots a kernel as it is: There is nothing to provision", g.name));
            Ok(0)
        }
        ("run", true) if a.push.is_empty() && a.keep.is_empty() && a.reach.is_none() && a.montauk.is_none() => kernel_run(a, &g, &places, &me),
        (form, true) => {
            let asked = match form {
                "run" if !a.push.is_empty() => "--push",
                "run" if !a.keep.is_empty() => "--keep",
                "run" if a.reach.is_some() => "--reach",
                "run" => "--montauk",
                form => form,
            };
            Err(crate::setup_error(format!("{asked} goes with a guest that boots an image: Nothing reaches into {}, which boots a kernel", g.name)))
        }
    };
    log::finish();
    ends
}

/// Why a form did not hold, said: 2 where nothing was booted, 1 where a
/// guest was and it or something in it failed.
fn fault(e: &Fault) -> Stop {
    log::error(e);
    Stop(match e {
        Fault::Setup(_) => 2,
        Fault::Failed(_) => 1,
    })
}

/// What this box lacks for a run of `g`. A provision to build is the last
/// lack, its fix being a form that wants every lack above it mended.
fn guest_lacks(g: &Guest, places: &Places, me: &User) -> Vec<String> {
    if g.kernel.is_some() {
        return kernel::lacks(g, places, me);
    }
    let mut lacks = [boot::lacks(g, places, me), boot::absent(&g.run.push), boot::given_lacks(g, me)].concat();
    lacks.extend(boot::provision(g, places).lack(g));
    lacks
}

/// A guest file or a ticket another of PRISM's commands names, by the words
/// check takes for it: A ticket's options and the file last.
enum Named {
    Guest(Box<Guest>),
    Ticket(Box<Ticket>),
}

fn named(words: &[String], me: &User) -> Result<Named, String> {
    let args: Vec<OsString> = std::iter::once("check").chain(words.iter().map(String::as_str)).map(OsString::from).collect();
    let mut o = parse(&args).asked?.ok_or("--help names no guest")?;
    let bytes = prism_vm::read_ticket(Path::new(&o.ticket))?;
    if prism_vm::is_ticket(&bytes) {
        o.file = Ok(bytes);
        return effective(&o, &me.home).map(|ticket| Named::Ticket(Box::new(ticket)));
    }
    match words {
        [_] => guest::guest_at(Path::new(&o.ticket), &me.home).map(|guest| Named::Guest(Box::new(guest))),
        _ => Err(format!("{} goes with a ticket, and {} is a guest's file", words[0], o.ticket)),
    }
}

/// What this box lacks to run the guest file or the ticket `words` name, as
/// check reads it for either: One that breaks a rule of its own lacks that.
pub fn lacks(words: &[String], me: &User) -> Vec<String> {
    match named(words, me) {
        Ok(Named::Guest(g)) => guest_lacks(&g, &Places::for_home(&me.home), me),
        Ok(Named::Ticket(t)) => matrix::lacks(&t, &Rig::of(&me.home), me),
        Err(e) => vec![e],
    }
}

/// How long the guest `words` name gives a run of its own, where they name
/// a guest file that reads.
pub fn bound(words: &[String], me: &User) -> Option<std::time::Duration> {
    match named(words, me) {
        Ok(Named::Guest(g)) => u64::try_from(g.run.bound).ok().map(std::time::Duration::from_secs),
        _ => None,
    }
}

fn check(g: &Guest, places: &Places, me: &User) -> i32 {
    let m = &g.machine;
    let network = if g.run.network { "open" } else { "closed" };
    let who = if g.run.root { "root" } else { guest::ADMIN };
    let cpus = if m.cpus == 1 { "1 CPU".to_string() } else { format!("{} CPUs", m.cpus) };
    log::info(format!("GUEST: {}, {} and {cpus}, its network {network} in a run, CMD as {who}", g.name, m.memory));
    if let Provision::Fresh { digest, kernel } = boot::provision(g, places) {
        log::info(format!("PROVISION: {digest}, kernel {kernel}"));
    }
    lacking(&guest_lacks(g, places, me), format!("a run of {} can go ahead on this box", g.name))
}

fn build(g: &Guest, places: &Places, me: &User) -> Ends {
    let said = |built: &boot::Built| {
        let how = if built.fresh { "is built from what its file says now" } else { "is provisioned" };
        log::info(format!("{} {how}: {}, kernel {}", g.name, built.digest, built.kernel));
    };
    // Nothing boots for a provision that is whole, so nothing waits on the
    // box either.
    if let Provision::Fresh { digest, kernel } = boot::provision(g, places) {
        said(&boot::Built { digest, kernel, fresh: true });
        return Ok(0);
    }
    boot::able(g, places, me, Vec::new()).map_err(|e| fault(&e))?;
    let _lock = crate::take_box(me)?;
    let built = boot::build(g, places, me).map_err(|e| fault(&e))?;
    log::blank();
    said(&built);
    Ok(0)
}

fn shell(a: &Asked, g: &Guest, places: &Places, me: &User) -> Ends {
    boot::bootable(g, places, me, g.run.push.iter().chain(&a.push)).map_err(|e| fault(&e))?;
    let sent = Sent::take(g, me, &a.push, &crate::sent(me)).map_err(|e| fault(&e))?;
    let _lock = crate::take_box(me)?;
    boot::shell(g, places, me, &sent, a.reach).map_err(|e| fault(&e))?;
    Ok(0)
}

fn kernel_check(g: &Guest, places: &Places, me: &User) -> i32 {
    let m = &g.machine;
    let cpus = if m.cpus == 1 { "1 CPU".to_string() } else { format!("{} CPUs", m.cpus) };
    let image = g.kernel.as_ref().map(|kernel| kernel.image.display().to_string()).unwrap_or_default();
    log::info(format!("GUEST: {}, {} and {cpus}, kernel {image}", g.name, m.memory));
    lacking(&guest_lacks(g, places, me), format!("a run of {} can go ahead on this box", g.name))
}

/// A kernel's run: 0 where its guest powered itself off within its bound, 1
/// for any other end and for a QEMU whose guest never ran, and 2 for a run
/// that started nothing.
fn kernel_run(a: &Asked, g: &Guest, places: &Places, me: &User) -> Ends {
    // What can be refused is refused before the wait on the box.
    kernel::able(g, places, me).map_err(|e| fault(&e))?;
    let _lock = crate::take_box(me)?;
    let reaped = kernel::run(g, places, me, a.out.as_deref()).map_err(|e| fault(&e))?;
    let console = reaped.folder.join(guest::CONSOLE);
    match reaped.held() {
        true => log::info(format!("REAPED: {} after {:.1} s", reaped.reason, reaped.seconds)),
        false => log::error(format!("REAPED: {} after {:.1} s; its console is {}", reaped.reason, reaped.seconds, console.display())),
    }
    if a.json {
        crate::print_json(Json::obj([
            ("guest", Json::str(&g.name)),
            ("reap", Json::str(&reaped.reason)),
            ("seconds", Json::Num(reaped.seconds)),
            ("held", Json::Bool(reaped.held())),
            ("folder", Json::str(reaped.folder.to_string_lossy())),
        ]));
    }
    Ok(i32::from(!reaped.held()))
}

/// run and drive: The command's own verdict, 0, 1 or its 77 or 78. A guest
/// that was started and failed ahead of the command is 1 too, and 2 is a run
/// that booted nothing.
fn command(a: &Asked, g: &Guest, places: &Places, me: &User) -> Ends {
    // What can be refused is refused before the wait on the box.
    boot::bootable(g, places, me, g.run.push.iter().chain(&a.push)).map_err(crate::setup_error)?;
    if let Some(lack) = a.montauk.as_ref().and_then(|_| recording::lack()) {
        return Err(crate::setup_error(lack));
    }
    let sent = Sent::take(g, me, &a.push, &crate::sent(me)).map_err(crate::setup_error)?;
    let _lock = crate::take_box(me)?;
    let ask = Ask { command: &a.command, beside: a.form == "drive", push: &sent, reach: a.reach, out: a.out.as_deref(), montauk: a.montauk.as_deref(), armed: &a.armed };
    let ran = boot::run(g, places, me, &ask).map_err(crate::setup_error)?;
    match ran.timed_out {
        true => log::error(format!("COMMAND: {}, past its bound of {} s", ran.ended, g.run.bound)),
        false => log::info(format!("COMMAND: {}", ran.ended)),
    }
    if a.json {
        let path = |p: &PathBuf| Json::str(p.to_string_lossy());
        crate::print_json(Json::obj([
            ("guest", Json::str(&g.name)),
            ("command", Json::Arr(a.command.iter().map(Json::str).collect())),
            ("exit", crate::ended_json(&ran.ended)),
            ("timed_out", Json::Bool(ran.timed_out)),
            ("guest_down", Json::Bool(ran.guest_down)),
            ("folder", path(&ran.folder)),
            ("pulled", Json::Arr(ran.pulled.iter().map(path).collect())),
            ("recording", ran.recording.as_ref().map_or(Json::Null, path)),
            ("journal", ran.journal.as_ref().map_or(Json::Null, path)),
        ]));
    }
    Ok(if ran.timed_out { 1 } else { crate::answer(&ran.ended) })
}
