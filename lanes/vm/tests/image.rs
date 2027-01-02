//! The guest's image, built for real where the box builds it: gcc, ldd,
//! strip and the unpackers are the box's own. What a build would fetch or
//! take from the box is stood in for: git and make are small programs in
//! the test's own directory, ahead of the real ones on PATH, and so is
//! montauk, a small program each case compiles. Each case runs this test
//! binary again as a helper, which is the process that builds.

mod common;

use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use common::{Entry, MONTAUK_CONF, all_said, archive, as_helper, compile, fixture, image_needs, kept, load_ticket, printed, rig, role, said};
use prism_core::user::User;
use prism_core::{guard, journal, sha256};
use prism_vm::boot::Fault;
use prism_vm::image::{self, GUEST_WORKLOADS, INIT, VERISTAT_COMMIT, module_plan};
use prism_vm::rig::{digest, read_json};
use prism_vm::{BENCH_PHASE, ENDING_PHASES, HOTPLUG_PHASES, PHASES, cells, kernels, records, schedulers};
use serde_json::{Value, json};

/// A directory for one case: What a guest's image is built from.
fn staged(name: &str) -> PathBuf {
    let dir = fixture(&format!("vm-image-{name}"));
    image_needs(&dir);
    dir
}

/// A BPF object's bytes: An ELF head whose machine is BPF, then `fill`.
fn bpf(fill: u8, len: usize) -> Vec<u8> {
    let mut bytes = b"\x7fELF\x02\x01\x01".to_vec();
    bytes.resize(18, 0);
    bytes.extend([247, 0]);
    bytes.resize(len, fill);
    bytes
}

/// The case's ticket, each kernel and scheduler the lines of its table.
fn ticket(dir: &Path, kernels: &[String], schedulers: &[String]) {
    let mut text = String::from("[ticket]\nid = \"t\"\n");
    for (table, lines) in kernels.iter().map(|k| ("kernel", k)).chain(schedulers.iter().map(|s| ("scheduler", s))) {
        text.push_str(&format!("[[{table}]]\n{lines}\n"));
    }
    fs::write(dir.join("ticket.toml"), text).unwrap();
}

/// A kernel a ticket takes as an image, with the modules directory `modules`
/// where there is one.
fn image_kernel(dir: &Path, label: &str, modules: Option<&Path>) -> String {
    fs::create_dir_all(dir.join("boot")).unwrap();
    fs::write(dir.join("boot/vmlinuz"), "an image the case never boots\n").unwrap();
    let modules = modules.map(|m| format!("\nmodules = \"{}\"", m.display())).unwrap_or_default();
    format!("label = \"{label}\"\nkind = \"image\"\nimage = \"{}\"{modules}", dir.join("boot/vmlinuz").display())
}

const STOCK: &str = "label = \"stock\"\nkind = \"none\"";

/// A module's bytes as the kernel loads them.
fn module(name: &str) -> Vec<u8> {
    format!("\x7fELF the module {name}").into_bytes()
}

/// A modules directory whose scratch-disk drivers are each packed another
/// way: virtio_pci built in, virtio_blk over virtio and ext4 over jbd2.
fn modules_dir(dir: &Path) -> PathBuf {
    let moddir = dir.join("modules/7.3.8-test");
    let packed = [("kernel/drivers/block/virtio_blk.ko", "zstd"), ("kernel/drivers/virtio/virtio.ko", "xz"), ("kernel/fs/ext4/ext4.ko", "gzip"), ("kernel/fs/jbd2/jbd2.ko", "")];
    for (rel, packer) in packed {
        let at = moddir.join(rel);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, module(at.file_stem().unwrap().to_str().unwrap())).unwrap();
        if !packer.is_empty() {
            let ran = Command::new(packer).arg("-q").arg(&at).status().expect("the packer runs");
            assert!(ran.success(), "{packer} {}", at.display());
            let _ = fs::remove_file(&at);
        }
    }
    fs::write(moddir.join("modules.builtin"), "kernel/drivers/virtio/virtio_pci.ko\n").unwrap();
    fs::write(
        moddir.join("modules.dep"),
        "kernel/drivers/block/virtio_blk.ko.zst: kernel/drivers/virtio/virtio.ko.xz\nkernel/drivers/virtio/virtio.ko.xz:\nkernel/fs/ext4/ext4.ko.gz: kernel/fs/jbd2/jbd2.ko\nkernel/fs/jbd2/jbd2.ko:\n",
    )
    .unwrap();
    moddir
}

fn entry<'a>(entries: &'a [Entry], name: &str) -> &'a Entry {
    entries.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("no {name} among {:?}", entries.iter().map(|e| &e.name).collect::<Vec<_>>()))
}

fn names(entries: &[Entry]) -> Vec<&str> {
    entries.iter().map(|e| e.name.as_str()).collect()
}

/// The entries of the one archive the file at `path` is.
fn unpacked(path: &Path) -> Vec<Entry> {
    let data = fs::read(path).unwrap();
    let (entries, taken) = archive(&data);
    assert_eq!(taken, data.len(), "one archive, whole");
    entries
}

fn cc() -> String {
    let out = Command::new("gcc").arg("--version").output().expect("gcc runs");
    String::from_utf8_lossy(&out.stdout).lines().next().unwrap().to_string()
}

