//! A ticket's kernels with stand-ins for what a fetch and a build start:
//! git and make are small programs in the test's own directory, ahead of
//! the real ones on PATH, and the kernel's two config scripts are written
//! into the worktree the stand-in git makes. Each case runs this test
//! binary again as a helper, which is the process that builds.

mod common;

use std::fs;
use std::path::PathBuf;

use common::{all_said, as_helper, fixture, kept, load_ticket, printed, rig, role, rooms, said, stand_in};
use prism_core::user::User;
use prism_core::{guard, journal};
use prism_vm::boot::Fault;
use prism_vm::kernels::{self, FRAGMENT, REQUIRED, bzimage_release, config_check, options};
use prism_vm::Kernel;

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const URL: &str = "https://git.example.org/linux.git";
const MIRROR: &str = "https://mirror.example.org/linux";

/// git: It keeps its words, serves a fetch where the case's `serves` names
/// the remote and the depth, and makes a worktree that holds the kernel's
/// two config scripts.
const GIT: &str = r#"#!/usr/bin/python3 -I
import os, shutil, sys
state = "@STATE@"
argv = sys.argv[1:]
def kept(name, text):
    with open(os.path.join(state, name), "a") as f:
        f.write(text + "\n")
def read(name):
    try:
        with open(os.path.join(state, name)) as f:
            return f.read().split()
    except OSError:
        return []
kept("git.log", " ".join(argv) + ("" if os.environ.get("GIT_TERMINAL_PROMPT") == "0" else " PROMPTS"))
where, words = argv[1], argv[2:]
if words[0] == "init":
    os.makedirs(words[-1])
    sys.exit(0)
if words[0] == "cat-file":
    sys.exit(0 if words[2].split("^")[0] in read("have") else 1)
if words[0] == "fetch":
    url, what = words[-2], words[-1]
    depth = next(w.split("=")[1] for w in words if w.startswith("--depth="))
    if url + "@" + depth not in read("serves"):
        sys.stderr.write("remote: Total 0\nfatal: remote error: upload-pack: not our ref " + what + "\n")
        sys.exit(128)
    kept("have", what if depth == "1" else read("wanted")[0])
    sys.exit(0)
if words[0] == "rev-parse":
    with open(os.path.join(where, ".sha")) as f:
        print(f.read())
    sys.exit(0)
if words[:2] == ["worktree", "add"]:
    tree, sha = words[-2], words[-1]
    os.makedirs(os.path.join(tree, "scripts", "kconfig"))
    with open(os.path.join(tree, ".sha"), "w") as f:
        f.write(sha)
    for name in ("merge_config.sh", "config"):
        path = os.path.join(tree, "scripts", "kconfig" if name.startswith("merge") else "", name)
        shutil.copy(os.path.join(state, name), path)
        os.chmod(path, 0o755)
elif words[:2] == ["worktree", "remove"]:
    shutil.rmtree(words[-1], ignore_errors=True)
"#;

/// make: Each target does what the kernel's does to the config and the
/// objects, as far as a build's steps read them.
const MAKE: &str = r##"#!/usr/bin/python3 -I
import os, sys
state = "@STATE@"
argv = sys.argv[1:]
obj = next(w[2:] for w in argv if w.startswith("O="))
target = argv[-1]
with open(os.path.join(state, "make.log"), "a") as f:
    f.write(" ".join(argv) + " | " + os.environ.get("KBUILD_BUILD_USER", "-") + "\n")
def read(name):
    try:
        with open(os.path.join(state, name)) as f:
            return f.read().split()
    except OSError:
        return []
config = os.path.join(obj, ".config")
if target == "x86_64_defconfig":
    with open(config, "w") as f:
        f.write("CONFIG_64BIT=y\nCONFIG_BLK_DEV_INITRD=y\nCONFIG_DEVTMPFS=y\nCONFIG_SERIAL_8250=y\nCONFIG_SERIAL_8250_CONSOLE=y\n# CONFIG_EXT4_FS is not set\n")
elif target == "kvm_guest.config":
    with open(config, "a") as f:
        f.write("CONFIG_VIRTIO_PCI=y\nCONFIG_VIRTIO_BLK=y\nCONFIG_VIRTIO_CONSOLE=y\n")
