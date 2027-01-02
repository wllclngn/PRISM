mod common;

use std::path::{Path, PathBuf};

use common::fixture;
use prism_vm::guest::{self, Boot, Guest, KernelBoot};

const HOME: &str = "/home/tester";
const FILE: &str = "/proj/tests/guest.toml";
const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIPrism prism-vm";

/// Every key a guest has, each given.
const WHOLE: &str = r#"
name = "whole"

[image]
disk = "30G"
packages = ["git", "base-devel"]
steps = ["echo {digest} | sudo tee /etc/prism-provision", "true"]
rebooted = ["uname -r"]

[machine]
memory = "8G"
cpus = 8
sockets = 2
cores = 4
threads = 1
ports = ["montauk.log"]
qemu = ["-device", "qemu-xhci", "-qmp", "unix:{run}/qmp.sock,server=on,wait=off"]

[[disk]]
name = "cache"
size = "40G"
keep = true

[run]
root = true
network = true
bound = 7200
env = { B = "two words", A = "1" }
into = "/opt/"
push = ["..", "~/vector", "/abs/tree"]
keep = ["/var/tmp/build/", "/opt/vector/out"]
pull = ["/var/tmp/results/", "/var/log/pacman.log"]
qemu = ["-device", "vfio-pci,host=06:00.0,multifunction=on", "-device", "vfio-pci,host=0000:06:00.1", "-monitor", "unix:{run}/hmp.sock,server=on,wait=off"]
"#;

/// The least a guest holds.
const LEAST: &str = "name = \"least\"\n[image]\n[machine]\nmemory = \"2G\"\ncpus = 2\n";

/// Every key a guest that boots a kernel has, each given.
const KERNEL: &str = r#"
name = "kern"

[kernel]
image = "build/bzImage"
initramfs = "~/cells/init.cpio"
append = " loglevel=6 panic=5 "

[machine]
memory = "4G"
cpus = 8
sockets = 1
cores = 4
threads = 2
ports = ["results-tty.bin", "stream.bin"]
channels = ["vmm.results"]
pin = true
qemu = ["-device", "pvpanic"]

[[disk]]
name = "scratch"
size = "2G"
fresh = true
fs = "ext4"
iops = 50

[[disk]]
name = "bare"
size = "512M"
fresh = true

[run]
bound = 1800
stall = 180
"#;

/// The least a guest that boots a kernel holds.
const KERNEL_LEAST: &str = "name = \"kleast\"\n[kernel]\nimage = \"/boot/vmlinuz\"\n[machine]\nmemory = \"1G\"\ncpus = 1\n";

fn read(text: &str) -> Guest {
    guest::guest_of(text, Path::new(FILE), Path::new(HOME)).expect("the guest holds")
}

fn refusal(text: &str) -> String {
    guest::guest_of(text, Path::new(FILE), Path::new(HOME)).expect_err("refused")
}

/// LEAST with `lines` after it, each a table of its own or a key of [machine].
fn least_with(lines: &str) -> String {
    format!("{LEAST}{lines}\n")
}

fn words(argv: &[std::ffi::OsString]) -> Vec<String> {
    argv.iter().map(|word| word.to_string_lossy().into_owned()).collect()
}

#[test]
fn prisms_own_guest_holds_to_a_guests_rules() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prism-guest/guest.toml");
    let g = guest::guest_at(&file, Path::new(HOME)).expect("PRISM's own guest holds");
    assert_eq!((g.name.as_str(), g.machine.memory.as_str(), g.machine.cpus), ("prism-guest", "2G", 2));
    assert!(!g.run.network && !g.run.root, "its network is closed, and its command is the image's user's");
    // The folder the file sits in is the tree, and its script is in it.
    assert_eq!(g.run.push.len(), 1);
    assert!(g.run.push[0].join("inside.py").is_file(), "{}", g.run.push[0].display());
    assert_eq!(g.lands(&std::fs::canonicalize(&g.run.push[0]).unwrap()).unwrap(), "/opt/prism-guest");
    assert_eq!(g.packages(), ["nftables"], "nothing but the firewall's");
}

#[test]
fn prisms_open_guest_holds_to_a_guests_rules() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/prism-guest-open/guest.toml");
    let g = guest::guest_at(&file, Path::new(HOME)).expect("PRISM's open guest holds");
    assert!(g.run.network && g.run.root, "its network is open, and its command is root's");
    assert_eq!(g.packages(), ["inetutils"], "no firewall's");
    assert_eq!((g.machine.cpus, g.machine.sockets, g.machine.cores, g.machine.threads), (4, 2, 2, 1));
    assert_eq!(g.disks.iter().map(|d| (d.name.as_str(), d.size.as_str())).collect::<Vec<_>>(), [("kept", "1G")]);
    assert_eq!(g.run.env, [("PRISM_GUEST_WORD".to_string(), "set".to_string())]);
    // With no folder named, the tree lands at the path it has on the host.
    let tree = std::fs::canonicalize(&g.run.push[0]).unwrap();
    assert!(tree.join("inside.py").is_file(), "{}", tree.display());
    assert_eq!(g.lands(&tree).unwrap(), tree.to_str().unwrap());
}

