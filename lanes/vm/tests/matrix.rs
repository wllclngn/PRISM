//! A ticket's whole matrix with stand-ins for what it fetches and boots:
//! What the box lacks for it, everything its cells boot built once, every
//! cell booted and judged, and a cell that cannot run. The image is built
//! for real, by the box's own compiler; git, make, QEMU, qemu-img and
//! mkfs.ext4 are small programs in the case's directory. Each case runs
//! this test binary again as a helper, the process that builds and boots.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{MKFS, QEMU, QEMU_IMG, all_said, as_helper, compile, fixture, image_needs, kept, load_ticket, printed, rig, role, rooms, said, stand_in};
use prism_core::user::User;
use prism_core::{guard, journal};
use prism_vm::boot::Fault;
use prism_vm::{cells, kernels, matrix, report};
use serde_json::{Value, json};

const SHA: &str = "d346f59069676eda84b3313cbd2c2ab21045d3ee";

/// The guest each cell boots: What it reports of its phases is its cell's,
/// the second rep under the scheduler that is a file ending otherwise than
/// the ticket expects.
const GUEST: &str = r#"
write(console, "Linux version 7.3.8-test\n")
own = "eevdf" in cell
attach = "skip" if own else "ok"
detach = "skip" if own else ("fail" if cell.endswith("rep1") else "ok")
with open(ports[1], "ab") as f:
    f.write(("@@KV phase.attach.result=%s\n@@KV phase.detach.result=%s\n@@END\n" % (attach, detach)).encode())
shutdown("guest-shutdown")
"#;

/// One kernel that is an image by the kernel's own scheduler and by one
/// that is a file, two reps a cell.
fn local(dir: &Path) -> String {
    format!(
        "[ticket]\nid = \"t/m#1\"\n[run]\nsmp = 2\nmem = \"1G\"\nreps = 2\nphases = [\"attach\", \"detach\"]\n\
         [[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{0}/boot/vmlinuz\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n\
         [[scheduler]]\nlabel = \"file\"\nkind = \"binary\"\nbinary = \"{0}/have/sched\"\nobjects = [\"{0}/have/main.bpf.o\"]\nops = \"sched\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\"]\nattach = \"skip\"\n\
         [[expect]]\nkernels = [\"*\"]\nschedulers = [\"file\"]\nattach = \"ok\"\ndetach = \"ok\"\n",
        dir.display()
    )
}

/// Two kernels built from a commit, each by another compiler, by a
/// scheduler built from one.
const FETCHED: &str = "[ticket]\nid = \"t/m#2\"\n\
    [[kernel]]\nlabel = \"next\"\nkind = \"git\"\nurl = \"https://example.org/linux.git\"\nsha = \"d346f59069676eda84b3313cbd2c2ab21045d3ee\"\n\
    [[kernel]]\nlabel = \"next-llvm\"\nkind = \"git\"\nurl = \"https://example.org/linux.git\"\nsha = \"d346f59069676eda84b3313cbd2c2ab21045d3ee\"\ncc = \"clang\"\n\
    [[scheduler]]\nlabel = \"sched\"\nkind = \"cargo\"\nurl = \"https://example.org/sched.git\"\ncommit = \"44e2d858abc320684828272456a6ed9abe123951\"\nbinary = \"sched\"\n";

/// One kernel built from a commit by the kernel's own scheduler.
const KEPT: &str = "[ticket]\nid = \"t/m#3\"\n\
    [[kernel]]\nlabel = \"next\"\nkind = \"git\"\nurl = \"https://example.org/linux.git\"\nsha = \"d346f59069676eda84b3313cbd2c2ab21045d3ee\"\n\
    [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n";

/// A directory for one case: The stand-ins, what an image is built from,
/// an image kernel, a scheduler that is a file with its object, the guest
/// the stand-in QEMU plays and the ticket.
fn staged(name: &str, ticket: impl Fn(&Path) -> String) -> PathBuf {
    let dir = fixture(&format!("matrix-{name}"));
    image_needs(&dir);
    for (tool, body) in [("qemu-system-x86_64", QEMU), ("qemu-img", QEMU_IMG), ("mkfs.ext4", MKFS)] {
        stand_in(&dir, tool, body);
    }
    fs::write(dir.join("state/guest.py"), GUEST).unwrap();
    fs::create_dir_all(dir.join("boot")).unwrap();
    fs::create_dir_all(dir.join("none")).unwrap();
    fs::write(dir.join("boot/vmlinuz"), "an image the stand-in boots\n").unwrap();
    compile(&dir.join("have/sched"), "int main(void) { return 3; }\n");
    let mut object = b"\x7fELF\x02\x01\x01".to_vec();
    object.resize(18, 0);
    object.extend([247, 0]);
    object.resize(64, 7);
    fs::write(dir.join("have/main.bpf.o"), object).unwrap();
    fs::write(dir.join("ticket.toml"), ticket(&dir)).unwrap();
    dir
}