elif target == "olddefconfig":
    # As Kconfig resolves: The last word on an option stands, and one this
    # kernel does not have is gone.
    held = {}
    with open(config) as f:
        for line in f.read().splitlines():
            if line.startswith("CONFIG_") and "=" in line:
                held[line.split("=", 1)[0]] = line
            elif line.startswith("# CONFIG_") and line.endswith(" is not set"):
                held[line[2:-len(" is not set")]] = line
    for name in read("kconfig-lacks"):
        held.pop(name, None)
    with open(config, "w") as f:
        f.write("\n".join(held.values()) + "\n")
elif target == "bzImage":
    if os.path.exists(os.path.join(state, "make-fails")):
        sys.stderr.write("make: *** [Makefile:2011: vmlinux] Error 1\n")
        sys.exit(2)
    with open(config) as f:
        local = next(line.split("=", 1)[1].strip('"') for line in f.read().splitlines() if line.startswith("CONFIG_LOCALVERSION="))
    for path, text in (("arch/x86/boot/bzImage", "the stand-in's kernel\n"), ("include/config/kernel.release", "7.4.0-rc1" + local + "\n")):
        os.makedirs(os.path.dirname(os.path.join(obj, path)), exist_ok=True)
        with open(os.path.join(obj, path), "w") as f:
            f.write(text)
"##;

/// The kernel's scripts/kconfig/merge_config.sh, as far as -m goes: The
/// fragment laid after the config.
const MERGE: &str = r#"#!/usr/bin/python3 -I
import os, sys
with open(os.path.join("@STATE@", "scripts.log"), "a") as f:
    f.write("merge_config.sh " + " ".join(sys.argv[1:]) + " in " + os.getcwd() + "\n")
config, fragment = sys.argv[-2], sys.argv[-1]
with open(fragment) as f, open(config, "a") as out:
    out.write(f.read())
"#;

/// The kernel's scripts/config, for a release's suffix.
const CONFIG: &str = r#"#!/usr/bin/python3 -I
import os, sys
argv = sys.argv[1:]
with open(os.path.join("@STATE@", "scripts.log"), "a") as f:
    f.write("config " + " ".join(argv) + "\n")
with open(argv[argv.index("--file") + 1], "a") as f:
    f.write('CONFIG_LOCALVERSION="' + argv[argv.index("--set-str") + 2] + '"\n# CONFIG_' + argv[argv.index("--disable") + 1] + " is not set\n")
"#;

/// A ticket of one git kernel, `more` going on in its table.
fn ticket(more: &str) -> String {
    format!("[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"bpf next\"\nkind = \"git\"\nurl = \"{URL}\"\nsha = \"{SHA}\"\n{more}\n[[scheduler]]\nlabel = \"s\"\nkind = \"none\"\n")
}

/// A directory for one case: The stand-ins, what they keep, and the ticket.
/// `serves` names each remote and depth a fetch brings the commit from.
fn staged(name: &str, ticket: &str, serves: &[&str]) -> PathBuf {
    let dir = fixture(&format!("vm-kernels-{name}"));
    stand_in(&dir, "git", GIT);
    stand_in(&dir, "make", MAKE);
    let state = dir.join("state");
    for (script, body) in [("merge_config.sh", MERGE), ("config", CONFIG)] {
        fs::write(state.join(script), body.replace("@STATE@", state.to_str().unwrap())).unwrap();
    }
    fs::write(state.join("serves"), serves.join("\n")).unwrap();
    fs::write(state.join("wanted"), SHA).unwrap();
    fs::write(dir.join("ticket.toml"), ticket).unwrap();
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
    for k in &t.kernels {
        match role.as_str() {
            "ensure" | "ensure-keeping" => match kernels::ensure(k, &rig, &me, role == "ensure-keeping") {
                Ok(built) => {
                    println!("BUILT {} release={} image={}", built.label, built.release, built.image.display());
                    println!("IDENTITY {}", serde_json::Value::Object(built.identity));
                }
                Err(Fault::Setup(why)) => println!("SETUP {}", why.replace('\n', " | ")),
                Err(Fault::Failed(why)) => println!("FAILED {}", why.replace('\n', " | ")),
            },
            "cached" => println!("CACHED {}", kernels::cached(k, &rig).expect("it reads").is_some()),
            other => panic!("unknown role {other}"),
        }
    }
}

