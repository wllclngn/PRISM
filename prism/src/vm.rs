//! prism vm: The one doorway to a QEMU guest, and vm-matrix's command line.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use prism_capture::compare as pc;
use prism_core::guard;
use prism_core::line::{self, Asks};
use prism_core::log::{self, Level};
use prism_core::tools::{self, SUBLIMATION};
use prism_core::user::{self, User};
use prism_records::Layout;
use prism_vm::boot::{self, Ask, Fault, Places, Provision};
use prism_vm::guest::{self, Guest};
use prism_vm::report::{self, Judged};
use prism_vm::rig::{self, Rig};
use prism_vm::{Overrides, Ticket, kernel, matrix, recording, slug};
use prism_work::Staged;

use crate::guests::{Given, Written};
use crate::json::Json;
use crate::words;

const USAGE: &str = "usage: prism vm FORM [OPTIONS] GUEST.toml [CMD...]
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

options, ahead of GUEST.toml, every word after it being CMD's own:
      --push DIR              one more tree to push, after the file's; repeatable (run, drive,
                              shell)
      --out DIR               the run's folder, in place of /tmp/prism/vm/NAME/STAMP (run, drive)
      --montauk ARGS          CMD recorded in the guest by this box's montauk, from ahead of CMD's
                              start to its end: ARGS is montauk's own, --trace PATTERN among it,
                              as in '--trace make --trace-syscall-set'. The capture comes back as
                              events.bin in the run's folder, what montauk printed beside it as
                              montauk.log (run, drive)
      --probes LIST           montauk's probe sets --montauk's recording arms: storm, resched,
                              dsq and placed (run, drive)
      --json                  the log on stderr, and one document on stdout where the run
                              reached CMD, or a kernel's guest ran (run, drive)
      --after LIST, --job NAME, --later
                              the run's place in the line for the box, as prism --help says; a
                              ticket's too (build, run, drive, shell)
  -q, --quiet                 warnings and errors only
  -v, --verbose               debug lines too
  -h, --help                  this text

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
                              its host path otherwise; push = [...], the trees; pull = [...],
                              the guest's paths that come back to the run's folder;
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

  vm-matrix: Each kernel a ticket names booted with each of its schedulers loaded, every
  pairing one cell held to what the ticket expects of it. TICKET is a ticket file, or - with
  --ticket-id for a matrix the --kernel and --scheduler flags give whole. A cell boots on the
  kernel's guest above: Its kernel and its scheduler built on this box, the scheduler in the
  image beside PRISM's own first process and this box's montauk, veristat run over the exact
  objects the binary loads, and what the guest sends kept in the run's folder under
  ~/.cache/prism/vm-matrix/tickets. The image holds PRISM's workloads too, on PATH as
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
  [run]                       sockets = N, as --sockets, and attach_hold_s = N, which holds the
                              thread that loads a scheduler still for N seconds in its load,
                              every other thread of its program running on
  [[expect]]                  exit = \"0\", how the scheduler's program ends, however it was
                              ended: A status, nonzero for any but 0, or a signal, sig6