#[test]
fn a_whole_file_reads_as_the_guest_it_writes() {
    let g = read(WHOLE);
    assert_eq!((g.name.as_str(), g.file.as_path()), ("whole", Path::new(FILE)));
    assert_eq!(g.image.disk, "30G");
    assert_eq!(g.image.packages, ["git", "base-devel"]);
    assert_eq!(g.image.steps, ["echo {digest} | sudo tee /etc/prism-provision", "true"]);
    assert_eq!(g.image.rebooted, ["uname -r"]);
    let m = &g.machine;
    assert_eq!((m.memory.as_str(), m.cpus, m.sockets, m.cores, m.threads), ("8G", 8, 2, 4, 1));
    assert_eq!(m.ports, ["montauk.log"]);
    assert_eq!(m.qemu, ["-device", "qemu-xhci", "-qmp", "unix:{run}/qmp.sock,server=on,wait=off"]);
    assert_eq!(g.disks.iter().map(|d| (d.name.as_str(), d.size.as_str())).collect::<Vec<_>>(), [("cache", "40G")]);
    let r = &g.run;
    assert_eq!((r.root, r.network, r.bound, r.into.as_str()), (true, true, 7200, "/opt"));
    assert_eq!(r.env, [("A".to_string(), "1".to_string()), ("B".to_string(), "two words".to_string())], "by name");
    // A relative tree is under the file's own folder, and ~ is the user's.
    assert_eq!(r.push, ["/proj/tests/..", "/home/tester/vector", "/abs/tree"].map(PathBuf::from));
    assert_eq!(r.keep, ["/var/tmp/build", "/opt/vector/out"]);
    assert_eq!(r.pull, ["/var/tmp/results", "/var/log/pacman.log"]);
    assert_eq!(r.qemu[1..3], ["vfio-pci,host=06:00.0,multifunction=on", "-device"], "as the file writes them");
    // The host's devices among a run's options, each as sysfs names it, and
    // what QEMU locks with them: The guest's memory and a GiB beside it.
    assert_eq!(r.given, ["0000:06:00.0", "0000:06:00.1"]);
    assert_eq!(g.locked(), Some(9 << 30));
}

#[test]
fn the_least_file_takes_a_guests_defaults() {
    let g = read(LEAST);
    assert_eq!(g.image, guest::Image::default());
    assert_eq!((g.machine.sockets, g.machine.cores, g.machine.threads), (0, 0, 0));
    assert!(g.machine.ports.is_empty() && g.machine.qemu.is_empty() && g.disks.is_empty());
    let r = &g.run;
    assert_eq!((r.root, r.network, r.bound, r.into.as_str()), (false, false, 3600, ""));
    assert!(r.env.is_empty() && r.push.is_empty() && r.keep.is_empty() && r.pull.is_empty() && r.qemu.is_empty() && r.given.is_empty());
    assert_eq!(g.locked(), None, "a run that gives the guest nothing of the host's locks nothing");
    let plain = read(&least_with("[run]\nqemu = [\"-device\", \"qemu-xhci\", \"-device\", \"usb-host,vendorid=0x045e\"]"));
    assert!(plain.run.given.is_empty() && plain.locked().is_none(), "a device QEMU makes, and one that is no PCI device");
}