fn kernel() -> Kernel {
    Kernel { label: "bpf next".into(), kind: "git".into(), url: URL.into(), sha: SHA.into(), ..Kernel::default() }
}

#[test]
fn a_git_kernel_is_fetched_at_its_commit_built_on_the_host_and_kept_under_its_key() {
    let dir = staged("built", &ticket("config = [\"CONFIG_EXT4_FS=y\", \"CONFIG_SCHED_DEBUG=y\"]\nenv = [\"KBUILD_BUILD_USER=prism\"]"), &[&format!("{URL}@1")]);
    fs::write(dir.join("state/kconfig-lacks"), "CONFIG_SCHED_DEBUG").unwrap();
    assert_eq!(said(&printed(as_helper("cached", &dir)), "CACHED "), "false");
    let out = printed(as_helper("ensure", &dir));
    let rig = rig(&dir);
    let k = Kernel { config: vec!["CONFIG_EXT4_FS=y".into(), "CONFIG_SCHED_DEBUG=y".into()], env: vec!["KBUILD_BUILD_USER=prism".into()], ..kernel() };
    let at = kernels::kept_at(&k, &rig);
    assert_eq!(at.file_name().unwrap().to_str().unwrap(), format!("bpf-next-0123456789ab-{}", kernels::key(&k)), "by its label, its commit and its key");
    assert_eq!(said(&out, "BUILT "), format!("bpf next release=7.4.0-rc1-vmm-0123456789ab image={}", at.join("bzImage").display()), "{out}");

    // Fetched by its SHA at depth 1 into the one repository, asking no one
    // for a word, and checked out as a worktree of its own.
    let (repo, src, obj) = (rig.build.join("linux"), rig.build.join("src-0123456789ab"), rig.build.join("obj-0123456789ab"));
    let (repo_s, src_s, obj_s) = (repo.to_str().unwrap(), src.to_str().unwrap(), obj.to_str().unwrap());
    let git = kept(&dir, "git.log");
    assert_eq!(
        git,
        [
            format!("-C {} init -q {repo_s}", rig.build.display()),
            format!("-C {repo_s} cat-file -e {SHA}^{{commit}}"),
            format!("-C {repo_s} fetch -q --depth=1 {URL} {SHA}"),
            format!("-C {repo_s} cat-file -e {SHA}^{{commit}}"),
            format!("-C {repo_s} worktree prune"),
            format!("-C {repo_s} worktree add --detach --force {src_s} {SHA}"),
            format!("-C {repo_s} worktree remove --force {src_s}"),
        ],
        "{git:#?}"
    );

    // Built out of tree: The two configs the kernel ships, the fragment
    // merged over them, the release named, and the whole resolved ahead of
    // the one compile, each make with the ticket's environment.
    let jobs = std::thread::available_parallelism().unwrap().get();
    let make = |target: &str| format!("-C {src_s} O={obj_s} -j{jobs} {target} | prism");
    assert_eq!(kept(&dir, "make.log"), [make("x86_64_defconfig"), make("kvm_guest.config"), make("olddefconfig"), make("bzImage")]);
    let stage = at.with_file_name(format!(".{}.build", at.file_name().unwrap().to_str().unwrap()));
    assert_eq!(
        kept(&dir, "scripts.log"),
        [
            format!("merge_config.sh -m -O {obj_s} {obj_s}/.config {}/kernel.config in {obj_s}", stage.display()),
            format!("config --file {obj_s}/.config --set-str LOCALVERSION -vmm-0123456789ab --disable LOCALVERSION_AUTO"),
        ]
    );

    // What is kept: The image, its config, its release, what the config
    // was asked and what came of it, and the record of what went in.
    assert_eq!(fs::read_to_string(at.join("bzImage")).unwrap(), "the stand-in's kernel\n");
    assert_eq!(fs::read_to_string(at.join("release")).unwrap(), "7.4.0-rc1-vmm-0123456789ab\n");
    assert_eq!(fs::read_to_string(at.join("kernel.config")).unwrap(), format!("{FRAGMENT}CONFIG_EXT4_FS=y\nCONFIG_SCHED_DEBUG=y\n"), "the rig's fragment, then the ticket's lines");
    let resolved = options(&fs::read_to_string(at.join("config")).unwrap());
    assert_eq!((resolved["CONFIG_EXT4_FS"].as_str(), resolved["CONFIG_SCHED_CLASS_EXT"].as_str(), resolved["CONFIG_LOCALVERSION"].as_str()), ("y", "y", "\"-vmm-0123456789ab\""));
    assert_eq!(fs::read_to_string(at.join("config-check.txt")).unwrap(), "CONFIG_SCHED_DEBUG: wanted y, resolved absent\n", "an option this kernel no longer has is said and stops nothing");
    let identity: serde_json::Value = serde_json::from_str(&fs::read_to_string(at.join("identity.json")).unwrap()).unwrap();
    assert_eq!(identity.to_string(), said(&out, "IDENTITY "), "the record is what the build returns");
    for (field, want) in [("label", "bpf next"), ("kind", "git"), ("url", URL), ("sha", SHA), ("cc", "gcc"), ("release", "7.4.0-rc1-vmm-0123456789ab")] {
        assert_eq!(identity[field], want, "{field}");
    }
    assert_eq!(identity["key"], kernels::key(&k));
    assert_eq!(identity["config_extra"], serde_json::json!(["CONFIG_EXT4_FS=y", "CONFIG_SCHED_DEBUG=y"]));
    assert_eq!(identity["env"], serde_json::json!(["KBUILD_BUILD_USER=prism"]));
    assert_eq!(identity["bzimage_sha256"], prism_core::sha256::hex(b"the stand-in's kernel\n"));

    // The build's own log holds what its steps printed, and its objects
    // and worktree are gone with it kept.
    assert!(rig.logs.join("kbuild-bpf-next-0123456789ab.log").is_file());
    assert!(!stage.exists() && !obj.exists() && !src.exists(), "one kernel's objects at a time");

    // Kept, it is built by nothing: No fetch, no make.
    assert_eq!(said(&printed(as_helper("cached", &dir)), "CACHED "), "true");
    let again = printed(as_helper("ensure", &dir));
    assert_eq!(said(&again, "BUILT "), said(&out, "BUILT "));
    assert_eq!((kept(&dir, "git.log").len(), kept(&dir, "make.log").len()), (7, 4), "nothing ran again");
}