a ticket's options:
      --keep-build            a kernel's worktree and objects stay once it is built (build, run)
      --json                  the log on stderr, and one document on stdout: Each cell's
                              verdict, with its verifier counts, and where a run read a bench
                              each kernel's report and metrics (run, report)
      --ticket-id ID          the ticket's id for -, or a new id for a ticket file
      --kernel SPEC           a kernel, replacing the ticket's of its label or joining the
                              matrix; repeatable: LABEL=git:URL@SHA[#REF] with mirror=,
                              config=, env=, cc= and note=; LABEL=image:PATH with modules=
                              and note=; or LABEL=running, the kernel this box runs, with
                              note=, each option after a comma and no value holding one. A
                              ticket's [[kernel]] says the same as kind = \"running\"
      --scheduler SPEC        a scheduler, as --kernel: LABEL=cargo:DIR, a worktree as it
                              stands, or LABEL=cargo:REPO@COMMIT[:SUBDIR], REPO a remote or a
                              local repository, with bin=, pkg=, ops=, ref=, note=, arg=,
                              sha256=RELPATH:HEX, mirror=, input= and preset=;
                              LABEL=binary:PATH with obj=, arg=, ops=, note=, sha256= and
                              preset=; or LABEL=none, the kernel's own, with arg=, ops= and
                              note=
      --only-kernel LIST      the matrix narrowed to these kernel labels; repeatable
      --only-scheduler LIST   the matrix narrowed to these scheduler labels; repeatable
      --reps N                runs of each cell: 1 with a bench, whose iterations are its runs
      --duration SECS         seconds a load phase holds for
      --smp N                 the guest's CPUs
      --threads N             SMT threads a guest core
      --sockets N             the guest's sockets, one a NUMA node unless given and a multiple
                              of --numa: The way to more last-level caches than nodes
      --numa N                the guest's NUMA nodes
      --mem SIZE              the guest's memory as qemu's -m takes it, such as 4G or 4096M
      --phases LIST           these of the guest's phases: veristat, attach, strand, ioflood,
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
                              stands wherever the ticket names one
      --bench NAME            the bench whose cells run in each guest: One PRISM carries, or a
                              bench file's path
      --cells LIST            these of the bench's cells
      --iterations N          timed runs of each cell in one boot, the bench's own unless given
      --probes LIST           montauk's probe sets each draw arms beside its cell's own
      --maps LIST             fields of the scheduler's BPF maps, each MAP or MAP.FIELD, read
                              in the guest once a second over each run, beside its cell's own
      --no-trace              no recorded draw
      --plan                  the run the ticket's bench would make, with nothing built or
                              booted: Each boot's pass as prism bench --plan counts one arm at
                              the guest's width, beside the bound --timeout gives the cell;
                              with --json, one document (run)
      --timeout SECS          wall seconds for one cell, its boot included
      --stall SECS            seconds without output on any port that reap a guest: 0 never,
                              else at least 60
      --pin-vcpus             each vCPU on a host CPU of its own
  -q, --quiet                 warnings and errors only
  -v, --verbose               debug lines too
  -h, --help                  this text

exit status: 0 when every part held: check where a run can go ahead, build where the guest is
provisioned, run and drive where CMD exited 0, a kernel's run where its guest powered itself
off, and a ticket's run and report where every cell matches what the ticket expects and its
bench held in every guest. 1 where one did not: A lack, a guest that was started and failed, at
its boot, in a step of a build or ahead of CMD, a CMD that exited otherwise or ran past its
bound, a kernel's boot that ended any other way, a ticket's build that failed, a cell that does
not match, did not finish or has no run, and a bench with an arm that did not hold.
2 where nothing was booted: A usage error, a file or a ticket that breaks one of its rules, a
box that cannot boot the guest or build the ticket, or a guest with no provision built from
what its file says now. 77 where what the run was to go after did not pass. A CMD's own 77 or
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
struct Asked {
    form: String,
    file: PathBuf,
    command: Vec<String>,
    push: Vec<PathBuf>,
    out: Option<PathBuf>,
    montauk: Option<Vec<String>>,
    /// What --probes puts in the environment of the recording's montauk.
    armed: Vec<(String, String)>,
    json: bool,
    line: Asks,
    floor: Level,
}

/// The labels of a repeatable LIST flag, each value split at its commas.
fn labels(into: &mut Vec<String>, value: &str) {
    into.extend(value.split(',').filter(|x| !x.is_empty()).map(String::from));
}

fn count(flag: &str, v: &str) -> Result<i64, String> {
    v.parse().map_err(|_| format!("{flag} {v}: a whole number"))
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
/// option takes after it: Whether the word asks for the usage.
fn word(text: &str, rest: &mut std::slice::Iter<'_, OsString>, o: &mut Opts, ticket: &mut Option<String>) -> Result<bool, String> {
    let (flag, written) = words::option(text);
    let mut value = |name: &str| words::value(name, written, rest);
    if o.line.option(flag, || value(flag))? {
        return Ok(false);
    }
    let r = &mut o.over;
    match flag {
        "-h" | "--help" => return Ok(true),
        "-q" | "--quiet" => o.floor = Level::Warn,
        "-v" | "--verbose" => o.floor = Level::Debug,
        "--keep-build" => o.keep_build = true,
        "--plan" => o.plan = true,
        "--json" => o.json = true,
        "--ticket-id" => o.ticket_id = Some(value(flag)?),
        "--kernel" => o.kernels.push(value(flag)?),
        "--scheduler" => o.schedulers.push(value(flag)?),
        "--only-kernel" => labels(&mut r.only_kernels, &value(flag)?),
        "--only-scheduler" => labels(&mut r.only_schedulers, &value(flag)?),
        "--reps" => r.reps = Some(count(flag, &value(flag)?)?),
        "--duration" => r.duration = Some(count(flag, &value(flag)?)?),
        "--smp" => r.smp = Some(count(flag, &value(flag)?)?),
        "--threads" => r.threads = Some(count(flag, &value(flag)?)?),
        "--sockets" => r.sockets = Some(count(flag, &value(flag)?)?),
        "--numa" => r.numa = Some(count(flag, &value(flag)?)?),
        "--timeout" => r.timeout = Some(count(flag, &value(flag)?)?),
        "--stall" => r.stall_s = Some(count(flag, &value(flag)?)?),
        "--mem" => r.mem = Some(value(flag)?),
        "--phases" => {
            let mut phases = Vec::new();
            labels(&mut phases, &value(flag)?);
            r.phases = Some(phases);
        }
        "--pin-vcpus" => r.pin_vcpus = Some(true),
        "--bench" => r.bench = Some(value(flag)?),
        "--cells" => {
            let mut cells = Vec::new();
            labels(&mut cells, &value(flag)?);
            r.bench_cells = Some(cells);
        }
        "--iterations" => r.bench_iterations = Some(count(flag, &value(flag)?)?),
        // A guest file's too, where it arms the recording --montauk makes.
        "--probes" => {
            let mut probes = Vec::new();
            labels(&mut probes, &value(flag)?);
            r.bench_probes = Some(probes);
        }
        "--maps" => {
            let mut maps = Vec::new();
            labels(&mut maps, &value(flag)?);
            r.bench_maps = Some(maps);
        }
        "--no-trace" => r.bench_trace = Some(false),
        // A guest file's own, read with its value so the word after it is
        // still the one in the TICKET's place.
        "--push" | "--out" | "--montauk" => {
            value(flag)?;
            return Err(format!("{flag} goes with a guest file, not a ticket"));
        }
        f if f.starts_with('-') && f != "-" => return Err(format!("unknown option {f}")),
        w if o.sub.is_empty() => o.sub = w.to_string(),
        w if ticket.is_none() => *ticket = Some(w.to_string()),
        w => return Err(format!("unexpected argument {w}")),
    }
    Ok(false)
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
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let read = match arg.to_str() {
            Some(text) => word(text, &mut rest, &mut o, &mut ticket),
            None => Err(format!("{} is not UTF-8", arg.to_string_lossy())),
        };
        match read {
            Ok(true) if wrong.is_none() => {
                help = true;
                break;
            }
            Ok(_) => {}
            Err(e) => {
                wrong.get_or_insert(e);
            }
        }
    }
    let form = o.sub.clone();
    let sub = form.as_str();
    let asked = match (wrong, ticket.clone()) {
        (Some(e), _) => Err(e),
        _ if help => Ok(None),
        _ if sub.is_empty() => Err("no subcommand given".into()),
        _ if !TICKET_FORMS.contains(&sub) => Err(format!("unknown subcommand {sub}")),
        (None, None) => Err(format!("{sub} takes a TICKET: a ticket file, or - with --ticket-id")),
        (None, Some(_)) if o.json && !matches!(sub, "run" | "report") => Err(format!("--json goes with run and report, not {sub}")),
        (None, Some(_)) if o.keep_build && !matches!(sub, "build" | "run") => Err(format!("--keep-build goes with build and run, not {sub}")),
        (None, Some(_)) if o.plan && sub != "run" => Err(format!("--plan goes with run, not {sub}")),
        (None, Some(_)) if o.plan && (o.keep_build || o.line.given().is_some()) => Err(format!("--plan runs nothing, and {} is a run's", if o.keep_build { "--keep-build" } else { o.line.given().unwrap_or_default() })),
        (None, Some(_)) if o.line.given().is_some() && !matches!(sub, "build" | "run") => Err(format!("{} goes with build and run, not {sub}", o.line.given().unwrap_or_default())),
        (None, Some(t)) => {
            o.ticket = t;
            Ok(Some(o))
        }
    };
    Read { form, ticket, asked }
}

/// What `form` is asked: Its options, which come ahead of the guest file,
/// the file, and every word after it as the command's own.
fn parse_guest(form: &str, args: &[OsString]) -> Result<Option<Asked>, String> {
    let runs = form == "run" || form == "drive";
    let mut a = Asked { form: form.to_string(), file: PathBuf::new(), command: Vec::new(), push: Vec::new(), out: None, montauk: None, armed: Vec::new(), json: false, line: Asks::default(), floor: Level::Info };
    let said = |arg: &OsString| arg.to_str().map(String::from).ok_or_else(|| format!("{} is not UTF-8", arg.to_string_lossy()));
    let mut args = args.iter();
    let mut file = None;
    while let Some(arg) = args.next() {
        let text = said(arg)?;
        let (flag, written) = words::option(&text);
        let mut value = |name: &str| words::value(name, written, &mut args);
        if a.line.option(flag, || value(flag))? {
            continue;
        }
        match flag {
            "-h" | "--help" => return Ok(None),
            "-q" | "--quiet" => a.floor = Level::Warn,
            "-v" | "--verbose" => a.floor = Level::Debug,
            "--json" if runs => a.json = true,
            "--push" if runs || form == "shell" => a.push.push(PathBuf::from(value(flag)?)),
            "--out" if runs => a.out = Some(PathBuf::from(value(flag)?)),
            "--montauk" if runs => {
                let words = prism_arms::split(&value(flag)?).map_err(|e| format!("--montauk: {e}"))?;
                if let Some(why) = recording::refused(&words) {
                    return Err(why);
                }
                a.montauk = Some(words);
            }
            "--probes" if runs => a.armed = prism_capture::probe_env(&prism_capture::probe_sets(&value(flag)?).map_err(|e| format!("--probes: {e}"))?),
            "--push" => return Err(format!("--push goes with run, drive and shell, not {form}")),
            "--json" | "--out" | "--montauk" | "--probes" => return Err(format!("{flag} goes with run and drive, not {form}")),
            f if f.starts_with('-') => return Err(format!("unknown option {f}")),
            _ => {
                file = Some(PathBuf::from(&text));
                break;
            }
        }
    }
    if let Some(flag) = a.line.given().filter(|_| form == "check") {
        return Err(format!("{flag} goes with build, run, drive and shell, not check"));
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

/// prism vm: Its exit code.
pub fn run(args: &[OsString]) -> i32 {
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
                let _ = writeln!(io::stderr(), "prism vm: {form} comes first and its options after it, as in prism vm {form} [OPTIONS] GUEST.toml\n\n{USAGE}");
                2
            }
        };
    }
    let mut o = match read.asked {
        Ok(Some(o)) => o,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "prism vm: {e}\n\n{USAGE}");
            return 2;
        }
    };
    if let Some(file) = file {
        o.file = file;
    }
    if o.sub != "show" && !o.plan {
        return ticket_form(&o);
    }
    // stdout carries the ticket alone, or the plan.
    log::to_stderr();
    log::set_floor(o.floor);
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => {
            log::error(format!("the invoking user: {e}"));
            return 2;
        }
    };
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
    match said {
        Ok(()) => 0,
        Err(e) => {
            log::error(e);
            2
        }
    }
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

