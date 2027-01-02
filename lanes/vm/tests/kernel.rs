//! A kernel's boot with stand-ins for what it starts: QEMU, qemu-img and
//! mkfs.ext4 are small programs written into the test's own directory,
//! ahead of the real ones on PATH. The stand-in QEMU speaks its monitor's
//! protocol on the descriptor it is handed, has a thread for each vCPU and
//! plays the end its kernel's words name, so every boot here is PRISM's own
//! code against a machine that says what QEMU says. Each case runs this
//! test binary again as a helper, which is the process that boots.

mod common;

use std::fs;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use common::{MKFS, QEMU, QEMU_IMG, as_helper, fixture, gone, kept, places, printed, qemu_pid, role, runs, said, signal, stand_in};
use prism_core::user::User;
use prism_core::{SIGKILL, SIGTERM, affinity, guard, journal};
use prism_vm::boot::Fault;
use prism_vm::{guest, kernel};

/// Three disks: One with a file system and a throttle, one bare and one
/// with the other file system.
const DISKS: &str = "[[disk]]\nname = \"scratch\"\nsize = \"64M\"\nfresh = true\nfs = \"ext4\"\niops = 50\n[[disk]]\nname = \"bare\"\nsize = \"32M\"\nfresh = true\n[[disk]]\nname = \"other\"\nsize = \"32M\"\nfresh = true\nfs = \"xfs\"";

/// A guest on the stand-in's kernel, which plays `plays`: `machine` goes on
/// in its [machine], and `rest` is its further tables.
fn guest_file(name: &str, plays: &str, machine: &str, rest: &str) -> String {
    format!("name = \"{name}\"\n[kernel]\nimage = \"bzImage\"\nappend = \"plays={plays} loglevel=6\"\n[machine]\nmemory = \"1G\"\ncpus = 2\n{machine}\n{rest}\n")
}

/// A directory for one case: The stand-ins, the files they keep, the kernel
/// and the guest's file.
fn staged(name: &str, guest: &str) -> PathBuf {
    let dir = fixture(&format!("vm-kernel-{name}"));
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("qemu-img", QEMU_IMG), ("mkfs.ext4", MKFS), ("mkfs.xfs", MKFS)] {
        stand_in(&dir, tool, body);
    }
    fs::write(dir.join("bzImage"), "the stand-in's kernel\n").unwrap();
    fs::write(dir.join("guest.toml"), guest).unwrap();
    dir
}