#[test]
fn a_clang_kernel_builds_with_llvm_and_a_kept_build_leaves_its_objects_and_worktree() {
    let dir = staged("clang", &ticket("cc = \"clang\""), &[&format!("{URL}@1")]);
    let out = printed(as_helper("ensure-keeping", &dir));
    assert!(said(&out, "BUILT ").starts_with("bpf next release=7.4.0-rc1-vmm-0123456789ab"), "{out}");
    let rig = rig(&dir);
    let make = kept(&dir, "make.log");
    assert!(make.iter().all(|line| line.contains(" LLVM=1 ") && line.ends_with(" | -")), "every make, and no environment of the ticket's: {make:#?}");
    assert!(rig.build.join("obj-0123456789ab").is_dir() && rig.build.join("src-0123456789ab").is_dir(), "kept for a second build");
    assert!(kept(&dir, "git.log").iter().all(|line| !line.contains("worktree remove")));
    assert_ne!(kernels::key(&Kernel { cc: "clang".into(), ..kernel() }), kernels::key(&kernel()), "another compiler is another kernel");
}

#[test]
fn a_kernel_the_build_folder_has_no_room_for_is_built_beside_the_cache_and_leaves_nothing_there() {
    let dir = staged("aside", &ticket(""), &[&format!("{URL}@1")]);
    let (rig, aside) = (rig(&dir), rig(&dir).cache.join("build"));
    let built_in = |role: &str| -> (String, Vec<String>) {
        let _ = fs::remove_dir_all(rig.kernels());
        let _ = fs::remove_file(dir.join("state/make.log"));
        (printed(as_helper(role, &dir)), kept(&dir, "make.log"))
    };
    let under = |make: &[String], work: &PathBuf| make.iter().all(|line| line.starts_with(&format!("-C {0}/src-0123456789ab O={0}/obj-0123456789ab ", work.display())));

    // The commit stays in the one repository, and the build and its
    // worktree go to the disk and are gone from it with the kernel kept.
    rooms(&dir, "14.9 btrfs", "20 btrfs");
    let (out, make) = built_in("ensure");
    assert!(said(&out, "BUILT ").starts_with("bpf next release=7.4.0-rc1-vmm-0123456789ab"), "{out}");
    let moved = format!("bpf next: {} has no room for a kernel's build, which works under {}", rig.build.display(), aside.display());
    assert!(out.contains(&moved) && make.len() == 4 && under(&make, &aside), "{out}\n{make:#?}");
    assert!(rig.linux().is_dir() && kernels::kept_at(&kernel(), &rig).join("bzImage").is_file() && !aside.exists());

    // A build that fails there leaves nothing either, and one that is asked
    // to stand for a second build does.
    fs::write(dir.join("state/make-fails"), "").unwrap();
    let (out, make) = built_in("ensure");
    assert!(said(&out, "FAILED ").starts_with("bpf next: make bzImage exited 2") && under(&make, &aside), "{out}");
    assert!(!aside.exists(), "no boot clears a disk, as one clears /tmp");
    fs::remove_file(dir.join("state/make-fails")).unwrap();
    built_in("ensure-keeping");
    assert!(aside.join("obj-0123456789ab").is_dir() && aside.join("src-0123456789ab").is_dir());

    // With room in the build folder, and with none on either, it is built
    // where every other build is.
    for (build, cache) in [("15 btrfs", "20 btrfs"), ("14.9 btrfs", "19.9 btrfs")] {
        rooms(&dir, build, cache);
        let (out, make) = built_in("ensure");
        assert!(under(&make, &rig.build) && !out.contains("has no room"), "{build}, {cache}: {out}\n{make:#?}");
    }
}

