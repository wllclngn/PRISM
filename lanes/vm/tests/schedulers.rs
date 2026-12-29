//! A ticket's schedulers with stand-ins for what a build starts: cargo,
//! rustc and clang are small programs in the test's own directory, ahead of
//! the real ones on PATH. git is the box's own, over repositories each case
//! makes in its directory, so a commit is fetched, read and written out as
//! git itself serves it. Each case runs this test binary again as a helper,
//! which is the process that builds.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use common::{all_said, as_helper, fixture, git, git_in, kept, printed, rig, role, said, stand_in};
use prism_core::user::User;
use prism_core::{guard, journal};
use prism_vm::boot::Fault;
use prism_vm::schedulers::{self, candidates, is_bpf, skeleton_objects};
use prism_vm::{load_ticket, rig::digest, sha256};
use serde_json::{Value, json};

/// cargo: It keeps what it was asked and in what environment, and leaves
/// what a build of a libbpf-cargo scheduler leaves. Its own build script
/// writes one skeleton the binary carries and one it does not, a build
/// script of a dependency's writes an object the binary carries, and each
/// object is made of the tree's BPF source, so another tree is another
/// binary.
const CARGO: &str = r##"#!/usr/bin/python3 -I
import hashlib, json, os, sys
state = "@STATE@"
argv = sys.argv[1:]
def has(name):
    return os.path.exists(os.path.join(state, name))
if argv == ["-V"]:
    print("cargo 1.90.0 (stand-in)")
    sys.exit(0)
def root_of(start):
    at, first = start, None
    while True:
        manifest = os.path.join(at, "Cargo.toml")
        if os.path.isfile(manifest):
            first = first or at
            with open(manifest) as f:
                if "[workspace]" in f.read():
                    return at
        if at == "/":
            return first
        at = os.path.dirname(at)
root = root_of(os.getcwd())
if argv[0] == "locate-project":
    if root is None:
        sys.stderr.write("error: could not find `Cargo.toml`\n")
        sys.exit(101)
    print(os.path.join(root, "Cargo.toml"))
    sys.exit(0)
target = os.environ["CARGO_TARGET_DIR"]
binary = argv[argv.index("--bin") + 1]
with open(os.path.join(state, "cargo.log"), "a") as f:
    f.write(json.dumps({"argv": argv, "cwd": os.getcwd(), "target": target,
                        "ceiling": os.environ.get("GIT_CEILING_DIRECTORIES"),
                        "locks": os.environ.get("GIT_OPTIONAL_LOCKS"),
                        "git_dir": os.environ.get("GIT_DIR"),
                        "flavor": os.environ.get("THING_FLAVOR")}) + "\n")
sys.stderr.write("   Compiling thing v0.1.0 (" + os.getcwd() + ")\n")
if has("cargo-fails"):
    sys.stderr.write("error[E0425]: cannot find value `x` in this scope\n --> src/main.rs:1:1\nerror: could not compile `thing` (bin \"thing\") due to 1 previous error\n")
    sys.exit(101)
lock = os.path.join(root, "Cargo.lock")
if not os.path.exists(lock):
    if "--locked" in argv:
        sys.stderr.write("error: the lock file needs to be updated but --locked was passed\n")
        sys.exit(101)
    with open(lock, "w") as f:
        f.write("# resolved by the stand-in\n")
if has("writes-tree"):
    with open(os.path.join(os.getcwd(), "generated.rs"), "w") as f:
        f.write("// left by the build\n")
def bpf(seed, size):
    # An ELF head whose machine is BPF, then bytes of the seed's own.
    body = b"\x7fELF\x02\x01\x01" + bytes(11) + bytes([247, 0])
    fill = hashlib.sha256(seed).digest()
    while len(body) < size:
        body += fill
    return body[:size]
with open(os.path.join(os.getcwd(), "src/bpf/main.bpf.c"), "rb") as f:
    source = f.read()
loaded = bpf(b"loaded " + source + (os.environ.get("THING_FLAVOR") or "").encode(), 96)
spare = bpf(b"spare " + source, 80)
probe = bpf(b"probe " + source, 64)
own = os.path.join(target, "release", "build", "thing-0a1b", "out")
dep = os.path.join(target, "release", "build", "probe-9f9f", "out")
os.makedirs(own, exist_ok=True)
os.makedirs(os.path.join(dep, "deep"), exist_ok=True)
def array(data):
    return ", ".join(str(b) for b in data)
if not has("no-objects"):
    with open(os.path.join(own, "main.skel.rs"), "w") as f:
        f.write("// @generated\nfn config() {\n    let mut builder = ObjectSkeletonConfigBuilder::new(DATA);\n    builder.name(\"main_bpf\");\n}\nstatic DATA: [u8; %d] = [%s];\n" % (len(loaded), array(loaded)))
    with open(os.path.join(own, "spare_skel.rs"), "w") as f:
        f.write("const DATA: &[u8] = &[\n    %s,\n];\n" % array(spare))
    with open(os.path.join(own, "zz-copy.o"), "wb") as f:
        f.write(loaded)
    with open(os.path.join(dep, "deep", "main.o" if has("same-name") else "probe.o"), "wb") as f:
        f.write(probe)
    with open(os.path.join(dep, "notes.txt"), "w") as f:
        f.write("no object\n")
with open(os.path.join(os.path.dirname(own), "output"), "w") as f:
    f.write("cargo:rerun-if-changed=src/bpf\ncargo:rerun-if-env-changed=THING_FLAVOR\ncargo::rerun-if-env-changed=THING_UNSET\n")
made = os.path.join(target, "release", binary)
with open(made, "wb") as f:
    f.write(b"\x7fELF\x02\x01\x01" + bytes(9) + b"the stand-in's scheduler ")
    if not has("no-embed"):
        f.write(loaded + b" between " + probe)
    f.write(b" end\n")
os.chmod(made, 0o755)
package = "path+file://" + os.getcwd() + "#thing@0.1.0"
print("warning: a line that is no message")
for message in (
    {"reason": "compiler-message", "message": {"rendered": "noise"}},
    {"reason": "build-script-executed", "package_id": "registry+https://example.org#probe@1.0.0", "out_dir": dep, "env": []},
    {"reason": "build-script-executed", "package_id": package, "out_dir": own, "env": [["THING_BUILD_ID", "b-" + hashlib.sha256(source).hexdigest()[:8]], ["THING_OTHER", "1"]]},
    {"reason": "compiler-artifact", "package_id": package, "target": {"name": "helper"}, "executable": None},
    {"reason": "compiler-artifact", "package_id": package, "target": {"name": "other" if has("no-binary") else binary}, "executable": made},
    {"reason": "build-finished", "success": True},
):
    print(json.dumps(message))