fn modified(path: &Path) -> std::time::SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let me = User::invoking().expect("the invoking user");
    let mut rig = rig(&dir);
    // A case's programs are the files of its programs folder.
    if let Ok(found) = fs::read_dir(dir.join("programs")) {
        rig.programs = found.map(|entry| entry.expect("a program").path()).collect();
        rig.programs.sort();
    }
    let shown = |what: &str, made: Result<String, Fault>| match made {
        Ok(text) => println!("{what} {text}"),
        Err(Fault::Setup(why)) => println!("SETUP {}", why.replace('\n', " | ")),
        Err(Fault::Failed(why)) => println!("FAILED {}", why.replace('\n', " | ")),
    };
    let at = |path: PathBuf| path.display().to_string();
    if role == "veristat" {
        return shown("VERISTAT", image::ensure_veristat(&rig, &me).map(at));
    }
    if role == "base" {
        return shown("BASE", image::base_image(&rig, &me).map(at));
    }
    let t = load_ticket(&dir.join("ticket.toml"), &me.home).expect("the ticket holds");
    match role.as_str() {
        "sched" => {
            for s in &t.schedulers {
                shown("SCHED", schedulers::ensure(s, &rig, &me, false).and_then(|built| image::scheduler_image(&built, &rig, &me)).map(at));
            }
        }
        "kmod" => {
            for k in &t.kernels {
                shown("KMOD", kernels::ensure(k, &rig, &me, false).and_then(|built| image::kernel_image(&built, &t.run.scratch_fs, &rig, &me)).map(|part| part.map_or("-".to_string(), at)));
            }
        }
        "cell" => {
            let made = (|| {
                let (k, s) = (kernels::ensure(&t.kernels[0], &rig, &me, false)?, schedulers::ensure(&t.schedulers[0], &rig, &me, false)?);
                image::initramfs(&image::base_image(&rig, &me)?, &k, &s, &t.run.scratch_fs, &rig, &me)
            })();
            shown("IMAGE", made.map(|(path, identity)| format!("{}\nIDENTITY {}", path.display(), Value::Object(identity))));
        }
        other => panic!("unknown role {other}"),
    }
}

/// The guest's first process knows each phase a ticket may name and no
/// other, runs them in one order whatever order a ticket lists them in, and
/// runs a hotplug phase, one that ends the scheduler and a ticket's bench
/// only where each is named.
#[test]
fn the_guests_first_process_knows_each_phase_a_ticket_may_name() {
    let table = INIT.split_once("static const char *const PHASE[P_COUNT] = {").and_then(|(_, rest)| rest.split_once("};")).expect("the first process's table of phases").0;
    let runs: Vec<&str> = table.split(',').map(|name| name.trim().trim_matches('"')).collect();
    assert_eq!(runs, ["veristat", "narrow", "attach", "bench", "strand", "ioflood", "idleping", "lockblock", "affinity", "mixed", "offline", "stall", "sysrq", "flap", "detach", "widen"]);
    let order = INIT.split_once("enum { P_").and_then(|(_, rest)| rest.split_once(", P_COUNT };")).expect("the phases' order").0;
    let ordered: Vec<String> = order.split(',').map(|name| name.trim().trim_start_matches("P_").to_lowercase()).collect();
    assert_eq!(ordered, runs, "a phase's name stands where its number does");
    let mut taken: Vec<&str> = PHASES.iter().chain(&HOTPLUG_PHASES).chain(&ENDING_PHASES).copied().chain([BENCH_PHASE]).collect();
    let mut known = runs.clone();
    taken.sort_unstable();
    known.sort_unstable();
    assert_eq!(taken, known);
    let named_only = INIT.split_once("static int named_only(int p) {").and_then(|(_, rest)| rest.split_once('}')).expect("which phases run only where named").0;
    for phase in runs {
        assert_eq!(named_only.contains(&format!("P_{}", phase.to_uppercase())), !PHASES.contains(&phase), "{phase}");
    }
}

/// bench starts PRISM's own binary, as the image holds it, on the bench the
/// image carries, and sends what that kept by the name the box lays a pass
/// by: After the attach and ahead of any load, under a scheduler that
/// attached or the kernel's own.
#[test]
fn bench_runs_prisms_own_binary_on_the_images_bench_and_sends_the_pass_it_kept() {
    for (name, value) in [("PRISM", "/bin/prism".to_string()), ("BENCH_FILE", format!("/{}", cells::BENCH_FILE)), ("BENCH_WORDS", format!("/{}", cells::BENCH_WORDS)), ("BENCH_TREE", records::TREE.trim_end_matches('/').to_string()), ("DRAW_PORT", cells::DRAW.to_string())] {
        let defined = INIT.lines().find(|line| line.starts_with(&format!("#define {name} "))).unwrap_or_else(|| panic!("{name} is defined"));
        assert_eq!(defined.split_whitespace().nth(2), Some(format!("\"{value}\"").as_str()), "{defined}");
    }
    let phase = INIT.split_once("static void phase_bench(void) {").and_then(|(_, rest)| rest.split_once("\n}\n")).expect("the first process's bench phase").0;
    let at = |what: &str| phase.find(what).unwrap_or_else(|| panic!("{what} in the phase"));
    // PRISM's own word to itself, the bench's file and the folder its pass
    // is kept in, then the words the host wrote.
    let started = ["argv[n++] = PRISM;", "argv[n++] = \"vm\";", "argv[n++] = \"inside\";", "argv[n++] = BENCH_FILE;", "argv[n++] = \"--into\";", "argv[n++] = BENCH_DIR;", "strtok_r(words, \"\\n\", &save)"];
    assert!(started.windows(2).all(|pair| at(pair[0]) < at(pair[1])), "{phase}");
    // The scheduler's process and each draw's port, as the guest finds them.
    assert!(at("argv[n++] = \"--scheduler-pid\";") < at("argv[n++] = \"--draw-port\";") && at("argv[n++] = \"--label\";") < at("spawn(argv, lfd, lfd, &e)"));
    assert!(phase.contains("if (!is_none() && !g_attached) {\n        phase_end(P_BENCH, \"skip\", t0, \"scheduler not attached\");"), "a scheduler that did not attach is timed as nothing: {phase}");
    // What it kept leaves once it has ended, and the phase holds where it
    // exited 0 under a scheduler still healthy.
    assert!(at("wait_child_said(c, BENCH_MS, \"bench\")") < at("send_tree(BENCH_DIR, BENCH_TREE, CAP_BENCH)"));
    assert!(phase.contains("phase_end(P_BENCH, ended && exited_ok(c) && healthy ? \"ok\" : \"fail\", t0, \"%s\", detail);"), "{phase}");
    let main = INIT.split_once("int main(void) {").map(|(_, rest)| rest).expect("the first process's main");
    let (attach, bench, loads) = (main.find("phase_attach();").unwrap(), main.find("phase_bench();").unwrap(), main.find("for (int p = P_STRAND; p <= P_MIXED; p++)").unwrap());
    assert!(attach < bench && bench < loads, "after the attach, in the loads' place");
}