/// How a run's boot was reaped, as the helper printed it: The word, the
/// seconds and whether it held.
fn reaped(out: &str) -> (&str, f64, bool) {
    let fields: Vec<&str> = said(out, "REAPED ").split(' ').collect();
    let seconds = fields[1].strip_prefix("seconds=").and_then(|s| s.parse().ok()).unwrap_or_else(|| panic!("no seconds in:\n{out}"));
    (fields[0], seconds, fields[2] == "held=true")
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let me = User::invoking().expect("the invoking user");
    let places = places(&dir);
    let mut g = guest::guest_at(&dir.join("guest.toml"), &me.home).expect("the guest's file holds");
    // A stream is no key of a guest's file: A case that boots with one
    // leaves the file it is written to.
    let stream = dir.join("state/streamed.bin");
    if stream.exists() {
        g.machine.streams.push(("heavy".into(), stream));
    }
    match role.as_str() {
        "lacks" => {
            for lack in kernel::lacks(&g, &places, &me) {
                println!("LACK {lack}");
            }
        }
        "run" => match kernel::run(&g, &places, &me, Some(&dir.join("out"))) {
            Ok(reaped) => println!("REAPED {} seconds={:.1} held={} folder={}", reaped.reason, reaped.seconds, reaped.held(), reaped.folder.display()),
            Err(Fault::Setup(why)) => println!("SETUP {}", why.replace('\n', " | ")),
            Err(Fault::Failed(why)) => println!("FAILED {}", why.replace('\n', " | ")),
        },
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_guest_that_powers_itself_off_is_a_clean_exit_with_what_it_said_in_the_runs_folder() {
    let dir = staged("poweroff", &guest_file("poweroff", "poweroff", "ports = [\"results.bin\"]\nchannels = [\"vmm.results\"]", ""));
    let out = printed(as_helper("run", &dir));
    let folder = dir.join("out");
    let (word, seconds, held) = reaped(&out);
    assert_eq!((word, held), ("clean-exit", true), "{out}");
    assert!(said(&out, "REAPED ").ends_with(&format!(" folder={}", folder.display())), "{out}");

    // The word is beside what the guest said, with the seconds from QEMU's
    // launch.
    assert_eq!(fs::read_to_string(folder.join(guest::REAP)).unwrap(), format!("clean-exit {seconds:.1}\n"));
    assert_eq!(fs::read_to_string(folder.join(guest::CONSOLE)).unwrap(), "the stand-in's kernel boots\n");
    assert_eq!(fs::read_to_string(folder.join("results.bin")).unwrap(), "said on results.bin\n");
    assert_eq!(fs::read_to_string(folder.join("vmm.results")).unwrap(), "said on vmm.results\n");
    assert!(folder.join(guest::QEMU_LOG).is_file(), "QEMU's own output has its file");

    // QEMU was started stopped, on the kernel the file names with PRISM's
    // word ahead of the file's, and with no vCPU to hold its monitor was
    // asked for its start alone.
    let argv = kept(&dir, "qemu.argv");
    assert_eq!(argv.len(), 1, "one boot: {argv:#?}");
    let words: Vec<&str> = argv[0].split('\x1f').collect();
    assert_eq!(words[..14], ["-machine", "q35", "-enable-kvm", "-cpu", "host", "-m", "1G", "-smp", "2", "-nodefaults", "-display", "none", "-no-reboot", "-S"]);
    assert!(words[15].starts_with("socket,id=monitor,fd=") && words[16..18] == ["-qmp", "chardev:monitor"], "{words:#?}");
    let image = dir.join("bzImage");
    assert_eq!(words[words.len() - 4..], ["-kernel", image.to_str().unwrap(), "-append", "console=ttyS0 plays=poweroff loglevel=6"]);
    assert_eq!(kept(&dir, "qmp.log"), ["qmp_capabilities", "cont"]);
    assert!(kept(&dir, "qemu.stopped").is_empty(), "it ended on its own");
    assert!(!dir.join("cache").exists(), "with no disk, nothing is made under the cache");
}

#[test]
fn a_reset_a_bare_exit_a_failing_qemu_and_a_killed_one_are_each_named_and_none_holds() {
    // QEMU exits 0 for the first two as it does for a power-off: What its
    // monitor said tells them apart.
    for (plays, want) in [("reset", "guest-reset"), ("bare", "qemu-rc0"), ("exit3", "qemu-rc3"), ("killed", "qemu-rc-9")] {
        let dir = staged(plays, &guest_file(plays, plays, "", ""));
        let out = printed(as_helper("run", &dir));
        let (word, seconds, held) = reaped(&out);
        assert_eq!((word, held), (want, false), "{plays}: {out}");
        assert_eq!(fs::read_to_string(dir.join("out").join(guest::REAP)).unwrap(), format!("{want} {seconds:.1}\n"), "{plays}");
    }
}

#[test]
fn a_guest_whose_ports_go_quiet_is_stopped_as_frozen_once_its_console_has_started() {
    let quiet = "[run]\nbound = 30\nstall = 1";
    let dir = staged("freezes", &guest_file("freezes", "freezes", "ports = [\"results.bin\"]", quiet));
    let out = printed(as_helper("run", &dir));
    let (word, seconds, held) = reaped(&out);
    assert_eq!((word, held), ("stall", false), "{out}");
    assert!((1.0..15.0).contains(&seconds), "a second after its last word, and far from its bound: {seconds}");
    assert_eq!(kept(&dir, "qemu.stopped"), ["freezes"], "PRISM stopped it");
    assert!(gone(qemu_pid(&dir)));

    // A port that goes on being written to holds the clock off, the console
    // having said its one line.
    let dir = staged("busy", &guest_file("busy", "busy", "ports = [\"results.bin\"]", quiet));
    let out = printed(as_helper("run", &dir));
    let (word, seconds, held) = reaped(&out);
    assert_eq!((word, held), ("clean-exit", true), "{out}");
    assert!(seconds >= 2.0, "it ran its 2.4 s out, twice the second a quiet guest gets: {seconds}");
    assert_eq!(fs::read_to_string(dir.join("out/results.bin")).unwrap().lines().count(), 8);

    // A stream that goes on being written to holds the clock off as a port
    // does, though no watch stands on its file, and the guest is frozen a
    // second after the stream's last write.
    let dir = staged("streams", &guest_file("streams", "streams", "", quiet));
    fs::write(dir.join("state/streamed.bin"), "").unwrap();
    let out = printed(as_helper("run", &dir));
    let (word, seconds, held) = reaped(&out);
    assert_eq!((word, held), ("stall", false), "{out}");
    assert!((3.0..15.0).contains(&seconds), "a second after the 2.4 s its stream was written for: {seconds}");
    assert_eq!(fs::read_to_string(dir.join("state/streamed.bin")).unwrap().lines().count(), 8);
    assert_eq!(kept(&dir, "qemu.stopped"), ["streams"], "PRISM stopped it");

    // And a guest whose console never started is not frozen, whatever its
    // ports say: Its bound is what ends it.
    let dir = staged("wordless", &guest_file("wordless", "wordless", "ports = [\"results.bin\"]", "[run]\nbound = 2\nstall = 1"));
    let out = printed(as_helper("run", &dir));
    let (word, seconds, held) = reaped(&out);
    assert_eq!((word, held), ("timeout", false), "{out}");
    assert!((2.0..15.0).contains(&seconds), "its bound, not the second before it: {seconds}");
    assert_eq!(fs::read_to_string(dir.join("out").join(guest::REAP)).unwrap(), format!("timeout {seconds:.1}\n"));
    assert_eq!(kept(&dir, "qemu.stopped"), ["wordless"], "PRISM stopped it");
    assert!(gone(qemu_pid(&dir)));
}

#[test]
fn each_vcpu_is_held_on_a_host_cpu_of_its_own_before_the_guest_is_set_running() {
    let own = affinity::own_cpus().unwrap();
    // Not the box's first CPUs where it has the room: The order is that of
    // the CPUs PRISM may run on.
    let allowed: Vec<u32> = if own.len() >= 4 { vec![own[1], own[3]] } else { own.iter().copied().take(2).collect() };
    let text = guest_file("pin", "poweroff", "pin = true", "").replace("cpus = 2", &format!("cpus = {}", allowed.len()));
    let dir = staged("pin", &text);
    let out = {
        let _pinned = affinity::Pinned::to(&allowed).unwrap();
        printed(as_helper("run", &dir))
    };
    assert_eq!(reaped(&out).0, "clean-exit", "{out}");
    assert_eq!(kept(&dir, "qmp.log"), ["qmp_capabilities", "query-cpus-fast", "cont"]);
    let each: Vec<String> = allowed.iter().map(u32::to_string).collect();
    assert_eq!(kept(&dir, "vcpus"), [each.join(" ")], "each on its own as the guest is set running");

    // A guest with more CPUs than PRISM may run on is refused before
    // anything is started.
    let dir = staged("pin-short", &guest_file("pin-short", "poweroff", "pin = true", ""));
    let out = {
        let _pinned = affinity::Pinned::to(&own[..1]).unwrap();
        printed(as_helper("run", &dir))
    };
    let refused = said(&out, "SETUP ");
    assert!(refused.starts_with("this box cannot boot pin-short: | "), "{out}");
    assert!(
        refused.contains("[machine] pin holds each of the guest's 2 CPUs on a host CPU of its own, and PRISM may run on 1: Give the guest that many or fewer"),
        "{out}"
    );
    assert!(kept(&dir, "qemu.argv").is_empty(), "nothing was started");
}

#[test]
fn a_disk_is_made_for_the_run_with_the_file_system_its_file_names_and_removed_with_it() {
    let dir = staged("disks", &guest_file("disks", "poweroff", "", DISKS));
    let out = printed(as_helper("run", &dir));
    assert_eq!(reaped(&out).0, "clean-exit", "{out}");
    let home = dir.join("cache/guests/disks");
    let (scratch, bare, other) = (home.join("scratch.raw"), home.join("bare.raw"), home.join("other.raw"));
    assert_eq!(
        kept(&dir, "qemu-img.log"),
        [
            format!("create -q -f raw -o preallocation=falloc {} 64M", scratch.display()),
            format!("create -q -f raw -o preallocation=falloc {} 32M", bare.display()),
            format!("create -q -f raw -o preallocation=falloc {} 32M", other.display()),
        ]
    );
    assert_eq!(
        kept(&dir, "mkfs.log"),
        [format!("mkfs.ext4 -F -q {}", scratch.display()), format!("mkfs.xfs -f -q {}", other.display())],
        "each that names a file system, by the tool that makes it"
    );
    let argv = kept(&dir, "qemu.argv");
    let words: Vec<&str> = argv[0].split('\x1f').collect();
    let throttled = format!("id=disk0,file={},format=raw,if=none,cache=none,aio=native,throttling.iops-total=50", scratch.display());
    let free = format!("id=disk1,file={},format=raw,if=none,cache=none,aio=native", bare.display());
    assert!(words.contains(&throttled.as_str()) && words.contains(&free.as_str()), "{words:#?}");
    assert!(words.contains(&"virtio-blk-pci,drive=disk0,iothread=io0,num-queues=2"), "a queue a vCPU: {words:#?}");
    assert_eq!(kept(&dir, "disks.seen"), ["True True True"], "each was there as QEMU started");
    assert!(!scratch.exists() && !bare.exists() && !other.exists(), "and each is removed with the run");

    // A disk that cannot be made ends the run before QEMU starts, and
    // leaves nothing of it.
    let dir = staged("disks-unmade", &guest_file("disks-unmade", "poweroff", "", DISKS));
    fs::write(dir.join("state/mkfs-fails"), "").unwrap();
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "SETUP "), "mkfs.ext4 exited 1", "{out}");
    assert!(kept(&dir, "qemu.argv").is_empty(), "nothing was booted");
    assert!(!dir.join("cache/guests/disks-unmade/scratch.raw").exists(), "the disk it had made is removed");
}

