//! A ticket's report over run folders written by hand: What each run is
//! judged to be, which runs a cell's verdict is taken from, and the report
//! and its summary as they are written.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{fixture, load_ticket};
use prism_core::sha256;
use prism_core::user::User;
use prism_vm::cells;
use prism_vm::report::{self, Across, Captured, Check, Eval, Found, INCOMPLETE, MATCH, MISMATCH, NOT_RUN, Offender, Recorded};
use prism_vm::rig::Rig;
use prism_vm::{Overrides, PHASES, Ticket, overlaid};
use serde_json::{Value, json};

const SHA: &str = "d346f59069676eda84b3313cbd2c2ab21045d3ee";
const COMMIT: &str = "44e2d858abc320684828272456a6ed9abe123951";
const PIN: &str = "7bc2c7375985875eee9a16e428688950634158ff09be3eadb579b6f226d07981";
const WANT: &str = "The sequence of 8193 jumps is too complex";
const NO_LOG: &str = "no verifier log: the program failed before the kernel verified it";
/// A kernel image and a modules directory the ticket names by paths that
/// read the same on any box: cargo runs a package's tests from its folder.
const IMAGE: &str = "tests/fixtures/vmlinuz";
const MODULES: &str = "tests/fixtures";
const LOADS: [&str; 6] = ["strand", "ioflood", "idleping", "lockblock", "affinity", "mixed"];

/// Two kernels by two schedulers, with an expectation for each cell the
/// first scheduler is in and none for the kernel's own.
const TICKET: &str = r#"[ticket]
id = "sched-ext/scx#3966"
url = "https://github.com/sched-ext/scx/issues/3966"
title = "scx_pandemonium: BPF verifier error on the bpf-next tree"

[run]
smp = 2
mem = "1G"
reps = 2

[[kernel]]
label = "bpf-next"
kind = "git"
url = "https://git.kernel.org/pub/scm/linux/kernel/git/bpf/bpf-next.git"
ref = "master"
sha = "d346f59069676eda84b3313cbd2c2ab21045d3ee"
note = "the failing tree"

[[kernel]]
label = "stock"
kind = "image"
image = "tests/fixtures/vmlinuz"
modules = "tests/fixtures"

[[scheduler]]
label = "baseline"
kind = "cargo"
repo = "/srv/personal"
commit = "44e2d858abc320684828272456a6ed9abe123951"
path = "PANDEMONIUM"
binary = "pandemonium"
ops = "pandemonium"
args = ["--verbose"]
note = "the tree before the fix"
[scheduler.sha256]
"src/bpf/main.bpf.c" = "7bc2c7375985875eee9a16e428688950634158ff09be3eadb579b6f226d07981"

[[scheduler]]
label = "eevdf"
kind = "none"

[[expect]]
kernels = ["bpf-next"]
schedulers = ["baseline"]
veristat = "failure"
fail_progs = ["pandemonium_select_cpu", "pandemonium_enqueue"]
error = "The sequence of 8193 jumps is too complex"
attach = "fail"

[[expect]]
kernels = ["stock"]
schedulers = ["baseline"]
veristat = "success"
attach = "ok"
phases = "ok"
detach = "ok"
"#;

struct Case {
    dir: PathBuf,
    rig: Rig,
    t: Ticket,
}

fn case(name: &str, ticket: &str) -> Case {
    held(fixture(name), ticket)
}

/// A case in `dir` with its ticket, and a rig whose cache is where one
/// under this directory as a home would be.
fn held(dir: PathBuf, ticket: &str) -> Case {
    fs::write(dir.join("ticket.toml"), ticket).unwrap();
    let rig = Rig { cache: dir.join(".cache/prism/vm"), build: dir.join("build"), logs: dir.join("logs"), programs: Vec::new() };
    let t = load_ticket(&dir.join("ticket.toml"), &dir).expect("the ticket holds");
    Case { dir, rig, t }
}

/// A run's folder under its cell's.
fn folder(c: &Case, kernel: &str, scheduler: &str, name: &str) -> PathBuf {
    let run = cells::root(&c.t, kernel, scheduler, &c.rig).join(name);
    fs::create_dir_all(&run).unwrap();
    run
}

fn put(run: &Path, file: &str, body: impl AsRef<[u8]>) {
    fs::write(run.join(file), body).unwrap();
}

/// A guest's stream: Its keys, then its files as (name, body, flag), then
/// its end where it had one.
fn stream(kv: &[(&str, &str)], files: &[(&str, &str, &str)], end: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (key, value) in kv {
        out.extend(format!("@@KV {key}={value}\n").into_bytes());
    }
    for (name, body, flag) in files {
        out.extend(format!("@@FILE {name} {} {flag}\n{body}\n", body.len()).into_bytes());
    }
    if end {
        out.extend(b"@@END\n");
    }
    out
}

/// The ticket.toml beside a run, which names the phases it ran.
fn kept(phases: &[&str]) -> String {
    format!("[run]\nphases = [{}]\n", phases.iter().map(|phase| format!("\"{phase}\"")).collect::<Vec<_>>().join(", "))
}

fn git_kernel(sha: &str) -> Value {
    json!({
        "label": "bpf-next", "kind": "git", "url": "https://git.kernel.org/pub/scm/linux/kernel/git/bpf/bpf-next.git", "sha": sha, "cc": "gcc",
        "compiler": "gcc (GCC) 15.2.1 20260209", "config_extra": [], "env": [], "key": "0123456789abcdef", "release": "7.4.0-rc1-gd346f5906967",
        "bzimage_sha256": "ab".repeat(32), "image": "/cache/kernels/bpf-next-0123456789abcdef/bzImage",
    })
}

fn image_kernel() -> Value {
    json!({"label": "stock", "kind": "image", "image": IMAGE, "image_sha256": sha256::hex_of_file(Path::new(IMAGE)).unwrap(), "release": "7.3.9-arch1-1", "modules": MODULES})
}

fn cargo_scheduler() -> Value {
    json!({
        "label": "baseline", "kind": "cargo", "source": "commit", "key": "89abcdef01234567", "provenance": "/srv/personal at 44e2d858abc3, PANDEMONIUM",
        "repo": "/srv/personal", "url": "", "commit": COMMIT, "path": "PANDEMONIUM", "package": "", "binary": "pandemonium", "binary_size": 5242880,
        "binary_sha256": "cd".repeat(32), "objects": [{"name": "main.bpf.o", "size": 81234, "sha256": "ef".repeat(32)}], "pins": {"src/bpf/main.bpf.c": PIN},
        "args": ["--verbose"], "ops": "pandemonium", "tree_unchanged": true,
    })
}

fn no_scheduler() -> Value {
    json!({"label": "eevdf", "kind": "none", "source": "none", "provenance": "none: the kernel's own scheduler", "binary": null, "objects": [], "args": [], "ops": ""})
}

fn cell(kernel: &Value, scheduler: &Value, rep: i64, reason: &str, seconds: f64) -> Value {
    json!({"ticket": "sched-ext/scx#3966", "kernel": kernel["label"], "scheduler": scheduler["label"], "rep": rep, "reason": reason, "seconds": seconds, "kernel_identity": kernel, "scheduler_identity": scheduler})
}

/// A stand-in for whoever reads montauk's envelope for the lane: The
/// document a case left at `at`, in the plain values a report takes.
fn envelope(at: &Path) -> Option<Captured> {
    let doc: Value = serde_json::from_slice(&fs::read(at).ok()?).ok()?;
    let text = |held: &Value, key: &str| held.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let listed = |held: &Value, key: &str| held.get(key).and_then(Value::as_array).cloned().unwrap_or_default();
    let header = |key: &str| doc.get("trace").and_then(|trace| trace.get(key)).cloned();
    let count = |key: &str| header(key).and_then(|n| n.as_u64()).unwrap_or(0);
    let offender = |o: &Value| Offender { sev: o.get("sev").and_then(Value::as_i64).unwrap_or(0), kind: text(o, "kind"), id: text(o, "id"), metric: text(o, "metric"), value: o.get("value").and_then(Value::as_f64) };
    let found = |r: &Value| Found { name: text(r, "name"), class: text(r, "class"), verdict: text(r, "verdict"), offenders: listed(r, "offenders").iter().map(offender).collect() };
    Some(Captured {
        events: count("events"),
        kept: header("capture_completeness").and_then(|kept| kept.as_f64()),
        dropped: count("dropped_events"),
        reports: listed(&doc, "reports").iter().map(found).collect(),
    })
}

fn judge(c: &Case, run: &Path) -> Eval {
    report::evaluate(&c.t, &cells::read_run(run), &envelope)
}

fn check(field: &'static str, expected: &str, got: &str, ok: Option<bool>) -> Check {
    Check { field, expected: expected.into(), got: got.into(), ok }
}

/// A run of bpf-next under the baseline scheduler as the ticket expects it:
/// Two programs the verifier refuses, one for the reason the ticket names,
/// and a scheduler that does not attach.
fn refused(c: &Case, name: &str, rep: i64) -> PathBuf {
    let run = folder(c, "bpf-next", "baseline", name);
    let mut kv = vec![
        ("uname.release", "7.4.0-rc1-gd346f5906967"),
        ("uname.version", "#1 SMP PREEMPT_DYNAMIC"),
        ("nr_cpus", "2"),
        ("btf", "yes"),
        ("sched_ext", "yes"),
        ("scratch", "ext4"),
        ("phase.veristat.result", "fail"),
        ("phase.veristat.ms", "412"),
        ("phase.veristat.detail", "2 of 3 programs failed"),
        ("veristat.rc", "1"),
        ("veristat.verbose.rc", "1"),
        ("phase.attach.result", "fail"),
        ("phase.attach.ms", "1503"),
        ("phase.attach.detail", "the scheduler exited 1"),
        ("attach.state", "disabled"),
        ("attach.ms", "1503"),
        ("sched.exit", "1"),
        ("phase.detach.result", "skip"),
    ];
    let skipped: Vec<String> = LOADS.iter().map(|phase| format!("phase.{phase}.result")).collect();
    kv.extend(skipped.iter().map(|key| (key.as_str(), "skip")));
    let csv = "file_name,prog_name,verdict,duration,total_insns,total_states,peak_states\n\
               main.bpf.o,pandemonium_select_cpu,failure,9401,131072,8193,512\n\
               main.bpf.o,pandemonium_enqueue,failure,120,0,0,0\n\
               main.bpf.o,pandemonium_dispatch,success,3810,4521,301,77\n";
    let verbose = "PROCESSING main.bpf.o/pandemonium_select_cpu, DURATION US: 9401, VERDICT: failure, VERIFIER LOG:\n\
                   func#0 @0\n\
                   0: R1=ctx() R10=fp0\n\
                   The sequence of 8193 jumps is too complex.\n\
                   processed 131072 insns (limit 1000000) max_states_per_insn 12 total_states 8193 peak_states 512 mark_read 3\n\
                   PROCESSING main.bpf.o/pandemonium_enqueue, DURATION US: 120, VERDICT: failure, VERIFIER LOG:\n\
                   what the program before it left in the buffer\n\
                   processed 131072 insns (limit 1000000)\n\
                   PROCESSING main.bpf.o/pandemonium_dispatch, DURATION US: 3810, VERDICT: success, VERIFIER LOG:\n\
                   processed 4521 insns (limit 1000000)\n\
                   File        Program                 Verdict\n\
                   Done. Processed 1 files, 0 programs. Skipped 0 files, 0 programs.\n";
    let kmsg = "6,300,1200000,-;sched_ext: BPF scheduler \"pandemonium\" enabled\n SUBSYSTEM=sched_ext\n3,301,2500000,-;sched_ext: pandemonium: load failed\n6,302,2600000,-;a line of another subsystem\n";
    let files = [("veristat.csv", csv, "full"), ("veristat-v.log", verbose, "full"), ("kmsg.txt", kmsg, "full"), ("sched.log", "libbpf: prog 'pandemonium_select_cpu': failed to load: -E2BIG\n", "full")];
    put(&run, "results.bin", stream(&kv, &files, true));
    put(&run, "console.log", "Linux version 7.4.0-rc1-gd346f5906967\n");
    put(&run, "ticket.toml", kept(&PHASES));
    put(&run, "cell.json", cell(&git_kernel(SHA), &cargo_scheduler(), rep, "clean-exit", 41.26).to_string());
    run
}