/// detach holds a scheduler to being enabled as it begins: One the kernel
/// threw out while its process ran on would pass on its exit and the state
/// after alone.
#[test]
fn detach_fails_a_scheduler_the_kernel_had_thrown_out_before_it_began() {
    let detach = INIT.split_once("static void phase_detach(void) {").and_then(|(_, rest)| rest.split_once("\n}\n")).expect("the first process's detach").0;
    let read = detach.find("sched_state(before, sizeof(before));").expect("detach reads the state it starts from");
    let stopped = detach.find("kill(g_schedc->pid, SIGINT);").expect("detach tells the scheduler to stop");
    assert!(read < stopped, "the state is read before the scheduler is told to stop");
    assert!(detach.contains("int was_enabled = !strcmp(before, \"enabled\");"), "{detach}");
    assert!(detach.contains("int ok = was_enabled && !killed && exited_ok(g_schedc) && !strcmp(st, \"disabled\");"), "{detach}");
}

/// stall and sysrq have the kernel end the scheduler, and hold only where it
/// says that was why and the program then left with nothing telling it to:
/// Ahead of the detach they stand for, with montauk's recording ended.
#[test]
fn a_phase_that_ends_the_scheduler_holds_by_the_kernels_reason_and_the_programs_own_leaving() {
    let body = |name: &str| INIT.split_once(&format!("static void {name}(")).and_then(|(_, rest)| rest.split_once("\n}\n")).unwrap_or_else(|| panic!("the first process's {name}")).0;
    let in_turn = |text: &str, steps: &[&str]| {
        let at: Vec<usize> = steps.iter().map(|step| text.find(step).unwrap_or_else(|| panic!("{step} in {text}"))).collect();
        assert!(at.is_sorted(), "{steps:?} in turn in {text}");
    };
    let end = body("put_out");
    in_turn(end, &["int left = wait_child(g_schedc, DETACH_EXIT_MS);", "last_reason(", "int ok = left && !strcmp(st, \"disabled\") && !strcmp(why, want);", "sched_finish();"]);
    assert!(!end.contains("kill(") && !end.contains("stop_child("), "nothing tells the program to stop: {end}");

    // What would run the task under the real-time thread is off, and the
    // first process is off the CPU, before either is there. The CPU is let
    // go before the kernel's reason is waited for.
    in_turn(
        body("phase_stall"),
        &["write_str(RT_RUNTIME, \"-1\");", "write_str(server, \"0\");", "stay_off(cpu);", "spin_on(cpu, i)", "sched_state(st, sizeof(st));", "kill_group(spin[i]);", "stay_off(-1);", "put_out(P_STALL, t0, \"runnable task stall\", did);"],
    );
    // sysrq counts from the attach, which the loop that waits for it sees
    // within a ms where the phase is to run.
    in_turn(body("phase_sysrq"), &["long ms = wait_since_attach(g_sysrq_after_ms);", "write(fd, \"S\", 1)", "put_out(P_SYSRQ, t0, \"disabled by sysrq-S\", did);"]);
    in_turn(body("phase_attach"), &["g_attached = 1;", "g_attached_at = now_ms();", "sleep_ms(g_want[P_SYSRQ] ? 1 : POLL_MS);"]);
    let main = INIT.split_once("int main(void) {").expect("the first process's main").1;
    in_turn(main, &["phase_attach();", "montauk_stop();", "phase_stall();", "phase_sysrq();", "phase_flap();", "phase_detach();"]);
}

#[test]
fn veristat_is_cloned_at_its_pinned_commit_built_here_and_kept_with_its_record() {
    let dir = staged("veristat");
    let rig = rig(&dir);
    let (out, side, src) = (rig.tools().join("veristat"), rig.tools().join("veristat.json"), rig.build.join("veristat-v0.5.1"));
    let log = rig.logs.join("veristat-v0.5.1.log");
    assert_eq!(said(&printed(as_helper("veristat", &dir)), "VERISTAT "), out.to_str().unwrap());

    // Cloned at its tag with the libbpf it pins, asking no one for a word,
    // and built with the one flag a newer C library asks for.
    let build = rig.build.to_str().unwrap();
    let cloned = [
        format!("-C {build} clone -q --depth 1 --branch v0.5.1 --recurse-submodules --shallow-submodules https://github.com/libbpf/veristat {build}/.veristat-v0.5.1.clone"),
        format!("-C {build}/.veristat-v0.5.1.clone rev-parse HEAD"),
        format!("-C {build}/veristat-v0.5.1/libbpf rev-parse HEAD"),
    ];
    assert_eq!(kept(&dir, "git.log"), cloned);
    let jobs = std::thread::available_parallelism().unwrap().get();
    let made = format!("-C {build}/veristat-v0.5.1/src -j{jobs} EXTRA_CFLAGS=-Wno-error=discarded-qualifiers");
    assert_eq!(kept(&dir, "make.log"), [made.as_str()]);

    // Kept as the build left it, with what it was made from.
    let binary = fs::read(&out).unwrap();
    assert_eq!(binary, fs::read(src.join("src/veristat")).unwrap());
    assert_eq!(fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o755);
    let record = Value::Object(read_json(&side));
    let key = digest(&[("url", "https://github.com/libbpf/veristat"), ("tag", "v0.5.1"), ("commit", VERISTAT_COMMIT), ("extra_cflags", "-Wno-error=discarded-qualifiers"), ("recipe", "host-1"), ("cc", &cc())]);
    let built = record["built"].as_str().unwrap().to_string();
    assert_eq!(
        record,
        json!({
            "url": "https://github.com/libbpf/veristat", "tag": "v0.5.1", "commit": VERISTAT_COMMIT, "extra_cflags": "-Wno-error=discarded-qualifiers",
            "recipe": "host-1", "cc": cc(), "key": key, "libbpf": "f".repeat(40), "sha256": sha256::hex(&binary), "built": built,
        })
    );

    // Kept, it is built by nothing. A binary that no longer holds its
    // record is built again, from the source already there.
    printed(as_helper("veristat", &dir));
    assert_eq!((kept(&dir, "git.log").len(), kept(&dir, "make.log").len()), (3, 1));
    fs::write(&out, "not what was kept").unwrap();
    printed(as_helper("veristat", &dir));
    let source_held = [format!("-C {build}/veristat-v0.5.1 rev-parse HEAD"), cloned[2].clone()];
    assert_eq!(kept(&dir, "git.log")[3..], source_held, "no second clone");
    assert_eq!((kept(&dir, "make.log"), fs::read(&out).unwrap()), (vec![made.clone(), made.clone()], binary));

    // A tag that has moved is refused and nothing of it is left.
    let (_, _, _) = (fs::remove_dir_all(&src), fs::remove_file(&out), fs::remove_file(&side));
    let moved = "1234567890123456789012345678901234567890";
    fs::write(dir.join("state/veristat-head"), moved).unwrap();
    assert_eq!(said(&printed(as_helper("veristat", &dir)), "FAILED "), format!("veristat v0.5.1 now resolves to {moved}, pinned {VERISTAT_COMMIT}"));
    assert!(!src.exists() && !rig.build.join(".veristat-v0.5.1.clone").exists() && !out.exists());
    fs::remove_file(dir.join("state/veristat-head")).unwrap();

    // A build that fails, or leaves no binary, keeps nothing.
    for (switch, why) in [("make-fails", format!("veristat's make exited 2, see {}", log.display())), ("make-leaves-nothing", format!("veristat's make left no binary, see {}", log.display()))] {
        fs::write(dir.join("state").join(switch), "").unwrap();
        assert_eq!(said(&printed(as_helper("veristat", &dir)), "FAILED "), why);
        fs::remove_file(dir.join("state").join(switch)).unwrap();
        assert!(!out.exists() && !side.exists());
    }
    assert!(fs::read_to_string(&log).unwrap().contains("make: *** [Makefile:1: veristat] Error 1"), "the build's own words are in its log");
}