#[test]
fn a_qemu_that_ends_before_its_guest_runs_fails_the_boot_with_its_last_line() {
    let dir = staged("dies", &guest_file("dies", "dies", "", DISKS));
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "FAILED "), "QEMU exited 1 before the guest ran: qemu-system-x86_64: the stand-in cannot open its kernel");
    assert!(!dir.join("cache/guests/dies/scratch.raw").exists(), "the run's disks are removed");
    assert!(!dir.join("out").join(guest::REAP).exists(), "a guest that never ran has no word");

    // A QEMU whose monitor closes a moment before its exit ended by itself
    // too, and no stop of PRISM's is told as its end.
    let dir = staged("lingers", &guest_file("lingers", "lingers", "", ""));
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "FAILED "), "QEMU exited 1 before the guest ran: qemu-system-x86_64: the stand-in refuses an option");

    // A monitor that refuses what PRISM asks leaves no QEMU behind.
    let dir = staged("refuses", &guest_file("refuses", "refuses", "", ""));
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "FAILED "), "QEMU's monitor refused qmp_capabilities: The command qmp_capabilities has not been found");
    assert_eq!(kept(&dir, "qemu.stopped"), ["refuses"], "PRISM stopped it");
    assert!(gone(qemu_pid(&dir)));
}

/// A run of the guest `name` stopped while it runs: The helper, the stand-in
/// QEMU's pid and the run's disk, once the guest's console has started.
fn running(dir: &Path, name: &str) -> (std::process::Child, u32, PathBuf) {
    let mut helper = as_helper("run", dir);
    helper.stdout(Stdio::piped());
    let helper = helper.spawn().unwrap();
    let qemu = qemu_pid(dir);
    let console = dir.join("out").join(guest::CONSOLE);
    let spoke = common::wait_for(Duration::from_secs(20), Duration::from_millis(20), || fs::metadata(&console).is_ok_and(|meta| meta.len() > 0));
    let disk = dir.join("cache/guests").join(name).join("bare.raw");
    assert!(spoke && runs(qemu) && disk.is_file(), "the guest runs");
    (helper, qemu, disk)
}