#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let me = User::invoking().expect("the invoking user");
    let rig = rig(&dir);
    let t = load_ticket(&dir.join("ticket.toml"), &me.home).expect("the ticket holds");
    let faulted = |fault: Fault| match fault {
        Fault::Setup(why) => println!("SETUP {}", why.replace('\n', " | ")),
        Fault::Failed(why) => println!("FAILED {}", why.replace('\n', " | ")),
    };
    match role.as_str() {
        "lacks" => {
            for lack in matrix::lacks(&t, &rig, &me) {
                println!("LACK {lack}");
            }
            if let Err(fault) = matrix::able(&t, &rig, &me) {
                faulted(fault);
            }
        }
        "run" => {
            let built = match matrix::able(&t, &rig, &me).and_then(|()| matrix::build(&t, &rig, &me, false)) {
                Ok(built) => built,
                Err(fault) => return faulted(fault),
            };
            println!("BUILT kernels={} schedulers={} images={}", built.kernels.len(), built.schedulers.len(), built.initrds.len());
            for (image, _) in &built.initrds {
                println!("IMAGE {}", image.display());
            }
            // No stand-in of these cases analyzes a capture, so no run's
            // folder holds an envelope to hand over.
            let unanalyzed = |_: &Path| None;
            println!("UNRUN {}", matrix::run(&t, &built, &rig, &me, None, &unanalyzed));
            let unread = |r: &report::Recorded| report::Across { kernel: r.kernel.clone(), ..report::Across::default() };
            let written = report::build(&t, "", "", &rig, &me, &unanalyzed, &unread).expect("the report is written");
            for cell in &written.cells {
                println!("CELL {} {} {} {} {}", cell.kernel, cell.scheduler, cell.verdict, report::reps(cell), report::cell_notes(cell));
            }
            println!("HELD {}", written.all_match());
        }
        other => panic!("unknown role {other}"),
    }
}

/// A helper whose PATH holds nothing at all.
fn bare(role: &str, dir: &Path) -> String {
    let mut helper = as_helper(role, dir);
    helper.env("PATH", dir.join("none"));
    printed(helper)
}