#[test]
fn the_base_part_holds_what_every_cell_boots_all_of_it_built_here() {
    let dir = staged("base");
    let rig = rig(&dir);
    let out = printed(as_helper("base", &dir));
    let base = PathBuf::from(said(&out, "BASE "));
    let record = Value::Object(read_json(&base.with_extension("json")));
    let key = record["digest"].as_str().unwrap();
    assert_eq!(base, rig.images().join(format!("base-{key}.cpio")), "{out}");
    let entries = unpacked(&base);

    // The tree: The folders the first process mounts over, itself, the
    // workloads, montauk and veristat, montauk's command line as the first
    // process starts it, a console, and the libraries the box's own loader
    // resolves, montauk's libbpf among them.
    let (libs, rest): (Vec<&Entry>, Vec<&Entry>) = entries.iter().partition(|e| e.name.starts_with("usr/lib/") || e.name.starts_with("lib64/"));
    assert_eq!(
        rest.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(),
        [
            "bin", "bin/montauk", "bin/pand-affinity-churn", "bin/pand-idle-ping", "bin/pand-io-flood", "bin/pand-lock-block", "bin/pand-strand-load", "bin/veristat",
            "dev", "dev/console", "etc", "etc/vmm", "etc/vmm/montauk.conf", "init", "lib64", "proc", "scratch", "sys", "sys/fs", "sys/fs/bpf", "tmp", "usr", "usr/lib",
        ]
    );
    for e in &rest {
        match e.name.as_str() {
            "dev/console" => assert_eq!((e.mode, e.rdev, e.body.len()), (0o020600, (5, 1), 0)),
            "etc/vmm/montauk.conf" => assert_eq!((e.mode, String::from_utf8_lossy(&e.body).as_ref()), (0o100644, MONTAUK_CONF)),
            name if name == "init" || name.starts_with("bin/") => assert!(e.mode == 0o100755 && e.body.starts_with(b"\x7fELF"), "{name}"),
            name => assert_eq!((e.mode, e.nlink), (0o040755, 2), "{name}"),
        }
    }
    let lib_names: Vec<&str> = libs.iter().map(|e| e.name.as_str()).collect();
    for needed in ["lib64/ld-linux-x86-64.so.2", "usr/lib/libc.so.6", "usr/lib/libbpf.so.1", "usr/lib/libelf.so.1"] {
        assert!(lib_names.contains(&needed), "{needed} among {lib_names:?}");
    }
    assert_eq!(lib_names.contains(&"usr/lib/liburing.so.2"), Path::new("/usr/lib/liburing.so.2").is_file(), "io_uring where the box has it");
    for lib in &libs {
        assert_eq!((lib.mode, &lib.body), (0o100755, &fs::read(Path::new("/").join(&lib.name)).unwrap()), "{}: the box's own", lib.name);
    }

    // The first process is PRISM's own source, and each workload a whole
    // program that asks the guest for no library and says its own usage.
    assert!(entry(&entries, "init").body.windows(11).any(|w| w == b"vmm.results"));
    for (source, _) in GUEST_WORKLOADS {
        let name = source.trim_end_matches(".c");
        let program = dir.join(name);
        fs::write(&program, &entry(&entries, &format!("bin/{name}")).body).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        // A sibling test's fork holds the program open to write until its
        // child execs, and a file open so does not start.
        let mut ran = Command::new(&program).output();
        let start = Instant::now();
        while ran.as_ref().is_err_and(|e| e.kind() == io::ErrorKind::ExecutableFileBusy) && start.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(10));
            ran = Command::new(&program).output();
        }
        let bare = ran.unwrap();
        assert!(bare.status.code().is_some_and(|code| code != 0) && String::from_utf8_lossy(&bare.stderr).starts_with("usage: "), "{name}: {bare:?}");
        let ldd = Command::new("ldd").arg(&program).output().unwrap();
        assert!(format!("{}{}", String::from_utf8_lossy(&ldd.stdout), String::from_utf8_lossy(&ldd.stderr)).contains("not a dynamic executable"), "{name}");
    }
    // montauk and veristat go in stripped.
    let (montauk, veristat) = (fs::read(dir.join("bin/montauk")).unwrap(), fs::read(rig.tools().join("veristat")).unwrap());
    assert!(entry(&entries, "bin/montauk").body.len() < montauk.len() && entry(&entries, "bin/veristat").body.len() < veristat.len());

    // A reader that is not PRISM's lists the same tree.
    let listed = Command::new("bsdtar").arg("-tf").arg(&base).output().expect("bsdtar runs");
    assert!(listed.status.success(), "{}", String::from_utf8_lossy(&listed.stderr));
    assert_eq!(String::from_utf8_lossy(&listed.stdout).lines().map(|line| line.trim_end_matches('/')).collect::<Vec<_>>(), names(&entries));

    // Its record: Every input by its hash, the libraries among them, and
    // the key is those inputs' own.
    let inputs = record["inputs"].as_object().unwrap();
    let pairs: Vec<(&str, &str)> = inputs.iter().map(|(name, hash)| (name.as_str(), hash.as_str().unwrap())).collect();
    assert_eq!(digest(&pairs), key);
    for (name, want) in [
        ("vmm-init.c", sha256::hex(INIT.as_bytes())),
        ("montauk.conf", sha256::hex(MONTAUK_CONF.as_bytes())),
        ("workloads/pand-affinity-churn.c", sha256::hex(GUEST_WORKLOADS[0].1.as_bytes())),
        ("workloads/pand-strand-load.c", sha256::hex(GUEST_WORKLOADS[4].1.as_bytes())),
        ("montauk", sha256::hex(&montauk)),
        ("veristat", sha256::hex(&veristat)),
        ("usr/lib/libc.so.6", sha256::hex(&fs::read("/usr/lib/libc.so.6").unwrap())),
        ("part", "base".to_string()),
        ("recipe", "host-1".to_string()),
        ("cc", cc()),
    ] {
        assert_eq!(inputs[name], want, "{name}");
    }
    assert_eq!(inputs["libc.a"].as_str().unwrap().len(), 64);
    assert_eq!(inputs.len(), 4 + 6 + 1 + 2 + libs.len(), "the facts, the six sources, montauk's command line, the two binaries and each library");
    let data = fs::read(&base).unwrap();
    assert_eq!((&record["part"], &record["sha256"], &record["bytes"]), (&json!("base"), &json!(sha256::hex(&data)), &json!(data.len())));
    assert_eq!(record["provenance"], json!({"montauk": dir.join("bin/montauk"), "veristat": rig.tools().join("veristat"), "veristat_commit": VERISTAT_COMMIT}));
    assert!(!rig.build.join("guest").join(format!("base-{key}")).exists(), "its stage is gone");

    // Kept, it is built by nothing. Another montauk is another part beside
    // it, and veristat is not built for it again.
    let then = modified(&base);
    assert_eq!(said(&printed(as_helper("base", &dir)), "BASE "), base.to_str().unwrap());
    assert_eq!(modified(&base), then);
    compile(&dir.join("bin/montauk"), "int main(void) { return 9; }\n");
    let other = PathBuf::from(said(&printed(as_helper("base", &dir)), "BASE "));
    assert!(other != base && other.is_file() && base.is_file());
    assert_ne!(entry(&unpacked(&other), "bin/montauk").body, entry(&entries, "bin/montauk").body);
    assert_eq!(kept(&dir, "make.log").len(), 1);

    // What it cannot be built without is said ahead of any build.
    fs::remove_file(dir.join("bin/montauk")).unwrap();
    let mut helper = as_helper("base", &dir);
    helper.env("PATH", format!("{}:/usr/bin", dir.join("bin").display()));
    assert_eq!(said(&printed(helper), "SETUP "), "montauk is not on PATH: The guest records with the box's own");
}