/// A form on a ticket that builds, boots or judges: Its exit code. Whatever
/// it starts is a child under the exit guard, which the form's own exit
/// runs.
fn ticket_form(o: &Opts) -> i32 {
    if o.json {
        log::to_stderr();
    }
    log::set_floor(o.floor);
    line::ask(o.line.clone());
    let _guard = guard::install();
    if let Err(e) = guard::stop_with_parent() {
        log::warn(format!("PRISM will not stop with its launcher: {e}"));
    }
    guard::exit(ticket_served(o))
}

fn ticket_served(o: &Opts) -> i32 {
    crate::intro(&format!("vm {}", o.sub), None);
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => return crate::setup_error(format!("the invoking user: {e}")),
    };
    // A ticket that breaks a rule is refused with nothing written.
    let t = match effective(o, &me.home) {
        Ok(t) => t,
        Err(e) => return crate::setup_error(e),
    };
    // Recorded runs are held to the ticket's programs as they stand, and a
    // program that is not there holds none of them.
    if o.sub == "report"
        && let Some(gone) = prism_vm::unbuilt(&t).into_iter().next()
    {
        return crate::setup_error(gone);
    }
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return crate::setup_error(why);
    }
    if let Err(e) = log::start("prism-vm", &layout.tmp, o.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    let mut rig = Rig::of(&me.home);
    let builds = matches!(o.sub.as_str(), "build" | "run");
    // Every cell's image carries PRISM's workloads as the box runs them.
    if builds {
        match Staged::stage(&user::runtime().join("bin")) {
            Ok(staged) => rig.programs = staged.all(),
            Err(e) => return crate::setup_error(format!("the workloads did not stage: {e}")),
        }
    }
    // A ticket's bench is read ahead of anything built: One that no guest
    // takes is refused with nothing written.
    let given = match o.sub.as_str() {
        "report" => None,
        _ => match Given::of(&t, &rig) {
            Ok(given) => given,
            Err(e) => return crate::setup_error(e),
        },
    };
    // Its cells are run in the guest by PRISM itself, as this binary stands.
    if builds && given.is_some() {
        match own_binary() {
            Ok(own) => rig.programs.push(own),
            Err(e) => return crate::setup_error(e),
        }
    }
    let cells = t.cells().len();
    log::info(format!("TICKET: {}, {} kernels by {} schedulers, {cells} cells of {} reps", t.id, t.kernels.len(), t.schedulers.len(), t.run.reps));
    if let Some(given) = &given {
        log::info(format!("BENCH: {}", given.said()));
    }
    let code = match o.sub.as_str() {
        "check" => ticket_check(&t, &rig, &me),
        "build" => ticket_build(o, &t, &rig, &me).map_or_else(|code| code, |_| 0),
        "run" => ticket_run(o, &t, &rig, &me, &layout, given.as_ref()),
        _ => ticket_report(o, &t, &rig, &me, 0, None),
    };
    log::finish();
    code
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
    let lacks = matrix::lacks(t, rig, me);
    for lack in &lacks {
        log::error(format!("LACK: {lack}"));
    }
    match lacks.is_empty() {
        true => {
            log::info(format!("{} can be built and run on this box", t.id));
            0
        }
        false => 1,
    }
}