#[test]
fn each_broken_rule_is_refused_by_what_it_breaks() {
    let cases: [(String, &str); 40] = [
        ("name = [".into(), "It is not valid TOML"),
        ("[image]\n[machine]\nmemory = \"2G\"\ncpus = 2\n".into(), "No name is given"),
        (LEAST.replace("least", "-least"), "A name is letters, digits and dashes"),
        (LEAST.replace("least", "two words"), "A name is letters, digits and dashes"),
        (LEAST.replace("name = \"least\"", "name = 7"), "The file name = 7: write it as a string"),
        ("name = \"n\"\n[machine]\nmemory = \"2G\"\ncpus = 2\n".into(), "No [image] is given"),
        ("name = \"n\"\n[image]\n".into(), "No [machine] is given"),
        (format!("colour = 1\n{LEAST}"), "The file holds a key no guest has, colour: Its keys are name, image, kernel, machine, disk, run"),
        (LEAST.replace("[image]", "[image]\nkernel = \"x\"\nbase = 1"), "[image] holds keys no guest has, base, kernel"),
        (LEAST.replace("[image]", "[image]\ndisk = \"30\""), "[image] disk = \"30\": A size is digits and one of K, M, G or T"),
        (LEAST.replace("[image]", "[image]\npackages = [\"git; reboot\"]"), "which is no package's name"),
        (LEAST.replace("[image]", "[image]\npackages = \"git\""), "[image] packages = \"git\": write it as a list of strings"),
        (LEAST.replace("[image]", "[image]\nsteps = [\"true\", \" \"]"), "[image] holds an empty step"),
        (LEAST.replace("memory = \"2G\"\n", ""), "[machine] gives no memory"),
        (LEAST.replace("2G", "lots"), "[machine] memory = \"lots\""),
        (LEAST.replace("cpus = 2\n", ""), "[machine] gives no cpus"),
        (LEAST.replace("cpus = 2", "cpus = 0"), "A guest has one CPU or more"),
        (LEAST.replace("cpus = 2", "cpus = \"2\""), "[machine] cpus = \"2\": write it as a whole number"),
        (least_with("sockets = 2"), "sockets, cores and threads go together"),
        (least_with("sockets = 2\ncores = 2\nthreads = 1"), "cpus = 2 is not 2 sockets of 2 cores of 1 threads"),
        (least_with("ports = [\"a\", \"b\", \"c\", \"d\"]"), "A PC has 4, and the first is the console"),
        (least_with("ports = [\"console.log\"]"), "[machine] ports holds \"console.log\""),
        (least_with("ports = [\"a/b\"]"), "[machine] ports holds \"a/b\""),
        (least_with("ports = [\"a\", \"a\"]"), "[machine] ports holds \"a\""),
        (least_with("qemu = [\"-device\", \"qemu-xhci\", \"-smp\", \"4\"]"), "[machine] qemu holds -smp, which PRISM gives the machine itself"),
        (least_with("[[disk]]\nname = \"run\"\nsize = \"1G\"\nkeep = true"), "provisioned and run are the guest's own disks"),
        (least_with("[[disk]]\nname = \"d\"\nsize = \"big\"\nkeep = true"), "[[disk]] d size = \"big\""),
        (least_with("[[disk]]\nname = \"d\"\nsize = \"1G\""), "said with keep = true"),
        (least_with("[[disk]]\nname = \"d\"\nsize = \"1G\"\nkeep = true\n[[disk]]\nname = \"d\"\nsize = \"1G\"\nkeep = true"), "Two disks are named d"),
        (least_with("[run]\nbound = 0"), "[run] bound = 0"),
        (least_with("[run]\nenv = { PRISM_VM_GIT = \"x\" }"), "[run] env names PRISM_VM_GIT"),
        (least_with("[run]\ninto = \"opt\""), "[run] into = \"opt\": A folder in the guest, from its root"),
        (least_with("[run]\npull = [\"/a/out\", \"/b/out\"]"), "two things that land as out"),
        (least_with("ports = [\"out\"]\n[run]\npull = [\"/a/out\"]"), "[run] pull and [machine] ports both write out"),
        (least_with("[run]\nqemu = \"-s\""), "[run] qemu = \"-s\": write it as a list of strings"),
        (least_with("[run]\nqemu = [\"-device\", \"qemu-xhci\", \"-m\", \"4G\"]"), "[run] qemu holds -m, which PRISM gives the machine itself"),
        (
            least_with("[run]\nqemu = [\"-device\", \"vfio-pci,sysfsdev=/sys/bus/pci/devices/0000:06:00.0\"]"),
            "[run] qemu holds vfio-pci,sysfsdev=/sys/bus/pci/devices/0000:06:00.0: A device of the host's is named by host= and its PCI address, as in host=0000:06:00.0",
        ),
        (least_with("[run]\nqemu = [\"-device\", \"vfio-pci,host=06:00\"]"), "[run] qemu holds vfio-pci,host=06:00: A device of the host's is named by host="),
        (
            least_with("[run]\nqemu = [\"-device\", \"vfio-pci,host=06:00.0\", \"-device\", \"vfio-pci-nohotplug,host=0000:06:00.0\"]"),
            "[run] qemu holds vfio-pci-nohotplug,host=0000:06:00.0: 0000:06:00.0 is given twice",
        ),
        (
            least_with("qemu = [\"-device\", \"vfio-pci,host=06:00.0\"]"),
            "[machine] qemu gives the guest a device of the host's: Its place is [run] qemu, which a run takes and a build's two boots do not",
        ),
    ];
    for (text, want) in cases {
        let said = refusal(&text);
        assert!(said.contains(want), "{said:?} does not say {want:?} of:\n{text}");
    }
    for path in ["build", "/", "", "/a/../b", "/a//b", "/./a"] {
        let said = refusal(&least_with(&format!("[run]\nkeep = [\"/fine\", \"{path}\"]")));
        assert!(said.contains(&format!("[run] keep holds \"{path}\": A folder of the guest, by its path from the root")), "{said}");
    }
    let relative = refusal(&least_with("[run]\npull = [\"results\"]"));
    assert!(relative.contains("[run] pull holds \"results\": A path in the guest, from its root"), "{relative}");
    let named = |bytes: usize| LEAST.replace("least", &"a".repeat(bytes));
    assert!(refusal(&named(64)).contains("A name is letters, digits and dashes"), "a host's name ends at 63");
    assert_eq!(read(&named(63)).name.len(), 63);
    let empty = refusal(&least_with("[run]\npush = [\"\"]"));
    assert!(empty.contains("[run] push holds an empty path"), "{empty}");
}

#[test]
fn a_ticket_is_no_guest_file() {
    let ticket = "[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"k\"\n";
    assert_eq!(refusal(ticket), "It is a ticket, and this form boots a guest file");
    assert_eq!(refusal("[[kernel]]\nlabel = \"k\"\n"), "It is a ticket, and this form boots a guest file", "a list of kernels is a ticket's");
    let missing = guest::guest_at(Path::new("/nonexistent/guest.toml"), Path::new(HOME)).expect_err("no file");
    assert_eq!(missing, "guest /nonexistent/guest.toml: No such file or directory");
}