/// A run of the stock kernel under the baseline scheduler, every phase of
/// it run: `strand` is how the first load phase ended, and `splats` whether
/// the kernel complained on the way.
fn loaded(c: &Case, name: &str, rep: i64, strand: &str, splats: bool) -> PathBuf {
    let run = folder(c, "stock", "baseline", name);
    let mut kv: Vec<(String, String)> = [
        ("uname.release", "7.3.9-arch1-1"),
        ("uname.version", "#1 SMP PREEMPT_DYNAMIC"),
        ("nr_cpus", "2"),
        ("btf", "yes"),
        ("sched_ext", "yes"),
        ("scratch", "ext4"),
        ("module.virtio_pci", "builtin"),
        ("module.virtio_blk", "loaded"),
        ("module.ext4", "loaded"),
        ("phase.veristat.result", "ok"),
        ("phase.veristat.ms", "388"),
        ("veristat.rc", "0"),
        ("veristat.verbose.rc", "0"),
        ("phase.attach.result", "ok"),
        ("phase.attach.ms", "312"),
        ("attach.state", "enabled"),
        ("attach.ops", "pandemonium"),
        ("attach.ms", "312"),
        ("sched.pid", "214"),
        ("phase.detach.result", "ok"),
        ("phase.detach.ms", "95"),
        ("detach.state", "disabled"),
        ("detach.ms", "95"),
        ("sched.exit", "0"),
        ("montauk.pid", "301"),
        ("montauk.exit", "0"),
        ("montauk.ready", "ok"),
        ("file.kmsg.txt.size", "5242880"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()))
    .into();
    for phase in LOADS {
        let result = if phase == "strand" { strand } else { "ok" };
        kv.extend([(format!("phase.{phase}.result"), result.to_string()), (format!("phase.{phase}.ms"), "20004".to_string())]);
        kv.extend([("state", "enabled"), ("ops", "pandemonium"), ("alive", "1")].map(|(key, value)| (format!("health.{phase}.{key}"), value.to_string())));
    }
    if strand != "ok" {
        kv.push(("phase.strand.detail".into(), "pand-strand-load exited 3".into()));
    }
    let kv: Vec<(&str, &str)> = kv.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
    let csv = "file_name,prog_name,verdict,duration,total_insns,total_states,peak_states\n\
               main.bpf.o,pandemonium_select_cpu,success,812,9000,640,81\n\
               \"aux.bpf.o\",\"pandemonium_exit\",success,40,\"12\",2,1\n";
    let lockdep = if splats { "4,400,12000000,-;WARNING: possible circular locking dependency detected\n" } else { "" };
    let kmsg = format!("6,300,1200000,-;sched_ext: BPF scheduler \"pandemonium\" enabled\n{lockdep}6,410,70100000,-;sched_ext: BPF scheduler \"pandemonium\" disabled (unregistered from user space)\n");
    let files = [("veristat.csv", csv, "full"), ("kmsg.txt", kmsg.as_str(), "tail")];
    put(&run, "results.bin", stream(&kv, &files, true));
    let complaints = "[   12.000000] WARNING: possible circular locking dependency detected\n[   13.000000] WARNING: CPU: 1 PID: 214 at kernel/sched/ext.c:4321\n";
    put(&run, "console.log", format!("Linux version 7.3.9-arch1-1\n{}", if splats { complaints } else { "" }));
    put(&run, "ticket.toml", kept(&PHASES));
    put(&run, "cell.json", cell(&image_kernel(), &cargo_scheduler(), rep, "clean-exit", 152.84).to_string());
    let analysis = json!({
        "trace": {"path": "/tmp/prism/vm/captures/sched-ext-scx-3966/the-cell.bin", "events": 48211, "dropped_events": 12, "capture_completeness": 0.9995},
        "reports": [
            {"name": "summary", "class": "summary", "verdict": "48211 events over 62.1 s", "offenders": []},
            {"name": "sched_latency", "class": "sched", "verdict": "p99 4.1 ms", "offenders": [
                {"kind": "cpu", "id": "1", "metric": "idle_pct", "value": 3, "sev": 0},
                {"kind": "task", "id": "pand-strand-load", "metric": "wait_p99_ms", "value": 41.5, "sev": 2},
            ]},
            {"name": "kick", "class": "", "verdict": "none", "offenders": []},
        ],
    });
    put(&run, "analyze.json", analysis.to_string());
    run
}

/// The stock kernel under its own scheduler, frozen before its end: A
/// stream cut inside a record, a panic on the console and no kernel log.
fn frozen(c: &Case, name: &str) -> PathBuf {
    let run = folder(c, "stock", "eevdf", name);
    let kv = [("uname.release", "7.3.9-arch1-1"), ("nr_cpus", "2"), ("phase.attach.result", "skip"), ("montauk.pid", "77")];
    let mut sent = stream(&kv, &[], false);
    sent.extend(b"@@FILE kmsg.txt 4096 full\nthe start of the kernel's log");
    put(&run, "results.bin", sent);
    put(&run, "console.log", "Linux version 7.3.9-arch1-1\n[   30.100000] BUG: unable to handle page fault for address: 0000000000000010\n[   30.200000] Oops: 0002 [#1] PREEMPT SMP\n[   30.300000] Kernel panic - not syncing: Fatal exception\n");
    put(&run, "ticket.toml", kept(&PHASES));
    put(&run, "cell.json", cell(&image_kernel(), &no_scheduler(), 0, "stall", 180.4).to_string());
    run
}

/// The four cells, each in another state: A match on both reps, a run of
/// another revision alone, a mismatch on the newest rep of the latest of
/// two batches, and a run that never finished.
fn matrix(c: &Case) {
    refused(c, "20261222-010000Z-rep0", 0);
    refused(c, "20261222-010230Z-rep1", 1);
    let other = folder(c, "bpf-next", "eevdf", "20261220-090000Z-rep0");
    put(&other, "cell.json", cell(&git_kernel(&"1".repeat(40)), &no_scheduler(), 0, "clean-exit", 30.0).to_string());
    for earlier in ["20261221-080000Z-rep0", "20261221-080300Z-rep1"] {
        put(&folder(c, "stock", "baseline", earlier), "cell.json", "{}");
    }
    loaded(c, "20261222-020000Z-rep0", 0, "ok", false);
    loaded(c, "20261222-020300Z-rep1", 1, "fail", true);
    frozen(c, "20261222-030000Z-rep0");
}

/// A comparison that read nothing, for a case whose runs left no recording
/// to hand one.
fn unread(r: &Recorded) -> Across {
    Across { kernel: r.kernel.clone(), ..Across::default() }
}

/// `actual` with the case's directory named as the fixtures name it, held
/// to the fixture `name` and left beside the case to read against it.
fn golden(c: &Case, name: &str, actual: &str) {
    let actual = actual.replace(c.dir.to_str().unwrap(), "@DIR@");
    fs::write(c.dir.join(name), &actual).unwrap();
    let at = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name);
    let want = fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()));
    assert!(actual == want, "{} is not {}", c.dir.join(name).display(), at.display());
}

#[test]
fn a_matrix_reads_as_its_report_and_its_summary() {
    let c = case("matrix", TICKET);
    matrix(&c);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    let verdicts: Vec<(&str, &str, &str)> = cells.iter().map(|cell| (cell.kernel.as_str(), cell.scheduler.as_str(), cell.verdict)).collect();
    assert_eq!(verdicts, [("bpf-next", "baseline", MATCH), ("bpf-next", "eevdf", NOT_RUN), ("stock", "baseline", MISMATCH), ("stock", "eevdf", INCOMPLETE)]);
    golden(&c, "report-matrix.txt", &report::ticket_text(&c.t, &cells, &[], "", "2026-12-22 03:04:05", &c.rig));
    golden(&c, "summary-matrix.md", &report::markdown(&c.t, &cells, &[], ""));

    // A narrowed report says what it was narrowed to, in both.
    let note = "kernels stock and schedulers all";
    let narrowed = report::ticket_text(&c.t, &cells, &[], note, "2026-12-22 03:04:05", &c.rig);
    assert_eq!(narrowed.lines().nth(4), Some("narrowed: kernels stock and schedulers all"));
    assert_eq!(narrowed.lines().nth(5), Some("generated: 2026-12-22 03:04:05"));
    assert_eq!(report::markdown(&c.t, &cells, &[], note).lines().nth(4), Some("Narrowed to kernels stock and schedulers all; summary.md covers the whole matrix."));
}

/// The case's report as text, left beside it: What the original report is
/// read against when the two are compared by hand.
fn left(c: &Case) -> String {
    let text = report::ticket_text(&c.t, &report::judged(&c.t, &c.rig, &envelope), &[], "", "2026-12-22 03:04:05", &c.rig).replace(c.dir.to_str().unwrap(), "@DIR@");
    fs::write(c.dir.join("report-actual.txt"), &text).unwrap();
    text
}