"##;

const RUSTC: &str = "#!/usr/bin/python3 -I\nprint(\"rustc 1.90.0 (stand-in)\")\n";

/// clang: The version the case's `clang` names, where it names one.
const CLANG: &str = r#"#!/usr/bin/python3 -I
import os
try:
    with open(os.path.join("@STATE@", "clang")) as f:
        print(f.read().strip())
except OSError:
    print("clang version 21.0.0")
print("Target: bpf")
"#;

/// A project a build of the stand-in's holds in.
const PROJECT: [(&str, &str); 4] = [
    ("Cargo.toml", "[package]\nname = \"thing\"\nversion = \"0.1.0\"\n"),
    ("Cargo.lock", "# the tree's own lock\n"),
    ("src/main.rs", "fn main() {}\n"),
    ("src/bpf/main.bpf.c", "int main_bpf;\n"),
];

fn holds(repo: &Path, commit: &str) -> bool {
    git_in(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).output().expect("git runs").status.success()
}

fn written(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let at = dir.join(path);
        fs::create_dir_all(at.parent().unwrap()).unwrap();
        fs::write(&at, text).unwrap();
    }
}

/// Everything the tree at `dir` holds as one more commit: Its name.
fn commit(dir: &Path, subject: &str) -> String {
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", subject]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A repository at `dir` whose one commit holds `files`: The commit.
fn repo(dir: &Path, files: &[(&str, &str)]) -> String {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main", "."]);
    written(dir, files);
    commit(dir, "one")
}

/// A directory for one case, the stand-ins in it.
fn staged(name: &str) -> PathBuf {
    let dir = fixture(&format!("vm-schedulers-{name}"));
    stand_in(&dir, "cargo", CARGO);
    stand_in(&dir, "rustc", RUSTC);
    stand_in(&dir, "clang", CLANG);
    dir
}

/// The case's ticket: One kernel no case builds and `schedulers`, each the
/// lines of its table.
fn ticket(dir: &Path, schedulers: &[String]) {
    let mut text = String::from("[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"k\"\nkind = \"git\"\nurl = \"https://git.example.org/linux.git\"\nsha = \"0123456789abcdef0123456789abcdef01234567\"\n");
    for s in schedulers {
        text.push_str(&format!("[[scheduler]]\n{s}\n"));
    }
    fs::write(dir.join("ticket.toml"), text).unwrap();
}

/// Each build the stand-in cargo was asked for, as it kept it.
fn cargo_runs(dir: &Path) -> Vec<Value> {
    kept(dir, "cargo.log").iter().map(|line| serde_json::from_str(line).unwrap()).collect()
}

/// Every file and link under `dir`, by its path from there.
fn files_of(dir: &Path) -> Vec<String> {
    fn walk(at: &Path, root: &Path, into: &mut Vec<String>) {
        for item in fs::read_dir(at).unwrap().flatten() {
            let path = item.path();
            match item.file_type().unwrap().is_dir() {
                true => walk(&path, root, into),
                false => into.push(path.strip_prefix(root).unwrap().display().to_string()),
            }
        }
    }
    let mut all = Vec::new();
    walk(dir, dir, &mut all);
    all.sort();
    all
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(dir).map(|read| read.flatten().map(|item| item.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
    all.sort();
    all
}

/// A BPF object's bytes: An ELF head whose machine is BPF, then `fill`.
fn bpf(fill: u8, len: usize) -> Vec<u8> {
    let mut bytes = b"\x7fELF\x02\x01\x01".to_vec();
    bytes.resize(18, 0);
    bytes.extend([247, 0]);
    bytes.resize(len, fill);
    bytes
}

fn list(bytes: &[u8]) -> String {
    bytes.iter().map(u8::to_string).collect::<Vec<_>>().join(", ")
}

fn sits_in(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|window| window == needle)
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
    for s in &t.schedulers {
        match schedulers::ensure(s, &rig, &me, role == "ensure-keeping") {
            Ok(built) => {
                let objects: Vec<String> = built.objects.iter().map(|o| o.display().to_string()).collect();
                let binary = built.binary.map_or("-".to_string(), |b| b.display().to_string());
                println!("BUILT {} | {} | {binary} | {} | {} | {}", built.label, built.kind, objects.join(","), built.args.join(" "), built.ops);
                println!("IDENTITY {}", Value::Object(built.identity));
            }
            Err(Fault::Setup(why)) => println!("SETUP {}", why.replace('\n', " | ")),
            Err(Fault::Failed(why)) => println!("FAILED {}", why.replace('\n', " | ")),
        }
    }
}

#[test]
fn a_bpf_object_is_an_elf_whose_machine_is_bpf_in_the_byte_order_it_names() {
    let little = bpf(7, 64);
    assert!(is_bpf(&little) && is_bpf(&little[..20]));
    assert!(!is_bpf(&little[..19]), "a head cut short");
    let mut big = little.clone();
    (big[5], big[18], big[19]) = (2, 0, 247);
    assert!(is_bpf(&big));
    let mut host = little.clone();
    host[18] = 62;
    assert!(!is_bpf(&host), "the host's own machine");
    let mut swapped = little.clone();
    swapped[5] = 2;
    assert!(!is_bpf(&swapped), "its machine read in the order it names");
    assert!(!is_bpf(b"#!/bin/sh\nexit 0\n# and no object at all"));
}

#[test]
fn a_skeletons_arrays_are_read_in_both_forms_libbpf_cargo_writes() {
    let (a, b, c) = (bpf(1, 40), bpf(2, 24), bpf(3, 32));
    // From 0.23: A sized static, named by the builder it is handed to.
    let new = format!("fn config() {{\n    let mut builder = ObjectSkeletonConfigBuilder::new(DATA);\n    builder.name(\"main_bpf\");\n}}\nstatic DATA: [u8; {}] = [{}];\n", a.len(), list(&a));
    assert_eq!(skeleton_objects(new.as_bytes(), "main.skel.rs"), [("main.bpf.o".to_string(), a.clone())]);
    // Before it: A const slice, named by its file where no builder names it.
    let old = format!("const DATA: &[u8] = &[\n    {},\n];\n", list(&b));
    assert_eq!(skeleton_objects(old.as_bytes(), "probe_skel.rs"), [("probe.bpf.o".to_string(), b.clone())]);
    assert_eq!(skeleton_objects(old.as_bytes(), "probe.skel.rs"), [("probe.bpf.o".to_string(), b.clone())]);
    let lifetime = format!("pub const OBJ: &'static [u8] = &[{}];", list(&c));
    assert_eq!(skeleton_objects(lifetime.as_bytes(), "x.rs"), [("x.bpf.o".to_string(), c.clone())]);
    // Two in one file, each by its own builder.
    let two = format!(
        "ObjectSkeletonConfigBuilder::new( &FIRST ).with(1).name(\"one\")\nObjectSkeletonConfigBuilder::new(SECOND)\n    .name(\"two_bpf\")\nstatic FIRST: [u8; {}] = [{}];\nstatic SECOND: [u8; {}] = [{}];\n",
        a.len(),
        list(&a),
        c.len(),
        list(&c)
    );
    assert_eq!(skeleton_objects(two.as_bytes(), "both.rs"), [("one.bpf.o".to_string(), a.clone()), ("two.bpf.o".to_string(), c.clone())]);
    // A builder that names nothing leaves its array to the file's name.
    let unnamed = format!("ObjectSkeletonConfigBuilder::new(DATA).map(\"m\").name(\"late\")\nstatic DATA: [u8; {}] = [{}];", a.len(), list(&a));
    assert_eq!(skeleton_objects(unnamed.as_bytes(), "file.skel.rs"), [("file.bpf.o".to_string(), a.clone())]);

    let mut host = a.clone();
    host[18] = 62;
    for (why, text) in [
        ("a size its bytes do not fill", format!("static DATA: [u8; {}] = [{}];", a.len() + 1, list(&a))),
        ("another machine's object", format!("static DATA: [u8; {}] = [{}];", host.len(), list(&host))),
        ("a value no byte holds", format!("const DATA: &[u8] = &[{}, 256];", list(&a))),
        ("what is no number", format!("const DATA: &[u8] = &[{}, 0x1f];", list(&a))),
        ("another type's array", format!("static DATA: [u16; {}] = [{}];", a.len(), list(&a))),
        ("a keyword run into a name", format!("staticDATA: [u8; {}] = [{}];", a.len(), list(&a))),
        ("an array never closed", format!("static DATA: [u8; {}] = [{}", a.len(), list(&a))),
        ("too few bytes for an object", "static DATA: [u8; 4] = [127, 69, 76, 70];".to_string()),
    ] {
        assert!(skeleton_objects(text.as_bytes(), "x.rs").is_empty(), "{why}");
    }
}

#[test]
fn a_build_scripts_folder_gives_up_every_object_it_holds() {
    let dir = fixture("vm-schedulers-candidates");
    let (a, b, c) = (bpf(1, 40), bpf(2, 24), bpf(3, 32));
    fs::create_dir_all(dir.join("deep/er")).unwrap();
    fs::write(dir.join("main.skel.rs"), format!("static DATA: [u8; {}] = [{}];", a.len(), list(&a))).unwrap();
    fs::write(dir.join("plain.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("deep/er/probe.o"), &b).unwrap();
    fs::write(dir.join("deep/named.bpf.o"), &c).unwrap();
    fs::write(dir.join("deep/host.o"), b"\x7fELF\x02\x01\x01 and the host's own machine").unwrap();
    fs::write(dir.join("notes.txt"), "short").unwrap();
    symlink(dir.join("deep/named.bpf.o"), dir.join("alias.bpf.o")).unwrap();
    assert_eq!(
        candidates(&dir),
        [
            ("probe.bpf.o".to_string(), b, dir.join("deep/er/probe.o")),
            ("named.bpf.o".to_string(), c, dir.join("deep/named.bpf.o")),
            ("main.bpf.o".to_string(), a, dir.join("main.skel.rs")),
        ],
        "in path order, a link passed over"
    );
    assert!(candidates(&dir.join("absent")).is_empty());
}

#[test]
fn a_commit_is_written_out_as_its_tree_holds_it_built_by_cargo_and_kept_under_its_key() {
    let dir = staged("commit");
    let repo_dir = dir.join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    git(&repo_dir, &["init", "-q", "-b", "main", "."]);
    written(&repo_dir, &PROJECT);
    // What an archive of the tree would drop, rewrite or convert.
    written(
        &repo_dir,
        &[
            (".gitattributes", "docs/** export-ignore\nVERSION export-subst\n*.txt text eol=crlf\n"),
            ("docs/notes.md", "an archive would leave this out\n"),
            ("VERSION", "$Format:%H$\n"),
            ("crlf.txt", "one\ntwo\n"),
            ("tools/run.sh", "#!/bin/sh\n"),
        ],
    );
    fs::set_permissions(repo_dir.join("tools/run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("src/main.rs", repo_dir.join("link")).unwrap();
    let sha = commit(&repo_dir, "one");
    let short = &sha[..12];
    written(&dir, &[("host/vmlinux.h", "struct task_struct;\n")]);
    let input = dir.join("host/vmlinux.h");
    let pin = sha256::hex(b"int main_bpf;\n");
    ticket(
        &dir,
        &[format!(
            "label = \"base line\"\nkind = \"cargo\"\nrepo = \"{}\"\ncommit = \"{sha}\"\nbinary = \"thing\"\nargs = [\"--verbose\", \"-x\"]\nops = \"thing\"\ninputs = [\"{}\"]\n[scheduler.sha256]\n\"src/bpf/main.bpf.c\" = \"{pin}\"",
            repo_dir.display(),
            input.display()
        )],
    );
    let refs = git(&repo_dir, &["for-each-ref"]);

    let out = printed(as_helper("ensure-keeping", &dir));
    let rig = rig(&dir);
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();
    let key = identity["key"].as_str().unwrap().to_string();
    assert!(key.len() == 16 && key.bytes().all(|b| b.is_ascii_hexdigit()), "{key}");
    let at = rig.schedulers().join(format!("base-line-{key}"));
    assert_eq!(said(&out, "BUILT "), format!("base line | cargo | {0}/thing | {0}/probe.bpf.o,{0}/main.bpf.o | --verbose -x | thing", at.display()), "{out}");

    // Written out blob by blob: Every file the commit's tree holds as the
    // tree holds it, whatever the repository's attributes say of an
    // archive, each with its mode and the commit's time.
    let work = rig.build.join("schedulers");
    let (src, target) = (work.join(format!("src-base-line-{short}")), work.join(format!("target-base-line-{short}")));
    assert_eq!(files_of(&src), [".gitattributes", "Cargo.lock", "Cargo.toml", "VERSION", "crlf.txt", "docs/notes.md", "link", "src/bpf/main.bpf.c", "src/main.rs", "tools/run.sh"]);
    assert_eq!(fs::read_to_string(src.join("VERSION")).unwrap(), "$Format:%H$\n");
    assert_eq!(fs::read_to_string(src.join("crlf.txt")).unwrap(), "one\ntwo\n");
    assert_eq!(fs::read_link(src.join("link")).unwrap(), Path::new("src/main.rs"));
    let mode = |path: &str| fs::metadata(src.join(path)).unwrap().mode() & 0o777;
    assert_eq!((mode("tools/run.sh"), mode("src/main.rs")), (0o755, 0o644));
    for path in ["", "src", "src/bpf", "docs", "tools", "Cargo.toml", "src/bpf/main.bpf.c", "tools/run.sh", "docs/notes.md"] {
        assert_eq!(fs::metadata(src.join(path)).unwrap().mtime(), 1_700_000_000, "{path}");
    }

    // Built there by cargo, held to the tree's lock, in a target of its
    // own and with no repository to be found above it.
    let runs = cargo_runs(&dir);
    assert_eq!(
        runs,
        [json!({
            "argv": ["build", "--release", "--message-format=json-render-diagnostics", "--bin", "thing", "--locked"],
            "cwd": src, "target": target, "ceiling": work, "locks": "0", "git_dir": null, "flavor": null,
        })]
    );

    // Kept: The binary, the objects it carries and no other, the lock it
    // was held to and the record of what went in.
    assert_eq!(names_in(&at), ["Cargo.lock", "identity.json", "main.bpf.o", "probe.bpf.o", "thing"]);
    let binary = fs::read(at.join("thing")).unwrap();
    let (loaded, probe) = (fs::read(at.join("main.bpf.o")).unwrap(), fs::read(at.join("probe.bpf.o")).unwrap());
    assert!(is_bpf(&loaded) && is_bpf(&probe) && sits_in(&binary, &loaded) && sits_in(&binary, &probe));
    assert_eq!(fs::metadata(at.join("thing")).unwrap().mode() & 0o111, 0o111);
    assert_eq!(fs::read_to_string(at.join("Cargo.lock")).unwrap(), "# the tree's own lock\n");
    let record: Value = serde_json::from_str(&fs::read_to_string(at.join("identity.json")).unwrap()).unwrap();
    assert_eq!(record, identity, "the record is what the build returns");
    let tools = json!({"rustc": "rustc 1.90.0 (stand-in)", "cargo": "cargo 1.90.0 (stand-in)", "clang": "clang version 21.0.0"});
    let inputs = json!({input.to_str().unwrap(): sha256::hex(b"struct task_struct;\n")});
    let build_id = format!("b-{}", &sha256::hex(b"int main_bpf;\n")[..8]);
    let built = identity["built"].as_str().unwrap();
    assert!(built.len() == 16 && built.ends_with('Z'), "{built}");
    let mut want = json!({
        "label": "base line", "kind": "cargo", "source": "commit", "key": key,
        "provenance": format!("{} at {short}, ., 1 pin(s) ok", repo_dir.display()),
        "repo": repo_dir, "url": "", "commit": sha, "path": "", "workspace_root": "",
        "tree": git(&repo_dir, &["rev-parse", &format!("{sha}^{{tree}}")]), "tree_files": 10,
        "pins": [{"path": "src/bpf/main.bpf.c", "sha256": pin, "ok": true}],
        "package": "", "binary": "thing", "binary_size": binary.len(), "binary_sha256": sha256::hex(&binary),
        "objects": [
            {"name": "probe.bpf.o", "size": 64, "sha256": sha256::hex(&probe), "source": "release/build/probe-9f9f/out/deep/probe.o"},
            {"name": "main.bpf.o", "size": 96, "sha256": sha256::hex(&loaded), "source": "release/build/thing-0a1b/out/main.skel.rs"},
        ],
        "toolchain": tools, "file_inputs": inputs,
        "cargo_lock": {"in_tree": true, "locked": true, "sha256": sha256::hex(b"# the tree's own lock\n")},
        "log": rig.logs.join("cargo-base-line.log"), "built": built,
        "package_id": format!("path+file://{}#thing@0.1.0", src.display()),
        "build_env": {"THING_BUILD_ID": build_id, "THING_OTHER": "1"}, "build_id": build_id,
        "env_inputs": {"THING_FLAVOR": null, "THING_UNSET": null}, "candidates": 3,
    });
    assert_eq!(identity, want, "{identity:#}");
    assert_eq!(Value::Object(prism_vm::rig::read_json(&target.join(".vm-matrix.json"))), json!({"toolchain": tools, "inputs": inputs}), "what the target was built with");
    let log = fs::read_to_string(rig.logs.join("cargo-base-line.log")).unwrap();
    assert!(log.contains(&format!("[INFO]   cargo build --release --message-format=json-render-diagnostics --bin thing --locked (cwd {})\n", src.display())), "{log}");
    assert!(log.contains("   Compiling thing v0.1.0"), "{log}");

    // The user's repository is as it was.
    assert_eq!((git(&repo_dir, &["status", "--porcelain"]), git(&repo_dir, &["for-each-ref"])), (String::new(), refs));
    assert_eq!(names_in(&rig.repos()), [] as [&str; 0], "nothing was fetched");

    // Kept, it is built by nothing, and what it was written out and built
    // in goes where no one keeps it.
    let run = |flavor: Option<&str>| {
        let mut helper = as_helper("ensure", &dir);
        if let Some(flavor) = flavor {
            helper.env("THING_FLAVOR", flavor);
        }
        let out = printed(helper);
        (said(&out, "BUILT ").to_string(), serde_json::from_str::<Value>(said(&out, "IDENTITY ")).unwrap())
    };
    assert_eq!(run(None), (said(&out, "BUILT ").to_string(), identity.clone()));
    assert_eq!(cargo_runs(&dir).len(), 1);
    assert!(!src.exists() && !target.exists());

    // Built again where a variable its build script reads is another, a
    // file of the host's it was given is, or a kept file no longer holds
    // its record: Each under the same key.
    let (_, spicy) = run(Some("spicy"));
    want["env_inputs"]["THING_FLAVOR"] = json!("spicy");
    assert_eq!((cargo_runs(&dir).len(), &spicy["env_inputs"], &spicy["key"]), (2, &want["env_inputs"], &want["key"]));
    assert_ne!(spicy["binary_sha256"], identity["binary_sha256"], "another flavor's binary");
    assert_eq!((run(Some("spicy")).1, cargo_runs(&dir).len()), (spicy.clone(), 2));
    fs::write(&input, "struct task_struct { int pid; };\n").unwrap();
    let (_, reread) = run(Some("spicy"));
    assert_eq!((cargo_runs(&dir).len(), &reread["file_inputs"]), (3, &json!({input.to_str().unwrap(): sha256::hex(b"struct task_struct { int pid; };\n")})));
    fs::write(at.join("probe.bpf.o"), "not what was kept").unwrap();
    let (_, mended) = run(Some("spicy"));
    assert_eq!((cargo_runs(&dir).len(), fs::read(at.join("probe.bpf.o")).unwrap()), (4, probe.clone()));
    assert_eq!(run(Some("spicy")).1, mended);
    assert_eq!(cargo_runs(&dir).len(), 4);

    // Another clang is another key, so another build beside this one.
    fs::write(dir.join("state/clang"), "clang version 22.0.0\n").unwrap();
    let (line, newer) = run(Some("spicy"));
    assert_ne!(newer["key"], identity["key"]);
    assert_eq!(newer["toolchain"]["clang"], "clang version 22.0.0");
    assert!(line.contains(&format!("base-line-{}/thing", newer["key"].as_str().unwrap())), "{line}");
    assert_eq!((cargo_runs(&dir).len(), names_in(&rig.schedulers()).len()), (5, 2));
}

/// A build keeps the presets its own tree held, as the record says them, so
/// a kept build is verified under what its commit named and not under what
/// the repository holds now.
#[test]
fn a_scheduler_s_presets_are_its_own_tree_s_and_are_kept_with_its_build() {
    let dir = staged("presets");
    let repo_dir = dir.join("repo");
    let deck = "[{\"value\": {\".rodata\": [{\"nr_cpu_ids\": 8}, {\"smt_enabled\": true}]}}]";
    let files = [&PROJECT[..], &[("veristat/deck.json", deck), ("veristat/notes.md", "no preset\n")]].concat();
    let sha = repo(&repo_dir, &files);
    let lines = |of: &str| format!("label = \"s\"\nkind = \"cargo\"\nbinary = \"thing\"\n{of}");
    let at_commit = |presets: &str| lines(&format!("repo = \"{}\"\ncommit = \"{sha}\"\n{presets}", repo_dir.display()));
    let ensured = || -> Value { serde_json::from_str(said(&printed(as_helper("ensure", &dir)), "IDENTITY ")).unwrap() };

    ticket(&dir, &[at_commit("presets = [\"veristat\"]")]);
    let identity = ensured();
    let want = json!([{"name": "deck", "file": "veristat/deck.json", "sha256": sha256::hex(deck.as_bytes()), "set": ["nr_cpu_ids = 8", "smt_enabled = 1"], "left_out": []}]);
    assert_eq!(identity["presets"], want);
    fs::write(repo_dir.join("veristat/deck.json"), deck.replace('8', "16")).unwrap();
    assert_eq!(ensured()["presets"], want, "the commit's own, whatever stands in the repository");
    assert_eq!(cargo_runs(&dir).len(), 1, "and kept with the build");
    // A ticket that names none is another key, and its record has none.
    ticket(&dir, &[at_commit("")]);
    let bare = ensured();
    assert!(bare.get("presets").is_none() && bare["key"] != identity["key"], "{bare:#}");

    // A worktree's are the ones that stand in it.
    ticket(&dir, &[lines(&format!("worktree = \"{}\"\npresets = [\"veristat/deck.json\"]", repo_dir.display()))]);
    assert_eq!(ensured()["presets"][0]["set"], json!(["nr_cpu_ids = 16", "smt_enabled = 1"]));
    ticket(&dir, &[at_commit("presets = [\"presets\"]")]);
    let refused = printed(as_helper("ensure", &dir));
    let gone = rig(&dir).build.join("schedulers").join(format!("src-s-{}", &sha[..12])).join("presets");
    assert_eq!(said(&refused, "SETUP "), format!("s: preset {}: No such file or directory", gone.display()));
}

#[test]
fn a_member_is_built_in_its_whole_workspace_and_a_project_with_no_workspace_from_its_own_folder() {
    let dir = staged("roots");
    let (ws, mono) = (dir.join("ws"), dir.join("mono"));
    let member = repo(
        &ws,
        &[
            ("Cargo.toml", "[workspace]\nmembers = [\"scheds/thing\"]\n"),
            ("Cargo.lock", "# the workspace's lock\n"),
            ("scheds/thing/Cargo.toml", "[package]\nname = \"thing\"\n"),
            ("scheds/thing/src/bpf/main.bpf.c", "int member;\n"),
            ("scheds/other/Cargo.toml", "[package]\nname = \"other\"\n"),
            ("README.md", "the workspace\n"),
        ],
    );
    let solo = repo(
        &mono,
        &[
            ("SYSTEM PROGRAMS/LINUX/solo/Cargo.toml", "[package]\nname = \"thing\"\n"),
            ("SYSTEM PROGRAMS/LINUX/solo/src/bpf/main.bpf.c", "int solo;\n"),
            ("SYSTEM PROGRAMS/LINUX/Cargo.toml", "this is no manifest [\n"),
            ("elsewhere/readme", "another project of the repository's\n"),
        ],
    );
    ticket(
        &dir,
        &[
            format!("label = \"member\"\nkind = \"cargo\"\nrepo = \"{}\"\ncommit = \"{member}\"\npath = \"scheds/thing/\"\npackage = \"thing\"\nbinary = \"thing\"", ws.display()),
            format!("label = \"solo\"\nkind = \"cargo\"\nrepo = \"{}\"\ncommit = \"{solo}\"\npath = \"./SYSTEM PROGRAMS//LINUX/solo\"\nbinary = \"thing\"", mono.display()),
        ],
    );
    let out = printed(as_helper("ensure-keeping", &dir));
    let rig = rig(&dir);
    let identities: Vec<Value> = all_said(&out, "IDENTITY ").iter().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(identities.len(), 2, "{out}");
    let work = rig.build.join("schedulers");
    let (in_ws, in_mono) = (work.join(format!("src-member-{}", &member[..12])), work.join(format!("src-solo-{}", &solo[..12])));
    let runs = cargo_runs(&dir);

    // A member: The whole workspace written out, cargo run in the member's
    // own folder for its package, held to the workspace's lock.
    assert_eq!(files_of(&in_ws), ["Cargo.lock", "Cargo.toml", "README.md", "scheds/other/Cargo.toml", "scheds/thing/Cargo.toml", "scheds/thing/src/bpf/main.bpf.c"]);
    assert_eq!(runs[0]["argv"], json!(["build", "--release", "--message-format=json-render-diagnostics", "--bin", "thing", "-p", "thing", "--locked"]));
    assert_eq!(runs[0]["cwd"], json!(in_ws.join("scheds/thing")));
    let m = &identities[0];
    assert_eq!((&m["path"], &m["workspace_root"], &m["package"], &m["tree_files"]), (&json!("scheds/thing"), &json!(""), &json!("thing"), &json!(6)));
    assert_eq!(m["tree"], git(&ws, &["rev-parse", &format!("{member}^{{tree}}")]));
    assert_eq!(m["provenance"], format!("{} at {}, scheds/thing", ws.display(), &member[..12]));
    assert_eq!(m["cargo_lock"], json!({"in_tree": true, "locked": true, "sha256": sha256::hex(b"# the workspace's lock\n")}));

    // A project under no workspace: Its own folder alone, whatever sits
    // beside it, and with no lock in the tree the one cargo resolved is
    // kept as the record of what went in.
    assert_eq!(files_of(&in_mono), ["Cargo.lock", "Cargo.toml", "src/bpf/main.bpf.c"]);
    assert_eq!(runs[1]["argv"], json!(["build", "--release", "--message-format=json-render-diagnostics", "--bin", "thing"]));
    assert_eq!(runs[1]["cwd"], json!(in_mono));
    let s = &identities[1];
    assert_eq!((&s["path"], &s["workspace_root"], &s["tree_files"]), (&json!("SYSTEM PROGRAMS/LINUX/solo"), &json!("SYSTEM PROGRAMS/LINUX/solo"), &json!(2)));
    assert_eq!(s["tree"], git(&mono, &["rev-parse", &format!("{solo}:SYSTEM PROGRAMS/LINUX/solo")]));
    assert_eq!(s["provenance"], format!("{} at {}, SYSTEM PROGRAMS/LINUX/solo", mono.display(), &solo[..12]));
    assert_eq!(s["cargo_lock"], json!({"in_tree": false, "locked": false, "sha256": sha256::hex(b"# resolved by the stand-in\n")}));
    let at = rig.schedulers().join(format!("solo-{}", s["key"].as_str().unwrap()));
    assert_eq!(fs::read_to_string(at.join("Cargo.lock")).unwrap(), "# resolved by the stand-in\n");
    assert_ne!(m["binary_sha256"], s["binary_sha256"], "each tree's own binary");
}

#[test]
fn a_commit_its_repository_lacks_is_fetched_into_a_clone_of_the_rigs_own() {
    let dir = staged("fetched");
    let (mine, lacking, origin) = (dir.join("mine"), dir.join("lacking.git"), dir.join("origin"));
    repo(&mine, &[("README", "another history\n")]);
    repo(&lacking, &[("README", "one more\n")]);
    let wanted = repo(&origin, &PROJECT);
    written(&origin, &[("later", "a commit past the one wanted\n")]);
    let tip = commit(&origin, "two");
    let table = |label: &str, more: &str| format!("label = \"{label}\"\nkind = \"cargo\"\nrepo = \"{}\"\ncommit = \"{wanted}\"\nbinary = \"thing\"\n{more}", mine.display());
    ticket(&dir, &[table("mirrored", &format!("url = \"{}/\"\nmirrors = [\"{}\"]", lacking.display(), origin.display()))]);
    let out = printed(as_helper("ensure", &dir));
    let rig = rig(&dir);
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();

    // The remote that lacks it is asked first and then each mirror, by the
    // commit's own name at depth 1, into a bare clone under the remote's
    // name: Held there by a ref, with nothing past it.
    let url = format!("{}/", lacking.display());
    let clone = rig.repos().join(format!("lacking-{}", digest(&[("url", &url)])));
    assert_eq!(names_in(&rig.repos()), [clone.file_name().unwrap().to_str().unwrap()]);
    assert_eq!(git(&clone, &["rev-parse", "--is-bare-repository"]), "true");
    assert_eq!(git(&clone, &["rev-parse", &format!("refs/vm-matrix/{wanted}")]), wanted);
    assert!(holds(&clone, &wanted) && !holds(&clone, &tip) && !holds(&mine, &wanted), "the user's repository is never fetched into");
    assert_eq!((&identity["repo"], &identity["url"]), (&json!(clone), &json!(url)));
    assert_eq!(identity["provenance"], format!("{url} at {}, .", &wanted[..12]));
    let log = fs::read_to_string(rig.logs.join("cargo-mirrored.log")).unwrap();
    assert!(log.contains(&wanted), "the remote's refusal is in the build's log:\n{log}");

    // Held there, it is fetched from no one again.
    fs::rename(&origin, dir.join("moved")).unwrap();
    let again = printed(as_helper("ensure", &dir));
    assert_eq!(said(&again, "IDENTITY "), said(&out, "IDENTITY "));

    // A commit no remote has names each try, and one with no remote to ask
    // says so.
    let absent = "0123456789abcdef0123456789abcdef01234567";
    let nowhere = table("nowhere", &format!("url = \"{url}\"")).replace(&wanted, absent);
    let unnamed = table("unnamed", "").replace(&wanted, absent);
    ticket(&dir, &[nowhere, unnamed]);
    let out = printed(as_helper("ensure", &dir));
    let failed = all_said(&out, "FAILED ");
    assert_eq!(failed.len(), 2, "{out}");
    assert!(failed[0].starts_with(&format!("nowhere: commit {absent} not fetchable: |   {url} 0123456789ab@1: ")), "{}", failed[0]);
    assert!(failed[0].len() > format!("nowhere: commit {absent} not fetchable: |   {url} 0123456789ab@1: ").len(), "git's own last word");
    assert_eq!(failed[1], format!("unnamed: commit {absent} not in {}; name a url to fetch it from", mine.display()));
    assert_eq!(cargo_runs(&dir).len(), 1, "nothing was built for either");
}

#[test]
fn a_remote_that_serves_no_commit_by_its_name_gives_it_on_its_branch() {
    let dir = staged("branch");
    let origin = dir.join("origin");
    let wanted = repo(&origin, &PROJECT);
    written(&origin, &[("later", "a commit past the one wanted\n")]);
    let tip = commit(&origin, "two");
    ticket(&dir, &[format!("label = \"by branch\"\nkind = \"cargo\"\nurl = \"{}\"\nref = \"main\"\ncommit = \"{wanted}\"\nbinary = \"thing\"", origin.display())]);
    // The older protocol, under which a remote serves a commit by its name
    // only where a ref of its own points at it.
    let mut helper = as_helper("ensure", &dir);
    helper.env("GIT_CONFIG_COUNT", "1").env("GIT_CONFIG_KEY_0", "protocol.version").env("GIT_CONFIG_VALUE_0", "0");
    let out = printed(helper);
    let rig = rig(&dir);
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();
    let clone = rig.repos().join(format!("origin-{}", digest(&[("url", origin.to_str().unwrap())])));
    assert_eq!(identity["repo"], json!(clone));
    assert!(holds(&clone, &wanted) && holds(&clone, &tip), "it came with its branch");
    assert_eq!(git(&clone, &["rev-parse", &format!("refs/vm-matrix/{wanted}")]), wanted);
    assert_eq!(identity["commit"], wanted.as_str());
}

#[test]
fn a_build_that_does_not_hold_keeps_nothing_and_says_why() {
    let dir = staged("failures");
    let repo_dir = dir.join("repo");
    let sha = repo(&repo_dir, &PROJECT);
    let table = |more: &str| format!("label = \"s\"\nkind = \"cargo\"\nrepo = \"{}\"\ncommit = \"{sha}\"\nbinary = \"thing\"\n{more}", repo_dir.display());
    let rig = rig(&dir);
    let work = rig.build.join("schedulers");
    let (src, target) = (work.join(format!("src-s-{}", &sha[..12])), work.join(format!("target-s-{}", &sha[..12])));
    let log = rig.logs.join("cargo-s.log");
    let state = dir.join("state");
    let failed = |switch: &str| {
        if !switch.is_empty() {
            fs::write(state.join(switch), "").unwrap();
        }
        let out = printed(as_helper("ensure", &dir));
        if !switch.is_empty() {
            fs::remove_file(state.join(switch)).unwrap();
        }
        assert!(names_in(&rig.schedulers()).is_empty(), "nothing is kept, whole or in part");
        assert!(!src.exists() && !target.exists(), "what it was built in is gone");
        said(&out, "FAILED ").to_string()
    };

    // A pin its tree does not match stops it ahead of any build.
    let (zeros, ones) = ("0".repeat(64), "1".repeat(64));
    ticket(&dir, &[table(&format!("[scheduler.sha256]\n\"src/bpf/main.bpf.c\" = \"{zeros}\"\n\"src/absent.c\" = \"{ones}\""))]);
    assert_eq!(
        failed(""),
        format!("s: provenance pins do not match {}: |   src/absent.c: pinned {ones}, found no such file |   src/bpf/main.bpf.c: pinned {zeros}, found {}", src.display(), sha256::hex(b"int main_bpf;\n"))
    );
    assert!(cargo_runs(&dir).is_empty());

    // A compile that fails says how it ended and what cargo called an
    // error in this build, not in one before it.
    ticket(&dir, &[table("")]);
    let compile = format!(
        "s: cargo build exited 101; --locked was in effect and Cargo.lock was not rewritten, see {} |   error[E0425]: cannot find value `x` in this scope |   error: could not compile `thing` (bin \"thing\") due to 1 previous error",
        log.display()
    );
    assert_eq!(failed("cargo-fails"), compile);
    assert_eq!(failed("cargo-fails"), compile);

    // A build that made no such binary, no object, or none the binary
    // carries.
    assert_eq!(failed("no-binary"), "s: cargo produced no binary named 'thing'");
    assert_eq!(failed("no-objects"), "s: no BPF object in any build script output of this build");
    assert_eq!(failed("no-embed"), format!("s: 3 BPF object(s) found in build outputs, none embedded verbatim in {}", target.join("release/thing").display()));

    // Two objects of one name are each kept, the later numbered.
    fs::write(state.join("same-name"), "").unwrap();
    let out = printed(as_helper("ensure", &dir));
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();
    let at = rig.schedulers().join(format!("s-{}", identity["key"].as_str().unwrap()));
    assert_eq!(said(&out, "BUILT "), format!("s | cargo | {0}/thing | {0}/main.bpf.o,{0}/main-2.bpf.o |  |", at.display()));
    assert_eq!(names_in(&at), ["Cargo.lock", "identity.json", "main-2.bpf.o", "main.bpf.o", "thing"]);
    assert_eq!(names_in(&rig.schedulers()).len(), 1, "no stage is left beside it");
}

#[test]
fn a_worktree_is_built_as_it_stands_and_must_be_left_as_it_was() {
    let dir = staged("worktree");
    let tree = dir.join("tree");
    let first = repo(&tree, &PROJECT);
    written(&tree, &[("src/main.rs", "fn main() { /* not yet committed */ }\n"), ("scratch.txt", "untracked\n")]);
    ticket(&dir, &[format!("label = \"as it stands\"\nkind = \"cargo\"\nworktree = \"{}\"\nbinary = \"thing\"", tree.display())]);
    let out = printed(as_helper("ensure", &dir));
    let rig = rig(&dir);
    let identity: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();

    // Kept under its binary's own hash, with what the tree was: Its head,
    // what was not committed, and the diff's hash.
    let binary_sha = identity["binary_sha256"].as_str().unwrap();
    let at = rig.schedulers().join(format!("as-it-stands-{}", &binary_sha[..16]));
    assert_eq!(said(&out, "BUILT "), format!("as it stands | cargo | {0}/thing | {0}/probe.bpf.o,{0}/main.bpf.o |  |", at.display()));
    assert_eq!(names_in(&at), ["identity.json", "main.bpf.o", "probe.bpf.o", "thing"]);
    assert_eq!(sha256::hex(&fs::read(at.join("thing")).unwrap()), binary_sha);
    let diff = identity["diff_sha256"].as_str().unwrap();
    assert_eq!(diff.len(), 64);
    for (field, want) in [
        ("source", json!("worktree")),
        ("key", json!(binary_sha[..16])),
        ("dir", json!(tree)),
        ("workspace_root", json!(tree)),
        ("repo", json!(tree)),
        ("head", json!(first)),
        ("dirty", json!(true)),
        ("status", json!([" M src/main.rs", "?? scratch.txt"])),
        ("tree_unchanged", json!(true)),
        ("cargo_lock", json!({"in_tree": true, "locked": true, "sha256": sha256::hex(b"# the tree's own lock\n")})),
        ("provenance", json!(format!("worktree {} on {}, dirty, diff {}", tree.display(), &first[..12], &diff[..12]))),
    ] {
        assert_eq!(identity[field], want, "{field}");
    }

    // Built where it stands, held to its lock, in a target named for the
    // tree's own path and left for its next build.
    let target = rig.build.join("schedulers").join(format!("target-tree-{}", digest(&[("dir", tree.to_str().unwrap())])));
    assert_eq!(
        cargo_runs(&dir),
        [json!({
            "argv": ["build", "--release", "--message-format=json-render-diagnostics", "--bin", "thing", "--locked"],
            "cwd": tree, "target": target, "ceiling": null, "locks": "0", "git_dir": null, "flavor": null,
        })]
    );
    assert!(target.join(".vm-matrix.json").is_file() && target.join("release/thing").is_file());
    assert_eq!(git(&tree, &["status", "--porcelain"]), "M src/main.rs\n?? scratch.txt", "the tree is as it was");

    // Committed, the same binary is the same key and its record says clean.
    fs::remove_file(tree.join("scratch.txt")).unwrap();
    let second = commit(&tree, "two");
    let clean: Value = serde_json::from_str(said(&printed(as_helper("ensure", &dir)), "IDENTITY ")).unwrap();
    assert_eq!((&clean["key"], &clean["dirty"], &clean["status"]), (&identity["key"], &json!(false), &json!([])));
    assert_eq!(clean["provenance"], format!("worktree {} on {}, clean", tree.display(), &second[..12]));

    // A build that writes into the tree is refused, with what it left.
    fs::write(dir.join("state/writes-tree"), "").unwrap();
    let out = printed(as_helper("ensure", &dir));
    assert_eq!(said(&out, "FAILED "), format!("as it stands: the build changed {} |   + ?? generated.rs", tree.display()));
    fs::remove_file(tree.join("generated.rs")).unwrap();

    // Outside any repository it is held to each file's size and time.
    let plain = dir.join("plain");
    written(&plain, &PROJECT);
    ticket(&dir, &[format!("label = \"plain\"\nkind = \"cargo\"\nworktree = \"{}\"\nbinary = \"thing\"", plain.display())]);
    let out = printed(as_helper("ensure", &dir));
    assert_eq!(said(&out, "FAILED "), format!("plain: the build changed {}", plain.display()));
    fs::remove_file(dir.join("state/writes-tree")).unwrap();
    fs::remove_file(plain.join("generated.rs")).unwrap();
    let out = printed(as_helper("ensure", &dir));
    let outside: Value = serde_json::from_str(said(&out, "IDENTITY ")).unwrap();
    assert_eq!((&outside["repo"], &outside["head"], &outside["dirty"], &outside["diff_sha256"]), (&Value::Null, &Value::Null, &Value::Null, &Value::Null));
    assert_eq!(outside["provenance"], format!("worktree {} (not in git)", plain.display()));

    // With no lock cargo would write one into the tree, so nothing is run.
    let runs = cargo_runs(&dir).len();
    fs::remove_file(plain.join("Cargo.lock")).unwrap();
    let out = printed(as_helper("ensure", &dir));
    assert_eq!(said(&out, "FAILED "), format!("plain: {} has no Cargo.lock and cargo would write one into the tree; add a lock there or build the scheduler from a commit", plain.display()));
    assert_eq!(cargo_runs(&dir).len(), runs);
    fs::remove_file(plain.join("Cargo.toml")).unwrap();
    assert_eq!(said(&printed(as_helper("ensure", &dir)), "FAILED "), format!("plain: no Cargo.toml in {}", plain.display()));
}

#[test]
fn a_binary_is_taken_as_it_is_and_the_kernels_own_scheduler_is_nothing_to_build() {
    let dir = staged("binary");
    let have = dir.join("have");
    fs::create_dir_all(&have).unwrap();
    fs::write(have.join("sched"), b"a scheduler someone built\n").unwrap();
    fs::write(have.join("a.bpf.o"), bpf(4, 48)).unwrap();
    fs::write(have.join("text.o"), "no object\n").unwrap();
    let sched_sha = sha256::hex(b"a scheduler someone built\n");
    let table = |objects: &str, pin: &str| {
        format!(
            "label = \"theirs\"\nkind = \"binary\"\nbinary = \"{0}/sched\"\nobjects = [{objects}]\nargs = [\"-v\"]\nops = \"x\"\n[scheduler.sha256]\nsched = \"{pin}\"",
            have.display()
        )
    };
    let object = |name: &str| format!("\"{}/{name}\"", have.display());
    ticket(&dir, &[table(&object("a.bpf.o"), &sched_sha), "label = \"stock\"\nkind = \"none\"".to_string()]);
    let out = printed(as_helper("ensure", &dir));
    assert_eq!(all_said(&out, "BUILT "), [format!("theirs | binary | {0}/sched | {0}/a.bpf.o | -v | x", have.display()), "stock | none | - |  |  |".to_string()], "{out}");
    let identities: Vec<Value> = all_said(&out, "IDENTITY ").iter().map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(
        identities,
        [
            json!({
                "label": "theirs", "kind": "binary", "source": "binary",
                "provenance": format!("binary {}/sched {}", have.display(), &sched_sha[..12]),
                "binary": have.join("sched"), "binary_size": 26, "binary_sha256": sched_sha,
                "objects": [{"name": "a.bpf.o", "path": have.join("a.bpf.o"), "size": 48, "sha256": sha256::hex(&bpf(4, 48))}],
                "pins": [{"path": "sched", "sha256": sched_sha, "ok": true}],
            }),
            json!({"label": "stock", "kind": "none", "source": "none", "provenance": "none: the kernel's own scheduler"}),
        ]
    );

    // What is no BPF object, an object that is not there and a binary its
    // pin does not match are each refused.
    let ones = "1".repeat(64);
    for (objects, pin, want) in [
        (object("text.o"), sched_sha.clone(), format!("FAILED theirs: {}/text.o is not a BPF ELF object", have.display())),
        (object("absent.o"), sched_sha.clone(), format!("SETUP theirs: object {}/absent.o not found", have.display())),
        (object("a.bpf.o"), ones.clone(), format!("FAILED theirs: provenance pins do not match {}: |   sched: pinned {ones}, found {sched_sha}", have.display())),
    ] {
        ticket(&dir, &[table(&objects, &pin)]);
        let out = printed(as_helper("ensure", &dir));
        assert_eq!(out.lines().filter(|line| line.starts_with("FAILED ") || line.starts_with("SETUP ")).collect::<Vec<_>>(), [want.as_str()], "{out}");
    }
    let rig = rig(&dir);
    assert!(!rig.schedulers().exists() && !rig.build.exists() && kept(&dir, "cargo.log").is_empty(), "nothing is built or kept for either");
}
