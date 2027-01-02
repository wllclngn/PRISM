//! A guest's life with stand-ins for what it starts: QEMU, ssh, qemu-img and
//! curl are small programs written into the test's own directory, ahead of
//! the real ones on PATH, so every boot here is PRISM's own code against a
//! machine that says what a guest says. stat is stood in for where PRISM
//! asks a folder's room, so no case turns on what the box has free. git, tar
//! and ssh-keygen are the box's. Each case runs this test binary again as a
//! helper, which is the process that boots.

mod common;

use std::fs;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::booted::{IMAGE, staged};
use common::{as_helper, git, gone, kept, places, printed, qemu_pid, role, runs, said, signal, stand_in};
use prism_core::user::User;
use prism_core::{SIGKILL, SIGTERM, guard, journal};
use prism_vm::boot::{self, Ask, Fault, Sent};
use prism_vm::{guest, recording};

/// A guest with a step for each boot, a further disk and a closed network.
const BUILT: &str = "name = \"built\"\n[image]\ndisk = \"30G\"\npackages = [\"git\"]\nsteps = [\"echo {digest} > /tmp/provision\"]\nrebooted = [\"uname -a\"]\n[machine]\nmemory = \"1G\"\ncpus = 2\n[[disk]]\nname = \"cache\"\nsize = \"4G\"\nkeep = true\n";