/// A run of bpf-next under the baseline scheduler that ran `phases` alone
/// and sent `kv` and `files`.
fn narrow(c: &Case, name: &str, phases: &[&str], kv: &[(&str, &str)], files: &[(&str, &str, &str)]) -> PathBuf {
    let run = folder(c, "bpf-next", "baseline", name);
    put(&run, "results.bin", stream(kv, files, true));
    put(&run, "ticket.toml", kept(phases));
    put(&run, "cell.json", cell(&git_kernel(SHA), &cargo_scheduler(), 0, "clean-exit", 9.0).to_string());
    run
}

/// veristat's passes are one verdict: A program that verifies bare and is
/// refused under a preset fails the cell and is named with it, and a preset
/// that verified nothing is no pass.
#[test]
fn a_scheduler_with_presets_is_judged_on_every_pass_veristat_made() {
    let c = case("presets", TICKET);
    let mut scheduler = cargo_scheduler();
    scheduler["presets"] = json!([{"name": "deck", "set": ["nr_cpu_ids = 8"]}, {"name": "big", "set": ["nr_cpu_ids = 256"]}]);
    let rows = |verdict: &str, insns: &str| format!("file_name,prog_name,verdict,duration,total_insns,total_states,peak_states\nmain.bpf.o,pandemonium_select_cpu,{verdict},9,{insns},8,5\nmain.bpf.o,pandemonium_enqueue,success,9,77,8,5\n");
    let log = |insns: &str| {
        format!("PROCESSING main.bpf.o/pandemonium_select_cpu, DURATION US: 9, VERDICT: failure, VERIFIER LOG:\nBPF program is too large.\nprocessed {insns} insns (limit 1000000)\nDone. Processed 1 files, 0 programs. Skipped 0 files, 0 programs.\n")
    };
    let judged = |name: &str, files: &[(&str, &str, &str)]| {
        let run = narrow(&c, name, &["veristat"], &[("phase.veristat.result", "ran")], files);
        put(&run, "cell.json", cell(&git_kernel(SHA), &scheduler, 0, "clean-exit", 9.0).to_string());
        judge(&c, &run)
    };
    let (held, over) = (rows("success", "812"), rows("failure", "1000001"));
    let all = judged("20261222-020000Z-rep0", &[("veristat.csv", &held, "full"), ("veristat@deck.csv", &held, "full"), ("veristat@big.csv", &held, "full")]);
    assert_eq!((all.veristat.verdict.as_str(), all.veristat.failing.len(), all.veristat.programs.len()), ("success", 0, 6));

    let why = log("1000001");
    let e = judged(
        "20261222-020100Z-rep0",
        &[("veristat.csv", &held, "full"), ("veristat@deck.csv", &held, "full"), ("veristat@big.csv", &over, "full"), ("veristat-v@big.log", &why, "full")],
    );
    assert_eq!((e.veristat.verdict.as_str(), e.veristat.failing.as_slice()), ("failure", &["pandemonium_select_cpu under big".to_string()][..]));
    assert_eq!(e.error_lines, [("pandemonium_select_cpu under big".to_string(), vec!["BPF program is too large.".to_string(), "processed 1000001 insns (limit 1000000)".to_string()])]);
    let presets: Vec<&str> = e.veristat.programs.iter().map(|p| p.preset.as_str()).collect();
    assert_eq!(presets, ["", "", "deck", "deck", "big", "big"], "each row with the pass it is of");
    let report = left(&c);
    for line in ["    pandemonium_select_cpu             success  812      8       5", "    pandemonium_select_cpu under big   failure  1000001  8       5", "    pandemonium_select_cpu under big: BPF program is too large."] {
        assert!(report.lines().any(|l| l == line), "no {line:?} in:\n{report}");
    }

    let e = judged("20261222-020200Z-rep0", &[("veristat.csv", &held, "full"), ("veristat@deck.csv", &held, "full"), ("veristat@big.csv", "", "full")]);
    assert_eq!((e.veristat.verdict.as_str(), e.veristat.failing.as_slice()), ("failure", &["nothing verified under big".to_string()][..]), "a preset that sets a constant the program has not");
    let e = judged("20261222-020300Z-rep0", &[]);
    assert_eq!((e.veristat.verdict.as_str(), e.veristat.failing.len()), ("absent", 0), "no table at all is no verdict");
}

#[test]
fn a_run_is_judged_only_on_the_phases_it_ran() {
    let c = case("narrowed", TICKET);
    let failing = "pandemonium_enqueue, pandemonium_select_cpu";
    let said = format!("libbpf: {WANT} (8193)\n");
    // The scheduler alone was attached: The verifier's fields are shown and
    // not judged, and the error is looked for where an attach leaves it.
    let run = narrow(&c, "20261222-010000Z-rep0", &["attach"], &[("phase.attach.result", "fail")], &[("sched.log", &said, "full")]);
    let e = judge(&c, &run);
    assert_eq!(
        e.checks,
        [check("veristat", "failure", "not requested", None), check("fail_progs", failing, "not requested", None), check("error", WANT, "found in sched.log", Some(true)), check("attach", "fail", "fail", Some(true))]
    );
    assert_eq!((e.verdict, e.incomplete.len(), e.phases.len(), e.veristat.verdict.as_str()), (MATCH, 0, 1, "absent"));
    assert_eq!(["veristat", "attach", "phases", "detach"].map(|field| report::phase_cell(Some(&e), field)), ["absent", "fail", "none run", "-"]);
    assert_eq!(report::phase_cell(None, "attach"), "-");
    assert_eq!(e.expected, [("veristat", "failure".to_string()), ("fail_progs", "pandemonium_select_cpu, pandemonium_enqueue".to_string()), ("error", WANT.to_string()), ("attach", "fail".to_string())]);

    // The verifier alone ran and verified nothing: Its fields are judged
    // and the attach's is not.
    put(&run, "ticket.toml", kept(&["veristat"]));
    let e = judge(&c, &run);
    assert_eq!(
        e.checks,
        [check("veristat", "failure", "absent", Some(false)), check("fail_progs", failing, "none", Some(false)), check("error", WANT, "found in sched.log", Some(true)), check("attach", "fail", "not requested", None)]
    );
    assert_eq!(e.verdict, MISMATCH);
    // A verifier the guest skipped is a skip, whatever table it left.
    let csv = "prog_name,verdict\npandemonium_enqueue,failure\n";
    let run = narrow(&c, "20261222-010100Z-rep0", &["veristat"], &[("phase.veristat.result", "skip")], &[("veristat.csv", csv, "full")]);
    let e = judge(&c, &run);
    assert_eq!(e.checks[..2], [check("veristat", "failure", "skip", Some(false)), check("fail_progs", failing, "pandemonium_enqueue", Some(false))]);
    assert_eq!(e.checks[2], check("error", WANT, "not found", Some(false)));

    // The load phases are one field: Each that ran and did not end ok is
    // named, one the guest never reported as absent.
    let stock = |name: &str, phases: &[&str], kv: &[(&str, &str)]| {
        let run = folder(&c, "stock", "baseline", name);
        put(&run, "results.bin", stream(kv, &[], true));
        put(&run, "ticket.toml", kept(phases));
        put(&run, "cell.json", cell(&image_kernel(), &cargo_scheduler(), 0, "clean-exit", 9.0).to_string());
        judge(&c, &run)
    };
    let e = stock("20261222-020000Z-rep0", &["attach", "detach"], &[("phase.attach.result", "ok"), ("phase.detach.result", "ok")]);
    assert_eq!(e.checks, [check("veristat", "success", "not requested", None), check("attach", "ok", "ok", Some(true)), check("phases", "ok", "not requested", None), check("detach", "ok", "ok", Some(true))]);
    assert_eq!(e.verdict, MATCH);
    let kv = [("phase.attach.result", "ok"), ("phase.strand.result", "ok"), ("phase.ioflood.result", "skip")];
    let e = stock("20261222-020100Z-rep0", &["attach", "strand", "ioflood", "mixed", "detach"], &kv);
    assert_eq!(e.checks[2..], [check("phases", "ok", "fail (ioflood=skip, mixed=absent)", Some(false)), check("detach", "ok", "absent", Some(false))]);
    assert_eq!(report::phase_cell(Some(&e), "phases"), "fail: ioflood=skip, mixed=absent");
    assert_eq!(e.verdict, MISMATCH);

    // A hotplug phase that ran is held as a load phase is, each to have
    // ended ok, and offline's health is read beside the loads'.
    let hotplug = ["narrow", "attach", "offline", "flap", "detach", "widen"];
    let ended = |widen: &'static str| {
        [
            ("phase.narrow.result", "ok"),
            ("phase.narrow.detail", "1 of 2 CPUs online"),
            ("phase.attach.result", "ok"),
            ("phase.offline.result", "ok"),
            ("phase.offline.ms", "17012"),
            ("health.offline.state", "enabled"),
            ("health.offline.ops", "pandemonium"),
            ("health.offline.alive", "yes"),
            ("phase.flap.result", "ok"),
            ("phase.flap.detail", "cpu1: 38 writes, 0 failed"),
            ("phase.detach.result", "ok"),
            ("phase.widen.result", widen),
        ]
    };
    let e = stock("20261222-020200Z-rep0", &hotplug, &ended("ok"));
    assert_eq!(e.checks[1..], [check("attach", "ok", "ok", Some(true)), check("phases", "ok", "ok", Some(true)), check("detach", "ok", "ok", Some(true))]);
    assert_eq!((report::phase_cell(Some(&e), "phases"), e.verdict), ("ok".to_string(), MATCH));
    assert_eq!(e.health, [["offline", "enabled", "pandemonium", "yes"].map(String::from)]);
    assert_eq!(e.phases.iter().map(|p| (p.phase.as_str(), p.result.as_str())).collect::<Vec<_>>(), hotplug.map(|phase| (phase, "ok")));
    let e = stock("20261222-020300Z-rep0", &hotplug, &ended("fail"));
    assert_eq!(e.checks[2], check("phases", "ok", "fail (widen=fail)", Some(false)));
    assert_eq!((report::phase_cell(Some(&e), "phases"), e.verdict), ("fail: widen=fail".to_string(), MISMATCH));

    // A ticket's bench stands in the loads' place and is held as one: Its
    // phase to have ended ok, with the scheduler's health read after it.
    let bench = |result: &'static str, alive: &'static str| {
        [
            ("phase.attach.result", "ok"),
            ("phase.bench.result", result),
            ("phase.bench.detail", "prism rc=0, 41 files; health ok (state=enabled ops=pandemonium alive=yes)"),
            ("health.bench.state", "enabled"),
            ("health.bench.ops", "pandemonium"),
            ("health.bench.alive", alive),
            ("phase.detach.result", "ok"),
        ]
    };
    let e = stock("20261222-020400Z-rep0", &["attach", "bench", "detach"], &bench("ok", "yes"));
    assert_eq!(e.checks[1..], [check("attach", "ok", "ok", Some(true)), check("phases", "ok", "ok", Some(true)), check("detach", "ok", "ok", Some(true))]);
    assert_eq!((report::phase_cell(Some(&e), "phases"), e.verdict), ("ok".to_string(), MATCH));
    assert_eq!(e.health, [["bench", "enabled", "pandemonium", "yes"].map(String::from)]);
    let e = stock("20261222-020500Z-rep0", &["attach", "bench", "detach"], &bench("fail", "no"));
    assert_eq!(e.checks[2], check("phases", "ok", "fail (bench=fail)", Some(false)));
    assert_eq!((report::phase_cell(Some(&e), "phases"), e.verdict), ("fail: bench=fail".to_string(), MISMATCH));
    // One the guest was stopped in never reported, and reads as absent.
    let e = stock("20261222-020600Z-rep0", &["attach", "bench", "detach"], &[("phase.attach.result", "ok")]);
    assert_eq!(e.checks[2], check("phases", "ok", "fail (bench=absent)", Some(false)));
    left(&c);
}