#[test]
fn a_build_in_memory_fills_no_more_than_the_box_can_spare() {
    const GIB: u64 = 1 << 30;
    let fills = |free: u64, memory: Option<u64>| kernels::fills(free * GIB, memory.map(|spare| spare * GIB)) / GIB;
    assert_eq!(fills(20, None), 20, "a disk's room is what is free on it");
    assert_eq!([40, 28, 18, 8, 5].map(|spare| fills(20, Some(spare))), [20, 20, 10, 0, 0], "8 GiB are the compilers'");
}

#[test]
fn a_commit_its_remote_does_not_serve_comes_from_a_mirror_then_from_its_branch() {
    let mirrored = format!("mirrors = [\"https://refuses.example.org/linux\", \"{MIRROR}\"]\nref = \"master\"");
    let dir = staged("mirror", &ticket(&mirrored), &[&format!("{MIRROR}@1")]);
    let out = printed(as_helper("ensure", &dir));
    assert!(said(&out, "BUILT ").starts_with("bpf next "), "{out}");
    let fetches: Vec<String> = kept(&dir, "git.log").into_iter().filter(|line| line.contains(" fetch ")).map(|line| line.split(" fetch ").nth(1).unwrap().to_string()).collect();
    assert_eq!(fetches, [format!("-q --depth=1 {URL} {SHA}"), format!("-q --depth=1 https://refuses.example.org/linux {SHA}"), format!("-q --depth=1 {MIRROR} {SHA}")], "its own remote first, each mirror in turn, and no further once it has come");

    // No remote serves the SHA: Its branch, at 200 commits and then 2000.
    let dir = staged("branch", &ticket(&mirrored), &[&format!("{URL}@2000")]);
    let out = printed(as_helper("ensure", &dir));
    assert!(said(&out, "BUILT ").starts_with("bpf next "), "{out}");
    let fetches: Vec<String> = kept(&dir, "git.log").into_iter().filter(|line| line.contains(" fetch ")).map(|line| line.split(" fetch ").nth(1).unwrap().to_string()).collect();
    assert_eq!(fetches[3..], [format!("-q --depth=200 {URL} master"), format!("-q --depth=2000 {URL} master")]);

    // Nothing serves it: Every try is named, and nothing is built or kept.
    let dir = staged("unfetchable", &ticket(&mirrored), &[]);
    let out = printed(as_helper("ensure", &dir));
    let why = said(&out, "FAILED ");
    assert!(why.starts_with(&format!("bpf next: commit {SHA} not fetchable: | ")), "{why}");
    for tried in [
        format!("{URL}: fatal: remote error: upload-pack: not our ref {SHA}"),
        format!("{MIRROR}: fatal: remote error: upload-pack: not our ref {SHA}"),
        format!("{URL} master@200: not reachable"),
        format!("{URL} master@2000: not reachable"),
    ] {
        assert!(why.contains(&tried), "{tried}: {why}");
    }
    assert!(kept(&dir, "make.log").is_empty() && !rig(&dir).cache.exists());

    // With no branch named, the SHA's remotes are all there is to try.
    let dir = staged("branchless", &ticket(""), &[]);
    let why = printed(as_helper("ensure", &dir));
    assert!(!said(&why, "FAILED ").contains("@200"), "{why}");
    assert!(kept(&dir, "git.log").iter().all(|line| !line.ends_with("PROMPTS")), "git asks no one for a word");
}