/// The names an archive the stand-in ssh was sent holds, in order.
fn archived(dir: &Path, nth: usize) -> Vec<String> {
    let out = Command::new("tar").arg("-tf").arg(dir.join(format!("state/pushed.{nth}.tar"))).output().expect("tar is on PATH");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect();
    names.sort();
    names
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let me = User::invoking().expect("the invoking user");
    let places = places(&dir);
    let g = guest::guest_at(&dir.join("guest.toml"), &me.home).expect("the guest's file holds");
    let fault = |e: Fault| match e {
        Fault::Setup(why) => println!("SETUP {}", why.replace('\n', " | ")),
        Fault::Failed(why) => println!("FAILED {}", why.replace('\n', " | ")),
    };
    match role.as_str() {
        "lacks" => {
            for lack in boot::lacks(&g, &places, &me) {
                println!("LACK {lack}");
            }
        }
        "build" => match boot::build(&g, &places, &me) {
            Ok(built) => println!("BUILT {} {} {}", built.digest, built.kernel, built.fresh),
            Err(e) => fault(e),
        },
        "run" | "drive" => {
            let listed = |key: &str| std::env::var(key).map(|all| all.split('\x1f').map(String::from).collect::<Vec<_>>()).unwrap_or_default();
            let command = listed("PRISM_TEST_CMD");
            let push: Vec<PathBuf> = listed("PRISM_TEST_PUSH").into_iter().map(PathBuf::from).collect();
            let montauk = listed("PRISM_TEST_MONTAUK");
            let out = dir.join("out");
            let reach = std::env::var("PRISM_TEST_REACH").ok().and_then(|port| port.parse().ok());
            let armed: Vec<(String, String)> = listed("PRISM_TEST_ARMED").iter().filter_map(|pair| pair.split_once('=')).map(|(name, value)| (name.into(), value.into())).collect();
            let sent = match Sent::take(&g, &me, &push, &dir.join("sent")) {
                Ok(sent) => sent,
                Err(e) => return fault(e),
            };
            let ask = Ask { command: &command, beside: role == "drive", push: &sent, reach, out: Some(&out), montauk: (!montauk.is_empty()).then_some(&montauk), armed: &armed };
            match boot::run(&g, &places, &me, &ask) {
                Ok(ran) => {
                    let pulled: Vec<String> = ran.pulled.iter().map(|path| path.display().to_string()).collect();
                    println!(
                        "RAN code={:?} signal={:?} sent={:?} timed_out={} guest_down={} held={} folder={} pulled={}",
                        ran.ended.code,
                        ran.ended.signal,
                        ran.ended.sent,
                        ran.timed_out,
                        ran.guest_down,
                        ran.held(),
                        ran.folder.display(),
                        pulled.join(",")
                    );
                    if let Some(journal) = &ran.journal {
                        println!("JOURNAL {}", journal.display());
                    }
                    if let Some(recording) = &ran.recording {
                        println!("RECORDING {}", recording.display());
                    }
                }
                Err(e) => fault(e),
            }
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn a_build_fetches_and_verifies_the_image_and_provisions_over_two_boots_its_record_written_last() {
    let dir = staged("build", BUILT);
    let p = places(&dir);
    let g = guest::guest_of(BUILT, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    let out = printed(as_helper("build", &dir));
    let built: Vec<&str> = said(&out, "BUILT ").split(' ').collect();
    let digest = built[0];
    assert_eq!(built[1..], ["9.9.9-stub", "false"], "{out}");

    // The checksum came first, then the image it names, kept where it holds.
    assert_eq!(kept(&dir, "curl.log"), [format!("{}.SHA256", guest::IMAGE_URL), guest::IMAGE_URL.to_string()]);
    assert_eq!(fs::read(p.image()).unwrap(), IMAGE);
    let sums = fs::read_to_string(p.sums()).unwrap();
    assert_eq!(sums.split_whitespace().next().unwrap(), prism_core::sha256::hex(IMAGE));
    assert_eq!(fs::read_dir(dir.join("cache/image")).unwrap().count(), 2, "nothing half fetched is left");
    let public = fs::read_to_string(p.key().with_extension("pub")).unwrap();
    assert!(public.starts_with("ssh-ed25519 ") && p.key().is_file(), "{public}");
    assert_eq!(digest, g.digest(sums.split_whitespace().next().unwrap(), public.trim()));

    // The disks: An overlay of the image grown to the file's size, and the
    // further disk made beside it.
    let image = p.image().display().to_string();
    let made = p.provisioned(&g).display().to_string();
    assert_eq!(
        kept(&dir, "qemu-img.log"),
        [
            format!("create -q -f qcow2 -b {image} -F qcow2 {made}"),
            format!("resize -q {made} 30G"),
            format!("create -q -f qcow2 {} 4G", p.kept(&g)[0].display()),
        ]
    );

    // Two boots, the seed for the first alone, the further disk on both.
    let boots = kept(&dir, "qemu.argv");
    assert_eq!(boots.len(), 2, "{boots:#?}");
    let seeded = |boot: &String| boot.split('\x1f').any(|word| word.starts_with("type=1,serial=ds=nocloud;s=http://10.0.2.2:"));
    assert!(seeded(&boots[0]) && !seeded(&boots[1]), "{boots:#?}");
    for boot in &boots {
        let drives: Vec<&str> = boot.split('\x1f').filter(|word| word.starts_with("file=")).collect();
        assert_eq!(drives, [format!("file={made},if=virtio,format=qcow2"), format!("file={},if=virtio,format=qcow2", p.kept(&g)[0].display())]);
    }
    let seed = |name: &str| fs::read_to_string(dir.join("state").join(format!("seed.{name}"))).unwrap();
    assert_eq!(seed("meta-data"), "200\ninstance-id: prism-built\nlocal-hostname: built\n");
    assert_eq!(seed("user-data"), format!("200\n{}", guest::user_data(public.trim())));
    assert_eq!((seed("vendor-data").as_str(), seed("network-config").as_str()), ("200\n", "404\n"));

    // The steps, each boot's in order and each boot ended by a poweroff.
    let steps = kept(&dir, "ssh.log");
    let opens: Vec<&str> = steps.iter().map(|step| step.split("\\n").next().unwrap()).collect();
    assert_eq!(
        opens,
        [
            "sudo cloud-init status --wait >/dev/null; test $? -ne 1",
            "pacman -Q git nftables >/dev/null 2>&1 || { sudo pacman -Sy --noconfirm --needed archlinux-keyring && sudo pacman -Su --noconfirm --needed git nftables; }",
            &format!("echo {digest} > /tmp/provision"),
            "sudo tee /etc/nftables.conf >/dev/null <<'NFT'",
            "sudo systemctl mask systemd-time-wait-sync.service >/dev/null 2>&1 && sudo systemctl enable nftables.service >/dev/null 2>&1",
            "sudo touch /etc/cloud/cloud-init.disabled",
            "sudo systemctl poweroff",
            "said=$(python3 -c 'import socket",
            "uname -a",
            "uname -r",
            "pacman -Q",
            "sudo systemctl poweroff",
        ]
    );
    assert_eq!(fs::read_to_string(p.ready(&g)).unwrap(), format!("digest = \"{digest}\"\nkernel = \"9.9.9-stub\"\n"));
    // What the second boot holds is listed beside the record, and a first
    // provision has none before it.
    assert_eq!(fs::read_to_string(p.packages(&g)).unwrap(), "git 2.52.0-1\nlinux 9.9.9.stub-1\n");
    assert!(!p.packages_before(&g).exists());
    assert!(out.lines().any(|line| line.ends_with(&format!("PACKAGES: 2, in {}", p.packages(&g).display()))), "{out}");
    assert!(gone(qemu_pid(&dir)), "the second boot's QEMU ended");
    for boot in ["first", "second"] {
        let logs: Vec<PathBuf> = fs::read_dir(dir.join("tmp/built")).unwrap().flatten().map(|folder| folder.path().join(boot)).collect();
        assert_eq!(logs.len(), 1);
        assert_eq!(fs::read_to_string(logs[0].join(guest::CONSOLE)).unwrap(), "the stand-in's console\n");
        assert!(logs[0].join(guest::QEMU_LOG).is_file());
    }

    // Built from what the file says now: Nothing is fetched and nothing boots.
    let again = printed(as_helper("build", &dir));
    assert_eq!(said(&again, "BUILT "), format!("{digest} 9.9.9-stub true"));
    assert_eq!((kept(&dir, "curl.log").len(), kept(&dir, "qemu.argv").len()), (2, 2));

    // A further disk that is gone, then a file that asks for something
    // else, each make it a provision no run boots.
    let run = || {
        let mut helper = as_helper("run", &dir);
        helper.env("PRISM_TEST_CMD", "true");
        printed(helper)
    };
    fs::remove_file(&p.kept(&g)[0]).unwrap();
    let form = format!("prism vm build {}", dir.join("guest.toml").display());
    assert_eq!(said(&run(), "SETUP "), format!("built's provision is stale, its disk cache is gone: {form}"));
    fs::write(&p.kept(&g)[0], "back").unwrap();
    fs::write(dir.join("guest.toml"), BUILT.replace("[\"git\"]", "[\"git\", \"make\"]")).unwrap();
    let stale = run();
    let why = said(&stale, "SETUP ");
    assert!(why.starts_with(&format!("built's provision is stale, it was built as {digest}, and its file, the image and PRISM's key now make ")), "{why}");
    assert!(why.ends_with(&form), "{why}");
    assert_eq!(kept(&dir, "qemu.argv").len(), 2, "nothing booted");

    // The build that follows replaces the provision over two boots more and
    // leaves the further disk as it found it.
    fs::write(dir.join("state/packages"), "git 2.52.1-1\nlinux 9.9.9.stub-1\nmake 4.4.1-2\n").unwrap();
    let out = printed(as_helper("build", &dir));
    let rebuilt = said(&out, "BUILT ");
    assert!(rebuilt.ends_with(" 9.9.9-stub false") && !rebuilt.starts_with(digest), "{rebuilt}");
    assert_eq!(fs::read_to_string(&p.kept(&g)[0]).unwrap(), "back", "a disk that outlives a provision");
    assert_eq!(kept(&dir, "qemu.argv").len(), 4);
    // The day's upgrade is told from the provision before it by two files:
    // One package at another version and one new.
    assert_eq!(fs::read_to_string(p.packages_before(&g)).unwrap(), "git 2.52.0-1\nlinux 9.9.9.stub-1\n");
    assert_eq!(fs::read_to_string(p.packages(&g)).unwrap(), "git 2.52.1-1\nlinux 9.9.9.stub-1\nmake 4.4.1-2\n");
    let told = format!("PACKAGES: 3, in {}; 2 differ from the provision before it, {}", p.packages(&g).display(), p.packages_before(&g).display());
    assert!(out.lines().any(|line| line.ends_with(&told)), "{out}");
}

#[test]
fn an_image_that_does_not_match_its_checksum_is_discarded_and_nothing_boots() {
    let dir = staged("mismatch", BUILT);
    fs::write(dir.join("state/sums"), format!("{}  {}\n", "0".repeat(64), guest::IMAGE_FILE)).unwrap();
    let out = printed(as_helper("build", &dir));
    assert_eq!(said(&out, "SETUP "), format!("the image {} sent does not match its checksum: It is discarded", guest::IMAGE_URL));
    assert_eq!(fs::read_dir(dir.join("cache/image")).unwrap().count(), 0, "neither the image nor its checksum is kept");
    assert!(kept(&dir, "qemu.argv").is_empty() && kept(&dir, "qemu-img.log").is_empty());

    // A checksum that names none is refused before the image is asked for.
    fs::write(dir.join("state/sums"), "<html>not found</html>\n").unwrap();
    let out = printed(as_helper("build", &dir));
    assert!(said(&out, "SETUP ").ends_with(".SHA256 names no checksum, and an image that cannot be checked is not used"), "{out}");
    assert_eq!(kept(&dir, "curl.log").len(), 3, "the image was not asked for again");
}

#[test]
fn a_step_that_fails_fails_the_build_and_leaves_no_provision_to_boot() {
    let dir = staged("step", BUILT);
    fs::write(dir.join("state/fail-step"), "/tmp/provision").unwrap();
    let out = printed(as_helper("build", &dir));
    let why = said(&out, "FAILED ");
    assert!(why.starts_with("a step exited 7: echo ") && why.ends_with(" > /tmp/provision"), "{why}");
    assert!(out.lines().any(|line| line == "the step's own complaint"), "the step's lines are in the log:\n{out}");
    assert!(gone(qemu_pid(&dir)), "the boot's QEMU is stopped");
    let p = places(&dir);
    let g = guest::guest_of(BUILT, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    assert!(!p.ready(&g).exists() && !p.packages(&g).exists(), "no record, and no list of what it never came to hold");
    let mut run = as_helper("run", &dir);
    run.env("PRISM_TEST_CMD", "true");
    let form = format!("prism vm build {}", dir.join("guest.toml").display());
    assert_eq!(said(&printed(run), "SETUP "), format!("built has no finished provision: {form}"));
    assert_eq!(kept(&dir, "qemu.argv").len(), 1, "the failed boot alone");
}

/// A guest whose command starts as root under /opt, with one tree of the
/// file's own to push and two paths to bring back.
const RUN: &str = "name = \"ran\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 2\nports = [\"stream.log\"]\n[run]\nroot = true\ninto = \"/opt\"\nenv = { K = \"v\" }\npush = [\"tree\"]\npull = [\"/var/tmp/results\", \"/var/tmp/absent\"]\nqemu = [\"-device\", \"qemu-xhci\", \"-monitor\", \"unix:{run}/hmp.sock,server=on,wait=off\"]\n";

/// `dir` with its guest built and a checkout to push: One file committed,
/// one committed and since removed, one new and one git ignores.
fn built_with_a_tree(dir: &Path) -> String {
    printed(as_helper("build", dir));
    let tree = dir.join("tree");
    fs::create_dir_all(tree.join("sub")).unwrap();
    fs::create_dir_all(tree.join("build")).unwrap();
    fs::write(tree.join(".gitignore"), "build/\n").unwrap();
    fs::write(tree.join("a.txt"), "a\n").unwrap();
    fs::write(tree.join("sub/b.txt"), "b\n").unwrap();
    fs::write(tree.join("gone.txt"), "gone\n").unwrap();
    fs::write(tree.join("build/out.o"), "object\n").unwrap();
    git(&tree, &["init", "-q"]);
    git(&tree, &["add", "-A"]);
    git(&tree, &["commit", "-q", "-m", "first"]);
    fs::remove_file(tree.join("gone.txt")).unwrap();
    fs::write(tree.join("new.txt"), "new\n").unwrap();
    git(&tree, &["rev-parse", "--short", "HEAD"])
}

#[test]
fn a_run_boots_a_fresh_overlay_pushes_what_git_sees_runs_the_command_and_brings_back_what_the_file_names() {
    let dir = staged("run", RUN);
    let commit = built_with_a_tree(&dir);
    let p = places(&dir);
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    fs::create_dir_all(dir.join("extra")).unwrap();
    fs::write(dir.join("extra/x.txt"), "x\n").unwrap();
    fs::write(dir.join("lone.conf"), "lone\n").unwrap();
    fs::create_dir_all(dir.join("state/guest/var/tmp/results")).unwrap();
    fs::write(dir.join("state/guest/var/tmp/results/r.txt"), "a result\n").unwrap();
    fs::write(dir.join("state/exit"), "3").unwrap();
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    let boots = kept(&dir, "qemu.argv").len();

    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "python3\x1ftests/run.py\x1fsuite").env("PRISM_TEST_PUSH", format!("{}\x1f{}", dir.join("extra").display(), dir.join("lone.conf").display()));
    let out = printed(helper);
    let ran = said(&out, "RAN ");
    let folder = dir.join("out");
    assert_eq!(
        ran,
        format!(
            "code=Some(3) signal=None sent=None timed_out=false guest_down=false held=false folder={0} pulled={0}/results",
            folder.display()
        )
    );
    // The command's lines, both its streams, as it printed them.
    let lines: Vec<&str> = out.lines().collect();
    assert!(lines.contains(&"line one from the guest") && lines.contains(&"line two, on its stderr"), "{out}");
    assert_eq!(fs::read_to_string(folder.join("results/r.txt")).unwrap(), "a result\n");
    assert!(lines.iter().any(|line| line.ends_with("nothing at /var/tmp/absent in the guest")), "{out}");
    // The command did not hold, so the guest's journal is kept with it.
    assert_eq!(said(&out, "JOURNAL "), folder.join(guest::JOURNAL_FILE).display().to_string());
    assert_eq!(fs::read_to_string(folder.join(guest::JOURNAL_FILE)).unwrap(), "Dec 22 01:00:00.000001 ran seatd[311]: Could not bind socket: Read-only file system\n");

    // What reached the guest, in order: The firewall's proof before any
    // tree, each tree where it lands, the command, what comes back, the
    // journal of a run that failed and the poweroff.
    let steps = kept(&dir, "ssh.log");
    let opens: Vec<&str> = steps.iter().map(|step| step.split("\\n").next().unwrap()).collect();
    assert_eq!(
        opens,
        [
            "python3 -c 'import socket",
            "sudo mkdir -p /opt/tree && sudo tar --no-same-owner -xf - -C /opt/tree",
            "sudo mkdir -p /opt/extra && sudo tar --no-same-owner -xf - -C /opt/extra",
            "sudo mkdir -p /opt && sudo tar --no-same-owner -xf - -C /opt",
            &format!("cd /opt/tree && sudo env K=v PRISM_VM_GIT={commit}-dirty python3 tests/run.py suite"),
            "sudo test -e /var/tmp/results",
            "sudo tar -C /var/tmp -cf - results",
            "sudo test -e /var/tmp/absent",
            guest::JOURNAL,
            "sudo systemctl poweroff",
        ]
    );
    // The checkout as git sees it, the folder whole and the file alone.
    assert_eq!(archived(&dir, 0), [".gitignore", "a.txt", "new.txt", "sub/b.txt"]);
    assert_eq!(archived(&dir, 1), ["./", "./x.txt"]);
    assert_eq!(archived(&dir, 2), ["lone.conf"]);

    // One boot, of an overlay of the provision that is gone again, the
    // console and the file's serial port in the run's folder.
    let all = kept(&dir, "qemu.argv");
    assert_eq!(all.len(), boots + 1);
    let boot: Vec<&str> = all[boots].split('\x1f').collect();
    let overlay = p.overlay(&g);
    assert!(boot.contains(&format!("file={},if=virtio,format=qcow2", overlay.display()).as_str()), "{boot:#?}");
    assert!(boot.contains(&format!("file,id=port0,path={}/stream.log", folder.display()).as_str()), "{boot:#?}");
    assert!(!boot.iter().any(|word| word.starts_with("type=1,serial=")), "a run takes no seed");
    // The file's [run] options go to the run's boot alone, last, {run} its
    // folder: Neither boot of the build before it took one.
    let own = format!("unix:{}/hmp.sock,server=on,wait=off", folder.display());
    assert_eq!(boot[boot.len() - 4..], ["-device", "qemu-xhci", "-monitor", own.as_str()], "{boot:#?}");
    assert!(!all[..boots].iter().any(|built| built.contains("qemu-xhci") || built.contains("hmp.sock")), "{all:#?}");
    let made = format!("create -q -f qcow2 -b {} -F qcow2 {}", p.provisioned(&g).display(), overlay.display());
    assert_eq!(kept(&dir, "qemu-img.log").last(), Some(&made));
    assert!(!overlay.exists(), "the overlay is removed");
    assert!(gone(qemu_pid(&dir)), "QEMU ended");
    assert_eq!(fs::read_to_string(folder.join(guest::CONSOLE)).unwrap(), "the stand-in's console\n");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).map(Iterator::count).unwrap_or(0), 0, "the journal is closed");
}

/// A hook of git's names its own repository in the environment of all it
/// starts, a suite's guest among it: The tree that goes in is still the one
/// the file names, at that tree's commit.
#[test]
fn a_run_under_a_hook_of_another_repository_pushes_its_own_tree() {
    let dir = staged("hook", RUN);
    let commit = built_with_a_tree(&dir);
    let other = dir.join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("theirs.txt"), "theirs\n").unwrap();
    git(&other, &["init", "-q"]);
    git(&other, &["add", "-A"]);
    git(&other, &["commit", "-q", "-m", "theirs"]);

    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true").env("GIT_DIR", other.join(".git")).env("GIT_INDEX_FILE", other.join(".git/index")).env("GIT_WORK_TREE", &other);
    let out = printed(helper);
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    assert_eq!(archived(&dir, 0), [".gitignore", "a.txt", "new.txt", "sub/b.txt"]);
    let command = format!("cd /opt/tree && sudo env K=v PRISM_VM_GIT={commit}-dirty true");
    let steps = kept(&dir, "ssh.log");
    assert!(steps.contains(&command), "{steps:#?}");
}

/// A guest whose run gives it a PCI device no box has.
const GIVEN: &str = "name = \"given\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 2\n[run]\nqemu = [\"-device\", \"vfio-pci,host=ffff:ff:1f.7\"]\n";

#[test]
fn a_run_that_gives_its_guest_a_device_the_box_cannot_hand_over_boots_nothing_and_its_build_is_held_to_none_of_it() {
    let dir = staged("given", GIVEN);
    let built = printed(as_helper("build", &dir));
    assert!(said(&built, "BUILT ").ends_with(" 9.9.9-stub false"), "{built}");
    let boots = kept(&dir, "qemu.argv");
    assert_eq!(boots.len(), 2, "{boots:#?}");
    assert!(!boots.iter().any(|boot| boot.contains("vfio-pci")), "a build's boots take none of the run's options: {boots:#?}");
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true");
    let out = printed(helper);
    let why = said(&out, "SETUP ");
    assert!(why.starts_with("this box cannot boot given: | "), "{why}");
    assert!(why.contains("the box has no PCI device ffff:ff:1f.7: Name it by its address as lspci -D prints it"), "{why}");
    assert_eq!(kept(&dir, "qemu.argv").len(), 2, "nothing booted");
    assert!(!places(&dir).overlay(&guest::guest_of(GIVEN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap()).exists(), "and no overlay was made");
}

/// The guest's tar exits 1 where a file changed as it read it, as one a
/// guest is still writing does, and 2 where something did not come.
#[test]
fn what_a_guest_is_still_writing_comes_back_and_what_did_not_come_is_said() {
    let dir = staged("changing", RUN);
    built_with_a_tree(&dir);
    fs::create_dir_all(dir.join("state/guest/var/tmp/results")).unwrap();
    fs::write(dir.join("state/guest/var/tmp/results/r.txt"), "a result\n").unwrap();
    let folder = dir.join("out");
    let run = || {
        let mut helper = as_helper("run", &dir);
        helper.env("PRISM_TEST_CMD", "true");
        printed(helper)
    };

    fs::write(dir.join("state/pack-exit"), "1").unwrap();
    let out = run();
    assert!(said(&out, "RAN ").ends_with(&format!("pulled={}/results", folder.display())), "{out}");
    let warned = format!("[WARN]   /var/tmp/results came back to {}/results, a file in it changing as it was read", folder.display());
    assert!(out.lines().any(|line| line.ends_with(&warned)), "{out}");
    assert_eq!(fs::read_to_string(folder.join("results/r.txt")).unwrap(), "a result\n");

    fs::write(dir.join("state/pack-exit"), "2").unwrap();
    let out = run();
    assert!(said(&out, "RAN ").ends_with(" pulled="), "{out}");
    assert!(out.lines().any(|line| line.contains("[WARN]   /var/tmp/results did not come back: ssh exited 2, and tar ")), "{out}");
    // Neither fails the run, whose verdict is its command's.
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    // A command that held leaves its guest's journal with the guest.
    assert!(!out.lines().any(|line| line.starts_with("JOURNAL ")) && !folder.join(guest::JOURNAL_FILE).exists(), "{out}");
    assert!(!kept(&dir, "ssh.log").iter().any(|step| step.contains("journalctl")));
}

#[test]
fn a_provision_with_no_list_beside_it_is_listed_at_its_next_run_ahead_of_all_else() {
    let dir = staged("unlisted", RUN);
    built_with_a_tree(&dir);
    let p = places(&dir);
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    let run = || {
        let mut helper = as_helper("run", &dir);
        helper.env("PRISM_TEST_CMD", "true");
        printed(helper)
    };
    let first = || kept(&dir, "ssh.log").first().cloned().unwrap_or_default();

    // One that has its list is asked nothing: The firewall's proof is first.
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    run();
    assert!(first().starts_with("python3 -c 'import socket"), "{}", first());

    // As one built before PRISM kept them: Listed off the fresh overlay,
    // which holds what its provision does, and with none before it.
    fs::remove_file(p.packages(&g)).unwrap();
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    let out = run();
    assert_eq!(first(), "pacman -Q");
    assert_eq!(fs::read_to_string(p.packages(&g)).unwrap(), "git 2.52.0-1\nlinux 9.9.9.stub-1\n");
    assert!(!p.packages_before(&g).exists());
    assert!(out.lines().any(|line| line.ends_with(&format!("PACKAGES: 2, in {}", p.packages(&g).display()))), "{out}");
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");

    // A list that is not made fails no run.
    fs::remove_file(p.packages(&g)).unwrap();
    fs::write(dir.join("state/fail-step"), "pacman -Q").unwrap();
    let out = run();
    assert!(out.lines().any(|line| line.contains("[WARN]   the provision's packages are not listed: the guest did not answer pacman -Q: ssh exited 7")), "{out}");
    assert!(said(&out, "RAN ").starts_with("code=Some(0) ") && !p.packages(&g).exists(), "{out}");
}

/// A port of the box's is the command's own to reach: No other session with
/// the guest has it. Where the guest holds a port of that number, the run
/// ends with ssh's word and no command started.
#[test]
fn a_command_that_reaches_a_port_of_the_boxs_does_not_start_where_the_guests_own_is_taken() {
    let dir = staged("reach", RUN);
    built_with_a_tree(&dir);
    let run = || {
        let mut helper = as_helper("run", &dir);
        helper.env("PRISM_TEST_CMD", "make").env("PRISM_TEST_REACH", "8080");
        printed(helper)
    };
    let out = run();
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    assert!(out.contains("[INFO]   REACHES: port 8080 of this box, at the guest's own 127.0.0.1:8080"), "{out}");
    assert_eq!(kept(&dir, "reach.log"), ["127.0.0.1:8080:127.0.0.1:8080 true", "127.0.0.1:8080:127.0.0.1:8080 cd"]);

    for log in ["reach.log", "ssh.log"] {
        fs::remove_file(dir.join("state").join(log)).unwrap();
    }
    fs::write(dir.join("state/fail-step"), "true").unwrap();
    assert_eq!(said(&run(), "FAILED "), "port 8080 of this box cannot be had in the guest: ssh exited 7: the step's own complaint");
    assert_eq!(kept(&dir, "reach.log").len(), 1);
    assert_eq!(kept(&dir, "ssh.log").last().map(String::as_str), Some("sudo systemctl poweroff"));
}

#[test]
fn a_journal_cut_short_is_kept_for_what_came_and_one_that_did_not_come_fails_no_run() {
    let dir = staged("journal", RUN);
    built_with_a_tree(&dir);
    fs::write(dir.join("state/exit"), "3").unwrap();
    let kept_in = dir.join("out").join(guest::JOURNAL_FILE);
    let run = || {
        let mut helper = as_helper("run", &dir);
        helper.env("PRISM_TEST_CMD", "true");
        printed(helper)
    };

    // The one a run before it left in the folder is not added to.
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(&kept_in, "an older run's\n").unwrap();
    fs::write(dir.join("state/journal"), "a line\nand the line ssh ended on\n").unwrap();
    fs::write(dir.join("state/journal-exit"), "255").unwrap();
    let out = run();
    assert_eq!(said(&out, "JOURNAL "), kept_in.display().to_string());
    assert_eq!(fs::read_to_string(&kept_in).unwrap(), "a line\nand the line ssh ended on\n");
    let short = format!("[WARN]   the guest's journal came back cut short, ssh exited 255: {}", kept_in.display());
    assert!(out.lines().any(|line| line.ends_with(&short)), "{out}");

    fs::write(dir.join("state/journal"), "").unwrap();
    let out = run();
    assert!(out.lines().any(|line| line.ends_with("[WARN]   the guest's journal did not come back: ssh exited 255")), "{out}");
    assert!(!out.lines().any(|line| line.starts_with("JOURNAL ")) && !kept_in.exists(), "{out}");
    assert!(said(&out, "RAN ").starts_with("code=Some(3) signal=None sent=None timed_out=false guest_down=false held=false "), "the run's verdict is its command's: {out}");
}

#[test]
fn a_command_past_its_bound_is_stopped_and_told_from_one_that_failed() {
    let dir = staged("bound", &RUN.replace("root = true", "root = true\nbound = 1"));
    built_with_a_tree(&dir);
    fs::create_dir_all(dir.join("state/guest/var/tmp/results")).unwrap();
    fs::write(dir.join("state/guest/var/tmp/results/r.txt"), "a result\n").unwrap();
    fs::write(dir.join("state/sleep"), "60").unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true");
    let began = Instant::now();
    let out = printed(helper);
    assert!(began.elapsed() < Duration::from_secs(30), "stopped at its bound, not at its end");
    let ran = said(&out, "RAN ");
    assert!(ran.starts_with(&format!("code=None signal=Some({SIGTERM}) sent=Some({SIGTERM}) timed_out=true guest_down=false held=false ")), "{ran}");
    // What the file names still comes back, the guest's journal with it,
    // and the guest is powered off.
    assert!(ran.ends_with(&format!("pulled={}", dir.join("out/results").display())), "{ran}");
    assert_eq!(fs::read_to_string(dir.join("out/results/r.txt")).unwrap(), "a result\n");
    assert_eq!(said(&out, "JOURNAL "), dir.join("out").join(guest::JOURNAL_FILE).display().to_string());
    assert_eq!(kept(&dir, "ssh.log").last().map(String::as_str), Some("sudo systemctl poweroff"));
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    assert!(!places(&dir).overlay(&g).exists() && gone(qemu_pid(&dir)));
}

#[test]
fn a_command_on_the_host_is_handed_the_guests_doors() {
    let dir = staged("drive", &RUN.replace("root = true\n", ""));
    let commit = built_with_a_tree(&dir);
    let mut helper = as_helper("drive", &dir);
    let script = "echo \"DOORS $PRISM_VM_SSH_PORT $PRISM_VM_SSH_KEY $PRISM_VM_SSH_USER $PRISM_VM_RUN $PRISM_VM_GIT\"; exit 4";
    helper.env("PRISM_TEST_CMD", format!("sh\x1f-c\x1f{script}"));
    let out = printed(helper);
    assert!(said(&out, "RAN ").starts_with("code=Some(4) signal=None sent=None timed_out=false guest_down=false held=false "), "{out}");
    let boot = kept(&dir, "qemu.argv").pop().unwrap();
    let port = boot.split('\x1f').find_map(|word| word.strip_prefix("user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:")?.strip_suffix("-:22")).expect("the forwarded port").to_string();
    assert_eq!(
        said(&out, "DOORS "),
        format!("{port} {} arch {} {commit}-dirty", dir.join("cache/id_ed25519").display(), dir.join("out").display())
    );
    // The tree went in as the image's own user's, and nothing ran inside.
    let steps = kept(&dir, "ssh.log");
    assert!(steps.contains(&"sudo mkdir -p /opt/tree && sudo tar --no-same-owner -xf - -C /opt/tree && sudo chown -R arch: /opt/tree".to_string()), "{steps:#?}");
    assert!(!steps.iter().any(|step| step.starts_with("cd ")), "{steps:#?}");
    // The command failed on the host, and the journal kept is the guest's.
    assert!(steps.contains(&guest::JOURNAL.to_string()), "{steps:#?}");
    assert_eq!(said(&out, "JOURNAL "), dir.join("out").join(guest::JOURNAL_FILE).display().to_string());
}

/// `dir`'s guest built, and a run in it under a montauk of the case's own.
fn recorded(dir: &Path, plays: &str) -> String {
    built_with_a_tree(dir);
    stand_in(dir, "montauk", "#!/bin/sh\nexit 0\n");
    fs::write(dir.join("state/montauk"), plays).unwrap();
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    let mut helper = as_helper("run", dir);
    helper.env("PRISM_TEST_CMD", "make\x1ftest").env("PRISM_TEST_MONTAUK", "--trace\x1fmake,the shell\x1f--trace-syscall-set");
    printed(helper)
}

/// montauk goes in ahead of the command and is at work before it starts, is
/// stopped once it has ended, and its capture comes back beside what it
/// printed. The run's verdict stays its command's.
#[test]
fn a_command_is_recorded_in_its_guest_by_the_boxs_own_montauk() {
    let dir = staged("recorded", RUN);
    let out = recorded(&dir, "attaches");
    let folder = dir.join("out");
    assert!(said(&out, "RAN ").starts_with("code=Some(0) signal=None sent=None timed_out=false guest_down=false held=true "), "{out}");
    assert_eq!(said(&out, "RECORDING "), folder.join(recording::CAPTURE).display().to_string());
    assert_eq!(fs::read_to_string(folder.join(recording::CAPTURE)).unwrap(), "a capture\n");
    assert_eq!(fs::read_to_string(folder.join(recording::LOG)).unwrap(), "the stand-in traces\n[01:00:00] [INFO]   eBPF trace attached (pattern: make)\n");
    assert_eq!(archived(&dir, 1), ["montauk"], "the binary alone, under no folder of the host's");

    let steps = kept(&dir, "ssh.log");
    let at = |opens: &str| {
        let found: Vec<usize> = (0..steps.len()).filter(|i| steps[*i].starts_with(opens)).collect();
        assert_eq!(found.len(), 1, "{opens}: {steps:#?}");
        found[0]
    };
    let own = "echo $$ >/var/tmp/prism-montauk/pid; exec /var/tmp/prism-montauk/montauk --trace '\\''make,the shell'\\'' --trace-syscall-set --trace-out /var/tmp/prism-montauk/events.bin";
    let order = [
        at("sudo mkdir -p /opt/tree "),
        at("sudo mkdir -p /var/tmp/prism-montauk && sudo tar --no-same-owner -xf - -C /var/tmp/prism-montauk"),
        at(&format!("sudo env sh -c '{own}'")),
        at("cd /opt/tree && sudo env "),
        at("sudo kill -INT $(cat /var/tmp/prism-montauk/pid)"),
        at("sudo tar -C /var/tmp/prism-montauk -cf - events.bin"),
        at("sudo test -e /var/tmp/results"),
        at("sudo systemctl poweroff"),
    ];
    assert!(order.is_sorted_by(|a, b| a < b), "{order:?}: {steps:#?}");
    // montauk's own word that it attached is all the wait reads: No session
    // beside montauk's asks the guest for it.
    assert!(!steps.iter().any(|step| step.starts_with("python3 -c 'import ctypes")), "{steps:#?}");
    assert!(gone(qemu_pid(&dir)));
}

/// What a run arms reaches the guest's montauk in its environment, each
/// value one word to the guest's shell.
#[test]
fn a_recording_takes_what_the_run_arms_in_its_environment() {
    let dir = staged("recorded-armed", RUN);
    built_with_a_tree(&dir);
    stand_in(&dir, "montauk", "#!/bin/sh\nexit 0\n");
    fs::write(dir.join("state/montauk"), "attaches").unwrap();
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "make").env("PRISM_TEST_MONTAUK", "--trace\x1fmake").env("PRISM_TEST_ARMED", "MONTAUK_SCX_DSQ=1\x1fA_WORD=two words");
    let out = printed(helper);
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    let steps = kept(&dir, "ssh.log");
    let started: Vec<&String> = steps.iter().filter(|step| step.starts_with("sudo env MONTAUK_SCX_DSQ=1 A_WORD='two words' sh -c '")).collect();
    assert_eq!(started.len(), 1, "{steps:#?}");
}

/// A montauk that does not attach is no recording, and the command does not
/// start without one. One that ends ahead of the command, or could not write
/// all it held, leaves what it had written, and is told of.
#[test]
fn a_montauk_that_does_not_attach_ends_the_run_ahead_of_its_command_and_one_cut_short_is_said() {
    let dir = staged("montauk-refuses", RUN);
    let out = recorded(&dir, "refuses");
    let why = "montauk exited 1 before it attached: [ERROR]  the stand-in cannot trace here";
    assert_eq!(said(&out, "FAILED "), format!("{why}; what it said is {}", dir.join("out").join(recording::LOG).display()));
    let steps = kept(&dir, "ssh.log");
    assert!(!steps.iter().any(|step| step.starts_with("cd ")), "{steps:#?}");
    assert_eq!(steps.last().map(String::as_str), Some("sudo systemctl poweroff"));
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    assert!(!places(&dir).overlay(&g).exists() && gone(qemu_pid(&dir)));

    let dir = staged("montauk-ends", RUN);
    fs::create_dir_all(dir.join("state")).unwrap();
    fs::write(dir.join("state/sleep"), "0.5").unwrap();
    let out = recorded(&dir, "ends");
    let folder = dir.join("out");
    let warned = format!("[WARN]   montauk exited 1 ahead of the command's end, so its capture stops there: {}", folder.join(recording::LOG).display());
    assert!(out.lines().any(|line| line.ends_with(&warned)), "{out}");
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    assert_eq!(said(&out, "RECORDING "), folder.join(recording::CAPTURE).display().to_string());
    assert!(!kept(&dir, "ssh.log").iter().any(|step| step.starts_with("sudo kill ")));

    let dir = staged("montauk-cut", RUN);
    let out = recorded(&dir, "cut");
    let folder = dir.join("out");
    let warned = format!("[WARN]   montauk exited 2 on its stop, so its capture is not whole: {}", folder.join(recording::LOG).display());
    assert!(out.lines().any(|line| line.ends_with(&warned)), "{out}");
    assert!(said(&out, "RAN ").starts_with("code=Some(0) "), "{out}");
    assert_eq!(said(&out, "RECORDING "), folder.join(recording::CAPTURE).display().to_string());
}

#[test]
fn what_records_no_command_is_refused_before_anything_boots() {
    let refused = |words: &[&str]| recording::words_refusal(&words.iter().map(|word| word.to_string()).collect::<Vec<_>>());
    assert_eq!(refused(&["--trace", "make", "--trace-syscall-set"]), None);
    assert_eq!(refused(&["--trace=make"]), None);
    assert_eq!(refused(&["--sched-detail"]).unwrap(), "--montauk takes montauk's own words for a trace, --trace PATTERN among them");
    assert_eq!(refused(&["--trace-classes", "io"]).unwrap(), "--montauk takes montauk's own words for a trace, --trace PATTERN among them");
    for out in [&["--trace", "make", "--trace-out", "x"][..], &["--trace", "make", "--trace-out=x"]] {
        assert_eq!(refused(out).unwrap(), "--montauk takes no --trace-out: The capture comes back as events.bin in the run's folder");
    }
}

#[test]
fn a_qemu_that_ends_before_the_guest_is_up_fails_the_boot_with_its_last_line_and_leaves_no_overlay() {
    let dir = staged("dies", RUN);
    built_with_a_tree(&dir);
    fs::write(dir.join("state/qemu-dies"), "").unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true");
    let out = printed(helper);
    let console = dir.join("out").join(guest::CONSOLE);
    assert_eq!(
        said(&out, "FAILED "),
        format!("QEMU exited 1 before the guest was up: qemu-system-x86_64: the stand-in cannot open its disk; its console is {}", console.display())
    );
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    assert!(!places(&dir).overlay(&g).exists(), "the overlay is removed");

    // A QEMU whose port closes a moment before its exit ended by itself too,
    // and no stop of PRISM's is told as its end.
    fs::remove_file(dir.join("state/qemu-dies")).unwrap();
    fs::write(dir.join("state/qemu-lingers"), "").unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true");
    let out = printed(helper);
    assert_eq!(
        said(&out, "FAILED "),
        format!("QEMU exited 1 before the guest was up: qemu-system-x86_64: the stand-in refuses an option; its console is {}", console.display())
    );
    assert!(!places(&dir).overlay(&g).exists(), "the overlay is removed");
}

#[test]
fn a_firewall_that_refuses_nothing_ends_the_run_before_a_tree_goes_in() {
    let dir = staged("open", RUN);
    built_with_a_tree(&dir);
    fs::write(dir.join("state/probe"), "sent").unwrap();
    fs::remove_file(dir.join("state/ssh.log")).unwrap();
    let mut helper = as_helper("run", &dir);
    helper.env("PRISM_TEST_CMD", "true");
    let out = printed(helper);
    assert!(said(&out, "FAILED ").starts_with("the guest's firewall is not up (sent): prism vm build "), "{out}");
    let steps = kept(&dir, "ssh.log");
    assert_eq!(steps.len(), 2, "the proof and the poweroff alone: {steps:#?}");
    assert_eq!(steps[1], "sudo systemctl poweroff");
}

/// A run stopped while its guest boots: The helper's pid, the stand-in
/// QEMU's and the overlay, once all three are there.
fn booting(dir: &Path) -> (std::process::Child, u32, PathBuf) {
    built_with_a_tree(dir);
    fs::write(dir.join("state/never-up"), "").unwrap();
    fs::remove_file(dir.join("state/qemu.pid")).unwrap();
    let mut helper = as_helper("run", dir);
    helper.env("PRISM_TEST_CMD", "true").stdout(Stdio::piped());
    let helper = helper.spawn().unwrap();
    let qemu = qemu_pid(dir);
    let g = guest::guest_of(RUN, &dir.join("guest.toml"), Path::new("/home/tester")).unwrap();
    let overlay = places(dir).overlay(&g);
    assert!(runs(qemu) && overlay.is_file(), "the guest is booting");
    (helper, qemu, overlay)
}

#[test]
fn a_prism_stopped_mid_boot_leaves_no_qemu_and_no_overlay() {
    let dir = staged("stopped", RUN);
    let (mut helper, qemu, overlay) = booting(&dir);
    signal(helper.id(), "TERM");
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGTERM), "it dies by the signal, its cleanup run");
    assert!(gone(qemu), "QEMU is ended");
    assert!(!overlay.exists(), "the overlay is removed");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).map(Iterator::count).unwrap_or(0), 0, "the journal is closed");
}