/// How a scheduler's program ended is held to the ticket's exit whichever way
/// it was ended, with nothing asked of a detach that did not run.
#[test]
fn a_scheduler_s_program_is_held_to_the_end_its_ticket_says() {
    let ticket = TICKET.replace("detach = \"ok\"\n", "detach = \"ok\"\nexit = \"nonzero\"\n");
    let c = case("exits", &ticket);
    let ran = |name: &str, phases: &[&str], kv: &[(&str, &str)]| {
        let run = folder(&c, "stock", "baseline", name);
        put(&run, "results.bin", stream(kv, &[], true));
        put(&run, "ticket.toml", kept(phases));
        put(&run, "cell.json", cell(&image_kernel(), &cargo_scheduler(), 0, "clean-exit", 9.0).to_string());
        judge(&c, &run)
    };
    let stalled = |ended: &'static str, exit: &'static str| {
        [
            ("phase.attach.result", "ok"),
            ("phase.stall.result", ended),
            ("phase.stall.detail", "cpu1 held 10480 ms: state=disabled, the kernel's reason: runnable task stall, exit=1"),
            ("sched.exit", exit),
        ]
    };
    let phases = ["attach", "stall"];
    let e = ran("20261222-010000Z-rep0", &phases, &stalled("ok", "1"));
    assert_eq!(
        e.checks[1..],
        [check("attach", "ok", "ok", Some(true)), check("phases", "ok", "ok", Some(true)), check("detach", "ok", "not requested", None), check("exit", "nonzero", "1", Some(true))]
    );
    assert_eq!((report::phase_cell(Some(&e), "exit"), e.verdict), ("1".to_string(), MATCH));
    assert_eq!(e.expected.last(), Some(&("exit", "nonzero".to_string())));
    // The program that says all is well of a scheduler the kernel threw out,
    // one a signal ended and one with no record of its end.
    for (name, exit) in [("20261222-010100Z-rep0", "0"), ("20261222-010200Z-rep0", "sig6")] {
        let e = ran(name, &phases, &stalled("ok", exit));
        assert_eq!((e.checks.last(), e.verdict), (Some(&check("exit", "nonzero", exit, Some(false))), MISMATCH));
    }
    let e = ran("20261222-010300Z-rep0", &phases, &stalled("ok", "1")[..3]);
    assert_eq!((e.checks.last(), report::phase_cell(Some(&e), "exit")), (Some(&check("exit", "nonzero", "absent", Some(false))), "-".to_string()));
    // A phase the kernel did not end the scheduler in is held as any other,
    // and a run that attached nothing has no end to hold.
    let e = ran("20261222-010400Z-rep0", &phases, &stalled("fail", "1"));
    assert_eq!((&e.checks[2], e.verdict), (&check("phases", "ok", "fail (stall=fail)", Some(false)), MISMATCH));
    let e = ran("20261222-010500Z-rep0", &["veristat"], &[("phase.veristat.result", "skip")]);
    assert_eq!(e.checks.last(), Some(&check("exit", "nonzero", "not requested", None)));

    // Both reports give it a column of its own, which a ticket that names no
    // exit has not.
    let written = left(&c);
    let header = |report: &str| report.lines().find(|line| line.trim_start().starts_with("kernel ")).expect("the matrix's header").to_string();
    assert!(header(&written).ends_with("detach  exit  notes"), "{written}");
    assert!(!header(&left(&case("exits-unnamed", TICKET))).contains("exit"));
}

#[test]
fn the_expected_error_is_looked_for_in_each_place_it_may_surface() {
    let c = case("error-sources", TICKET);
    let said = format!("one line\nlibbpf: {WANT}.\n");
    let places = ["sched.log", "veristat.err", "veristat-v.err", "veristat-v.log"];
    // The first place of the four that holds it is the one named.
    for (count, first) in places.iter().enumerate() {
        let files: Vec<(&str, &str, &str)> = places[..=count].iter().map(|name| (*name, said.as_str(), "full")).collect();
        let run = narrow(&c, &format!("20261222-01000{count}Z-rep0"), &["attach"], &[("phase.attach.result", "fail")], &files);
        let e = judge(&c, &run);
        assert_eq!(e.checks[2], check("error", WANT, &format!("found in {first}"), Some(true)), "{first}");
        assert_eq!(e.verdict, MATCH, "{first}");
    }
    // A file that says something else is no place it surfaced.
    let run = narrow(&c, "20261222-010009Z-rep0", &["attach"], &[("phase.attach.result", "fail")], &[("sched.log", "The sequence of 8192 jumps is too complex\n", "full")]);
    let e = judge(&c, &run);
    assert_eq!((e.checks[2].clone(), e.verdict), (check("error", WANT, "not found", Some(false)), MISMATCH));
    left(&c);
}

#[test]
fn each_failing_program_is_given_the_line_that_says_why() {
    let c = case("error-lines", TICKET);
    let csv = "file_name,prog_name,verdict,total_insns\n\
               a.bpf.o,unverified,failure,0\n\
               a.bpf.o,stolen,failure,9\n\
               a.bpf.o,empty_log,failure,7\n\
               a.bpf.o,named,failure,55\n\
               a.bpf.o,plain,failure,\n\
               a.bpf.o,hit_only,failure,\n\
               a.bpf.o,unlogged,failure,3\n\
               a.bpf.o,fine,success,10\n\
               a.bpf.o,last_line,failure,31\n";
    let log = format!(
        "PROCESSING a.bpf.o/unverified, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         what was left in the buffer\n\
         processed 5 insns (limit 1000000)\n\
         PROCESSING a.bpf.o/stolen, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         another program's log\n\
         processed 5 insns (limit 1000000)\n\
         processed 7 insns (limit 1000000)\n\
         PROCESSING a.bpf.o/empty_log, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         PROCESSING a.bpf.o/named, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         0: (bf) r6 = r1\n\
         {WANT}, of a path the verifier came back from\n\
         {WANT}.   \n\
         then more of the log\n\
         processed 55 insns (limit 1000000) max_states_per_insn 4\n\
         verification time 120 usec\n\
         PROCESSING a.bpf.o/plain, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         libbpf: failed to find BTF for the program\n\
         Done. Processed 1 files, 0 programs. Skipped 0 files, 0 programs.\n\
         {WANT}, said past the end of every block\n\
         processed 99 insns (limit 1000000)\n\
         PROCESSING a.bpf.o/hit_only, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         libbpf: {WANT}\n\
         PROCESSING a.bpf.o/fine, DURATION US: 1, VERDICT: success, VERIFIER LOG:\n\
         processed 10 insns (limit 1000000)\n\
         PROCESSING a.bpf.o/last_line, DURATION US: 1, VERDICT: failure, VERIFIER LOG:\n\
         0: (bf) r6 = r1\n\
         R1 type=scalar expected=fp\n\
         \n\
         stack depth 16\n\
         processed 31 insns (limit 1000000)\n\
         File     Program  Verdict\n\
         {WANT}, in the table and no program's\n"
    );
    let run = narrow(&c, "20261222-010000Z-rep0", &["veristat"], &[], &[("veristat.csv", csv, "full"), ("veristat-v.log", &log, "full")]);
    let e = judge(&c, &run);
    assert_eq!(e.veristat.failing, ["empty_log", "hit_only", "last_line", "named", "plain", "stolen", "unlogged", "unverified"]);
    let lines = |prog: &str, lines: &[&str]| (prog.to_string(), lines.iter().map(|line| line.to_string()).collect::<Vec<_>>());
    assert_eq!(
        e.error_lines,
        [
            // A log the verbose pass printed for a program the kernel
            // verified under another count is not this program's.
            lines("empty_log", &["verbose log not this program's: processed nothing, csv pass 7 insns"]),
            // The line that carries what the ticket expects, alone where the
            // verifier printed no count.
            lines("hit_only", &[&format!("libbpf: {WANT}")]),
            // With no line the ticket names, the last ahead of the
            // verifier's statistics, and the count.
            lines("last_line", &["R1 type=scalar expected=fp", "processed 31 insns (limit 1000000)"]),
            lines("named", &[&format!("{WANT}."), "processed 55 insns (limit 1000000) max_states_per_insn 4"]),
            // No count and nothing the ticket names: The kernel never
            // verified it, and what follows the table's end is no part of it.
            lines("plain", &[NO_LOG]),
            lines("stolen", &["verbose log not this program's: processed 5, 7, csv pass 9 insns"]),
            // A program with no block of its own has no line, and one the
            // CSV pass counted no instruction of was never verified.
            lines("unverified", &[NO_LOG]),
        ]
    );
    let text = left(&c);
    assert!(text.contains("  verifier errors\n    empty_log: verbose log not this program's: processed nothing, csv pass 7 insns\n    hit_only: libbpf: The sequence"), "{text}");

    // With no verbose log at all the failing programs are named as having none.
    let run = narrow(&c, "20261222-010100Z-rep0", &["veristat"], &[], &[("veristat.csv", csv, "full")]);
    assert!(judge(&c, &run).error_lines.is_empty());
    assert!(left(&c).contains("  verifier errors: no verbose log for empty_log, hit_only, last_line, named, plain, stolen, unlogged, unverified\n"));
}