#[test]
fn a_required_option_resolved_away_and_a_failed_compile_each_stop_the_build_and_keep_nothing() {
    let dir = staged("required", &ticket(""), &[&format!("{URL}@1")]);
    fs::write(dir.join("state/kconfig-lacks"), "CONFIG_SCHED_CLASS_EXT CONFIG_DEBUG_INFO_BTF").unwrap();
    let out = printed(as_helper("ensure", &dir));
    assert_eq!(said(&out, "FAILED "), "bpf next: required options unresolved: CONFIG_DEBUG_INFO_BTF, CONFIG_SCHED_CLASS_EXT", "{out}");
    assert_eq!(kept(&dir, "make.log").len(), 3, "the compile never starts");
    let rig = rig(&dir);
    assert!(!kernels::kept_at(&kernel(), &rig).exists(), "nothing is kept");
    assert_eq!(said(&printed(as_helper("cached", &dir)), "CACHED "), "false");

    let dir = staged("compile", &ticket(""), &[&format!("{URL}@1")]);
    fs::write(dir.join("state/make-fails"), "").unwrap();
    let out = printed(as_helper("ensure", &dir));
    let log = common::rig(&dir).logs.join("kbuild-bpf-next-0123456789ab.log");
    assert_eq!(said(&out, "FAILED "), format!("bpf next: make bzImage exited 2, see {}", log.display()), "{out}");
    assert!(fs::read_to_string(&log).unwrap().contains("make: *** [Makefile:2011: vmlinux] Error 1"), "what make said is in the build's log");
    assert!(!kernels::kept_at(&kernel(), &common::rig(&dir)).exists());
    assert!(all_said(&out, "BUILT ").is_empty());

    // The same build once the compile holds: The worktree that stood is
    // built in again, with no second fetch.
    fs::remove_file(dir.join("state/make-fails")).unwrap();
    let out = printed(as_helper("ensure", &dir));
    assert!(said(&out, "BUILT ").starts_with("bpf next "), "{out}");
    let git = kept(&dir, "git.log");
    assert_eq!(git.iter().filter(|line| line.contains(" fetch ")).count(), 1, "{git:#?}");
    assert_eq!(git.iter().filter(|line| line.contains("worktree add")).count(), 1, "{git:#?}");
    assert!(git.iter().any(|line| line.ends_with("rev-parse HEAD")), "the worktree's commit is read before it is trusted");
}

#[test]
fn a_config_is_held_to_what_was_asked_of_it() {
    let wanted = "# a comment\nCONFIG_A=y\nCONFIG_B=m\n# CONFIG_C is not set\nCONFIG_D=4\nCONFIG_BPF_JIT=y\n  CONFIG_E=\"x=y\"\n";
    let read = options(wanted);
    assert_eq!(read.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>(), ["CONFIG_A=y", "CONFIG_B=m", "CONFIG_BPF_JIT=y", "CONFIG_C=n", "CONFIG_D=4", "CONFIG_E=\"x=y\""]);

    let every: String = REQUIRED.iter().map(|name| format!("{name}=y\n")).collect();
    assert_eq!(config_check(wanted, &format!("{every}CONFIG_A=y\nCONFIG_B=m\n# CONFIG_C is not set\nCONFIG_D=4\nCONFIG_E=\"x=y\"\n")), (vec![], vec![]), "what was asked is what stands");

    let resolved = every.replace("CONFIG_BPF_JIT=y\n", "# CONFIG_BPF_JIT is not set\n").replace("CONFIG_EXT4_FS=y\n", "CONFIG_EXT4_FS=m\n").replace("CONFIG_DEVTMPFS=y\n", "");
    let (lines, fatal) = config_check(wanted, &format!("{resolved}CONFIG_A=y\nCONFIG_C=y\nCONFIG_D=8\n"));
    assert_eq!(
        lines,
        [
            "CONFIG_B: wanted m, resolved absent",
            "CONFIG_BPF_JIT: wanted y, resolved n",
            "CONFIG_C: wanted n, resolved y",
            "CONFIG_D: wanted 4, resolved 8",
            "CONFIG_E: wanted \"x=y\", resolved absent",
            "CONFIG_DEVTMPFS: required =y, resolved absent",
            "CONFIG_EXT4_FS: required =y, resolved m",
        ]
    );
    assert_eq!(fatal, ["CONFIG_BPF_JIT", "CONFIG_DEVTMPFS", "CONFIG_EXT4_FS"], "only what a guest cannot do without stops a build, asked for or not");
    assert!(REQUIRED.iter().all(|name| options(FRAGMENT).get(*name).is_some_and(|v| v == "y")), "the rig's fragment asks for each of them");
}