#[test]
fn a_prism_killed_mid_boot_is_cleaned_up_after_by_its_watcher() {
    let dir = staged("killed", RUN);
    let (mut helper, qemu, overlay) = booting(&dir);
    helper.kill().unwrap();
    assert_eq!(helper.wait().unwrap().signal(), Some(SIGKILL));
    // The watcher holds the helper's stdout until it has cleaned up.
    let mut rest = String::new();
    helper.stdout.take().unwrap().read_to_string(&mut rest).unwrap();
    assert!(rest.contains(&format!("PRISM {} ended without its cleanup: Cleaning up after it", helper.id())), "{rest}");
    assert!(rest.contains("qemu-system-x86_64 was left running: Ending "), "{rest}");
    assert!(rest.contains(&format!("the run's overlay: rm -f {}", overlay.display())), "{rest}");
    assert!(gone(qemu), "QEMU is ended");
    assert!(!overlay.exists(), "the overlay is removed");
    assert_eq!(fs::read_dir(dir.join("prism/runs")).unwrap().count(), 0, "the journal is removed");
}

#[test]
fn a_box_without_the_tools_names_each_with_its_package() {
    let dir = staged("lacks", &format!("{RUN}keep = [\"/var/tmp/build\"]\n"));
    let mut helper = as_helper("lacks", &dir);
    helper.env("PATH", dir.join("nowhere"));
    let out = printed(helper);
    let lacks: Vec<&str> = out.lines().filter_map(|line| line.strip_prefix("LACK ")).collect();
    for (tool, package) in [
        ("qemu-system-x86_64", "qemu-system-x86"),
        ("qemu-img", "qemu-img"),
        ("ssh", "openssh"),
        ("ssh-keygen", "openssh"),
        ("curl", "curl"),
        ("git", "git"),
        ("tar", "tar"),
        ("mkfs.ext4", "e2fsprogs"),
    ] {
        let line = format!("{tool} is not on PATH: Install it, Arch's package being {package}");
        assert!(lacks.contains(&line.as_str()), "{line:?} is not among {lacks:#?}");
    }
}

#[test]
fn a_box_short_of_room_under_its_cache_says_what_is_free_and_what_wants_more() {
    let dir = staged("room", RUN);
    let p = places(&dir);
    let short = |free: &str| -> Vec<String> {
        fs::write(dir.join("state/rooms"), format!("/ {free} ext2/ext3\n")).unwrap();
        let out = printed(as_helper("lacks", &dir));
        out.lines().filter_map(|line| line.strip_prefix("LACK ")).filter(|lack| lack.contains(" is free under ")).map(String::from).collect()
    };
    // With no provision, the image and its provision are still to come.
    assert!(short("10").is_empty(), "room for both is no lack");
    assert_eq!(short("9.8"), [format!("9.8 GiB is free under {}, and the image and its provision wants 10: Free the rest", p.cache.display())]);
    // Built, a run takes its overlay alone.
    fs::remove_file(dir.join("state/rooms")).unwrap();
    printed(as_helper("build", &dir));
    assert!(short("9.8").is_empty() && short("4").is_empty(), "a run's overlay fits");
    assert_eq!(short("3.5"), [format!("3.5 GiB is free under {}, and a run's overlay wants 4: Free the rest", p.cache.display())]);
}