#[test]
fn a_run_that_did_not_finish_is_incomplete_whatever_it_matched() {
    let c = case("incomplete", TICKET);
    let run = narrow(&c, "20261222-010000Z-rep0", &["attach"], &[("phase.attach.result", "ok")], &[]);
    // As it stands the run is whole, and it does not match.
    assert_eq!((judge(&c, &run).verdict, judge(&c, &run).incomplete.len()), (MISMATCH, 0));
    let with = |reason: &str, more: Value| {
        let mut held = cell(&git_kernel(SHA), &cargo_scheduler(), 0, reason, 9.0);
        held.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        put(&run, "cell.json", held.to_string());
        judge(&c, &run)
    };
    for (reason, why) in [("timeout", "reaped timeout"), ("guest-reset", "reaped guest-reset"), ("qemu-rc-9", "reaped qemu-rc-9"), ("interrupted", "reaped interrupted")] {
        let e = with(reason, json!({}));
        assert_eq!((e.verdict, e.incomplete.as_slice()), (INCOMPLETE, [why.to_string()].as_slice()), "{reason}");
    }
    // A guest that never ran says why in a line.
    let e = with("unstarted", json!({"error": "QEMU ended before its guest ran: It exited 1\nqemu-system-x86_64: cannot set up guest memory"}));
    assert_eq!(e.incomplete, ["the guest never ran: QEMU ended before its guest ran: It exited 1"]);
    assert_eq!(with("unstarted", json!({})).incomplete, ["the guest never ran"]);
    // A run read with no word for its end at all.
    let mut ran = cells::read_run(&run);
    ran.reason.clear();
    assert_eq!(report::evaluate(&c.t, &ran, &envelope).incomplete, ["reaped without a recorded reason"]);

    // A stream with no end, cut between records or inside one.
    with("clean-exit", json!({}));
    put(&run, "results.bin", stream(&[("phase.attach.result", "fail")], &[], false));
    assert_eq!(judge(&c, &run).incomplete, ["no @@END"]);
    put(&run, "results.bin", [stream(&[("phase.attach.result", "fail")], &[], false), b"@@KV phase.detach".to_vec()].concat());
    assert_eq!(judge(&c, &run).incomplete, ["no @@END, stream ended mid-record"]);
    // A panic on the console, though the guest wrote its end and powered off.
    put(&run, "results.bin", stream(&[("phase.attach.result", "fail")], &[("sched.log", WANT, "full")], true));
    assert_eq!(judge(&c, &run).verdict, MATCH);
    put(&run, "console.log", "[    9.000000] Kernel panic - not syncing: Attempted to kill init!\n");
    let e = judge(&c, &run);
    assert_eq!((e.verdict, e.incomplete.as_slice()), (INCOMPLETE, ["kernel panic on the console".to_string()].as_slice()));
    assert!(e.checks.iter().all(|check| check.ok != Some(false)), "it is incomplete though every field it ran matched");
    left(&c);
}

#[test]
fn a_run_with_no_ticket_beside_it_is_judged_on_the_tickets_phases() {
    let c = case("no-ticket", TICKET);
    let run = narrow(&c, "20261222-010000Z-rep0", &["attach"], &[("phase.attach.result", "fail")], &[]);
    assert_eq!(judge(&c, &run).phases.len(), 1);
    for unread in [None, Some("phases = [\"attach\"]\n"), Some("[run]\nphases = \"attach\"\n"), Some("[run]\nphases = [1]\n"), Some("no toml at [[[")] {
        match unread {
            Some(text) => put(&run, "ticket.toml", text),
            None => fs::remove_file(run.join("ticket.toml")).unwrap(),
        }
        let e = judge(&c, &run);
        let ran: Vec<&str> = e.phases.iter().map(|phase| phase.phase.as_str()).collect();
        assert_eq!(ran, PHASES, "{unread:?}");
        assert_eq!(e.checks[0], check("veristat", "failure", "absent", Some(false)), "{unread:?}: the ticket's phases are all asked for");
    }
}

/// A run of the stock kernel under its own scheduler, which the ticket
/// expects nothing of.
fn bare(c: &Case, name: &str, kv: &[(&str, &str)], files: &[(&str, &str, &str)], more: Value) -> PathBuf {
    let run = folder(c, "stock", "eevdf", name);
    put(&run, "results.bin", stream(kv, files, true));
    put(&run, "ticket.toml", kept(&["attach", "mixed", "detach"]));
    let mut held = cell(&image_kernel(), &no_scheduler(), 0, "clean-exit", 9.0);
    held.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
    put(&run, "cell.json", held.to_string());
    run
}

#[test]
fn the_capture_reads_as_montauk_analyzed_it() {
    let c = case("montauk", TICKET);
    let headline = |run: &Path| judge(&c, run).montauk.headline;
    // No capture, and why not.
    let run = bare(&c, "20261222-010000Z-rep0", &[], &[], json!({}));
    assert_eq!(headline(&run), "no capture: montauk did not run (no load phase ran)");
    let run = bare(&c, "20261222-010001Z-rep0", &[("montauk.pid", "88")], &[], json!({}));
    assert_eq!(headline(&run), "no capture");
    let log = "\x1b[31m[00:00:01] [ERROR]   cannot attach the tracer\x1b[0m\n[00:00:02] [ERROR] a second error\n";
    let kv = [("montauk.pid", "88"), ("montauk.ready", "timeout"), ("montauk.exit", "2")];
    let run = bare(&c, "20261222-010002Z-rep0", &kv, &[("montauk.log", log, "full")], json!({}));
    assert_eq!(headline(&run), "no capture; guest montauk never reported its trace attached; guest montauk exit 2; montauk.log: cannot attach the tracer");
    // A kernel with no virtio port for it gave the guest's montauk nowhere
    // to write one.
    let run = bare(&c, "20261222-010003Z-rep0", &[("montauk.pid", "88"), ("montauk.exit", "0"), ("montauk.capture", "none")], &[], json!({}));
    assert_eq!(headline(&run), "no capture: the guest's kernel gave montauk no virtio port to write one to");
    assert!(judge(&c, &run).tails.is_empty(), "and a capture is no file the guest sends, so none is cut");
    // An analysis that failed says its last line, whatever blank follows it.
    let run = bare(&c, "20261222-010004Z-rep0", &[("montauk.exit", "0"), ("montauk.capture", "vmm.capture")], &[], json!({"analyze_error": "montauk: reading the capture\nmontauk: its header is no capture's\n\n"}));
    assert_eq!(headline(&run), "analysis failed: montauk: its header is no capture's");

    // A trace with no summary is said by its events.
    let run = bare(&c, "20261222-010006Z-rep0", &[("montauk.pid", "88")], &[], json!({}));
    put(&run, "analyze.json", json!({"trace": {"events": 77}, "reports": [{"name": "kick", "verdict": "none"}]}).to_string());
    let e = judge(&c, &run);
    assert_eq!(e.montauk.headline, "77 events; no offenders");
    assert_eq!(e.montauk.reports, [["kick".to_string(), String::new(), "none".to_string()]]);
    put(&run, "analyze.json", json!({"trace": {}, "reports": []}).to_string());
    assert_eq!(headline(&run), "0 events; no offenders");

    // Offenders by montauk's own severity, the first of the highest named;
    // a severity it has no word for is said as its number.
    let offender = |id: &str, sev: i64| json!({"kind": "task", "id": id, "metric": "wait_ms", "value": 12, "sev": sev});
    let reports = json!([{"name": "summary", "verdict": ""}, {"name": "a", "offenders": [offender("low", 0), offender("mid", 1)]}, {"name": "b", "offenders": [offender("other-mid", 1), offender("odd", 7)]}]);
    put(&run, "analyze.json", json!({"trace": {"events": 5, "capture_completeness": 1}, "reports": reports}).to_string());
    assert_eq!(headline(&run), "5 events; 100.00% of events kept, 0 dropped; offenders 0 high, 2 med, 1 low; first 7: b task odd wait_ms=12");
    put(&run, "analyze.json", json!({"reports": [{"name": "a", "offenders": [offender("low", 0), {"sev": 1}, offender("mid", 1)]}]}).to_string());
    assert_eq!(headline(&run), "0 events; offenders 0 high, 2 med, 1 low; first med: a   =");

    // How the guest's montauk ended is said beside what it captured, its
    // first logged error with it; an error alone, of a montauk that ended
    // clean, is not.
    let whole = json!({"trace": {"events": 9}, "reports": [{"name": "summary", "verdict": "9 events over 1.0 s"}]}).to_string();
    let run = bare(&c, "20261222-010007Z-rep0", &[("montauk.exit", "1")], &[("montauk.log", "[00:00:02] [ERROR]\tthe ring overflowed  \n", "full")], json!({}));
    put(&run, "analyze.json", &whole);
    assert_eq!(headline(&run), "9 events over 1.0 s; no offenders; guest montauk exit 1; montauk.log: the ring overflowed");
    let run = bare(&c, "20261222-010008Z-rep0", &[("montauk.exit", "0")], &[("montauk.log", "[00:00:02] [ERROR] the ring overflowed\n[ERROR]no space after it\n", "full")], json!({}));
    put(&run, "analyze.json", &whole);
    assert_eq!(headline(&run), "9 events over 1.0 s; no offenders");
    // An analysis that printed its document and still ended on an error
    // says so beside it.
    let run = bare(&c, "20261222-010009Z-rep0", &[("montauk.exit", "0")], &[], json!({"analyze_error": "montauk: a report could not be made\nexited 1\n\n"}));
    put(&run, "analyze.json", &whole);
    assert_eq!(headline(&run), "9 events over 1.0 s; no offenders; the analysis ended on an error: exited 1");
    assert_eq!(judge(&c, &run).montauk.dropped, 0, "a capture that says nothing of a drop dropped none");

    // A capture that dropped events says so under its line, over its
    // reports: Their verdicts are montauk's, of what the capture kept.
    let run = bare(&c, "20261222-010010Z-rep0", &[("montauk.exit", "0")], &[], json!({}));
    let reports = json!([{"name": "summary", "verdict": "20200000 events over 30.0 s"}, {"name": "doublefree", "class": "LOGIC", "verdict": "22 double frees"}]);
    put(&run, "analyze.json", json!({"trace": {"events": 20200000, "capture_completeness": 0.92, "dropped_events": 1800000}, "reports": reports}).to_string());
    let e = judge(&c, &run);
    assert_eq!(e.montauk.headline, "20200000 events over 30.0 s; 92.00% of events kept, 1800000 dropped; no offenders");
    assert_eq!(e.montauk.dropped, 1800000);
    let text = left(&c);
    let lines: Vec<&str> = text.lines().collect();
    let at = lines.iter().position(|l| l.starts_with("  montauk: 20200000 events")).unwrap_or_else(|| panic!("{text}"));
    let lossy = "    a lossy capture, 1800000 events dropped: A report below reads what it kept, and what one finds missing may have been dropped";
    assert_eq!(lines[at + 1], lossy, "{text}");
    assert!(lines[at + 2].trim_start().starts_with("report"), "over the reports it speaks of: {text}");
    assert!(lines[at + 2..].iter().any(|l| l.contains("doublefree") && l.contains("22 double frees")), "which stand as montauk gave them: {text}");
}