#[test]
fn a_kernels_key_is_what_went_into_it() {
    let base = kernel();
    let key = kernels::key(&base);
    assert_eq!(key.len(), 16);
    assert_eq!(kernels::key(&Kernel { label: "another".into(), note: "n".into(), mirrors: vec!["m".into()], branch: "b".into(), url: "u".into(), ..base.clone() }), key, "where it comes from and what it is called are no part of it");
    for other in [
        Kernel { sha: "f".repeat(40), ..base.clone() },
        Kernel { config: vec!["CONFIG_X=y".into()], ..base.clone() },
        Kernel { env: vec!["KCFLAGS=-O1".into()], ..base.clone() },
    ] {
        assert_ne!(kernels::key(&other), key, "{other:?}");
    }
}

#[test]
fn an_image_kernel_is_read_as_it_stands_and_names_its_own_release() {
    let dir = fixture("vm-kernels-image");
    fs::create_dir_all(dir.join("modules/build")).unwrap();
    // A bzImage's setup header: HdrS at 0x202, and at 0x20E the release's
    // offset from 0x200.
    let mut image = vec![0u8; 0x400];
    image[0x202..0x206].copy_from_slice(b"HdrS");
    image[0x20E..0x210].copy_from_slice(&0x100u16.to_le_bytes());
    image[0x300..0x300 + 47].copy_from_slice(b"7.1.3-2-cachyos (linux@cachyos) #1 SMP PREEMPT\0");
    let path = dir.join("vmlinuz");
    fs::write(&path, &image).unwrap();
    assert_eq!(bzimage_release(&path), "7.1.3-2-cachyos");
    fs::write(dir.join("not-a-kernel"), "text").unwrap();
    assert_eq!((bzimage_release(&dir.join("not-a-kernel")), bzimage_release(&dir.join("absent"))), (String::new(), String::new()));

    let k = Kernel { label: "cachy".into(), kind: "image".into(), image: path.display().to_string(), modules: dir.join("modules").display().to_string(), ..Kernel::default() };
    let rig = rig(&dir);
    let built = kernels::cached(&k, &rig).unwrap().expect("an image is there as it stands");
    assert_eq!((built.image.as_path(), built.release.as_str(), built.config.as_deref()), (path.as_path(), "7.1.3-2-cachyos", None), "no config where its modules carry none");
    assert_eq!(built.modules.as_deref(), Some(dir.join("modules").as_path()));
    assert_eq!(built.identity["image_sha256"], prism_core::sha256::hex(&image));
    assert_eq!((&built.identity["kind"], &built.identity["release"]), (&serde_json::json!("image"), &serde_json::json!("7.1.3-2-cachyos")));
    fs::write(dir.join("modules/build/.config"), "CONFIG_EXT4_FS=m\n").unwrap();
    let k = Kernel { modules: dir.join("modules").display().to_string(), ..k };
    assert_eq!(kernels::cached(&k, &rig).unwrap().unwrap().config, Some(dir.join("modules/build/.config")));
    assert!(!rig.cache.exists(), "nothing of an image is kept");
    assert!(matches!(kernels::cached(&Kernel { image: "/nowhere/vmlinuz".into(), ..k }, &rig), Err(Fault::Setup(why)) if why.contains("/nowhere/vmlinuz")));
}