/// A guest that runs until it is stopped, with a disk made for its run.
fn held_up(name: &str) -> String {
    guest_file(name, "freezes", "", "[[disk]]\nname = \"bare\"\nsize = \"32M\"\nfresh = true")
}

#[test]
fn a_prism_stopped_mid_run_leaves_no_qemu_no_disk_and_no_word() {
    let dir = staged("stopped", &held_up("stopped"));
    let (mut helper, qemu, disk) = running(&dir, "stopped");
    signal(helper.id(), "TERM");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGTERM), "it dies by the signal, its cleanup run");
    assert!(gone(qemu), "QEMU is ended");
    assert!(!disk.exists(), "the run's disk is removed");
    assert!(!dir.join("out").join(guest::REAP).exists(), "a run PRISM did not see the end of has no word");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).map(Iterator::count).unwrap_or(0), 0, "the journal is closed");
}

#[test]
fn a_prism_killed_mid_run_is_cleaned_up_after_by_its_watcher() {
    let dir = staged("unwatched", &held_up("unwatched"));
    let (mut helper, qemu, disk) = running(&dir, "unwatched");
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    // The watcher holds the helper's stdout until it has cleaned up.
    let mut rest = String::new();
    helper.stdout.take().unwrap().read_to_string(&mut rest).unwrap();
    assert!(rest.contains(&format!("PRISM {} ended without its cleanup: Cleaning up after it", helper.id())), "{rest}");
    assert!(rest.contains("qemu-system-x86_64 was left running: Ending "), "{rest}");
    assert!(rest.contains(&format!("the run's disks: rm -f {}", disk.display())), "{rest}");
    assert!(gone(qemu), "QEMU is ended");
    assert!(!disk.exists(), "the run's disk is removed");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
}