#[test]
fn a_file_that_names_a_kernel_reads_as_the_guest_it_writes() {
    let g = read(KERNEL);
    let k = g.kernel.as_ref().expect("its kernel");
    assert_eq!(k.image, Path::new("/proj/tests/build/bzImage"), "a relative path is under the file's own folder");
    assert_eq!(k.initramfs.as_deref(), Some(Path::new("/home/tester/cells/init.cpio")), "and ~ is the user's");
    assert_eq!(k.append, "loglevel=6 panic=5");
    assert_eq!(g.image, guest::Image::default(), "it has no image");
    let m = &g.machine;
    assert_eq!(m.ports, ["results-tty.bin", "stream.bin"]);
    assert_eq!((m.channels.as_slice(), m.pin), (&["vmm.results".to_string()][..], true));
    assert_eq!(g.written(), ["console.log", "results-tty.bin", "stream.bin", "vmm.results"], "the console first");
    let disks: Vec<(&str, &str, bool, &str, i64)> = g.disks.iter().map(|d| (d.name.as_str(), d.size.as_str(), d.fresh, d.fs.as_str(), d.iops)).collect();
    assert_eq!(disks, [("scratch", "2G", true, "ext4", 50), ("bare", "512M", true, "", 0)]);
    let r = &g.run;
    assert_eq!((r.bound, r.stall), (1800, 180));
    assert!(!r.root && !r.network && r.env.is_empty() && r.into.is_empty() && r.push.is_empty() && r.pull.is_empty(), "nothing reaches into it");
    let made: Vec<(&str, &[&str], &str)> = ["ext4", "xfs"].iter().filter_map(|fs| guest::mkfs(fs)).map(|made| (made.tool, made.words, made.package)).collect();
    assert_eq!(made, [("mkfs.ext4", &["-F", "-q"][..], "e2fsprogs"), ("mkfs.xfs", &["-f", "-q"][..], "xfsprogs")]);
    assert!(guest::mkfs("").is_none() && guest::mkfs("btrfs").is_none());
    assert_eq!(read(&KERNEL.replace("fs = \"ext4\"", "fs = \"xfs\"")).disks[0].fs, "xfs");

    let least = read(KERNEL_LEAST);
    let k = least.kernel.as_ref().expect("its kernel");
    assert_eq!((k.image.as_path(), k.initramfs.as_ref(), k.append.as_str()), (Path::new("/boot/vmlinuz"), None, ""));
    assert_eq!((least.run.bound, least.run.stall), (3600, 0), "an hour, and never taken as frozen");
    assert!(least.machine.channels.is_empty() && !least.machine.pin && least.disks.is_empty());
    assert_eq!(least.written(), ["console.log"]);

    let image = read(WHOLE);
    assert_eq!(image.kernel, None);
    assert!(image.disks.iter().all(|d| !d.fresh && d.fs.is_empty() && d.iops == 0) && image.run.stall == 0);
}

#[test]
fn a_kernel_guests_broken_rules_are_refused_by_what_they_break() {
    let with = |lines: &str| format!("{KERNEL_LEAST}{lines}\n");
    let fresh = |more: &str| with(&format!("[[disk]]\nname = \"d\"\nsize = \"1G\"\n{more}"));
    let cases: [(String, &str); 23] = [
        (format!("{KERNEL_LEAST}[image]\n"), "[image] and [kernel] are both given: A guest boots one of the two"),
        ("name = \"n\"\n[machine]\nmemory = \"2G\"\ncpus = 2\n".into(), "No [image] is given, and no [kernel]: One of the two is what boots"),
        (KERNEL_LEAST.replace("image = \"/boot/vmlinuz\"\n", ""), "[kernel] gives no image"),
        (KERNEL_LEAST.replace("/boot/vmlinuz", ""), "[kernel] image is an empty path"),
        (KERNEL_LEAST.replace("[kernel]", "[kernel]\ninitrd = \"x\""), "[kernel] holds a key no guest has, initrd: Its keys are image, initramfs, append"),
        (KERNEL_LEAST.replace("[kernel]", "[kernel]\nappend = 7"), "[kernel] append = 7: write it as a string"),
        (
            with("channels = [\"reap-reason\"]"),
            "[machine] channels holds \"reap-reason\": Each is the name of a file of its own in the run's folder, and console.log, qemu.log and reap-reason are the boot's",
        ),
        (with("ports = [\"a\"]\nchannels = [\"a\"]"), "[machine] channels holds \"a\""),
        (with("channels = [\"a/b\"]"), "[machine] channels holds \"a/b\""),
        (with("ports = [\"reap-reason\"]"), "[machine] ports holds \"reap-reason\""),
        (with("pin = 1"), "[machine] pin = 1: write it as true or false"),
        (with("qemu = [\"-append\", \"quiet\"]"), "[machine] qemu holds -append, which PRISM gives the machine itself"),
        (with("qemu = [\"-nic\", \"user\"]"), "[machine] qemu holds -nic: Nothing reaches into a guest that boots a kernel, and it has no network"),
        (fresh("keep = true"), "[[disk]] d: A kernel guest's disk is made for the run and removed with it, said with fresh = true"),
        (fresh(""), "said with fresh = true"),
        (fresh("fresh = false"), "said with fresh = true"),
        (fresh("fresh = true\nfs = \"btrfs\""), "[[disk]] d fs = \"btrfs\": The file systems PRISM makes on a disk are ext4 and xfs"),
        (fresh("fresh = true\niops = 0"), "[[disk]] d iops = 0: The operations a second it is throttled to, 1 or more"),
        (
            with("[run]\nroot = true\npush = [\"x\"]\nkeep = [\"/x\"]"),
            "[run] names root, push and keep: Nothing reaches into a guest that boots a kernel, and its [run] names bound and stall alone",
        ),
        (with("[run]\nstall = 0"), "[run] stall = 0: The seconds no port's file may go without growing, 1 or more"),
        (with("[run]\nbound = 0"), "[run] bound = 0: The seconds the boot gets, 1 or more"),
        (with("[run]\nqemu = [\"-s\"]"), "[run] qemu goes with an [image]: Every boot of a kernel takes [machine] qemu"),
        (
            with("qemu = [\"-device\", \"vfio-pci,host=06:00.0\"]"),
            "[machine] qemu gives the guest a device of the host's: PRISM gives one to the run of an [image] alone",
        ),
    ];
    for (text, want) in cases {
        let said = refusal(&text);
        assert!(said.contains(want), "{said:?} does not say {want:?} of:\n{text}");
    }
    assert_eq!(read(&fresh("fresh = true\niops = 1")).disks[0].iops, 1, "one a second is a throttle");
    // An image's guest takes none of a kernel's keys.
    let kept = |more: &str| least_with(&format!("[[disk]]\nname = \"d\"\nsize = \"1G\"\nkeep = true\n{more}"));
    let image: [(String, &str); 6] = [
        (least_with("channels = [\"a\"]"), "[machine] channels and pin go with a [kernel]"),
        (least_with("pin = false"), "[machine] channels and pin go with a [kernel]"),
        (kept("fresh = true"), "[[disk]] d: fresh, fs and iops go with a [kernel]'s disk, and an image's second disk outlives its runs"),
        (kept("iops = 5"), "fresh, fs and iops go with a [kernel]'s disk"),
        (kept("fs = \"ext4\""), "fresh, fs and iops go with a [kernel]'s disk"),
        (least_with("[run]\nstall = 60"), "[run] stall goes with a [kernel]: An image's run ends with its command"),
    ];
    for (text, want) in image {
        let said = refusal(&text);
        assert!(said.contains(want), "{said:?} does not say {want:?} of:\n{text}");
    }
    assert!(refusal(&least_with("ports = [\"console.log\"]")).ends_with("and console.log and qemu.log are the boot's"), "an image's boot writes no reap-reason");
    assert_eq!(read(&least_with("ports = [\"reap-reason\"]")).machine.ports, ["reap-reason"]);
}