/// A program of the box's own compiler at `to`, linked as `flags` say.
fn linked(to: &Path, source: &str, flags: &[&str]) {
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let src = to.with_extension("c");
    fs::write(&src, source).unwrap();
    let built = Command::new("gcc").arg("-g").arg("-o").arg(to).arg(&src).args(flags).status().expect("gcc runs");
    assert!(built.success(), "gcc {}", src.display());
    fs::remove_file(src).unwrap();
}

/// What the rig names goes into every cell's image as the box has it: The
/// file's own bytes under its own name, on PATH, with each library it
/// loads.
#[test]
fn the_base_part_carries_each_program_its_rig_names_as_the_box_has_it() {
    let dir = staged("programs");
    let bare = PathBuf::from(said(&printed(as_helper("base", &dir)), "BASE "));
    assert!(!names(&unpacked(&bare)).contains(&"usr/lib/libm.so.6"), "no part of the bare image loads libm");
    // One loads a library nothing else in the part does, and one is
    // linked whole.
    let (loads, whole) = (dir.join("programs/prism-loads"), dir.join("programs/prism-whole"));
    linked(&loads, "#include <math.h>\nint main(int argc, char **argv) { return (int)pow(argc, 2.5) + !argv; }\n", &["-lm"]);
    linked(&whole, "int main(void) { return 3; }\n", &["-static"]);
    let out = printed(as_helper("base", &dir));
    let base = PathBuf::from(said(&out, "BASE "));
    assert!(base != bare && bare.is_file(), "another part, beside the bare one: {out}");
    let entries = unpacked(&base);
    let in_bin: Vec<&str> = names(&entries).into_iter().filter(|name| name.starts_with("bin/")).collect();
    assert_eq!(
        in_bin,
        ["bin/montauk", "bin/pand-affinity-churn", "bin/pand-idle-ping", "bin/pand-io-flood", "bin/pand-lock-block", "bin/pand-strand-load", "bin/prism-loads", "bin/prism-whole", "bin/veristat"]
    );
    let record = Value::Object(read_json(&base.with_extension("json")));
    let inputs = record["inputs"].as_object().unwrap();
    for program in [&loads, &whole] {
        let name = program.file_name().unwrap().to_str().unwrap();
        let (e, bytes) = (entry(&entries, &format!("bin/{name}")), fs::read(program).unwrap());
        assert_eq!((e.mode, &e.body), (0o100755, &bytes), "{name}: the box's own bytes, not stripped");
        assert_eq!(inputs[&format!("programs/{name}")], sha256::hex(&bytes), "{name}");
    }
    let libm = entry(&entries, "usr/lib/libm.so.6");
    assert_eq!((libm.mode, &libm.body), (0o100755, &fs::read("/usr/lib/libm.so.6").unwrap()));
    assert_eq!(inputs["usr/lib/libm.so.6"], sha256::hex(&libm.body));
    let pairs: Vec<(&str, &str)> = inputs.iter().map(|(name, hash)| (name.as_str(), hash.as_str().unwrap())).collect();
    assert_eq!(digest(&pairs), record["digest"].as_str().unwrap());

    // A program that changes is another part, and a name the part holds
    // already is refused ahead of any build.
    linked(&whole, "int main(void) { return 4; }\n", &["-static"]);
    let other = PathBuf::from(said(&printed(as_helper("base", &dir)), "BASE "));
    assert!(other != base && base.is_file());
    assert_eq!(entry(&unpacked(&other), "bin/prism-whole").body, fs::read(&whole).unwrap());
    fs::copy(&whole, dir.join("programs/montauk")).unwrap();
    let kept_before = fs::read_dir(rig(&dir).images()).unwrap().count();
    assert_eq!(said(&printed(as_helper("base", &dir)), "SETUP "), format!("{}: every cell's image holds a program of that name already", dir.join("programs/montauk").display()));
    assert_eq!(fs::read_dir(rig(&dir).images()).unwrap().count(), kept_before);
}

