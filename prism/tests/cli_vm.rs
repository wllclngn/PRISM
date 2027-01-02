//! prism vm as a user types it, where nothing boots: A ticket shown, a form
//! refused, a box checked, a run planned and a ticket's recorded runs
//! judged. Each case ends before a guest would start.

mod common;

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};

use common::{GUEST, PLANNED, compare_path, drop_log, guest_file, path_dir, prism, prism_on, prism_with, program, text, ticket_file};

#[test]
fn vm_show_prints_the_effective_ticket_alone_on_stdout() {
    let ticket = Path::new(env!("CARGO_MANIFEST_DIR")).join("../lanes/vm/tests/fixtures/ticket.toml");
    let out = prism(&["vm", "show", ticket.to_str().unwrap(), "--only-kernel", "bpf-next", "--reps=2", "--pin-vcpus"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    assert!(shown.starts_with("[ticket]\nid = \"example/sched#12\"\n"), "{shown}");
    assert!(shown.contains("\nreps = 2\n") && shown.contains("\npin_vcpus = true\n"), "{shown}");
    assert!(shown.contains("\n# cells: 3, each with its merged expectation\n"), "{shown}");
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    let out = prism(&["vm", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).starts_with("usage: prism vm FORM [OPTIONS] GUEST.toml [CMD...]\n       prism vm FORM TICKET [OPTIONS]\n"),
        "{}",
        text(&out.stdout)
    );
}

#[test]
fn vm_refuses_a_usage_error_with_its_own_usage_and_a_broken_ticket_on_stderr() {
    let cases: [(&[&str], &str); 11] = [
        (&["vm"], "no subcommand given"),
        (&["vm", "boot", "t.toml"], "unknown subcommand boot"),
        (&["vm", "show"], "show takes a TICKET: a ticket file, or - with --ticket-id"),
        (&["vm", "report"], "report takes a TICKET: a ticket file, or - with --ticket-id"),
        (&["vm", "show", "a", "b"], "unexpected argument b"),
        (&["vm", "show", "a", "--reps", "many"], "--reps many: a whole number"),
        (&["vm", "show", "a", "--kernel"], "--kernel takes a value"),
        (&["vm", "show", "a", "--json"], "--json goes with run and report, not show"),
        (&["vm", "show", "a", "--keep-build"], "--keep-build goes with build and run, not show"),
        (&["vm", "report", "a", "--keep-build"], "--keep-build goes with build and run, not report"),
        (&["vm", "show", "a", "--no-kvm"], "unknown option --no-kvm"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["-v", "vm", "show", "t.toml"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: vm comes first and its options after it, as in prism vm show TICKET -v"), "{}", text(&out.stderr));
    let out = prism(&["vm", "show", "-", "--scheduler", "s=none"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  TICKET - needs --ticket-id"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "the refusal leaves stdout to the ticket");
}

#[test]
fn vm_refuses_a_guest_forms_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 25] = [
        (&["vm", "run"], "run takes a guest file: prism vm run [OPTIONS] GUEST.toml CMD..."),
        (&["vm", "check"], "check takes a guest file: prism vm check [OPTIONS] GUEST.toml\n"),
        (&["vm", "run", "g.toml"], "run takes the command to run, after the guest file"),
        (&["vm", "drive", "--json", "g.toml"], "drive takes the command to run, after the guest file"),
        (&["vm", "build", "g.toml", "make"], "build takes no command: make is one"),
        (&["vm", "check", "--json", "g.toml"], "--json goes with run and drive, not check"),
        (&["vm", "check", "--push", "x", "g.toml"], "--push goes with run, drive and shell, not check"),
        (&["vm", "build", "--keep", "/x", "g.toml"], "--keep goes with run, drive and shell, not build"),
        (&["vm", "run", "--keep", "x", "g.toml", "true"], "--keep \"x\": A folder of the guest, by its path from the root"),
        (&["vm", "drive", "--reach", "8080", "g.toml", "true"], "--reach goes with run and shell, not drive"),
        (&["vm", "run", "--reach", "80", "g.toml", "true"], "--reach 80: a port from 1024 to 65535"),
        (&["vm", "shell", "--out", "x", "g.toml"], "--out goes with run and drive, not shell"),
        (&["vm", "build", "--out=x", "g.toml"], "--out goes with run and drive, not build"),
        (&["vm", "check", "--later", "g.toml"], "--later goes with build, run, drive and shell, not check"),
        (&["vm", "run", "--after"], "--after takes a value"),
        (&["vm", "run", "--push"], "--push takes a value"),
        (&["vm", "run", "--montauk"], "--montauk takes a value"),
        (&["vm", "check", "--montauk", "--trace make", "g.toml"], "--montauk goes with run and drive, not check"),
        (&["vm", "build", "--probes", "dsq", "g.toml"], "--probes goes with run and drive, not build"),
        (&["vm", "run", "--probes", "dsq,kicks", "g.toml", "true"], "--probes: no probe set kicks: storm, resched, dsq, placed"),
        (&["vm", "run", "--probes", "dsq", "g.toml", "true"], "--probes arms the recording --montauk makes, and this run names none"),
        (&["vm", "drive", "--montauk=--trace 'make", "g.toml", "true"], "--montauk: no closing quotation"),
        (&["vm", "run", "--montauk", "--sched-detail", "g.toml", "true"], "--montauk takes montauk's own words for a trace, --trace PATTERN among them"),
        (&["vm", "run", "--montauk", "--trace make --trace-out x", "g.toml", "true"], "--montauk takes no --trace-out: The capture comes back as events.bin in the run's folder"),
        (&["vm", "run", "--nope", "g.toml", "true"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}")) && err.contains("\n\nusage: prism vm FORM"), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    for form in ["check", "build", "run", "drive", "shell"] {
        let out = prism(&["vm", form, "--help"]);
        assert_eq!(out.status.code(), Some(0), "{form}");
        assert!(text(&out.stdout).starts_with("usage: prism vm FORM"), "{form}");
    }
}

#[test]
fn vm_refuses_a_guest_file_that_breaks_a_rule_with_nothing_written() {
    let file = guest_file("broken", &GUEST.replace("cpus = 1", "cpus = 0"));
    let said = format!("[ERROR]  guest {file}: [machine] cpus = 0: A guest has one CPU or more");
    let out = prism(&["vm", "check", &file]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains(&said), "{}", text(&out.stdout));
    assert!(!text(&out.stdout).contains("LOG: "), "no log is opened for it: {}", text(&out.stdout));
    // A word after the file is the command's own, PRISM's --json among them.
    let out = prism(&["vm", "run", &file, "--json"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains(&said) && out.stderr.is_empty(), "{}", text(&out.stderr));
    // Ahead of it, it is PRISM's, and stdout is left to the document.
    let out = prism(&["vm", "run", "--json", &file, "true"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&said) && out.stdout.is_empty(), "{}", text(&out.stdout));
    let out = prism(&["vm", "build", "/nonexistent/guest.toml"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("[ERROR]  guest /nonexistent/guest.toml: No such file or directory"), "{}", text(&out.stdout));
}

/// What `prism vm check` says a box lacks, where its PATH holds no tool.
fn tool_lacks() -> Vec<String> {
    [
        ("qemu-system-x86_64", "qemu-system-x86"),
        ("qemu-img", "qemu-img"),
        ("ssh", "openssh"),
        ("ssh-keygen", "openssh"),
        ("curl", "curl"),
        ("git", "git"),
        ("tar", "tar"),
    ]
    .iter()
    .map(|(tool, package)| format!("{tool} is not on PATH: Install it, Arch's package being {package}"))
    .collect()
}

#[test]
fn vm_check_names_each_lack_of_a_box_without_the_tools_and_exits_1() {
    let file = guest_file("check", GUEST);
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   GUEST: prism-cli-none, 1G and 1 CPU, its network closed in a run, CMD as arch\n"), "{said}");
    for lack in tool_lacks() {
        assert!(said.contains(&format!("[ERROR]  LACK: {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    // A provision to build is a lack as well, and the last: 0 from check is
    // a run that can go ahead.
    let unbuilt = format!("[ERROR]  LACK: prism-cli-none has no finished provision: prism vm build {file}\n");
    let after = said.split_once(&unbuilt).map(|(_, after)| after).unwrap_or_else(|| panic!("no provision's lack in:\n{said}"));
    assert!(!after.contains("LACK: ") && !said.contains("PROVISION: "), "{said}");
    assert!(!said.contains("can go ahead") && said.contains("[INFO]   LOG: "), "{said}");
}

#[test]
fn vm_run_on_a_box_that_cannot_boot_the_guest_is_a_setup_error_before_anything_boots() {
    let file = guest_file("unable", GUEST);
    for form in ["run", "drive"] {
        let out = prism(&["vm", form, "--json", &file, "true"]);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{said}");
        assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n"), "{said}");
        for lack in tool_lacks() {
            assert!(said.contains(&format!("[ERROR]  {lack}\n")), "{lack:?} is not in:\n{said}");
        }
        assert!(out.stdout.is_empty(), "no document for a run that never began: {}", text(&out.stdout));
    }
    let out = prism(&["vm", "build", &file]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[ERROR]  this box cannot boot prism-cli-none:\n"), "{}", text(&out.stdout));
    // A session takes trees as a run does, each held to being there.
    let out = prism(&["vm", "shell", "--push", "/nonexistent/tree", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  /nonexistent/tree is not there to push: "), "{said}");
}

#[test]
fn vm_check_names_what_a_run_lacks_to_give_its_guest_a_device_of_the_hosts_and_a_run_refuses_on_it() {
    let file = guest_file("given", &format!("{GUEST}[run]\nqemu = [\"-device\", \"vfio-pci,host=ffff:ff:1f.7\"]\n"));
    let lack = "the box has no PCI device ffff:ff:1f.7: Name it by its address as lspci -D prints it\n";
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: {lack}")), "{said}");
    // The provision to build stays the last lack.
    let unbuilt = format!("[ERROR]  LACK: prism-cli-none has no finished provision: prism vm build {file}\n");
    let after = said.split_once(&unbuilt).map(|(_, after)| after).unwrap_or_else(|| panic!("no provision's lack in:\n{said}"));
    assert!(!after.contains("LACK: "), "{said}");
    for form in ["run", "drive"] {
        let out = prism(&["vm", form, "--json", &file, "true"]);
        let said = text(&out.stderr);
        assert_eq!(out.status.code(), Some(2), "{said}");
        assert!(said.contains(&format!("[ERROR]  {lack}")) && out.stdout.is_empty(), "{said}");
    }
    // A build takes none of a run's options, and is held to none of them.
    let out = prism(&["vm", "build", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n") && !said.contains("ffff:ff:1f.7"), "{said}");
    // A device with no address is a broken rule of the file, and refused as one.
    let unnamed = guest_file("given-unnamed", &format!("{GUEST}[run]\nqemu = [\"-device\", \"vfio-pci\"]\n"));
    let out = prism(&["vm", "check", &unnamed]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[run] qemu holds vfio-pci: A device of the host's is named by host= and its PCI address"), "{}", text(&out.stdout));
}

/// A guest that boots a kernel no box holds.
const KERNEL_GUEST: &str = "name = \"prism-cli-kernel\"\n[kernel]\nimage = \"absent/bzImage\"\n[machine]\nmemory = \"1G\"\ncpus = 1\n";

#[test]
fn vm_boots_a_kernels_guest_with_no_command_and_reaches_into_it_with_nothing() {
    let file = guest_file("kernel", KERNEL_GUEST);
    let image = Path::new(&file).with_file_name("absent/bzImage");
    let no_qemu = "qemu-system-x86_64 is not on PATH: Install it, Arch's package being qemu-system-x86\n";

    // check names what the boot lacks, and nothing an image's boot takes.
    let out = prism(&["vm", "check", &file]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains(&format!("[INFO]   GUEST: prism-cli-kernel, 1G and 1 CPU, kernel {}\n", image.display())), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: {no_qemu}")), "{said}");
    assert!(said.contains(&format!("[ERROR]  LACK: the kernel {} cannot be read: No such file or directory\n", image.display())), "{said}");
    assert!(!said.contains("openssh") && !said.contains("qemu-img") && !said.contains("no finished provision"), "{said}");

    let out = prism(&["vm", "build", &file]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains("[INFO]   prism-cli-kernel boots a kernel as it is: There is nothing to provision\n"), "{}", text(&out.stdout));

    // Its run takes no command, and a box that cannot boot it starts nothing.
    let out = prism(&["vm", "run", "--json", &file]);
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-kernel:\n") && said.contains(&format!("[ERROR]  {no_qemu}")), "{said}");
    assert!(out.stdout.is_empty(), "no document for a run that never began: {}", text(&out.stdout));
    let out = prism(&["vm", "run", &file, "true"]);
    assert_eq!(out.status.code(), Some(2));
    let err = text(&out.stderr);
    assert!(err.starts_with("prism vm: run takes no command with a guest that boots a kernel: true is one\n\nusage: prism vm FORM"), "{err}");

    // The forms that reach into a guest refuse it, with a command or without.
    let cases: [(&[&str], &str); 7] = [
        (&["vm", "drive", &file, "true"], "drive goes with a guest that boots an image"),
        (&["vm", "drive", &file], "drive goes with a guest that boots an image"),
        (&["vm", "shell", &file], "shell goes with a guest that boots an image"),
        (&["vm", "run", "--push", "/tmp", &file], "--push goes with a guest that boots an image"),
        (&["vm", "run", "--keep", "/var/tmp/build", &file], "--keep goes with a guest that boots an image"),
        (&["vm", "run", "--reach", "8080", &file], "--reach goes with a guest that boots an image"),
        (&["vm", "run", "--montauk", "--trace make", &file], "--montauk goes with a guest that boots an image"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(&format!("[ERROR]  {says}: Nothing reaches into prism-cli-kernel, which boots a kernel\n")), "{args:?}: {said}");
    }
}

#[test]
fn vm_reads_check_build_and_run_as_a_tickets_where_their_file_is_one() {
    let ticket = ticket_file("forms");
    let guest = guest_file("forms", GUEST);
    // A ticket's usage error is told as a ticket's, wherever its file stands
    // among the words.
    let cases: [(&[&str], &str); 12] = [
        (&["vm", "check", &ticket, "--json"], "--json goes with run and report, not check"),
        (&["vm", "build", "--json", &ticket], "--json goes with run and report, not build"),
        (&["vm", "check", &ticket, "--job", "a"], "--job goes with build and run, not check"),
        (&["vm", "report", &ticket, "--after=a"], "--after goes with build and run, not report"),
        (&["vm", "check", &ticket, "--keep-build"], "--keep-build goes with build and run, not check"),
        (&["vm", "run", &ticket, "extra"], "unexpected argument extra"),
        (&["vm", "run", "--reps", "many", &ticket], "--reps many: a whole number"),
        (&["vm", "build", &ticket, "--nope"], "unknown option --nope"),
        (&["vm", "run", "--out", "x", &ticket], "--out goes with a guest file, not a ticket"),
        (&["vm", "run", &ticket, "--push=x"], "--push goes with a guest file, not a ticket"),
        (&["vm", "run", "--montauk", "--trace make", &ticket], "--montauk goes with a guest file, not a ticket"),
        (&["vm", "check", "-", "--bogus"], "unknown option --bogus"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    // A guest file's form is the first word, every word after the file
    // being its command's own.
    let cases: [(&[&str], &str); 3] = [
        (&["vm", "-q", "check", &guest], "check"),
        (&["vm", "--out", "x", "run", &guest, "true"], "run"),
        (&["vm", "-v", "drive", &guest, "true"], "drive"),
    ];
    for (args, form) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {form} comes first and its options after it, as in prism vm {form} [OPTIONS] GUEST.toml\n\nusage: prism vm FORM")), "{args:?}: {err}");
    }
    // A ticket's options stand where they like, its form among them. A quiet
    // run names no log for the case to remove, so this one writes a file of
    // the case's own, as a PRISM started by a PRISM writes its parent's.
    fs::write(path_dir("quiet").join("run.log"), "").expect("the case's own log");
    let out = prism_with(path_dir("empty")).args(["vm", "-q", "check", &ticket]).env("PRISM_LOG", path_dir("quiet").join("run.log")).output().expect("prism runs");
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[ERROR]  LACK: ") && !said.contains("[INFO]"), "{said}");
    // The forms that reach into a guest have no ticket to reach into, and a
    // word after a guest file is no ticket's, whatever it names.
    for args in [&["vm", "drive", &ticket, "true"][..], &["vm", "shell", &ticket]] {
        let out = prism(args);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {said}");
        assert!(said.contains(&format!("[ERROR]  guest {ticket}: It is a ticket, and this form boots a guest file\n")), "{args:?}: {said}");
    }
    let out = prism(&["vm", "run", &guest, "cat", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot boot prism-cli-none:\n") && !said.contains("TICKET: "), "{said}");
}

#[test]
fn vm_holds_a_box_to_what_a_ticket_takes_before_anything_is_built() {
    let ticket = ticket_file("unable");
    let lacks = [
        "montauk is not on PATH: The guest records with the box's own",
        "gcc is not on PATH: The guest's first process and its workloads are compiled here, Arch's package being gcc",
        "ldd is not on PATH: Install it, Arch's package being glibc",
        "strip is not on PATH: Install it, Arch's package being binutils",
        "qemu-system-x86_64 is not on PATH: Install it, Arch's package being qemu-system-x86",
        "qemu-img is not on PATH: Install it, Arch's package being qemu-img",
        "mkfs.ext4 is not on PATH: Install it, Arch's package being e2fsprogs",
    ];
    let out = prism(&["vm", "check", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   prism vm check v") && said.contains("[INFO]   TICKET: prism-cli/unable#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
    for lack in lacks {
        assert!(said.contains(&format!("[ERROR]  LACK: {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    assert!(!said.contains("can be built and run") && said.contains("[INFO]   LOG: "), "{said}");

    // build and run refuse the same box in one refusal that names every
    // lack, and no document is written for a run that never began.
    let out = prism(&["vm", "build", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unable#1:\n"), "{said}");
    for lack in lacks {
        assert!(said.contains(&format!("[ERROR]  {lack}\n")), "{lack:?} is not in:\n{said}");
    }
    let out = prism(&["vm", "run", "--json", "--reps", "2", &ticket]);
    let said = text(&out.stderr);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.contains("TICKET: prism-cli/unable#1, 1 kernels by 1 schedulers, 1 cells of 2 reps\n"), "{said}");
    assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unable#1:\n"), "{said}");
    assert!(out.stdout.is_empty(), "{}", text(&out.stdout));

    // A ticket that breaks a rule is refused with nothing written, and a
    // machine PRISM cannot lay out is a lack that check names.
    let broken = Path::new(&ticket).with_file_name("broken.toml");
    fs::write(&broken, fs::read_to_string(&ticket).unwrap().replace("id = \"prism-cli/unable#1\"\n", "")).unwrap();
    for form in ["check", "build", "run", "report"] {
        let out = prism(&["vm", form, broken.to_str().unwrap()]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  ticket.id is required\n") && !said.contains("LOG: "), "{form}: {said}");
    }
    let cramped = Path::new(&ticket).with_file_name("cramped.toml");
    fs::write(&cramped, fs::read_to_string(&ticket).unwrap().replace("[run]\n", "[run]\nnuma = 4\nmem = \"2M\"\n")).unwrap();
    let out = prism(&["vm", "check", cramped.to_str().unwrap()]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[ERROR]  LACK: prism-cli/unable#1: [run] mem 2M cannot be split over 4 NUMA nodes\n"), "{said}");
}

/// PRISM with `fed` on its standard input, a pipe.
fn prism_fed(args: &[&str], fed: &str) -> Output {
    let mut child = prism_with(path_dir("empty"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("prism runs");
    child.stdin.take().expect("its standard input").write_all(fed.as_bytes()).expect("the ticket goes down the pipe");
    let out = child.wait_with_output().expect("prism ends");
    drop_log(&out);
    out
}

#[test]
fn vm_reads_a_ticket_off_a_pipe_once() {
    let fed = fs::read_to_string(ticket_file("piped")).expect("the ticket's text");
    let out = prism_fed(&["vm", "show", "/dev/stdin"], &fed);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("[ticket]\nid = \"prism-cli/piped#1\"\n"), "{}", text(&out.stdout));
    // check reads the pipe for whose form this is and takes the ticket from
    // the same read, where a second one would find the pipe empty.
    let out = prism_fed(&["vm", "check", "/dev/stdin"], &fed);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/piped#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n") && !said.contains("ticket.id is required"), "{said}");
}

#[test]
fn vm_holds_a_narrowed_matrix_to_its_own_kernels_alone() {
    let ticket = ticket_file("narrowed");
    let gone = Path::new(&ticket).with_file_name("gone");
    let wider = Path::new(&ticket).with_file_name("wider.toml");
    let second = format!("[[kernel]]\nlabel = \"gone\"\nkind = \"image\"\nimage = \"{}\"\n[[scheduler]]", gone.display());
    fs::write(&wider, fs::read_to_string(&ticket).unwrap().replace("[[scheduler]]", &second)).unwrap();
    let wider = wider.to_str().unwrap();
    // The whole matrix boots a kernel whose image is gone, and is refused.
    let out = prism(&["vm", "show", wider]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  kernel gone: image '{}' not found\n", gone.display())), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty(), "the refusal leaves stdout to the ticket");
    // Narrowed to the kernel that is here, nothing asks after the other.
    let out = prism(&["vm", "show", wider, "--only-kernel", "stock"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let shown = text(&out.stdout);
    assert!(shown.contains("label = \"stock\"\n") && !shown.contains("label = \"gone\"\n"), "{shown}");
    let out = prism(&["vm", "check", wider, "--only-kernel=stock"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/narrowed#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
}

/// A bench of two cells: One that is its recorded draw alone, and one that
/// runs only with a command no guest is given.
const DRAWN: &str = "name = \"d\"\ntitle = \"D\"\n\
    [[cell]]\nname = \"drawn\"\ntitle = \"DRAWN\"\ndraw_only = true\n[cell.trace]\npattern = \"x\"\n\
    [[cell.phase]]\nname = \"work\"\nproc = [{ run = [\"true\"], timeout = 20, series = \"s\" }]\n\
    [[cell.reading]]\nname = \"worst\"\nof = \"s\"\nstat = \"max\"\n\
    [[cell]]\nname = \"built\"\ntitle = \"BUILT\"\nneeds = \"cmd\"\n\
    [[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sh\", \"-c\", \"{cmd}\"], span = \"wall_s\" }]\n";

/// A ticket of a case's own with two cells to boot, and the two benches
/// beside it: One kernel that is an image, by the kernel's own scheduler and
/// by one that is a file. `more` goes on after its [run] table's phases.
fn bench_ticket(name: &str, phases: &str, more: &str) -> (String, String, String) {
    let dir = path_dir(&format!("vm-{name}"));
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    program(&dir.join("sched"), "#!/bin/sh\nexit 0\n");
    let (planned, drawn) = (dir.join("planned.toml"), dir.join("drawn.toml"));
    fs::write(&planned, PLANNED).expect("a bench");
    fs::write(&drawn, DRAWN).expect("a bench");
    let ticket = format!(
        "[ticket]\nid = \"prism-cli/{name}#1\"\n[run]\nphases = [{phases}]\n{more}[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[scheduler]]\nlabel = \"new\"\nkind = \"binary\"\nbinary = \"{}\"\nops = \"sched\"\n",
        image.display(),
        dir.join("sched").display()
    )
    .replace("@DRAWN@", drawn.to_str().expect("a UTF-8 path"));
    let file = dir.join(format!("{name}.toml"));
    fs::write(&file, ticket).expect("the ticket's file");
    let said = |path: &Path| path.to_str().expect("a UTF-8 path").to_string();
    (said(&file), said(&planned), said(&drawn))
}

#[test]
fn vm_reads_a_ticket_whose_program_is_not_built_yet_as_sound_and_names_the_lack() {
    let (ticket, planned, _) = bench_ticket("unbuilt", "\"attach\"", "");
    let program = Path::new(&ticket).with_file_name("sched");
    fs::remove_file(&program).expect("the scheduler's program");
    let gone = format!("scheduler new: binary '{}' not found", program.display());

    // The ticket is shown and its bench planned with nothing built.
    let out = prism(&["vm", "show", &ticket]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains(&format!("binary = \"{}\"\n", program.display())), "{}", text(&out.stdout));
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--plan"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("PRISM T: THE PLAN, IN GUESTS\n") && text(&out.stdout).contains("SCHEDULERS:  eevdf, new\n"), "{}", text(&out.stdout));

    // check names the program as a lack of the box with what to do about
    // it, and a build and a run are refused for it with the rest.
    let out = prism(&["vm", "check", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    let lack = format!("[ERROR]  LACK: {gone}: Build it, or name the program where it stands\n");
    assert!(said.contains("[INFO]   TICKET: prism-cli/unbuilt#1, 1 kernels by 2 schedulers, 2 cells of 1 reps\n") && said.contains(&lack), "{said}");
    for form in ["build", "run"] {
        let out = prism(&["vm", form, &ticket]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  this box cannot build and run prism-cli/unbuilt#1:\n") && said.contains(&format!("{gone}: Build it, or name the program where it stands\n")), "{form}: {said}");
    }

    // Recorded runs are judged against the program as it stands, so a
    // report waits for it and writes nothing.
    let out = prism(&["vm", "report", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(2), "{said}");
    assert!(said.ends_with(&format!("[ERROR]  {gone}\n")) && !said.contains("TICKET: ") && !said.contains("LOG: "), "{said}");
}

#[test]
fn vm_plans_the_run_a_tickets_bench_would_make_and_builds_none_of_it() {
    let (ticket, planned, drawn) = bench_ticket("plan", "\"attach\"", "");
    // The run's own words with --plan among them: PRISM's PATH holds none of
    // what a build or a boot takes, and the plan asks for none of it.
    let run = ["vm", "run", &ticket, "--bench", &planned, "--iterations", "3", "--probes", "storm", "--smp", "4", "--threads", "2", "--sockets", "2"];
    let out = prism(&[&run[..], &["--plan"]].concat());
    let (said, err) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{said}{err}");
    assert!(err.is_empty(), "a plan with nothing to warn of says nothing beside itself: {err}");
    let head = format!(
        "PRISM T: THE PLAN, IN GUESTS\nCOMMAND:     prism vm run {ticket} --bench {planned} --iterations 3 --probes storm --smp 4 --threads 2 --sockets 2\n\
         TICKET:      prism-cli/plan#1\nKERNELS:     stock\nSCHEDULERS:  eevdf, new\n\
         MACHINE:     4 CPUs, 2 sockets of 1 core of 2 threads, 1 NUMA node, 4G of memory\nITERATIONS:  3\n\
         DRAWS:       timed; 1 a boot, each capture leaving its guest by a port of its own\n\
         BOUND:       30m 00s a boot, the guest's start and the ticket's other phases in it\n\n"
    );
    assert!(said.starts_with(&head), "{said}");
    // The cell as the bench's own plan says it, the ticket's probes beside
    // its own, at the width the guest is.
    let cell = "CELL:        timed (TIMED)\nREST:        1s ahead of each run\nTRACE:       x\nPROBES:      dsq, storm\n\
                PHASE:       hold, 10s\n             sleep 60, stopped as the phase ends\n\
                PHASE:       work, as long as its work takes, 20s at most\n             true, 20s at most\n\
                READINGS:    worst\nONE RUN:     11s at least, 31s at most\nONE DRAW:    14s at least, 34s at most\n";
    assert!(said.contains(cell), "{said}");
    // One boot a cell of the matrix, each the one arm's pass: A draw and
    // three timed runs, beside the bound the ticket gives a cell.
    let boots = "BOOTS\n\
                 KERNEL  SCHEDULER  PRIMED  DRAWS  TIMED      AT LEAST       AT MOST         BOUND\n\
                 stock   eevdf           0      1      3           47s        2m 07s       30m 00s\n\
                 stock   new             0      1      3           47s        2m 07s       30m 00s\n\
                 ALL                     0      2      6        1m 34s        4m 14s    1h 00m 00s\n\n\
                 NOT COUNTED: a guest's boot and its power-off,\n";
    assert!(said.contains(boots), "{said}");
    assert!(!said.contains("PAST BOUND:") && !said.contains("COUNTERS:"), "{said}");
    // As one document the same run, its lengths in seconds.
    let out = prism(&[&run[..], &["--plan", "--json"]].concat());
    let doc = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{doc}{}", text(&out.stderr));
    assert!(out.stderr.is_empty(), "{}", text(&out.stderr));
    assert_eq!(doc.lines().count(), 1, "{doc}");
    assert!(doc.starts_with("{\"bench\":\"t\",\"command\":\"prism vm run "), "{doc}");
    let machine = "\"ticket\":\"prism-cli/plan#1\",\"kernels\":[\"stock\"],\"schedulers\":[\"eevdf\",\"new\"],\
                   \"machine\":{\"cpus\":4,\"online\":4,\"sockets\":2,\"cores\":1,\"threads\":2,\"numa\":1,\"mem\":\"4G\"},\
                   \"iterations\":3,\"draws\":true,\"probes\":[\"storm\"],";
    assert!(doc.contains(machine), "{doc}");
    let rows = "\"boots\":[{\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127,\"bound_s\":1800},\
                {\"kernel\":\"stock\",\"scheduler\":\"new\",\"primed\":0,\"draws\":1,\"timed\":3,\"least_s\":47,\"most_s\":127,\"bound_s\":1800}],\
                \"least_s\":94,\"most_s\":254,\"bound_s\":3600,\"not_counted\":[";
    assert!(doc.contains(rows), "{doc}");
    assert!(doc.contains("\"at\":[{\"cores\":4,\"not_run\":null,\"no_draw\":null,\"run\":{\"least_s\":11,\"most_s\":31,\"about_s\":null},\"draw\":{\"least_s\":14,\"most_s\":34,\"about_s\":null}}]"), "{doc}");

    // A pass runs on the CPUs the narrow phase leaves online, and one that
    // may outlast the cell's bound is said to: It would be stopped unread.
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--iterations", "3", "--smp", "4", "--phases", "narrow,attach,detach,widen", "--timeout", "48", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("MACHINE:     4 CPUs, 1 socket of 2 cores of 2 threads, 1 NUMA node, 4G of memory; 2 online for the pass, as the narrow phase leaves them\n"), "{said}");
    assert!(said.contains("stock   eevdf           0      1      3           47s        2m 07s           48s\n"), "{said}");
    let past = "\nPAST BOUND:  one boot's pass may last 2m 07s, and one still running at 48s is stopped with nothing of it read:\n             --timeout SECS raises the bound\n";
    assert!(said.contains(past), "{said}");

    // A ticket's own [bench] table plans as the command line's does: A cell
    // that is its draw alone times nothing, and one no guest can run is said
    // with why.
    let (own, _, _) = bench_ticket("plan-own", "\"attach\", \"bench\", \"detach\"", "[bench]\nname = \"@DRAWN@\"\n");
    let out = prism(&["vm", "run", &own, "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("MACHINE:     8 CPUs, 1 socket of 4 cores of 2 threads, 1 NUMA node, 4G of memory\nITERATIONS:  1\n"), "{said}");
    assert!(said.contains("CELL:        drawn (DRAWN), its recorded draw alone\n") && said.contains("\nAT 8 CORES:  not run: no --cmd given\n"), "{said}");
    assert!(said.contains("stock   eevdf           0      1      0            3s           23s       30m 00s\n"), "{said}");
    // One of PRISM's own benches is named as prism bench names it, and
    // counters a cell asks for are said to go unread.
    let out = prism(&["vm", "run", &ticket, "--bench", "fork_thread", "--cells", "thread_g24", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("\nCOUNTERS:    not read in a guest: A reading over one is missing there\n"), "{said}");

    // show prints the ticket as the command line leaves it: The bench in the
    // load phases' place, and its sockets.
    let out = prism(&["vm", "show", &ticket, "--bench", &planned, "--cells", "timed", "--iterations", "3", "--probes", "storm", "--maps", "knobs.slice_ns,ring", "--sockets", "2", "--smp", "4"]);
    let shown = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(shown.contains("\nsmp = 4\nthreads = 2\nsockets = 2\nnuma = 1\n") && shown.contains("\nphases = [\"attach\", \"bench\"]\n"), "{shown}");
    let table = format!("\n[bench]\nname = \"{planned}\"\ncells = [\"timed\"]\niterations = 3\nprobes = [\"storm\"]\nmaps = [\"knobs.slice_ns\", \"ring\"]\ntrace = true\n\n[[kernel]]\n");
    assert!(shown.contains(&table), "{shown}");
    // The plan says the fields each run of the cell reads in its guest.
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--maps", "knobs.slice_ns,ring", "--plan"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}{}", text(&out.stderr));
    assert!(said.contains("READINGS:    worst\nMAPS:        knobs.slice_ns, ring\nONE RUN:"), "{said}");
    let out = prism(&["vm", "run", &ticket, "--bench", &planned, "--maps", "ring", "--plan", "--json"]);
    assert!(text(&out.stdout).contains("\"probes\":[],\"maps\":[\"ring\"],\"cells\":[{"), "{}", text(&out.stdout));
    let out = prism(&["vm", "show", &ticket]);
    assert!(out.status.success() && !text(&out.stdout).contains("[bench]") && !text(&out.stdout).contains("sockets"), "{}", text(&out.stdout));

    // A bench no guest's pass can make is refused with the plan unsaid.
    let cases: [(&[&str], &str); 15] = [
        (&[], "--plan says the run a ticket's bench would make, and this ticket names none: Add --bench NAME"),
        (&["--cells", "timed"], "--cells goes with a ticket's bench, and this ticket names none: Add --bench NAME"),
        (&["--maps", "ring"], "--maps goes with a ticket's bench, and this ticket names none: Add --bench NAME"),
        (&["--bench", &planned, "--maps", "knobs.slice-ns"], "--maps: 'knobs.slice-ns': a map's field is MAP or MAP.FIELD, as the scheduler's source names them"),
        (&["--bench", &planned, "--cells", "nope"], "--cells: t has no cell nope (timed)"),
        (&["--bench", &planned, "--reps", "2"], "a ticket's bench runs every iteration of a cell in one boot, and run.reps is 2: Give the runs as bench.iterations"),
        (&["--bench", &planned, "--iterations", "3", "--timeout", "47"], "one boot's pass of t lasts 47s at least, and a cell's bound is 47s, its boot included: Raise --timeout"),
        (&["--bench", &planned, "--probes", "kicks"], "--probes: no probe set kicks: storm, resched, dsq, placed"),
        (&["--bench", &planned, "--no-trace", "--probes", "dsq"], "bench.probes arms the recorded draws, which trace = false takes away"),
        (&["--bench", &drawn, "--cells", "drawn", "--iterations", "25"], "d would record 25 draws in one boot, and a guest has ports for 24: Name fewer cells or iterations"),
        (&["--bench", &drawn, "--cells", "drawn", "--no-trace"], "every cell of the run runs as its recorded draw alone, which --no-trace takes away"),
        (&["--bench", &drawn, "--cells", "built"], "no cell of the run runs in a guest of 8 CPUs: built is not run, no --cmd given"),
        (&["--bench", "nosuch"], "no bench nosuch: scale, media, "),
        (&["--bench", "media"], "media opens and closes with a calibration under EEVDF, which a pass in a guest does not: It runs on the box"),
        (&["--bench", &planned, "--sockets", "3", "--smp", "4"], "run.smp 4 is not a multiple of sockets*threads = 6"),
    ];
    for (words, says) in cases {
        let out = prism(&[&["vm", "run", &ticket], words, &["--plan"]].concat());
        assert_eq!(out.status.code(), Some(2), "{words:?}: {}", text(&out.stdout));
        assert!(text(&out.stderr).contains(&format!("[ERROR]  {says}")), "{words:?}: {}", text(&out.stderr));
        assert!(out.stdout.is_empty(), "{words:?}: the refusal leaves stdout to the plan");
    }
    // check, build and run refuse the same bench ahead of what they build.
    for form in ["check", "build", "run"] {
        let out = prism(&["vm", form, &ticket, "--bench", &drawn, "--cells", "built"]);
        let said = text(&out.stdout);
        assert_eq!(out.status.code(), Some(2), "{form}: {said}");
        assert!(said.contains("[ERROR]  no cell of the run runs in a guest of 8 CPUs: built is not run, no --cmd given\n") && !said.contains("LACK: "), "{form}: {said}");
    }
    // One that can is said beside its ticket, before the box is held to it.
    let out = prism(&["vm", "check", &ticket, "--bench", &planned, "--iterations", "3"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    let at = |line: &str| said.find(line);
    let (named, bench, lack) = (at("[INFO]   TICKET: prism-cli/plan#1, 1 kernels by 2 schedulers, 2 cells of 1 reps\n"), at("[INFO]   BENCH: t, cells timed, 3 iterations, 1 draw recorded a boot\n"), at("[ERROR]  LACK: "));
    assert!(named.is_some() && named < bench && bench < lack, "{said}");

    // The plan is a run's, and takes none of a run's own options.
    let cases: [(&[&str], &str); 5] = [
        (&["vm", "show", &ticket, "--plan"], "--plan goes with run, not show"),
        (&["vm", "check", &ticket, "--bench", &planned, "--plan"], "--plan goes with run, not check"),
        (&["vm", "run", &ticket, "--bench", &planned, "--plan", "--keep-build"], "--plan runs nothing, and --keep-build is a run's"),
        (&["vm", "run", &ticket, "--bench", &planned, "--plan", "--job", "x"], "--plan runs nothing, and --job is a run's"),
        (&["vm", "run", &ticket, "--sockets", "many"], "--sockets many: a whole number"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism vm: {says}\n\nusage: prism vm FORM")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
}

/// The value of `key` in a document PRISM printed, where it is a string.
fn json_text(doc: &str, key: &str) -> String {
    let after = doc.split_once(&format!("\"{key}\":\"")).unwrap_or_else(|| panic!("{key} in {doc}")).1;
    after.split_once('"').expect("the value's end").0.to_string()
}

/// A case's folder in the invoking user's cache, which goes however the
/// case ends.
struct Leaves(PathBuf);

impl Drop for Leaves {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn vm_report_judges_a_tickets_recorded_runs_and_answers_as_one_document() {
    let ticket = ticket_file("report");
    // A ticket's runs and reports are kept in the invoking user's own
    // cache, under the ticket's id: The case's own is all it touches there.
    let found = prism(&["vm", "report", &ticket, "--json"]);
    assert!(!found.stdout.is_empty(), "the report's document: {}", text(&found.stderr));
    let home = Path::new(&json_text(&text(&found.stdout), "report")).parent().expect("the ticket's folder").to_path_buf();
    assert!(home.ends_with(".cache/prism/vm/tickets/prism-cli-report-1"), "{}", home.display());
    let _leaves = Leaves(home.clone());
    let _ = fs::remove_dir_all(&home);
    let (report, summary) = (home.join("report.txt"), home.join("summary.md"));

    // Nothing run: Each cell says so, and the matrix is no match.
    let out = prism(&["vm", "report", &ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{said}");
    assert!(said.contains("[INFO]   TICKET: prism-cli/report#1, 1 kernels by 1 schedulers, 1 cells of 1 reps\n"), "{said}");
    let shown = format!("\nPRISM report for prism-cli/report#1\nsource: {ticket}\ngenerated: ");
    assert!(said.contains(&shown) && said.contains("\nresult: 0 MATCH, 0 MISMATCH, 0 INCOMPLETE, 1 NOT RUN of 1 cells\n\nMATRIX\n"), "{said}");
    assert!(said.contains("\n  stock   eevdf      NOT RUN  0/0   -       -         -       -       -       no run recorded\n"), "{said}");
    assert!(said.contains(&format!("[INFO]   REPORT: {}\n", report.display())) && said.contains(&format!("[INFO]   SUMMARY: {}\n", summary.display())), "{said}");
    assert!(fs::read_to_string(&report).unwrap().contains("CELL stock x eevdf\n  verdict: NOT RUN\n") && summary.is_file());

    // With --json the log is stderr's and stdout is the one document.
    let out = prism(&["vm", "report", "--json", &ticket]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("[INFO]   REPORT: "), "{}", text(&out.stderr));
    let unrun = format!(
        "{{\"ticket\":\"prism-cli/report#1\",\"source\":\"{ticket}\",\"cells\":[{{\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"verdict\":\"NOT RUN\",\"reps\":\"0/0\",\"reaped\":null,\
         \"veristat\":\"-\",\"attach\":\"-\",\"phases\":\"-\",\"detach\":\"-\",\"notes\":\"no run recorded\",\"dir\":null,\"programs\":[]}}],\"unrun\":0,\"report\":\"{}\",\"summary\":\"{}\",\"bench\":null,\"held\":false}}\n",
        report.display(),
        summary.display()
    );
    assert_eq!(text(&out.stdout), unrun);

    // A run as a boot leaves it, ending as the ticket expects: The cell is
    // a match, and so is the matrix.
    let run = home.join("runs/stock__eevdf/20261222-010000Z-rep0");
    fs::create_dir_all(&run).unwrap();
    fs::write(run.join("cell.json"), "{\"ticket\":\"prism-cli/report#1\",\"kernel\":\"stock\",\"scheduler\":\"eevdf\",\"rep\":0,\"reason\":\"clean-exit\",\"seconds\":12.5,\"kernel_identity\":{},\"scheduler_identity\":{}}").unwrap();
    fs::write(run.join("results.bin"), "@@KV uname.release=7.3.9-test\n@@KV phase.attach.result=skip\n@@END\n").unwrap();
    let out = prism(&["vm", "report", &ticket, "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let matched = unrun
        .replace("\"verdict\":\"NOT RUN\",\"reps\":\"0/0\",\"reaped\":null,", "\"verdict\":\"MATCH\",\"reps\":\"1/1\",\"reaped\":\"clean-exit\",")
        .replace("\"veristat\":\"-\",\"attach\":\"-\",\"phases\":\"-\",", "\"veristat\":\"absent\",\"attach\":\"skip\",\"phases\":\"none run\",")
        .replace("\"notes\":\"no run recorded\",\"dir\":null,", &format!("\"notes\":\"\",\"dir\":\"{}\",", run.display()))
        .replace("\"held\":false", "\"held\":true");
    assert_eq!(text(&out.stdout), matched);

    // What this box's montauk made of the run's capture reads into its cell
    // as montauk wrote it: Its summary, what the capture kept, and the first
    // of the causes it ranks highest.
    let analysis = r#"{"schema_version":1,"trace":{"path":"/tmp/prism/vm/captures/the-cell.bin","events":48211,"dropped_events":12,"capture_completeness":0.9995},"reports":[
        {"name":"summary","class":"summary","verdict":"48211 events over 62.1 s","offenders":[]},
        {"name":"sched_latency","class":"sched","verdict":"p99 4.1 ms","offenders":[
            {"kind":"cpu","id":"1","metric":"idle_pct","value":3,"sev":0},
            {"kind":"task","id":"pand-strand-load","obj":"cpu3","metric":"wait_p99_ms","value":41.5,"sev":2}]},
        {"name":"kick","class":"","verdict":"none","offenders":[]}]}"#;
    fs::write(run.join("analyze.json"), analysis).unwrap();
    let out = prism(&["vm", "report", &ticket]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let read = fs::read_to_string(&report).unwrap();
    let line = "\n  montauk: 48211 events over 62.1 s; 99.95% of events kept, 12 dropped; offenders 1 high, 0 med, 1 low; first high: sched_latency task pand-strand-load wait_p99_ms=41.5\n";
    assert!(read.contains(line) && read.contains("\n    a lossy capture, 12 events dropped: "), "{read}");
    assert!(read.contains("\n    sched_latency  sched    p99 4.1 ms\n") && read.contains("\n    kick           -        none\n"), "{read}");
    // One that is no envelope of montauk's is none.
    fs::write(run.join("analyze.json"), "{\"reports\":7}").unwrap();
    let out = prism(&["vm", "report", &ticket]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(fs::read_to_string(&report).unwrap().contains("\n  montauk: no capture: montauk did not run (no load phase ran)\n"));
    fs::remove_file(run.join("analyze.json")).unwrap();

    // A narrowed matrix's report is named for what it was narrowed to, and
    // the whole matrix's is left as it was written.
    let whole = fs::read_to_string(&report).unwrap();
    let out = prism(&["vm", "report", &ticket, "--only-scheduler", "eevdf"]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    let narrowed = home.join("report-all__eevdf.txt");
    assert!(said.contains(&format!("[INFO]   REPORT: {}\n", narrowed.display())) && said.contains(&format!("[INFO]   SUMMARY: {}\n", home.join("summary-all__eevdf.md").display())), "{said}");
    assert!(said.contains("\nnarrowed: kernels all and schedulers eevdf\n") && said.contains("\nresult: 1 MATCH, 0 MISMATCH, 0 INCOMPLETE, 0 NOT RUN of 1 cells\n"), "{said}");
    assert!(fs::read_to_string(&narrowed).unwrap().contains("\nnarrowed: kernels all and schedulers eevdf\n"));
    assert_eq!(fs::read_to_string(&report).unwrap(), whole);
    let out = prism(&["vm", "report", &ticket, "--only-kernel", "nope"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("[ERROR]  --only-kernel: unknown labels nope; known: stock\n"), "{}", text(&out.stdout));
}

#[test]
fn vm_report_compares_a_kernels_schedulers_on_the_recordings_their_runs_left() {
    // One kernel under two schedulers, four reps each over one load phase.
    let dir = path_dir("vm-across");
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    let ticket = dir.join("ticket.toml");
    let text_of = format!(
        "[ticket]\nid = \"prism-cli/across#1\"\n[run]\nreps = 4\nphases = [\"attach\", \"strand\"]\n[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[scheduler]]\nlabel = \"fair\"\nkind = \"none\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\", \"fair\"]\nattach = \"skip\"\nphases = \"ok\"\n",
        image.display()
    );
    fs::write(&ticket, text_of).expect("the ticket's file");
    let ticket = ticket.to_str().expect("a UTF-8 path");
    let found = prism(&["vm", "report", ticket, "--json"]);
    assert!(!found.stdout.is_empty(), "the report's document: {}", text(&found.stderr));
    let home = Path::new(&json_text(&text(&found.stdout), "report")).parent().expect("the ticket's folder").to_path_buf();
    assert!(home.ends_with(".cache/prism/vm/tickets/prism-cli-across-1"), "{}", home.display());
    let _leaves = Leaves(home.clone());
    let _ = fs::remove_dir_all(&home);

    // Each run as a boot leaves it, its recording among the files it sent,
    // and montauk's rows over them: A counter the two schedulers stand apart
    // on, a gauge they share, a gauge one of them alone holds and a process
    // each boot gave a pid of its own.
    let mut rows = Vec::new();
    for (s, (scheduler, shared)) in [("eevdf", [10.0, 13.0, 11.0, 14.0]), ("fair", [12.0, 10.5, 13.5, 11.5])].into_iter().enumerate() {
        for (rep, busy) in shared.into_iter().enumerate() {
            let run = home.join(format!("runs/stock__{scheduler}/20261222-010{rep}00Z-rep{rep}"));
            fs::create_dir_all(run.join("files")).unwrap();
            let cell = format!("{{\"ticket\":\"prism-cli/across#1\",\"kernel\":\"stock\",\"scheduler\":\"{scheduler}\",\"rep\":{rep},\"reason\":\"clean-exit\",\"seconds\":12.5,\"kernel_identity\":{{}},\"scheduler_identity\":{{}}}}");
            fs::write(run.join("cell.json"), cell).unwrap();
            fs::write(run.join("results.bin"), "@@KV uname.release=7.3.9-test\n@@KV phase.attach.result=skip\n@@KV phase.strand.result=ok\n@@END\n").unwrap();
            fs::write(run.join("ticket.toml"), "[run]\nphases = [\"attach\", \"strand\"]\n").unwrap();
            let prom = run.join("files/montauk_2026-12-22_01.prom");
            fs::write(&prom, "# montauk_run\n").unwrap();
            let row = |metric: &str, labels: &str, kind: &str, value: f64| {
                format!(
                    "{{\"metric\":\"{metric}\",\"labels\":{{{labels}}},\"capture\":\"{scheduler}-{rep}\",\"version\":\"9.1.0\",\"commit\":\"abc\",\"kind\":\"{kind}\",\"value\":{value},\"scrapes\":30,\"file\":\"{}\"}}",
                    prom.display()
                )
            };
            rows.push(row("montauk_ctx_switches_total", "", "counter", (100 * (s + 1) + rep) as f64));
            rows.push(row("montauk_cpu_busy_ratio", "\"core\":\"0\"", "gauge", busy));
            if s == 0 {
                rows.push(row("montauk_swap_used_bytes", "", "gauge", 3.0));
            }
            rows.push(row("montauk_proc_cpu_seconds_total", &format!("\"cmd\":\"load\",\"pid\":\"{}\"", 77 + 4 * s), "counter", 3.0 + rep as f64));
        }
    }
    let answered = dir.join("rows.json");
    fs::write(&answered, format!("{{\"rows\":[{}]}}\n", rows.join(","))).unwrap();
    let path = compare_path("vm-across-path", &answered);

    // The report compares the two, a group a scheduler and a run a rep,
    // leaves out the series a pid keys and keeps the whole comparison
    // beside it.
    let out = prism_on(&path, &["vm", "report", ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    let whole = home.join("compare-stock.json");
    assert!(said.contains(&format!("[INFO]   COMPARED: {}\n", whole.display())) && said.contains("\nresult: 2 MATCH, 0 MISMATCH, 0 INCOMPLETE, 0 NOT RUN of 2 cells\n"), "{said}");
    let report = fs::read_to_string(home.join("report.txt")).unwrap();
    let section = format!(
        "\nSCHEDULERS COMPARED\n\
         \x20 prism compare by group of each kernel's cells whose load phases ran, over the recording\n\
         \x20 each guest's montauk kept, a group a scheduler and a run a rep; pairs at perm p < 0.05\n\
         \x20 a series a pid or a tid keys is left out, a boot's pids naming other processes in the next\n\
         \x20 stock: eevdf (4 runs), fair (4 runs); 2 of 3 series across 3 metrics compared, 1 of 2 pairs under p 0.05 (about 0.1 expected by chance alone)\n\
         \x20   left out: 2 series a pid or a tid keys\n\
         \x20   whole: {}\n\
         \x20   metric                      pair           mean a  mean b  cliff  magnitude  perm p\n\
         \x20   montauk_ctx_switches_total  eevdf vs fair  101.5   201.5   -1.00  large      0.0286\n\
         \nCELL stock x eevdf\n",
        whole.display()
    );
    assert!(report.contains(&section), "{report}");
    let summary = fs::read_to_string(home.join("summary.md")).unwrap();
    let tail = "\n\n#### Schedulers compared\n\n**stock** (eevdf 4 runs, fair 4 runs): 1 of 2 pairs under permutation p 0.05, about 0.1 expected by chance alone. Left out: 2 series a pid or a tid keys.\n\n\
                | metric | pair | mean a | mean b | cliff | magnitude | perm p |\n|---|---|---|---|---|---|---|\n\
                | montauk_ctx_switches_total | eevdf vs fair | 101.5 | 201.5 | -1.00 | large | 0.0286 |\n";
    assert!(summary.ends_with(tail), "{summary}");
    let kept = fs::read_to_string(&whole).unwrap();
    assert!(kept.starts_with(r#"{"schema_version":1,"compare":{"files":8,"by":"group","better":"lower","pairs":"all","seed":1729,"skipped":0,"warnings":[],"#), "{kept}");
    assert!(kept.contains(r#"{"metric":"montauk_cpu_busy_ratio","cells":[{"cell":"core=0","labels":{"core":"0"},"groups":[{"group":"eevdf","n":4,"#), "montauk's version and commit stay out of a cell: {kept}");
    assert!(!kept.contains("montauk_proc_cpu_seconds_total"), "a series a pid keys is in no cell: {kept}");

    // One scheduler alone is no comparison, and its report leaves the whole
    // matrix's comparison as it was kept.
    let out = prism_on(&path, &["vm", "report", ticket, "--only-scheduler", "fair"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(!fs::read_to_string(home.join("report-all__fair.txt")).unwrap().contains("SCHEDULERS COMPARED"));
    assert!(!home.join("compare-stock-all__fair.json").exists() && fs::read_to_string(&whole).unwrap() == kept);

    // Without montauk the report is written all the same, and says what
    // kept the schedulers from being compared.
    let out = prism(&["vm", "report", ticket]);
    let said = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{said}");
    assert!(said.contains("[WARN]   stock: its schedulers are not compared: montauk is not on PATH: The comparison reads its rows\n"), "{said}");
    let report = fs::read_to_string(home.join("report.txt")).unwrap();
    assert!(report.contains("\n  stock: eevdf (4 runs), fair (4 runs); not compared: montauk is not on PATH: The comparison reads its rows\n\nCELL stock x eevdf\n"), "{report}");
    assert!(fs::read_to_string(home.join("summary.md")).unwrap().ends_with("\n\n#### Schedulers compared\n\n**stock** (eevdf 4 runs, fair 4 runs): not compared: montauk is not on PATH: The comparison reads its rows.\n"));
}