#[test]
fn what_the_kernel_complained_of_is_counted_on_the_console_and_in_its_log() {
    let c = case("signatures", TICKET);
    let console = "Oopsie, an Oops: and Oops_x and (Oops)\n\
                   WARNING: possible irq lock inversion dependency detected\n\
                   WARNING: suspicious RCU usage\n\
                   WARNING: held lock freed!\n\
                   WARNING: possible deadlock, which is no lockdep heading\n\
                   INFO: rcu_preempt self-detected stall on CPU\n\
                   INFO: srcu_sched detected stalls on CPUs/tasks\n\
                   rcu_ detected stall\n\
                   rcu_x  detected stall\n\
                   rcu_y selfdetected stall\n\
                   watchdog: BUG: soft lockup - CPU#1 stuck for 23s!\n\
                   NMI watchdog: Watchdog detected hard LOCKUP on cpu 1\n\
                   kernel panic - not syncing, in another case\n";
    let kmsg = "4,1,5,-;WARNING: inconsistent lock state\n4,2,6,-;WARNING: bad unlock balance detected!\n4,3,7,-;WARNING: possible recursive locking detected\n4,4,8,-;WARNING: lock held when returning to user space!\n0,5,9,-;Kernel panic - not syncing: Oops\n";
    let run = bare(&c, "20261222-010000Z-rep0", &[], &[("kmsg.txt", kmsg, "full")], json!({}));
    put(&run, "console.log", console);
    let e = judge(&c, &run);
    assert_eq!(
        e.signatures,
        [("WARNING", 4, Some(4)), ("BUG", 1, Some(0)), ("Oops", 2, Some(1)), ("lockdep", 3, Some(4)), ("RCU stall", 2, Some(0)), ("soft lockup", 1, Some(0)), ("hard LOCKUP", 1, Some(0)), ("Kernel panic", 0, Some(1))]
    );
    assert!(e.incomplete.is_empty(), "the console holds no panic: {:?}", e.incomplete);
    assert_eq!(report::cell_notes(&report::judged(&c.t, &c.rig, &envelope)[3]), "splats: WARNING 4, BUG 1, Oops 2, lockdep 4, RCU stall 2, soft lockup 1, hard LOCKUP 1, Kernel panic 1");
    // A source that never arrived is not one that was clean.
    let run = bare(&c, "20261222-010001Z-rep0", &[], &[], json!({}));
    let e = judge(&c, &run);
    assert!(e.signatures.iter().all(|(_, console, kmsg)| *console == 0 && kmsg.is_none()), "{:?}", e.signatures);
    let text = left(&c);
    assert!(text.contains("  kernel signatures: none on the console (no kmsg.txt arrived)\n"), "{text}");

    // The kernel log's lines that name sched_ext, each at its second; one
    // that is a record's continuation or has no stamp is taken as it is.
    let kmsg = "6,1,1500000,-;sched_ext: enabled\n SUBSYSTEM=sched_ext\nsched_ext with no head\n6,2,x,-;sched_ext: no stamp\n6,3,123456789012,caller=T1;sched_ext: late; with a semicolon\n6,4,5,-;another subsystem\n";
    let run = bare(&c, "20261222-010002Z-rep0", &[], &[("kmsg.txt", kmsg, "full")], json!({}));
    assert_eq!(judge(&c, &run).sched_ext, ["[    1.500000] sched_ext: enabled", "sched_ext with no head", "6,2,x,-;sched_ext: no stamp", "[123456.789012] sched_ext: late; with a semicolon"]);
    // Past sixty, the rest are counted and left in the file.
    let many: String = (0..63).map(|n| format!("6,{n},{n}000000,-;sched_ext: line {n}\n")).collect();
    bare(&c, "20261222-010003Z-rep0", &[], &[("kmsg.txt", &many, "full")], json!({}));
    let text = left(&c);
    assert!(text.contains("  sched_ext in kmsg (63 lines)\n    [    0.000000] sched_ext: line 0\n"), "{text}");
    assert!(text.contains("    [   59.000000] sched_ext: line 59\n    3 more in files/kmsg.txt\n"), "{text}");
}

#[test]
fn a_cells_verdict_is_its_latest_batchs() {
    let runs = |cell: &report::Judged| cell.evals.iter().map(|e| e.run.clone()).collect::<Vec<_>>();
    // A rep run again: The newer run alone is the batch.
    let c = case("batch-rerun", TICKET);
    loaded(&c, "20261222-010000Z-rep0", 0, "ok", false);
    loaded(&c, "20261222-020000Z-rep0", 0, "fail", false);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    let cell = &cells[2];
    assert_eq!((cell.verdict, cell.total, report::reps(cell)), (MISMATCH, 2, "0/1".to_string()));
    assert_eq!(runs(cell), ["20261222-020000Z-rep0"]);
    // A cell with no run at all is not run, and still says what it expects.
    let unrun = &cells[0];
    assert_eq!((unrun.verdict, unrun.rep, unrun.total, unrun.evals.len(), report::reps(unrun)), (NOT_RUN, None, 0, 0, "0/0".to_string()));
    assert!(unrun.judged().is_none());
    assert_eq!(report::cell_notes(unrun), "no run recorded");
    assert_eq!(unrun.expected.iter().map(|(field, _)| *field).collect::<Vec<_>>(), ["veristat", "fail_progs", "error", "attach"]);
    assert!(cells[1].expected.is_empty(), "nothing is expected of a cell no expectation covers");

    // Three reps, the oldest the one that did not match: The batch is all
    // three, newest first, and the verdict the one's.
    let c = case("batch-three", TICKET);
    loaded(&c, "20261222-010000Z-rep0", 0, "fail", false);
    loaded(&c, "20261222-010100Z-rep1", 1, "ok", false);
    loaded(&c, "20261222-010200Z-rep2", 2, "ok", false);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    let cell = &cells[2];
    assert_eq!(runs(cell), ["20261222-010200Z-rep2", "20261222-010100Z-rep1", "20261222-010000Z-rep0"]);
    assert_eq!((cell.verdict, cell.rep, cell.total, report::reps(cell)), (MISMATCH, Some(2), 3, "2/3".to_string()));
    assert_eq!(cell.judged().unwrap().run, "20261222-010000Z-rep0");
    // Two that did not match: The newer of them.
    loaded(&c, "20261222-010100Z-rep1", 1, "skip", false);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!((cells[2].rep, cells[2].judged().unwrap().run.as_str(), report::reps(&cells[2])), (Some(1), "20261222-010100Z-rep1", "1/3".to_string()));
    assert_eq!(report::cell_notes(&cells[2]), "phases: expected ok, got fail (strand=skip)");
    // And where every rep matched, the newest speaks for the cell.
    loaded(&c, "20261222-010000Z-rep0", 0, "ok", false);
    loaded(&c, "20261222-010100Z-rep1", 1, "ok", false);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!((cells[2].verdict, cells[2].rep, cells[2].judged().unwrap().run.as_str(), report::reps(&cells[2])), (MATCH, Some(0), "20261222-010200Z-rep2", "3/3".to_string()));

    // A batch ends at its rep 0, and at a rep no lower than the one after.
    let c = case("batch-ends", TICKET);
    loaded(&c, "20261222-010000Z-rep1", 1, "fail", false);
    loaded(&c, "20261222-010100Z-rep0", 0, "ok", false);
    loaded(&c, "20261222-010200Z-rep2", 2, "ok", false);
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!(runs(&cells[2]), ["20261222-010200Z-rep2", "20261222-010100Z-rep0"]);
    assert_eq!((cells[2].verdict, cells[2].total), (MATCH, 3), "the mismatch is an earlier batch's");
    loaded(&c, "20261222-010300Z-rep2", 2, "ok", false);
    assert_eq!(runs(&report::judged(&c.t, &c.rig, &envelope)[2]), ["20261222-010300Z-rep2"]);
    loaded(&c, "20261222-010400Z-rep3", 3, "ok", false);
    assert_eq!(runs(&report::judged(&c.t, &c.rig, &envelope)[2]), ["20261222-010400Z-rep3", "20261222-010300Z-rep2"]);
    let text = left(&c);
    assert!(text.contains("  run: 20261222-010400Z-rep3 (rep 3; batch of 2, 2/2 MATCH; 3 earlier runs not counted)\n"), "{text}");
    let c = case("batch-one-earlier", TICKET);
    loaded(&c, "20261222-010000Z-rep0", 0, "ok", false);
    loaded(&c, "20261222-010100Z-rep0", 0, "ok", false);
    assert!(left(&c).contains("  run: 20261222-010100Z-rep0 (rep 0; batch of 1, 1/1 MATCH; 1 earlier run not counted)\n"));
}

/// `base` with `key` set to `value`.
fn with(mut base: Value, key: &str, value: Value) -> Value {
    base[key] = value;
    base
}

/// A local ticket: An image kernel with no modules, a scheduler built from
/// a tree as it stands and one that is a file.
const LOCAL: &str = r#"[ticket]
id = "local"
[[kernel]]
label = "stock"
kind = "image"
image = "@DIR@/vmlinuz"
[[scheduler]]
label = "tree"
kind = "cargo"
worktree = "@DIR@/tree"
path = "sub//dir/"
binary = "sched"
[[scheduler]]
label = "file"
kind = "binary"
binary = "tests/fixtures/vmlinuz"
"#;