#[test]
fn a_box_without_what_a_ticket_takes_names_each_lack_once() {
    let missing = |tool: &str, package: &str| format!("{tool} is not on PATH: Install it, Arch's package being {package}");
    // Two kernels to build, one of them by clang, and a scheduler to build:
    // What each build runs, then what the image is made with, then what
    // boots a cell, a tool two of them run named once.
    let dir = staged("lacks", |_| FETCHED.to_string());
    let out = bare("lacks", &dir);
    let mut want: Vec<String> = [("git", "git"), ("make", "make"), ("bc", "bc"), ("flex", "flex"), ("bison", "bison"), ("perl", "perl"), ("pahole", "pahole"), ("gcc", "gcc"), ("clang", "clang"), ("ld.lld", "lld"), ("cargo", "rust"), ("rustc", "rust")]
        .map(|(tool, package)| missing(tool, package))
        .into();
    let image = [
        "montauk is not on PATH: The guest records with the box's own".to_string(),
        "gcc is not on PATH: The guest's first process and its workloads are compiled here, Arch's package being gcc".to_string(),
        missing("ldd", "glibc"),
        missing("strip", "binutils"),
    ];
    let boots = [missing("qemu-system-x86_64", "qemu-system-x86"), missing("qemu-img", "qemu-img"), missing("mkfs.ext4", "e2fsprogs")];
    want.extend(image.iter().chain(&boots).cloned());
    assert_eq!(all_said(&out, "LACK "), want, "{out}");
    let refused = said(&out, "SETUP ");
    assert!(refused.starts_with("this box cannot build and run t/m#2: | git is not on PATH") && refused.ends_with(&boots[2]), "one refusal names them all: {out}");

    // A scheduler's program that is still to be built is the one lack of a
    // box that has all else, named with what to do about it.
    let dir = staged("lacks-unbuilt", local);
    fs::remove_file(dir.join("have/sched")).unwrap();
    let out = printed(as_helper("lacks", &dir));
    let unbuilt = format!("scheduler file: binary '{}/have/sched' not found: Build it, or name the program where it stands", dir.display());
    assert_eq!(all_said(&out, "LACK "), [unbuilt.as_str()], "{out}");
    assert_eq!(said(&out, "SETUP "), format!("this box cannot build and run t/m#1: | {unbuilt}"), "{out}");

    // A kernel kept from a build before takes none of its tools, and
    // veristat kept none of its own.
    let dir = staged("lacks-kept", |_| KEPT.to_string());
    let rig = rig(&dir);
    let t = load_ticket(&dir.join("ticket.toml"), Path::new("/nonexistent")).unwrap();
    let kept_at = kernels::kept_at(&t.kernels[0], &rig);
    fs::create_dir_all(&kept_at).unwrap();
    fs::write(kept_at.join("bzImage"), "a kernel built before\n").unwrap();
    fs::write(kept_at.join("identity.json"), json!({"key": kernels::key(&t.kernels[0]), "release": "7.4.0-rc1", "sha": SHA}).to_string()).unwrap();
    fs::create_dir_all(rig.tools()).unwrap();
    fs::write(rig.tools().join("veristat"), "a veristat built before\n").unwrap();
    assert_eq!(all_said(&bare("lacks", &dir), "LACK "), image.iter().chain(&boots).cloned().collect::<Vec<_>>());
    // Without them the kernel is to build again, and veristat to clone.
    fs::remove_file(kept_at.join("bzImage")).unwrap();
    fs::remove_file(rig.tools().join("veristat")).unwrap();
    let lacks = bare("lacks", &dir);
    assert_eq!(all_said(&lacks, "LACK ")[..8], want[..8], "{lacks}");
    assert!(!lacks.contains("clang") && !lacks.contains("cargo"), "and no tool of a build the ticket has none of: {lacks}");

    // An image kernel whose scratch disk's drivers are modules takes what
    // unpacks each, named once, and modules that do not resolve are a lack
    // in the plan's own words.
    let with_modules = |dir: &Path| local(dir).replace("/boot/vmlinuz\"\n", &format!("/boot/vmlinuz\"\nmodules = \"{}/mods\"\n", dir.display()));
    let dir = staged("lacks-modules", with_modules);
    let mods = dir.join("mods");
    fs::create_dir_all(&mods).unwrap();
    fs::write(mods.join("modules.builtin"), "kernel/drivers/virtio/virtio_pci.ko\n").unwrap();
    let dep = "kernel/drivers/block/virtio_blk.ko.zst: kernel/drivers/virtio/virtio.ko.xz\nkernel/drivers/virtio/virtio.ko.xz:\nkernel/fs/ext4/ext4.ko.zst:\n";
    fs::write(mods.join("modules.dep"), dep).unwrap();
    let mut with: Vec<String> = image.to_vec();
    with.extend([missing("git", "git"), missing("make", "make"), missing("xz", "xz"), missing("zstd", "zstd")]);
    with.extend(boots.iter().cloned());
    assert_eq!(all_said(&bare("lacks", &dir), "LACK "), with);
    fs::write(mods.join("modules.dep"), "fs/ext4.ko: fs/gone.ko\n").unwrap();
    with.splice(6..8, [format!("{}: ext4 needs gone, absent from modules.dep", mods.display())]);
    assert_eq!(all_said(&bare("lacks", &dir), "LACK "), with);

    // A scratch disk of another file system takes the tool that makes it.
    let dir = staged("lacks-xfs", |dir| local(dir).replace("reps = 2\n", "reps = 2\nscratch = { fs = \"xfs\" }\n"));
    let mut other: Vec<String> = image.to_vec();
    other.extend([missing("git", "git"), missing("make", "make"), boots[0].clone(), boots[1].clone(), missing("mkfs.xfs", "xfsprogs")]);
    assert_eq!(all_said(&bare("lacks", &dir), "LACK "), other);

    // With the box's own tools and the case's stand-ins, a ticket that
    // fetches nothing lacks nothing.
    let dir = staged("lacks-none", local);
    let out = printed(as_helper("lacks", &dir));
    assert!(all_said(&out, "LACK ").is_empty() && !out.contains("SETUP "), "{out}");
}