/// Everything the ticket's cells boot, built under the box lock, which the
/// caller holds on with: An error is the form's exit code.
fn ticket_build(o: &Opts, t: &Ticket, rig: &Rig, me: &User) -> Result<(matrix::Built, Option<prism_core::boxlock::BoxLock>), i32> {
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
fn ticket_run(o: &Opts, t: &Ticket, rig: &Rig, me: &User, layout: &Layout, given: Option<&Given>) -> i32 {
    let (built, lock) = match ticket_build(o, t, rig, me) {
        Ok(built) => built,
        Err(code) => return code,
    };
    let unrun = matrix::run(t, &built, rig, me, given.map(Given::inside));
    // A bench's passes are read with the box still held: montauk reads
    // each draw's capture whole.
    let bench = given.map(|given| (given.name(), given.read(t, &built, layout, me)));
    drop(lock);
    ticket_report(o, t, rig, me, unrun, bench.as_ref().map(|(name, written)| (*name, written)))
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

/// One kernel's schedulers compared on their recordings as prism compare
/// reads them, a group a scheduler and a run a rep, with the whole
/// comparison kept beside the report: montauk's version and commit are the
/// recorder's and no series', so they stay out of every cell, and a series
/// a pid or a tid keys stays out whole, since a boot's pids name other
/// processes in the next.
fn across(t: &Ticket, tag: &str, rig: &Rig, me: &User, r: &report::Recorded) -> report::Across {
    let schedulers = r.schedulers.iter().map(|(name, runs)| (name.clone(), runs.len())).collect();
    let mut out = report::Across { kernel: r.kernel.clone(), schedulers, ..report::Across::default() };
    let read = || -> Result<(pc::Compared, usize), String> {
        let montauk = tools::on_path("montauk").ok_or("montauk is not on PATH")?;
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
        Ok((pc::compared(&rows, &ask)?, left_out))
    };
    let (c, left_out) = match read() {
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
    out.under = pc::pairs_under(&c, report::UNDER_P);
    out.said = c.warnings.clone();
    let at = report::compared_file(t, tag, &r.kernel, rig);
    match rig::write_whole(&at, format!("{}\n", crate::compare::document(&c).render()).as_bytes(), me) {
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
    let written = match report::build(t, &tag, &note, rig, me, &|r| across(t, &tag, rig, me, r)) {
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
fn guest_form(form: &str, args: &[OsString]) -> i32 {
    let asked = match parse_guest(form, args) {
        Ok(Some(asked)) => asked,
        Ok(None) => {
            println!("{USAGE}");
            return 0;
        }
        Err(e) => {
            let _ = writeln!(io::stderr(), "prism vm: {e}\n\n{USAGE}");
            return 2;
        }
    };
    if asked.json {
        log::to_stderr();
    }
    log::set_floor(asked.floor);
    line::ask(asked.line.clone());
    let _guard = guard::install();
    if let Err(e) = guard::stop_with_parent() {
        log::warn(format!("PRISM will not stop with its launcher: {e}"));
    }
    guard::exit(served(&asked))
}

fn served(a: &Asked) -> i32 {
    crate::intro(&format!("vm {}", a.form), None);
    let me = match User::invoking() {
        Ok(me) => me,
        Err(e) => return crate::setup_error(format!("the invoking user: {e}")),
    };
    // A file that breaks a rule is refused with nothing written.
    let g = match guest::load(&a.file, &me.home) {
        Ok(g) => g,
        Err(e) => return crate::setup_error(e),
    };
    let layout = Layout::for_user(&me);
    if let Some(why) = user::refused(&layout.tmp, Some(&me)) {
        return crate::setup_error(why);
    }
    if let Err(e) = log::start("prism-vm", &layout.tmp, a.floor, Some(&me)) {
        log::warn(format!("no log file in {}: {e}", layout.tmp.display()));
    }
    let places = places(&layout);
    let code = match (a.form.as_str(), g.kernel.is_some()) {
        ("check", false) => check(&g, &places, &me),
        ("build", false) => build(&g, &places, &me),
        ("shell", false) => shell(a, &g, &places, &me),
        (_, false) => command(a, &g, &places, &me),
        ("check", true) => kernel_check(&g, &places, &me),
        ("build", true) => {
            log::info(format!("{} boots a kernel as it is: There is nothing to provision", g.name));
            0
        }
        ("run", true) if a.push.is_empty() && a.montauk.is_none() => kernel_run(a, &g, &places, &me),
        (form, true) => {
            let asked = match form {
                "run" if a.push.is_empty() => "--montauk",
                "run" => "--push",
                form => form,
            };
            crate::setup_error(format!("{asked} goes with a guest that boots an image: Nothing reaches into {}, which boots a kernel", g.name))
        }
    };
    log::finish();
    code
}

/// Log why a form did not hold: 2 where nothing was booted, 1 where a guest
/// was and it or something in it failed.
fn fault(e: &Fault) -> i32 {
    log::error(e);
    match e {
        Fault::Setup(_) => 2,
        Fault::Failed(_) => 1,
    }
}

/// Where every guest's files sit.
fn places(layout: &Layout) -> Places {
    Places { cache: layout.cache.join("vm"), tmp: layout.tmp.join("vm") }
}

/// What this box lacks for a run of `g`. A provision to build is the last
/// lack, its fix being a form that wants every lack above it mended.
fn guest_lacks(g: &Guest, places: &Places, me: &User) -> Vec<String> {
    if g.kernel.is_some() {
        return kernel::lacks(g, places, me);
    }
    let mut lacks = [boot::lacks(g, places, me), boot::absent(g, &[]), boot::given_lacks(g, me)].concat();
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
        [_] => guest::load(Path::new(&o.ticket), &me.home).map(|guest| Named::Guest(Box::new(guest))),
        _ => Err(format!("{} goes with a ticket, and {} is a guest's file", words[0], o.ticket)),
    }
}

/// What this box lacks to run the guest file or the ticket `words` name, as
/// check reads it for either: One that breaks a rule of its own lacks that.
pub fn lacks(words: &[String], me: &User) -> Vec<String> {
    match named(words, me) {
        Ok(Named::Guest(g)) => guest_lacks(&g, &places(&Layout::for_user(me)), me),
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
    let lacks = guest_lacks(g, places, me);
    for lack in &lacks {
        log::error(format!("LACK: {lack}"));
    }
    match lacks.is_empty() {
        true => {
            log::info(format!("a run of {} can go ahead on this box", g.name));
            0
        }
        false => 1,
    }
}

fn build(g: &Guest, places: &Places, me: &User) -> i32 {
    let said = |built: &boot::Built| {
        let how = if built.fresh { "is built from what its file says now" } else { "is provisioned" };
        log::info(format!("{} {how}: {}, kernel {}", g.name, built.digest, built.kernel));
    };
    // Nothing boots for a provision that is whole, so nothing waits on the
    // box either.
    if let Provision::Fresh { digest, kernel } = boot::provision(g, places) {
        said(&boot::Built { digest, kernel, fresh: true });
        return 0;
    }
    if let Err(e) = boot::able(g, places, me, None) {
        return fault(&e);
    }
    let _lock = match crate::take_box(me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    match boot::build(g, places, me) {
        Ok(built) => {
            log::blank();
            said(&built);
            0
        }
        Err(e) => fault(&e),
    }
}

fn shell(a: &Asked, g: &Guest, places: &Places, me: &User) -> i32 {
    if let Err(e) = boot::bootable(g, places, me, &a.push) {
        return fault(&e);
    }
    let _lock = match crate::take_box(me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    match boot::shell(g, places, me, &a.push) {
        Ok(()) => 0,
        Err(e) => fault(&e),
    }
}

fn kernel_check(g: &Guest, places: &Places, me: &User) -> i32 {
    let m = &g.machine;
    let cpus = if m.cpus == 1 { "1 CPU".to_string() } else { format!("{} CPUs", m.cpus) };
    let image = g.kernel.as_ref().map(|kernel| kernel.image.display().to_string()).unwrap_or_default();
    log::info(format!("GUEST: {}, {} and {cpus}, kernel {image}", g.name, m.memory));
    let lacks = guest_lacks(g, places, me);
    for lack in &lacks {
        log::error(format!("LACK: {lack}"));
    }
    match lacks.is_empty() {
        true => {
            log::info(format!("a run of {} can go ahead on this box", g.name));
            0
        }
        false => 1,
    }
}

/// A kernel's run: 0 where its guest powered itself off within its bound, 1
/// for any other end and for a QEMU whose guest never ran, and 2 for a run
/// that started nothing.
fn kernel_run(a: &Asked, g: &Guest, places: &Places, me: &User) -> i32 {
    // What can be refused is refused before the wait on the box.
    if let Err(e) = kernel::able(g, places, me) {
        return fault(&e);
    }
    let _lock = match crate::take_box(me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    let reaped = match kernel::run(g, places, me, a.out.as_deref()) {
        Ok(reaped) => reaped,
        Err(e) => return fault(&e),
    };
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
    i32::from(!reaped.held())
}

/// run and drive: The command's own verdict, 0, 1 or its 77 or 78. A guest
/// that was started and failed ahead of the command is 1 too, and 2 is a run
/// that booted nothing.
fn command(a: &Asked, g: &Guest, places: &Places, me: &User) -> i32 {
    // What can be refused is refused before the wait on the box.
    if let Err(e) = boot::bootable(g, places, me, &a.push) {
        return fault(&e);
    }
    if let Some(lack) = a.montauk.as_ref().and_then(|_| recording::lack()) {
        return fault(&Fault::Setup(lack));
    }
    let _lock = match crate::take_box(me) {
        Ok(lock) => lock,
        Err(code) => return code,
    };
    let ask = Ask { command: &a.command, beside: a.form == "drive", push: &a.push, out: a.out.as_deref(), montauk: a.montauk.as_deref(), armed: &a.armed };
    let ran = match boot::run(g, places, me, &ask) {
        Ok(ran) => ran,
        Err(e) => return fault(&e),
    };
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
    if ran.timed_out { 1 } else { crate::answer(&ran.ended) }
}