#[test]
fn a_run_of_another_revision_is_set_aside_and_said() {
    let c = case("stale", TICKET);
    let mut count = 0;
    let mut made = |kernel: &str, scheduler: &str, identities: Option<(Value, Value)>| -> String {
        count += 1;
        let name = format!("20261222-01{count:04}Z-rep0");
        let held = match identities {
            Some((kid, sid)) => json!({"kernel_identity": kid, "scheduler_identity": sid}).to_string(),
            None => "a cell.json cut short {".to_string(),
        };
        put(&folder(&c, kernel, scheduler, &name), "cell.json", held);
        name
    };
    let (k, s) = (git_kernel(SHA), cargo_scheduler());
    // Each run says one thing otherwise than the ticket does now, the last
    // three things at once.
    let both = with(with(s.clone(), "binary", json!("/x/other")), "kind", json!("none"));
    let one: Vec<(Value, Value, Vec<&str>)> = vec![
        (with(k.clone(), "kind", json!("image")), s.clone(), vec!["kernel kind image"]),
        (with(k.clone(), "sha", json!("1".repeat(40))), s.clone(), vec!["kernel sha 111111111111"]),
        (with(k.clone(), "cc", json!("clang")), s.clone(), vec!["kernel cc clang"]),
        (with(k.clone(), "config_extra", json!(["CONFIG_X=y"])), s.clone(), vec!["kernel config_extra [\"CONFIG_X=y\"]"]),
        (with(k.clone(), "env", json!(["A=b"])), s.clone(), vec!["kernel env [\"A=b\"]"]),
        (k.clone(), with(s.clone(), "kind", json!("binary")), vec!["scheduler kind binary"]),
        (k.clone(), with(s.clone(), "args", json!([])), vec!["scheduler args []"]),
        (k.clone(), with(s.clone(), "ops", json!("other")), vec!["scheduler ops other"]),
        (k.clone(), with(s.clone(), "binary", json!("/x/y/other")), vec!["scheduler binary /x/y/other"]),
        (k.clone(), with(s.clone(), "package", json!("scx_pandemonium")), vec!["scheduler package scx_pandemonium"]),
        (k.clone(), with(s.clone(), "source", json!("worktree")), vec!["scheduler source worktree"]),
        (k.clone(), with(s.clone(), "commit", json!("2".repeat(40))), vec!["scheduler commit 222222222222"]),
        (k.clone(), with(s.clone(), "path", json!("OTHER")), vec!["scheduler path OTHER"]),
        (with(k.clone(), "cc", json!("clang")), both, vec!["kernel cc clang", "scheduler binary /x/other", "scheduler kind none"]),
    ];
    let mut want = Vec::new();
    for (kid, sid, why) in one {
        want.push((made("bpf-next", "baseline", Some((kid, sid))), why.into_iter().map(String::from).collect::<Vec<_>>()));
    }
    // What counts: The identity as the ticket has it, a binary named by the
    // path it was built at, an identity that recorded nothing, a field the
    // rule does not read, and a cell.json that cannot be read.
    let fresh = [
        Some((k.clone(), s.clone())),
        Some((k.clone(), with(s.clone(), "binary", json!("/cache/schedulers/baseline-89abcdef/pandemonium")))),
        Some((json!({}), json!({}))),
        Some((with(k.clone(), "compiler", json!("clang 21")), with(s.clone(), "binary_sha256", json!("0".repeat(64))))),
        None,
    ];
    let counted = fresh.len();
    for identities in fresh {
        made("bpf-next", "baseline", identities);
    }
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!(cells[0].stale, want);
    assert_eq!((cells[0].total, cells[0].evals.len()), (counted, 1), "and the newest of the rest is the batch");

    // An image kernel is held to its path, its modules and its bytes, and a
    // scheduler that is the kernel's own to its words alone.
    let (k, s) = (image_kernel(), no_scheduler());
    let mut want = Vec::new();
    for (kid, sid, why) in [
        (with(k.clone(), "image", json!("/other/vmlinuz")), s.clone(), "kernel image /other/vmlinuz"),
        (with(k.clone(), "modules", Value::Null), s.clone(), "kernel modules null"),
        (with(k.clone(), "image_sha256", json!("0".repeat(64))), s.clone(), "kernel image_sha256 000000000000"),
        (k.clone(), with(s.clone(), "args", json!(["x"])), "scheduler args [\"x\"]"),
    ] {
        want.push((made("stock", "eevdf", Some((kid, sid))), vec![why.to_string()]));
    }
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!(cells[3].stale, want);
    assert_eq!((cells[3].verdict, cells[3].total), (NOT_RUN, 0));
    let newest = &want[3].0;
    assert_eq!(report::cell_notes(&cells[3]), format!("4 runs of another revision not counted, newest {newest}: scheduler args [\"x\"]"));
    made("stock", "eevdf", Some((k, s)));
    assert_eq!(report::judged(&c.t, &c.rig, &envelope)[3].total, 1);
    let text = left(&c);
    assert!(text.contains(&format!("  stale: 4 runs of another revision not counted, newest {newest}: scheduler args [\"x\"]\n")), "{text}");
    assert!(text.contains("  stale: 14 runs of another revision not counted, newest 20261222-010014Z-rep0: kernel cc clang, scheduler binary /x/other, scheduler kind none\n"), "{text}");
}

#[test]
fn a_tree_a_file_and_an_image_are_each_held_to_what_they_are_now() {
    let dir = fixture("stale-local");
    fs::create_dir_all(dir.join("tree/sub/dir")).unwrap();
    fs::write(dir.join("vmlinuz"), "the image as the run booted it\n").unwrap();
    let c = held(dir.clone(), &LOCAL.replace("@DIR@", dir.to_str().unwrap()));
    let image = dir.join("vmlinuz");
    let booted = sha256::hex_of_file(&image).unwrap();
    let project = fs::canonicalize(dir.join("tree/sub/dir")).unwrap();
    let k = json!({"kind": "image", "image": image, "image_sha256": booted, "modules": null});
    let tree = json!({"kind": "cargo", "source": "worktree", "dir": project, "package": "", "binary": "sched", "args": [], "ops": ""});
    let file = json!({"kind": "binary", "binary": "tests/fixtures/vmlinuz", "binary_sha256": sha256::hex_of_file(Path::new(IMAGE)).unwrap(), "args": [], "ops": ""});
    let mut count = 0;
    let mut made = |scheduler: &str, kid: Value, sid: Value| -> String {
        count += 1;
        let name = format!("20261222-01{count:04}Z-rep0");
        put(&folder(&c, "stock", scheduler, &name), "cell.json", json!({"kernel_identity": kid, "scheduler_identity": sid}).to_string());
        name
    };
    // A tree is its directory, wherever a commit of the same name would be.
    let elsewhere = made("tree", k.clone(), with(tree.clone(), "dir", json!("/elsewhere/tree/sub/dir")));
    let committed = made("tree", k.clone(), with(with(tree.clone(), "source", json!("commit")), "commit", json!("3".repeat(40))));
    let moduled = made("tree", with(k.clone(), "modules", json!("/usr/lib/modules/7.3.9")), tree.clone());
    made("tree", k.clone(), with(tree.clone(), "commit", json!("3".repeat(40))));
    // A file is its path and its bytes.
    let moved = made("file", k.clone(), with(file.clone(), "binary", json!("/other/file")));
    let rebuilt = made("file", k.clone(), with(file.clone(), "binary_sha256", json!("0".repeat(64))));
    made("file", k.clone(), file.clone());
    let why = |text: &str| vec![text.to_string()];
    let cells = report::judged(&c.t, &c.rig, &envelope);
    assert_eq!(cells[0].stale, [(elsewhere.clone(), why("scheduler dir /elsewhere/tree/sub/dir")), (committed.clone(), why("scheduler source commit")), (moduled.clone(), why("kernel modules /usr/lib/modules/7.3.9"))]);
    assert_eq!(cells[1].stale, [(moved.clone(), why("scheduler binary /other/file")), (rebuilt.clone(), why("scheduler binary_sha256 000000000000"))]);
    assert_eq!((cells[0].total, cells[1].total), (1, 1));

    // The image written over: Every run that booted the one before is of
    // another revision now, said by the bytes it booted.
    fs::write(&image, "the image after an update\n").unwrap();
    let cells = report::judged(&c.t, &c.rig, &envelope);
    let was = format!("kernel image_sha256 {}", &booted[..12]);
    assert_eq!((cells[0].total, cells[1].total, cells[0].stale.len(), cells[1].stale.len()), (0, 0, 4, 3));
    assert_eq!(cells[1].stale[2].1, [was.as_str()]);
    assert_eq!(cells[0].stale[2].1, ["kernel modules /usr/lib/modules/7.3.9".to_string(), was], "each field that differs, in the rule's order");
    // And an image that is gone holds no run either.
    fs::remove_file(&image).unwrap();
    assert_eq!(report::judged(&c.t, &c.rig, &envelope)[1].total, 0);
}

#[test]
fn the_report_and_its_summary_are_written_beside_the_tickets_runs() {
    let c = case("build", TICKET);
    matrix(&c);
    let me = User::invoking().expect("the invoking user");
    let dir = c.dir.to_str().unwrap();
    let fixture = |name: &str| fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)).unwrap().replace("@DIR@", dir);
    let written = report::build(&c.t, "", "", &c.rig, &me, &envelope, &unread).expect("the report is written");
    let home = c.rig.cache.join("tickets/sched-ext-scx-3966");
    assert_eq!((written.text.clone(), written.summary.clone()), (home.join("report.txt"), home.join("summary.md")));
    assert_eq!(report::files(&c.t, "", &c.rig), (home.join("report.txt"), home.join("summary.md")));
    let text = fs::read_to_string(&written.text).unwrap();
    let want = fixture("report-matrix.txt");
    let (got, wanted): (Vec<&str>, Vec<&str>) = (text.lines().collect(), want.lines().collect());
    assert_eq!(got.len(), wanted.len());
    assert!(got.iter().zip(&wanted).enumerate().all(|(n, (a, b))| n == 4 || a == b), "all but the second it was made in is the matrix's report");
    let made = got[4].strip_prefix("generated: ").expect("when it was made");
    assert!(made.len() == 19 && made.as_bytes()[10] == b' ' && made[..4].bytes().all(|b| b.is_ascii_digit()), "{made}");
    assert_eq!(fs::read_to_string(&written.summary).unwrap(), fixture("summary-matrix.md"));

    // The terminal is shown the header and the matrix, and the result is a
    // match only where every cell is one.
    assert_eq!(written.overview, format!("{}\n", text.split("\n\nKERNELS\n").next().unwrap()));
    assert!(written.overview.starts_with("PRISM report for sched-ext/scx#3966\n") && written.overview.ends_with("splats: BUG 1, Oops 1, Kernel panic 1\n"), "{}", written.overview);
    assert_eq!((written.cells.len(), written.all_match()), (4, false));
    assert_eq!(report::overview("a\nb\n\nc\nd\n\ne\n\nf\n"), "a\nb\n\nc\nd\n");
    assert_eq!(report::overview("only\n"), "only\n");

    // A narrowed matrix's report has a name of its own, and the whole
    // matrix's stays as it was written.
    let only = Overrides { only_kernels: vec!["bpf-next".into()], only_schedulers: vec!["baseline".into()], ..Overrides::default() };
    let narrowed = overlaid(c.t.clone(), &only).expect("the narrowed ticket");
    let part = report::build(&narrowed, "bpf-next__baseline", "kernels bpf-next and schedulers baseline", &c.rig, &me, &envelope, &unread).expect("the report is written");
    assert_eq!((part.text.clone(), part.summary.clone()), (home.join("report-bpf-next__baseline.txt"), home.join("summary-bpf-next__baseline.md")));
    assert_eq!((part.cells.len(), part.all_match()), (1, true));
    let narrow_text = fs::read_to_string(&part.text).unwrap();
    assert!(narrow_text.contains("\nnarrowed: kernels bpf-next and schedulers baseline\n") && narrow_text.contains("\nresult: 1 MATCH, 0 MISMATCH, 0 INCOMPLETE, 0 NOT RUN of 1 cells\n"), "{narrow_text}");
    assert!(!narrow_text.contains("CELL stock") && !narrow_text.contains("\n  stock "), "{narrow_text}");
    assert!(fs::read_to_string(&part.summary).unwrap().contains("**Result:** 1 of 1 cells MATCH the ticket's expectations.\n"));
    assert_eq!(fs::read_to_string(&written.text).unwrap(), text);
    assert_eq!(report::files(&c.t, "a tag/of its own__all", &c.rig).0, home.join("report-a-tag-of-its-own__all.txt"));

    // A matrix with nothing run is no match.
    let c = case("build-unrun", TICKET);
    let written = report::build(&c.t, "", "", &c.rig, &me, &envelope, &unread).expect("the report is written");
    assert!(!written.all_match() && written.overview.contains("result: 0 MATCH, 0 MISMATCH, 0 INCOMPLETE, 4 NOT RUN of 4 cells\n"), "{}", written.overview);
    let summary = fs::read_to_string(&written.summary).unwrap();
    assert!(summary.contains("**Result:** 0 of 4 cells MATCH the ticket's expectations; 4 NOT RUN.\n") && !summary.contains("Failing programs"), "{summary}");
    let runs = c.rig.cache.join("tickets/sched-ext-scx-3966/runs");
    let unrun = format!("CELL bpf-next x baseline\n  verdict: NOT RUN\n  no run recorded under {}\n  expected: veristat failure, fail_progs pandemonium_select_cpu, pandemonium_enqueue, error {WANT}, attach fail\n", runs.display());
    let text = fs::read_to_string(&written.text).unwrap();
    assert!(text.contains(&unrun), "{text}");
}