#[test]
fn a_box_short_of_room_for_a_ticket_is_told_which_folder_and_by_how_much() {
    let dir = staged("tight", |_| KEPT.to_string());
    let rig = rig(&dir);
    let told = |build: &str, cache: &str| -> Vec<String> {
        rooms(&dir, build, cache);
        let out = printed(as_helper("lacks", &dir));
        out.lines().filter_map(|line| line.split_once("[WARN]   ")).map(|(_, said)| said.to_string()).collect()
    };
    let build = format!("{} has room for 14.9 GiB, and one kernel's build has taken 15", rig.build.display());
    let cache = format!("{} has room for 4.9 GiB, and a ticket's kernels, schedulers and images have taken 5", rig.cache.display());
    assert_eq!(told("14.9 btrfs", "4.9 btrfs"), [build.as_str(), &cache]);
    assert_eq!(told("14.9 btrfs", "5 btrfs"), [build.as_str()]);
    assert!(told("14.9 btrfs", "20 btrfs").is_empty(), "the kernel is built beside the cache");
    assert!(told("15 btrfs", "5 btrfs").is_empty());

    // A kernel kept from a build before takes no room.
    let t = load_ticket(&dir.join("ticket.toml"), Path::new("/nonexistent")).unwrap();
    let kept_at = kernels::kept_at(&t.kernels[0], &rig);
    fs::create_dir_all(&kept_at).unwrap();
    fs::write(kept_at.join("bzImage"), "a kernel built before\n").unwrap();
    fs::write(kept_at.join("identity.json"), json!({"key": kernels::key(&t.kernels[0])}).to_string()).unwrap();
    assert!(told("1 btrfs", "5 btrfs").is_empty());
}

/// Each run's folder name under a cell of the case's ticket, oldest first.
fn runs(dir: &Path, scheduler: &str) -> Vec<PathBuf> {
    let t = load_ticket(&dir.join("ticket.toml"), Path::new("/nonexistent")).unwrap();
    let all = cells::dirs(&t, &rig(dir));
    all[t.cells().iter().position(|(_, s)| s.label == scheduler).expect("the cell")].clone()
}

fn cell_json(run: &Path) -> Value {
    serde_json::from_slice(&fs::read(run.join("cell.json")).expect("cell.json is there")).expect("cell.json is JSON")
}

#[test]
fn a_cell_s_runs_stand_in_the_order_they_were_made_whatever_second_that_was() {
    let dir = staged("order", local);
    let first = printed(as_helper("run", &dir));
    assert_eq!(all_said(&first, "CELL "), ["stock eevdf MATCH 2/2", "stock file MISMATCH 1/2 detach: expected ok, got fail"], "{first}");

    // A folder's name is its second and then its rep, so a batch's first
    // rep made in the second of a second rep before it would sort ahead of
    // that rep, and the report walks a batch back by the names. A second
    // rep stands in each of the seconds the next batch can start in, the
    // first batch's own where it was made in one of them.
    let earlier = runs(&dir, "file");
    let root = earlier[0].parent().expect("the cell's runs").to_path_buf();
    let now = SystemTime::now();
    let stood = (0..3).filter(|&ahead| fs::create_dir(root.join(format!("{}-rep1", prism_core::log::stamp_utc(now + Duration::from_secs(ahead))))).is_ok()).count();
    let again = printed(as_helper("run", &dir));
    let found = runs(&dir, "file");
    assert_eq!(found.len(), earlier.len() + stood + 2, "{found:?}");
    let newest: Vec<(bool, i64)> = found[found.len() - 2..].iter().map(|run| (run.join("cell.json").is_file(), cells::rep_named(run))).collect();
    assert_eq!(newest, [(true, 0), (true, 1)], "the batch is the last of the cell's folders: {found:?}");
    assert_eq!(all_said(&again, "CELL "), ["stock eevdf MATCH 2/2", "stock file MISMATCH 1/2 detach: expected ok, got fail"], "{again}");
}