#[test]
fn a_box_without_what_a_kernels_boot_takes_names_each_lack() {
    let text = guest_file("lacks", "poweroff", "", DISKS).replace("image = \"bzImage\"", "image = \"absent/bzImage\"\ninitramfs = \"bin\"");
    let dir = staged("lacks", &text);
    let mut helper = as_helper("lacks", &dir);
    helper.env("PATH", dir.join("nowhere"));
    let out = printed(helper);
    let lacks: Vec<&str> = out.lines().filter_map(|line| line.strip_prefix("LACK ")).collect();
    for want in [
        "qemu-system-x86_64 is not on PATH: Install it, Arch's package being qemu-system-x86".to_string(),
        "qemu-img is not on PATH: Install it, Arch's package being qemu-img".to_string(),
        "mkfs.ext4 is not on PATH: Install it, Arch's package being e2fsprogs".to_string(),
        "mkfs.xfs is not on PATH: Install it, Arch's package being xfsprogs".to_string(),
        format!("the kernel {} cannot be read: No such file or directory", dir.join("absent/bzImage").display()),
        format!("the initramfs {} is no file", dir.join("bin").display()),
    ] {
        assert!(lacks.contains(&want.as_str()), "{want:?} is not among {lacks:#?}");
    }

    // A guest with no disk asks for neither of the tools that make one.
    let dir = staged("lacks-least", &guest_file("lacks-least", "poweroff", "", ""));
    let mut helper = as_helper("lacks", &dir);
    helper.env("PATH", dir.join("nowhere"));
    let out = printed(helper);
    let lacks: Vec<&str> = out.lines().filter_map(|line| line.strip_prefix("LACK ")).collect();
    assert!(lacks.iter().any(|lack| lack.starts_with("qemu-system-x86_64 is not on PATH")), "{lacks:#?}");
    assert!(!lacks.iter().any(|lack| lack.starts_with("qemu-img ") || lack.starts_with("mkfs.") || lack.starts_with("the ")), "{lacks:#?}");
}