/// A recording among the files `run` sent: The folder it lies in.
fn recording(run: &Path) -> PathBuf {
    let files = run.join("files");
    fs::create_dir_all(&files).unwrap();
    put(&files, "montauk_2026-12-22_02.prom", "# montauk_run 20261222-020000-1\n");
    files
}

/// The stock kernel under its own scheduler over one load phase, which
/// ended as `strand` says.
fn own(c: &Case, name: &str, strand: &str) -> PathBuf {
    let run = folder(c, "stock", "eevdf", name);
    put(&run, "results.bin", stream(&[("uname.release", "7.3.9-arch1-1"), ("phase.attach.result", "skip"), ("phase.strand.result", strand)], &[], true));
    put(&run, "ticket.toml", kept(&["attach", "strand"]));
    put(&run, "cell.json", cell(&image_kernel(), &no_scheduler(), 0, "clean-exit", 30.0).to_string());
    run
}

fn pair(series: &str, a: &str, b: &str) -> [String; 7] {
    [series, "baseline vs eevdf", a, b, "-1.00", "large", "0.0286"].map(String::from)
}

#[test]
fn a_kernels_schedulers_that_left_recordings_are_compared_in_the_report() {
    let c = case("across", TICKET);
    refused(&c, "20261222-010000Z-rep0", 0);
    let first = loaded(&c, "20261222-020000Z-rep0", 0, "ok", false);
    let second = loaded(&c, "20261222-020300Z-rep1", 1, "fail", false);
    let alone = own(&c, "20261222-030000Z-rep0", "skip");
    let recorded = || report::recorded(&report::judged(&c.t, &c.rig, &envelope));
    // No run sent a recording, and then one scheduler's alone did: There is
    // nothing to compare it with.
    assert_eq!(recorded(), []);
    let (first, second) = (recording(&first), recording(&second));
    assert_eq!(recorded(), []);
    // A recording of a run none of whose load phases held is none of load.
    let sent = recording(&alone);
    assert_eq!(recorded(), []);
    // Two schedulers' on one kernel are compared: A scheduler's runs are its
    // batch's, the oldest first, one whose first load phase failed among
    // them since the rest of it held. The kernel nothing recorded on is left
    // out.
    own(&c, "20261222-030000Z-rep0", "ok");
    let stock = Recorded { kernel: "stock".into(), schedulers: vec![("baseline".into(), vec![first, second]), ("eevdf".into(), vec![sent])] };
    assert_eq!(recorded(), std::slice::from_ref(&stock));

    // The report is built over what the comparison read of each, and says
    // it between the schedulers and the cells.
    let home = c.rig.cache.join("tickets/sched-ext-scx-3966");
    let whole = report::compared_file(&c.t, "", "stock", &c.rig);
    assert_eq!(whole, home.join("compare-stock.json"));
    assert_eq!(report::compared_file(&c.t, "stock__all", "a kernel/of its own", &c.rig), home.join("compare-a-kernel-of-its-own-stock__all.json"));
    let read = Across {
        kernel: "stock".into(),
        schedulers: vec![("baseline".into(), 2), ("eevdf".into(), 1)],
        metrics: 3,
        series: 40,
        compared: 12,
        left_out: 28,
        pairs: 12,
        under: vec![pair("montauk_ctx_switches_total", "101.5", "201.5"), pair("montauk_cpu_busy_ratio{core=1}", "0.25", "0.75")],
        said: vec!["group value(s) one run backs: eevdf".into()],
        whole: Some(whole.clone()),
        error: String::new(),
    };
    let me = User::invoking().expect("the invoking user");
    let compare = |r: &Recorded| {
        assert_eq!(*r, stock);
        read.clone()
    };
    let written = report::build(&c.t, "", "", &c.rig, &me, &envelope, &compare).expect("the report is written");
    let text = fs::read_to_string(&written.text).unwrap();
    let section = format!(
        "\n  eevdf: provenance=none: the kernel's own scheduler source=none\n\
         \n\
         SCHEDULERS COMPARED\n\
         \x20 prism compare by group of each kernel's cells whose load phases ran, over the recording\n\
         \x20 each guest's montauk kept, a group a scheduler and a run a rep; pairs at perm p < 0.05\n\
         \x20 a series a pid or a tid keys is left out, a boot's pids naming other processes in the next\n\
         \x20 stock: baseline (2 runs), eevdf (1 run); 12 of 40 series across 3 metrics compared, 2 of 12 pairs under p 0.05 (about 0.6 expected by chance alone)\n\
         \x20   left out: 28 series a pid or a tid keys\n\
         \x20   compare: group value(s) one run backs: eevdf\n\
         \x20   whole: {}\n\
         \x20   metric                          pair               mean a  mean b  cliff  magnitude  perm p\n\
         \x20   montauk_ctx_switches_total      baseline vs eevdf  101.5   201.5   -1.00  large      0.0286\n\
         \x20   montauk_cpu_busy_ratio{{core=1}}  baseline vs eevdf  0.25    0.75    -1.00  large      0.0286\n\
         \n\
         CELL bpf-next x baseline\n",
        whole.display()
    );
    assert!(text.contains(&section), "{text}");
    assert!(!written.overview.contains("SCHEDULERS COMPARED"), "the terminal is shown the header and the matrix alone: {}", written.overview);
    let summary = fs::read_to_string(&written.summary).unwrap();
    let tail = "\n\n#### Schedulers compared\n\
                \n\
                **stock** (baseline 2 runs, eevdf 1 run): 2 of 12 pairs under permutation p 0.05, about 0.6 expected by chance alone. Left out: 28 series a pid or a tid keys.\n\
                \n\
                | metric | pair | mean a | mean b | cliff | magnitude | perm p |\n\
                |---|---|---|---|---|---|---|\n\
                | montauk_ctx_switches_total | baseline vs eevdf | 101.5 | 201.5 | -1.00 | large | 0.0286 |\n\
                | montauk_cpu_busy_ratio{core=1} | baseline vs eevdf | 0.25 | 0.75 | -1.00 | large | 0.0286 |\n";
    assert!(summary.ends_with(tail), "{summary}");

    // With no pair under the p there is no table, with no series left out
    // no line of them, and the summary lists the first twelve pairs of more.
    let cells = report::judged(&c.t, &c.rig, &envelope);
    let none = Across { under: Vec::new(), said: Vec::new(), whole: None, left_out: 0, ..read.clone() };
    let text = report::ticket_text(&c.t, &cells, std::slice::from_ref(&none), "", "2026-12-22 03:04:05", &c.rig);
    assert!(text.contains("compared, 0 of 12 pairs under p 0.05 (about 0.6 expected by chance alone)\n\nCELL bpf-next x baseline\n"), "{text}");
    let summary = report::markdown(&c.t, &cells, std::slice::from_ref(&none), "");
    assert!(summary.ends_with("**stock** (baseline 2 runs, eevdf 1 run): 0 of 12 pairs under permutation p 0.05, about 0.6 expected by chance alone.\n"), "{summary}");
    let many = Across { under: (0..13).map(|n| pair(&format!("series_{n}"), "1", "2")).collect(), pairs: 300, ..read.clone() };
    let text = report::ticket_text(&c.t, &cells, std::slice::from_ref(&many), "", "2026-12-22 03:04:05", &c.rig);
    assert!(text.contains("13 of 300 pairs under p 0.05 (about 15.0 expected by chance alone)\n") && text.contains("\n    series_12  "), "{text}");
    let summary = report::markdown(&c.t, &cells, std::slice::from_ref(&many), "");
    assert!(summary.ends_with("| series_11 | baseline vs eevdf | 1 | 2 | -1.00 | large | 0.0286 |\n") && !summary.contains("series_12"), "{summary}");

    // A comparison that could not be read says why in the kernel's line,
    // and the next kernel's follows it.
    let failed = Across { kernel: "bpf-next".into(), error: "montauk is not on PATH: The comparison reads its rows".into(), ..read.clone() };
    let both = [failed, none];
    let text = report::ticket_text(&c.t, &cells, &both, "", "2026-12-22 03:04:05", &c.rig);
    assert!(text.contains("\n  bpf-next: baseline (2 runs), eevdf (1 run); not compared: montauk is not on PATH: The comparison reads its rows\n  stock: baseline (2 runs), eevdf (1 run); 12 of 40 series"), "{text}");
    let summary = report::markdown(&c.t, &cells, &both, "");
    let tail = "\n\n#### Schedulers compared\n\n**bpf-next** (baseline 2 runs, eevdf 1 run): not compared: montauk is not on PATH: The comparison reads its rows.\n\n**stock** (baseline 2 runs, eevdf 1 run): 0 of 12 pairs";
    assert!(summary.contains(tail), "{summary}");
}