#[test]
fn every_cell_is_built_once_booted_for_each_rep_and_judged() {
    let dir = staged("run", local);
    let out = printed(as_helper("run", &dir));
    assert_eq!(said(&out, "BUILT "), "kernels=1 schedulers=2 images=2", "{out}");
    assert_eq!(said(&out, "UNRUN "), "0", "{out}");
    assert!(out.contains("scheduler eevdf: none, 0 BPF objects") && out.contains("scheduler file: binary, 1 BPF objects"), "{out}");

    // An image a cell, each its kernel's and its scheduler's, kept in the
    // rig's cache.
    let images: Vec<PathBuf> = all_said(&out, "IMAGE ").into_iter().map(PathBuf::from).collect();
    assert_eq!(images.len(), 2, "{out}");
    assert!(images[0] != images[1] && images.iter().all(|image| image.is_file() && image.starts_with(dir.join("rig/cache/images"))), "{images:?}");
    assert!(out.contains(&format!("initramfs stock x eevdf: {}", images[0].display())) && out.contains(&format!("initramfs stock x file: {}", images[1].display())), "{out}");

    // Four boots, a cell's reps together, each on its cell's image.
    let argv = kept(&dir, "qemu.argv");
    let word_after = |line: &str, flag: &str| {
        let words: Vec<&str> = line.split('\x1f').collect();
        words[words.iter().position(|word| *word == flag).unwrap_or_else(|| panic!("{flag} in {words:?}")) + 1].to_string()
    };
    let booted: Vec<(String, String)> = argv.iter().map(|line| (word_after(line, "-append").split(' ').find_map(|word| word.strip_prefix("vmm.cell=")).unwrap().to_string(), word_after(line, "-initrd"))).collect();
    let image = |n: usize| images[n].display().to_string();
    assert_eq!(
        booted,
        [("stock__eevdf__rep0".to_string(), image(0)), ("stock__eevdf__rep1".to_string(), image(0)), ("stock__file__rep0".to_string(), image(1)), ("stock__file__rep1".to_string(), image(1))]
    );
    assert!(argv.iter().all(|line| word_after(line, "-kernel") == dir.join("boot/vmlinuz").display().to_string()));

    // Each boot left its folder, and each was judged as it ended.
    for (scheduler, n) in [("eevdf", 0), ("file", 1)] {
        let found = runs(&dir, scheduler);
        assert_eq!(found.len(), 2, "{scheduler}: {found:?}");
        for (rep, run) in found.iter().enumerate() {
            let cell = cell_json(run);
            assert!(run.file_name().unwrap().to_string_lossy().ends_with(&format!("-rep{rep}")), "{}", run.display());
            assert_eq!((&cell["rep"], &cell["reason"], &cell["initrd"]), (&json!(rep), &json!("clean-exit"), &json!(images[n])), "{scheduler} rep{rep}");
            assert_eq!(cell["scheduler_identity"]["kind"], if n == 0 { "none" } else { "binary" });
            let verdict = if (scheduler, rep) == ("file", 1) { "MISMATCH" } else { "MATCH" };
            assert!(out.contains(&format!("cell stock x {scheduler} rep{rep}: {verdict} (clean-exit after ")) && out.contains(&format!(" s) {}", run.display())), "{scheduler} rep{rep}: {out}");
        }
    }
    assert_eq!(all_said(&out, "CELL "), ["stock eevdf MATCH 2/2", "stock file MISMATCH 1/2 detach: expected ok, got fail"], "{out}");
    assert_eq!(said(&out, "HELD "), "false");
    assert_eq!((kept(&dir, "git.log").iter().filter(|line| line.contains(" clone ")).count(), kept(&dir, "make.log").len()), (1, 1), "veristat is built once");

    // Run again, with one cell's second rep on a QEMU that ends before its
    // guest runs: Nothing is built again, the cell is counted as one that
    // could not run, and every other cell is booted and judged all the same.
    fs::write(dir.join("state/plays-stock__file__rep1"), "dies").unwrap();
    let again = printed(as_helper("run", &dir));
    assert_eq!(all_said(&again, "IMAGE "), images.iter().map(|image| image.display().to_string()).collect::<Vec<_>>(), "the images are the ones kept: {again}");
    assert_eq!((kept(&dir, "git.log").iter().filter(|line| line.contains(" clone ")).count(), kept(&dir, "make.log").len()), (1, 1), "and veristat the one kept");
    assert_eq!(said(&again, "UNRUN "), "1", "{again}");
    assert!(again.contains("cell stock x file rep1: could not run: ") && again.contains("the stand-in cannot open its kernel"), "{again}");
    assert_eq!(kept(&dir, "qemu.argv").len(), 8, "every rep was started");
    let found = runs(&dir, "file");
    assert_eq!(found.len(), 4);
    assert_eq!((cell_json(&found[2])["reason"].clone(), cell_json(&found[3])["reason"].clone()), (json!("clean-exit"), json!("unstarted")));
    let cells = all_said(&again, "CELL ");
    assert_eq!(cells[0], "stock eevdf MATCH 2/2", "{again}");
    assert!(cells[1].starts_with("stock file INCOMPLETE 1/2 no @@END; the guest never ran: ") && cells[1].contains("the stand-in cannot open its kernel"), "{again}");
    assert_eq!(said(&again, "HELD "), "false");
}