#[test]
fn a_schedulers_part_holds_its_binary_as_built_its_objects_and_what_the_first_process_reads() {
    let dir = staged("sched");
    let have = dir.join("have");
    compile(&have.join("my sched"), "int main(void) { return 3; }\n");
    let (first, second) = (bpf(1, 40), bpf(2, 40));
    for (folder, bytes) in [("a", &first), ("b", &second)] {
        fs::create_dir_all(have.join(folder)).unwrap();
        fs::write(have.join(folder).join("main.bpf.o"), bytes).unwrap();
    }
    fs::create_dir_all(have.join("veristat")).unwrap();
    fs::write(have.join("veristat/steam deck.json"), "[{\"value\": {\".rodata\": [{\"nr_cpu_ids\": 8}, {\"slice_ns\": 20000000}]}}]").unwrap();
    let theirs = |args: &str| {
        format!(
            "label = \"theirs\"\nkind = \"binary\"\nbinary = \"{0}/my sched\"\nobjects = [\"{0}/a/main.bpf.o\", \"{0}/b/main.bpf.o\"]\npresets = [\"{0}/veristat\"]\nargs = [{args}]\nops = \"sched\"",
            have.display()
        )
    };
    let kernel = image_kernel(&dir, "k", None);
    ticket(&dir, std::slice::from_ref(&kernel), &[theirs("\"--verbose\", \"two words\""), STOCK.to_string()]);
    let out = printed(as_helper("sched", &dir));
    let rig = rig(&dir);
    let parts: Vec<PathBuf> = all_said(&out, "SCHED ").into_iter().map(PathBuf::from).collect();
    assert_eq!(parts.len(), 2, "{out}");

    // One built elsewhere: Its binary under a name a path holds, byte for
    // byte as it was built, each object under a name of its own, and the
    // libraries the binary loads.
    let record = Value::Object(read_json(&parts[0].with_extension("json")));
    assert_eq!(parts[0], rig.images().join(format!("sched-theirs-{}.cpio", record["digest"].as_str().unwrap())));
    let entries = unpacked(&parts[0]);
    assert_eq!(
        names(&entries),
        [
            "bin", "bin/my-sched", "etc", "etc/vmm", "etc/vmm/presets", "etc/vmm/presets/steam-deck", "etc/vmm/sched.conf", "lib64", "lib64/ld-linux-x86-64.so.2", "obj",
            "obj/1-main.bpf.o", "obj/main.bpf.o", "usr", "usr/lib", "usr/lib/libc.so.6",
        ]
    );
    let conf = "kind=binary\nlabel=theirs\nbinary=/bin/my-sched\narg=--verbose\narg=two words\nops=sched\nobject=/obj/main.bpf.o\nobject=/obj/1-main.bpf.o\npreset=steam-deck\n";
    assert_eq!(entry(&entries, "etc/vmm/presets/steam-deck").body, b"nr_cpu_ids = 8\nslice_ns = 20000000\n", "as veristat's -G reads a file");
    let binary = fs::read(have.join("my sched")).unwrap();
    for (name, mode, body) in [("bin/my-sched", 0o100755, &binary[..]), ("etc/vmm/sched.conf", 0o100644, conf.as_bytes()), ("obj/main.bpf.o", 0o100644, &first[..]), ("obj/1-main.bpf.o", 0o100644, &second[..])] {
        let e = entry(&entries, name);
        assert!(e.mode == mode && e.body == body, "{name}");
    }
    assert_eq!((&record["part"], &record["label"], &record["sched.conf"]), (&json!("sched"), &json!("theirs"), &json!(conf)));
    let inputs = record["inputs"].as_object().unwrap();
    assert_eq!(inputs.keys().map(String::as_str).collect::<Vec<_>>(), ["bin/my-sched", "lib64/ld-linux-x86-64.so.2", "obj/1-main.bpf.o", "obj/main.bpf.o", "part", "presets/steam-deck", "recipe", "sched.conf", "usr/lib/libc.so.6"]);
    assert_eq!((&inputs["bin/my-sched"], &inputs["sched.conf"], &inputs["obj/1-main.bpf.o"]), (&json!(sha256::hex(&binary)), &json!(sha256::hex(conf.as_bytes())), &json!(sha256::hex(&second))));

    // The kernel's own: What the first process reads and nothing else.
    let stock = unpacked(&parts[1]);
    assert_eq!(names(&stock), ["etc", "etc/vmm", "etc/vmm/sched.conf"]);
    assert_eq!(entry(&stock, "etc/vmm/sched.conf").body, b"kind=none\nlabel=stock\nops=\n");
    assert!(parts[1].file_name().unwrap().to_str().unwrap().starts_with("sched-stock-"));

    // Kept, it is built by nothing, and another word to the scheduler is
    // another part.
    let then = modified(&parts[0]);
    assert_eq!(all_said(&printed(as_helper("sched", &dir)), "SCHED ")[0], parts[0].to_str().unwrap());
    assert_eq!(modified(&parts[0]), then);
    ticket(&dir, std::slice::from_ref(&kernel), &[theirs("\"--quiet\"")]);
    assert_ne!(said(&printed(as_helper("sched", &dir)), "SCHED "), parts[0].to_str().unwrap());

    // A value that would break the file's lines is refused.
    ticket(&dir, &[kernel], &[theirs("\"a\\nb\"")]);
    assert_eq!(said(&printed(as_helper("sched", &dir)), "SETUP "), "scheduler theirs: sched.conf value carries a newline: \"arg=a\\nb\"");
}