#[test]
fn a_file_is_known_for_a_kernels_by_its_table() {
    let dir = fixture("vm-guest-boots-kernel");
    let file = |name: &str, text: &str| {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    assert!(guest::boots_kernel(&file("kernel.toml", KERNEL_LEAST)));
    assert!(!guest::boots_kernel(&file("image.toml", LEAST)));
    assert!(!guest::boots_kernel(&file("ticket.toml", "[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"k\"\n")), "a ticket's kernels are a list");
    assert!(!guest::boots_kernel(&file("broken.toml", "[kernel\n")));
    assert!(!guest::boots_kernel(&dir.join("absent.toml")));
}

#[test]
fn a_kernels_boot_is_stopped_at_its_start_with_its_monitor_its_disks_its_ports_and_its_words() {
    let g = read(KERNEL);
    let disks = [PathBuf::from("/c/scratch.raw"), PathBuf::from("/c/bare.raw")];
    let boot = KernelBoot { disks: &disks, folder: Path::new("/r"), monitor_fd: 9 };
    let want = [
        "qemu-system-x86_64", "-machine", "q35", "-enable-kvm", "-cpu", "host", "-m", "4G", "-smp", "8,sockets=1,cores=4,threads=2",
        "-nodefaults", "-display", "none", "-no-reboot", "-S",
        "-chardev", "socket,id=monitor,fd=9", "-qmp", "chardev:monitor",
        "-object", "iothread,id=io0",
        "-drive", "id=disk0,file=/c/scratch.raw,format=raw,if=none,cache=none,aio=native,throttling.iops-total=50",
        "-device", "virtio-blk-pci,drive=disk0,iothread=io0,num-queues=8",
        "-object", "iothread,id=io1",
        "-drive", "id=disk1,file=/c/bare.raw,format=raw,if=none,cache=none,aio=native",
        "-device", "virtio-blk-pci,drive=disk1,iothread=io1,num-queues=8",
        "-chardev", "file,id=console,path=/r/console.log", "-serial", "chardev:console",
        "-chardev", "file,id=port0,path=/r/results-tty.bin", "-serial", "chardev:port0",
        "-chardev", "file,id=port1,path=/r/stream.bin", "-serial", "chardev:port1",
        "-device", "virtio-serial-pci,id=channels",
        "-chardev", "file,id=channel0,path=/r/vmm.results",
        "-device", "virtserialport,bus=channels.0,chardev=channel0,name=vmm.results",
        "-kernel", "/proj/tests/build/bzImage", "-initrd", "/home/tester/cells/init.cpio",
        "-append", "console=ttyS0 loglevel=6 panic=5",
        "-device", "pvpanic",
    ];
    assert_eq!(words(&g.kernel_qemu(g.kernel.as_ref().unwrap(), &boot)), want);

    // The least file boots with PRISM's word alone, and one that names its
    // machine keeps it, {run} in its options the run's folder.
    let own = read(&format!("{KERNEL_LEAST}qemu = [\"-M\", \"microvm\", \"-drive\", \"file={{run}}/x.img\"]\n"));
    let boot = KernelBoot { disks: &[], folder: Path::new("/r,s"), monitor_fd: 3 };
    let line = words(&own.kernel_qemu(own.kernel.as_ref().unwrap(), &boot));
    assert_eq!(line[..8], ["qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "1G", "-smp", "1"]);
    assert!(!line.contains(&"-machine".to_string()) && !line.contains(&"-initrd".to_string()), "{line:?}");
    assert!(!line.iter().any(|word| word.starts_with("virtio-") || word.starts_with("iothread")), "no disk and no channel: {line:?}");
    assert!(line.contains(&"file,id=console,path=/r,,s/console.log".to_string()), "{line:?}");
    assert_eq!(line[line.len() - 8..], ["-kernel", "/boot/vmlinuz", "-append", "console=ttyS0", "-M", "microvm", "-drive", "file=/r,s/x.img"]);

    // A stream is a port of the channels' device, there for a stream alone,
    // and its file is the one it names, wherever that is.
    let mut heavy = read(KERNEL_LEAST);
    heavy.machine.streams = vec![("vmm.capture".into(), PathBuf::from("/tmp/a,b/cell.bin")), ("other".into(), PathBuf::from("/tmp/other.bin"))];
    let line = words(&heavy.kernel_qemu(heavy.kernel.as_ref().unwrap(), &boot));
    let at = line.iter().position(|word| word == "virtio-serial-pci,id=channels").expect("the streams' device");
    assert_eq!(
        line[at - 1..at + 9],
        [
            "-device", "virtio-serial-pci,id=channels",
            "-chardev", "file,id=stream0,path=/tmp/a,,b/cell.bin",
            "-device", "virtserialport,bus=channels.0,chardev=stream0,name=vmm.capture",
            "-chardev", "file,id=stream1,path=/tmp/other.bin",
            "-device", "virtserialport,bus=channels.0,chardev=stream1,name=other",
        ]
    );
    assert_eq!(line[at + 9], "-kernel");
    assert_eq!(heavy.written(), ["console.log"], "and it is no file of the run's folder");
}

#[test]
fn a_closed_network_plans_the_firewall_and_its_proof_and_an_open_one_plans_neither() {
    let closed = read(&least_with("[run]\nnetwork = false")).plan();
    assert_eq!(closed.first.len(), 5, "{:#?}", closed.first);
    assert_eq!(closed.first[0], "sudo cloud-init status --wait >/dev/null; test $? -ne 1");
    assert_eq!(
        closed.first[1],
        "pacman -Q nftables >/dev/null 2>&1 || { sudo pacman -Sy --noconfirm --needed archlinux-keyring && sudo pacman -Su --noconfirm --needed nftables; }"
    );
    assert!(closed.first[2].starts_with("sudo tee /etc/nftables.conf >/dev/null <<'NFT'\nflush ruleset\n"), "{}", closed.first[2]);
    assert!(closed.first[2].ends_with("}\nNFT"), "{}", closed.first[2]);
    assert!(closed.first[2].contains("type filter hook output priority 0; policy drop;"));
    assert!(closed.first[3].contains("mask systemd-time-wait-sync.service") && closed.first[3].contains("enable nftables.service"));
    assert_eq!(closed.first[4], "sudo touch /etc/cloud/cloud-init.disabled");
    assert_eq!(closed.second.len(), 1);
    assert!(closed.second[0].starts_with("said=$(python3 -c 'import socket") && closed.second[0].contains("test \"$said\" = 'errno 1'"));

    // An open guest with nothing to install: cloud-init waited out and
    // turned off about the file's own steps, the second boot the file's alone.
    let open = read(WHOLE);
    assert_eq!(open.packages(), ["git", "base-devel"]);
    let plan = open.plan();
    assert_eq!(plan.first.len(), 5);
    assert!(plan.first[1].starts_with("pacman -Q git base-devel >/dev/null 2>&1 || "));
    assert_eq!(plan.first[2..4], ["echo {digest} | sudo tee /etc/prism-provision", "true"]);
    assert_eq!(plan.first[4], "sudo touch /etc/cloud/cloud-init.disabled");
    assert_eq!(plan.second, ["uname -r"]);
    let bare = read(&least_with("[run]\nnetwork = true")).plan();
    assert_eq!(bare.first, ["sudo cloud-init status --wait >/dev/null; test $? -ne 1", "sudo touch /etc/cloud/cloud-init.disabled"]);
    assert!(bare.second.is_empty());
}

#[test]
fn the_digest_moves_with_what_goes_into_the_image_and_with_nothing_else() {
    let base = read(WHOLE);
    let digest = base.digest(SHA, KEY);
    assert_eq!(digest.len(), 16);
    assert!(digest.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(digest, read(WHOLE).digest(SHA, KEY), "the same file keys the same provision");
    let moved = [
        WHOLE.replace("name = \"whole\"", "name = \"other\""),
        WHOLE.replace("disk = \"30G\"", "disk = \"31G\""),
        WHOLE.replace("\"git\", ", ""),
        WHOLE.replace("\"true\"", "\"false\""),
        WHOLE.replace("\"uname -r\"", "\"uname -a\""),
        WHOLE.replace("network = true", "network = false"),
        WHOLE.replace("name = \"cache\"", "name = \"store\""),
    ];
    for text in &moved {
        assert_ne!(read(text).digest(SHA, KEY), digest, "{text}");
    }
    assert_ne!(base.digest(&SHA.replace('0', "f"), KEY), digest, "another image");
    assert_ne!(base.digest(SHA, &KEY.replace("Prism", "Other")), digest, "another key");
    // A step moved from the first boot to the second is another provision.
    let swapped = WHOLE.replace("\"true\"]", "\"uname -r\"]").replace("rebooted = [\"uname -r\"]", "rebooted = [\"true\"]");
    assert_ne!(read(&swapped).digest(SHA, KEY), digest);
    let kept = [
        WHOLE.replace("memory = \"8G\"", "memory = \"16G\""),
        WHOLE.replace("ports = [\"montauk.log\"]", "ports = []"),
        WHOLE.replace("\"qemu-xhci\"", "\"usb-ehci\""),
        WHOLE.replace("size = \"40G\"", "size = \"80G\""),
        WHOLE.replace("root = true", "root = false"),
        WHOLE.replace("bound = 7200", "bound = 60"),
        WHOLE.replace("into = \"/opt/\"", "into = \"/srv\""),
        WHOLE.replace("\"/abs/tree\"", "\"/abs/other\""),
        WHOLE.replace("keep = [\"/var/tmp/build/\", \"/opt/vector/out\"]\n", ""),
        WHOLE.replace("\"/var/log/pacman.log\"", "\"/var/log/other.log\""),
        WHOLE.replace("host=0000:06:00.1", "host=0000:06:00.3"),
        WHOLE.replace("\"-monitor\", \"unix:{run}/hmp.sock,server=on,wait=off\"", "\"-s\""),
    ];
    for text in &kept {
        assert_eq!(read(text).digest(SHA, KEY), digest, "{text}");
    }
}

#[test]
fn a_boots_qemu_is_kvm_its_disks_one_forwarded_port_its_serial_ports_and_the_port_it_says_up_on() {
    let g = read(WHOLE);
    let kept = [PathBuf::from("/c/cache.qcow2")];
    let boot = Boot { disk: Path::new("/c/run.qcow2"), kept: &kept, keep: None, folder: Path::new("/r"), ssh_port: 2222, ready_fd: 7, seed_port: Some(8000), run: false };
    let want = [
        "qemu-system-x86_64", "-enable-kvm", "-cpu", "host", "-m", "8G", "-smp", "8,sockets=2,cores=4,threads=1",
        "-drive", "file=/c/run.qcow2,if=virtio,format=qcow2",
        "-drive", "file=/c/cache.qcow2,if=virtio,format=qcow2",
        "-nic", "user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:2222-:22",
        "-display", "none", "-vga", "none",
        "-chardev", "file,id=console,path=/r/console.log", "-serial", "chardev:console",
        "-chardev", "file,id=port0,path=/r/montauk.log", "-serial", "chardev:port0",
        "-device", "virtio-serial-pci",
        "-chardev", "socket,id=ready,fd=7",
        "-device", "virtserialport,chardev=ready,name=prism.ready",
        "-no-reboot",
        "-smbios", "type=1,serial=ds=nocloud;s=http://10.0.2.2:8000/",
        "-device", "qemu-xhci", "-qmp", "unix:/r/qmp.sock,server=on,wait=off",
    ];
    assert_eq!(words(&g.qemu(&boot)), want, "a provision's boot takes none of the file's [run] options");

    // A run's boot takes no seed, and the file's [run] options after the
    // machine's own, {run} its folder in each.
    let run = Boot { seed_port: None, run: true, ..boot };
    let line = words(&g.qemu(&run));
    let (seeded, own) = (want.len() - 6, want.len() - 4);
    assert_eq!(line[..seeded], want[..seeded]);
    assert_eq!(line[seeded..seeded + 4], want[own..], "the machine's own first");
    let runs = ["-device", "vfio-pci,host=06:00.0,multifunction=on", "-device", "vfio-pci,host=0000:06:00.1", "-monitor", "unix:/r/hmp.sock,server=on,wait=off"];
    assert_eq!(line[seeded + 4..], runs);
    // The disk a run keeps things on is the last, so each of the file's own
    // is where its steps found it.
    let keeps = words(&g.qemu(&Boot { keep: Some(Path::new("/c/a,b.ext4")), ..run }));
    assert_eq!((&keeps[..12], &keeps[12..14], &keeps[14..]), (&line[..12], &["-drive", "file=/c/a,,b.ext4,if=virtio,format=raw,discard=unmap"].map(String::from)[..], &line[12..]));

    // A machine that names its own display keeps it, as a run that names
    // one does, and a comma in a path is doubled for QEMU's own reader.
    let shown = read(&least_with("[run]\nqemu = [\"-vga\", \"virtio\"]"));
    let (built, ran) = (words(&shown.qemu(&boot)), words(&shown.qemu(&run)));
    assert!(built.windows(2).any(|pair| pair == ["-vga", "none"]) && !built.contains(&"virtio".to_string()), "{built:?}");
    assert_eq!((ran.iter().filter(|word| *word == "-vga").count(), &ran[ran.len() - 2..]), (1, &["-vga".to_string(), "virtio".to_string()][..]), "{ran:?}");
    let own = read(&least_with("qemu = [\"-vga\", \"std\"]"));
    let boot = Boot { disk: Path::new("/c,d/run.qcow2"), kept: &[], keep: None, folder: Path::new("/r,s"), ssh_port: 1, ready_fd: 3, seed_port: None, run: true };
    let line = words(&own.qemu(&boot));
    assert_eq!(line[4..8], ["-m", "2G", "-smp", "2"]);
    assert!(line.contains(&"file=/c,,d/run.qcow2,if=virtio,format=qcow2".to_string()), "{line:?}");
    assert!(line.contains(&"file,id=console,path=/r,,s/console.log".to_string()), "{line:?}");
    assert!(!line.contains(&"-smbios".to_string()), "{line:?}");
    assert_eq!(line.iter().filter(|word| *word == "none").count(), 1, "the display's alone: {line:?}");
    assert_eq!(line[line.len() - 3..], ["-no-reboot", "-vga", "std"]);
    assert_eq!(line.iter().filter(|word| *word == "-vga").count(), 1, "{line:?}");
}

#[test]
fn a_runs_command_reaches_the_guests_shell_one_word_a_word() {
    let root = read(WHOLE);
    let command = ["python3", "tests/run.py", "it's", "a b", ""].map(String::from);
    assert_eq!(
        root.command(&command, Some("/opt/my tree"), "abc1234-dirty"),
        "cd '/opt/my tree' && sudo env A=1 'B=two words' PRISM_VM_GIT=abc1234-dirty python3 tests/run.py 'it'\\''s' 'a b' ''"
    );
    let user = read(LEAST);
    assert_eq!(user.command(&["true".to_string()], None, "unknown"), "env PRISM_VM_GIT=unknown true");
}

#[test]
fn a_tree_lands_under_the_files_folder_or_at_its_own_path_and_is_the_commands_users() {
    let into = read(WHOLE);
    assert_eq!(into.lands(Path::new("/home/tester/vector")).unwrap(), "/opt/vector");
    assert!(into.lands(Path::new("/")).unwrap_err().contains("has no name to land under /opt"));
    assert_eq!(into.unpack("/opt/vector", false), "sudo mkdir -p /opt/vector && sudo tar --no-same-owner -xf - -C /opt/vector");
    let own = read(LEAST);
    let lands = own.lands(Path::new("/home/tester/SYSTEM PROGRAMS/DEMIURGE")).unwrap();
    assert_eq!(lands, "/home/tester/SYSTEM PROGRAMS/DEMIURGE");
    assert_eq!(
        own.unpack(&lands, false),
        "sudo mkdir -p '/home/tester/SYSTEM PROGRAMS/DEMIURGE' && sudo tar --no-same-owner -xf - -C '/home/tester/SYSTEM PROGRAMS/DEMIURGE' && sudo chown -R arch: '/home/tester/SYSTEM PROGRAMS/DEMIURGE'"
    );
    // A lone file's archive holds it by name, so it unpacks beside itself.
    assert_eq!(own.unpack("/srv/app.conf", true), "sudo mkdir -p /srv && sudo tar --no-same-owner -xf - -C /srv && sudo chown arch: /srv/app.conf");
    assert_eq!(own.unpack("/app.conf", true), "sudo mkdir -p / && sudo tar --no-same-owner -xf - -C / && sudo chown arch: /app.conf");
    assert_eq!(guest::holds("/var/tmp/my results"), "sudo test -e '/var/tmp/my results'");
    assert_eq!(guest::pack("/var/tmp/my results"), "sudo tar -C /var/tmp -cf - 'my results'");
    assert_eq!(guest::pack("/results"), "sudo tar -C / -cf - results");
}

#[test]
fn the_seed_carries_the_key_and_the_unit_that_says_the_guest_is_up() {
    let seed = guest::user_data(KEY);
    assert!(seed.starts_with(&format!("#cloud-config\nssh_authorized_keys:\n  - {KEY}\nwrite_files:\n  - path: /etc/systemd/system/prism-ready.service\n    content: |\n      [Unit]\n")), "{seed}");
    for line in [
        "      After=sshd.service dev-virtio\\x2dports-prism.ready.device\n",
        "      BindsTo=dev-virtio\\x2dports-prism.ready.device\n",
        "      ExecStart=/bin/sh -c 'echo up > /dev/virtio-ports/prism.ready'\n",
        "      WantedBy=multi-user.target\nruncmd:\n  - systemctl daemon-reload\n  - systemctl enable prism-ready.service\n  - systemctl start sshd.service\n  - systemctl start prism-ready.service\n",
    ] {
        assert!(seed.contains(line), "{line:?} is not in:\n{seed}");
    }
    assert_eq!(read(WHOLE).meta_data(), "instance-id: prism-whole\nlocal-hostname: whole\n");
    assert_eq!(guest::READY_PORT, "prism.ready");
}

#[test]
fn ssh_reaches_the_guest_by_prisms_key_with_nothing_of_the_users_own() {
    let line = words(&guest::ssh(Path::new("/k/id_ed25519"), 2222, None, false));
    assert_eq!(line[..7], ["ssh", "-F", "/dev/null", "-i", "/k/id_ed25519", "-p", "2222"]);
    for option in ["StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null", "IdentitiesOnly=yes", "BatchMode=yes", "ConnectTimeout=10"] {
        assert!(line.windows(2).any(|pair| pair[0] == "-o" && pair[1] == option), "{option}: {line:?}");
    }
    assert_eq!(line.last().map(String::as_str), Some("arch@127.0.0.1"));
    assert!(!line.contains(&"-R".to_string()), "{line:?}");
    let session = words(&guest::ssh(Path::new("/k/id_ed25519"), 2222, Some(8080), true));
    assert!(session.contains(&"-t".to_string()) && !session.contains(&"BatchMode=yes".to_string()), "{session:?}");
    assert!(session.windows(4).any(|words| words == ["-o", "ExitOnForwardFailure=yes", "-R", "127.0.0.1:8080:127.0.0.1:8080"]), "{session:?}");
}

#[test]
fn two_lists_of_packages_are_apart_by_each_one_in_a_single_list_or_at_two_versions() {
    let before = "git 2.52.0-1\nlinux 7.3.7.arch1-1\nseatd 0.9.3-1\nsystemd 262.2-1\n";
    assert_eq!(guest::packages_apart(before, before), 0);
    assert_eq!(guest::packages_apart("", ""), 0);
    // systemd and linux at another version, seatd gone and make new; the
    // order of a list and a line's own spaces are nothing.
    let after = "make 4.4.1-2\nsystemd 262.3-1\n  linux 7.3.9.arch1-1  \ngit 2.52.0-1\n";
    assert_eq!(guest::packages_apart(before, after), 4);
    assert_eq!(guest::packages_apart(after, before), 4);
    assert_eq!(guest::packages_apart("", after), 4, "against no list, every package is one alone");
    assert_eq!(guest::packages_apart(before, "a line that names\nnoversion\n"), 5, "a line with no version names no package");
}

#[test]
fn a_steps_line_in_the_log_is_its_first_line_cut_where_it_is_long() {
    assert_eq!(guest::said("  sudo tee /etc/x <<'E'\nbody\nE"), "sudo tee /etc/x <<'E'");
    let long = "x".repeat(140);
    assert_eq!(guest::said(&long), format!("{}...", "x".repeat(100)));
}

#[test]
fn memory_reads_as_qemu_reads_it() {
    for (said, bytes) in [("8G", 8u64 << 30), ("8192M", 8 << 30), ("8192", 8 << 30), ("512m", 512 << 20), ("4GiB", 4 << 30), ("1T", 1 << 40), ("2048K", 2 << 20)] {
        assert_eq!(guest::memory_bytes(said), bytes, "{said}");
    }
}