#[test]
fn the_scratch_disks_modules_are_laid_every_dependency_first() {
    let dir = fixture("vm-image-plan");
    let wrote = |name: &str, text: &str| fs::write(dir.join(name), text).unwrap();
    wrote("modules.builtin", "kernel/drivers/virtio/virtio_pci.ko\nkernel/lib/crc16.ko\n\n");
    wrote(
        "modules.dep",
        "kernel/drivers/block/virtio_blk.ko.zst: kernel/drivers/virtio/virtio_ring.ko.zst kernel/drivers/virtio/virtio.ko.zst\n\
         kernel/drivers/virtio/virtio.ko.zst:\n\
         kernel/drivers/virtio/virtio_ring.ko.zst: kernel/drivers/virtio/virtio.ko.zst\n\
         kernel/fs/ext4/ext4.ko.zst: kernel/fs/jbd2/jbd2.ko.zst kernel/fs/mbcache.ko.zst\n\
         kernel/fs/jbd2/jbd2.ko.zst:\n\
         kernel/fs/mbcache.ko.zst:\n\
         kernel/fs/xfs/xfs.ko.zst: kernel/lib/libcrc32c.ko.zst\n\
         kernel/arch/x86/crypto/crc32c-intel.ko.zst:\n\
         kernel/lib/libcrc32c.ko.zst:\n\
         a line with no module\n",
    );
    wrote(
        "modules.softdep",
        "# Soft dependencies extracted from modules themselves.\nsoftdep ext4 pre: crc32c\nsoftdep jbd2 pre: crc32c post: libcrc32c\nsoftdep mbcache pre: crc16 nowhere\nsoftdep unrelated pre: libcrc32c\n",
    );
    wrote("modules.alias", "alias crc32c crc32c_generic\nalias crc32c crc32c_intel\nalias crypto-crc32c libcrc32c\nalias too many words here\n");
    let (states, files) = module_plan(&dir, "ext4").unwrap();
    assert_eq!(states, [("virtio_pci", "builtin"), ("virtio_blk", "module"), ("ext4", "module")]);
    // virtio ahead of what needs it, whatever order depmod listed them in;
    // crc32c, which ext4 and jbd2 ask for softly, by the alias that is a
    // module here, once; what is built in or nowhere passed over.
    let order: Vec<String> = files.iter().map(|f| f.strip_prefix(&dir).unwrap().display().to_string()).collect();
    assert_eq!(
        order,
        [
            "kernel/drivers/virtio/virtio.ko.zst",
            "kernel/drivers/virtio/virtio_ring.ko.zst",
            "kernel/drivers/block/virtio_blk.ko.zst",
            "kernel/arch/x86/crypto/crc32c-intel.ko.zst",
            "kernel/fs/jbd2/jbd2.ko.zst",
            "kernel/fs/mbcache.ko.zst",
            "kernel/fs/ext4/ext4.ko.zst",
        ]
    );
    // The modules follow the scratch disk's file system: xfs and what it
    // needs in ext4's place, and nothing of ext4's.
    let (states, files) = module_plan(&dir, "xfs").unwrap();
    assert_eq!(states, [("virtio_pci", "builtin"), ("virtio_blk", "module"), ("xfs", "module")]);
    let order: Vec<String> = files.iter().map(|f| f.strip_prefix(&dir).unwrap().display().to_string()).collect();
    assert_eq!(
        order,
        ["kernel/drivers/virtio/virtio.ko.zst", "kernel/drivers/virtio/virtio_ring.ko.zst", "kernel/drivers/block/virtio_blk.ko.zst", "kernel/lib/libcrc32c.ko.zst", "kernel/fs/xfs/xfs.ko.zst"]
    );
    assert_eq!(image::scratch_modules("btrfs"), image::scratch_modules("ext4"), "a file system PRISM does not make is refused by the ticket, and read here as ext4");

    let failed = |dep: &str| {
        wrote("modules.dep", dep);
        match module_plan(&dir, "ext4") {
            Err(Fault::Failed(why)) => why,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(failed("fs/ext4.ko: fs/jbd2.ko\nfs/jbd2.ko: fs/mbcache.ko\nfs/mbcache.ko: fs/ext4.ko\n"), format!("{}: dependency cycle ext4 -> jbd2 -> mbcache -> ext4", dir.display()));
    assert_eq!(failed("fs/ext4.ko: fs/jbd2.ko\nfs/jbd2.ko: fs/gone.ko\n"), format!("{}: jbd2 needs gone, absent from modules.dep", dir.display()));

    // Built in or not there at all, nothing is to load.
    wrote("modules.dep", "");
    wrote("modules.builtin", "kernel/drivers/virtio/virtio_pci.ko\nkernel/fs/ext4/ext4.ko\n");
    assert_eq!(module_plan(&dir, "ext4").unwrap(), (vec![("virtio_pci", "builtin"), ("virtio_blk", "missing"), ("ext4", "builtin")], vec![]));
    assert_eq!(module_plan(&dir, "xfs").unwrap().0, [("virtio_pci", "builtin"), ("virtio_blk", "missing"), ("xfs", "missing")]);
    assert_eq!(module_plan(&dir.join("absent"), "ext4").unwrap().0, [("virtio_pci", "missing"), ("virtio_blk", "missing"), ("ext4", "missing")]);
}

#[test]
fn an_image_kernels_modules_go_in_unpacked_in_the_order_they_load() {
    let dir = staged("kmod");
    let moddir = modules_dir(&dir);
    let bare = dir.join("modules/builtin-all");
    fs::create_dir_all(&bare).unwrap();
    fs::write(bare.join("modules.builtin"), "kernel/drivers/virtio/virtio_pci.ko\nkernel/drivers/block/virtio_blk.ko\nkernel/fs/ext4/ext4.ko\n").unwrap();
    ticket(&dir, &[image_kernel(&dir, "host 7.3", Some(&moddir)), image_kernel(&dir, "all in", Some(&bare)), image_kernel(&dir, "no modules", None)], &[STOCK.to_string()]);
    let out = printed(as_helper("kmod", &dir));
    let rig = rig(&dir);
    let parts = all_said(&out, "KMOD ");
    assert_eq!(parts[1..], ["-", "-"], "a kernel with them built in, or with no modules directory, has no such part");
    let part = PathBuf::from(parts[0]);
    let record = Value::Object(read_json(&part.with_extension("json")));
    assert_eq!(part, rig.images().join(format!("kmod-host-7.3-{}.cpio", record["digest"].as_str().unwrap())));

    // Each module as the kernel loads it, out of whatever it was packed
    // in, and the order the first process loads them in.
    let entries = unpacked(&part);
    assert_eq!(
        names(&entries),
        ["etc", "etc/vmm", "etc/vmm/modules.order", "lib", "lib/modules", "lib/modules/vmm", "lib/modules/vmm/ext4.ko", "lib/modules/vmm/jbd2.ko", "lib/modules/vmm/virtio.ko", "lib/modules/vmm/virtio_blk.ko"]
    );
    assert_eq!(entry(&entries, "etc/vmm/modules.order").body, b"virtio.ko\nvirtio_blk.ko\njbd2.ko\next4.ko\n");
    for name in ["ext4", "jbd2", "virtio", "virtio_blk"] {
        let e = entry(&entries, &format!("lib/modules/vmm/{name}.ko"));
        assert_eq!((e.mode, &e.body), (0o100644, &module(name)), "{name}");
    }
    assert_eq!(record["plan"], json!({"virtio_pci": "builtin", "virtio_blk": "module", "ext4": "module"}));
    assert_eq!(record["order"], json!(["virtio.ko.xz", "virtio_blk.ko.zst", "jbd2.ko", "ext4.ko.gz"]));
    assert_eq!((&record["label"], &record["modules_dir"]), (&json!("host 7.3"), &json!(moddir)));
    assert_eq!(
        record["inputs"].as_object().unwrap().keys().map(String::as_str).collect::<Vec<_>>(),
        ["modules.order", "modules/ext4.ko.gz", "modules/jbd2.ko", "modules/virtio.ko.xz", "modules/virtio_blk.ko.zst", "part", "recipe"]
    );

    // What does not unpack to a module stops the part.
    fs::write(moddir.join("kernel/fs/jbd2/jbd2.ko"), "a text file under a module's name\n").unwrap();
    assert_eq!(all_said(&printed(as_helper("kmod", &dir)), "FAILED "), ["jbd2.ko: not an ELF module after decompression"]);
}

#[test]
fn a_cells_image_is_its_parts_end_to_end_with_a_record_of_each() {
    let dir = staged("cell");
    let moddir = modules_dir(&dir);
    let have = dir.join("have");
    compile(&have.join("sched"), "int main(void) { return 3; }\n");
    let theirs = format!("label = \"theirs\"\nkind = \"binary\"\nbinary = \"{}/sched\"\nops = \"sched\"", have.display());
    ticket(&dir, &[image_kernel(&dir, "host 7.3", Some(&moddir))], &[theirs]);
    let out = printed(as_helper("cell", &dir));
    let rig = rig(&dir);
    let image = PathBuf::from(said(&out, "IMAGE "));
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();

    // Three archives, one after another: The base, the scheduler, the
    // kernel's modules, each the kept part's own bytes.
    let data = fs::read(&image).unwrap();
    let mut whole = Vec::new();
    let mut digests = Vec::new();
    let mut at = 0;
    for (part, holds) in [("base", "init"), ("sched", "etc/vmm/sched.conf"), ("kmod", "etc/vmm/modules.order")] {
        let of = &identity["parts"][part];
        let file = rig.images().join(of["file"].as_str().unwrap());
        let bytes = fs::read(&file).unwrap();
        let record = Value::Object(read_json(&file.with_extension("json")));
        assert_eq!(of, &json!({"file": of["file"], "digest": record["digest"], "sha256": sha256::hex(&bytes), "inputs": record["inputs"]}), "{part}");
        let (entries, taken) = archive(&data[at..]);
        assert!(names(&entries).contains(&holds), "{part}");
        assert_eq!(taken, bytes.len(), "{part}");
        at += taken;
        whole.extend(bytes);
        digests.push((part, record["digest"].as_str().unwrap().to_string()));
    }
    assert!(data == whole && at == data.len());
    let key = digest(&digests.iter().map(|(part, digest)| (*part, digest.as_str())).collect::<Vec<_>>());
    assert_eq!(image, rig.images().join(format!("initrd-{key}.cpio")));
    assert_eq!(
        (&identity["digest"], &identity["file"], &identity["sha256"], &identity["bytes"]),
        (&json!(key), &json!(format!("initrd-{key}.cpio")), &json!(sha256::hex(&data)), &json!(data.len()))
    );
    let record = Value::Object(read_json(&image.with_extension("json")));
    let files: Vec<&Value> = ["base", "sched", "kmod"].iter().map(|part| &identity["parts"][part]["file"]).collect();
    assert_eq!(record, json!({"digest": key, "parts": files, "sha256": sha256::hex(&data), "built": record["built"]}));

    // Kept, it is made by nothing.
    let then = modified(&image);
    let again = printed(as_helper("cell", &dir));
    assert_eq!((said(&again, "IMAGE "), said(&again, "IDENTITY ")), (said(&out, "IMAGE "), said(&out, "IDENTITY ")));
    assert_eq!(modified(&image), then);

    // A kernel with nothing to load: Two parts, and its record says so.
    ticket(&dir, &[image_kernel(&dir, "no modules", None)], &[STOCK.to_string()]);
    let out = printed(as_helper("cell", &dir));
    let bare: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();
    assert_eq!(bare["parts"]["kmod"], Value::Null);
    assert_eq!(bare["parts"]["base"], identity["parts"]["base"], "the same base under every cell");
    let data = fs::read(said(&out, "IMAGE ")).unwrap();
    let (first, taken) = archive(&data);
    let (second, rest) = archive(&data[taken..]);
    assert!(names(&first).contains(&"init") && names(&second) == ["etc", "etc/vmm", "etc/vmm/sched.conf"] && taken + rest == data.len());
}
