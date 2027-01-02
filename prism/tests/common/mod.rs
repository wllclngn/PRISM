//! What the binary's tests share: PRISM started as a user starts it, child
//! of no PRISM a suite runs under, and read by what it prints and its exit
//! status.

#![allow(dead_code, unused_imports)]

#[path = "../../../lanes/vm/tests/common/mod.rs"]
mod lane;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub use lane::{MKFS, QEMU, QEMU_IMG, as_a_user, booted, compile, fixture, git, image_needs, kept, on_its_own, program, signal, stand_in, wait_for};
use prism_core::user::User;

/// The binary the build made.
pub const PRISM: &str = env!("CARGO_BIN_EXE_prism");

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// A directory PRISM's PATH is, with no sudo in it: In the build's own, the
/// user's alone.
pub fn path_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("cli-{name}"));
    fs::create_dir_all(&dir).expect("PATH directory");
    dir
}

/// Whether `path` is a run log in the box's own folder of them.
fn is_run_log(path: &str) -> bool {
    path.starts_with("/tmp/prism/prism-") && path.ends_with(".log")
}

/// Remove the run log a PRISM named on its LOG line: A case's run is no run
/// of the box's, and the box's folder of logs keeps none of a suite's.
pub fn drop_log(out: &Output) {
    for said in [&out.stdout, &out.stderr] {
        for path in text(said).lines().filter_map(|line| line.split_once("LOG: ")).map(|(_, path)| path) {
            if is_run_log(path) {
                let _ = fs::remove_file(path);
            }
        }
    }
}

/// The run log the PRISM `pid` has open, for a case that ends its PRISM
/// before the PRISM names it.
pub fn open_log(pid: u32) -> Option<PathBuf> {
    let open = fs::read_dir(format!("/proc/{pid}/fd")).ok()?;
    open.flatten().filter_map(|fd| fs::read_link(fd.path()).ok()).find(|path| path.to_str().is_some_and(is_run_log))
}

/// PRISM for the caller to start, its PATH the folder `path`: Child of no
/// PRISM the suite runs under.
pub fn prism_with(path: impl AsRef<OsStr>) -> Command {
    let mut cmd = Command::new(PRISM);
    on_its_own(cmd.env("PATH", path));
    cmd
}

pub fn prism_on<S: AsRef<OsStr>>(path: &Path, args: &[S]) -> Output {
    let out = prism_with(path).args(args).output().expect("prism runs");
    drop_log(&out);
    out
}

pub fn prism(args: &[&str]) -> Output {
    prism_on(&path_dir("empty"), args)
}

/// What puts the case's folders in place, each named with the place it
/// takes, and starts the rest of its words as the user again.
const APART: &str = r#"u=$1; g=$2; shift 2
while [ "$1" != -- ]; do mkdir -p "$1" "$2" && mount --bind "$1" "$2" || exit 99; shift 2; done
shift
exec unshare -U --map-user="$u" --map-group="$g" "$@""#;

/// prism vm for the case in `dir`: Its cache and its folder of runs the
/// case's own, its PATH led by the case's stand-ins.
pub fn vm(dir: &Path, words: &[&str]) -> Output {
    let me = User::invoking().expect("the invoking user");
    let (uid, gid) = (me.uid.to_string(), me.gid.to_string());
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let mut cmd = Command::new("unshare");
    cmd.args(["-Urm", "sh", "-c", APART, "sh", &uid, &gid]);
    for (own, place) in [("cache", me.home.join(".cache/prism")), ("tmp", "/tmp/prism".into())] {
        cmd.arg(dir.join(own)).arg(place);
    }
    cmd.arg("--").arg(PRISM).arg("vm").args(words);
    on_its_own(cmd.env("PATH", path).env("XDG_RUNTIME_DIR", dir).env("GIT_CONFIG_GLOBAL", "/dev/null"));
    cmd.output().expect("unshare, of util-linux")
}

/// montauk --trace as it runs: Writes down what it was given and the probes
/// armed for it, attaches, writes its events where it was told and ends on
/// SIGINT.
pub const TRACER: &str = r#"#!/bin/sh
prev= log= out= stream=
for a in "$@"; do
  case "$prev" in --log) log=$a ;; --trace-out) out=$a ;; --stream-out) stream=$a ;; esac
  prev=$a
done
for a in "$@"; do printf '%s\n' "$a"; done > "$log/argv"
printf 'dsq=%s storm=%s placed=%s\n' "${MONTAUK_SCX_DSQ-}" "${MONTAUK_SCX_STORM-}" "${MONTAUK_SCX_PLACED-}" > "$log/env"
trap 'exit 0' INT
[ -n "$out" ] && printf events > "$out"
[ -n "$stream" ] && printf events > "$stream"
: > "$log/montauk_2026-12-25_17.prom"
while :; do sleep 0.05; done
"#;

/// A bench of one cell at 2 CPUs: A rest of 1s, 10s held, then work its
/// timeout bounds at 20s, with a recorded draw of it.
pub const PLANNED: &str = "name = \"t\"\ntitle = \"T\"\nsettle = 5\nwidths = [2]\n\
    [[cell]]\nname = \"timed\"\ntitle = \"TIMED\"\nrest = 1\n[cell.trace]\npattern = \"x\"\nprobes = [\"dsq\"]\n\
    [[cell.phase]]\nname = \"hold\"\nseconds = 10\nproc = [{ run = [\"sleep\", \"60\"], stop = true }]\n\
    [[cell.phase]]\nname = \"work\"\nproc = [{ run = [\"true\"], timeout = 20, series = \"s\" }]\n\
    [[cell.reading]]\nname = \"worst\"\nof = \"s\"\nstat = \"max\"\n";

/// A guest no cache holds a provision of.
pub const GUEST: &str = "name = \"prism-cli-none\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n";

/// A guest's file of a case's own.
pub fn guest_file(name: &str, guest: &str) -> String {
    let file = path_dir(&format!("vm-{name}")).join("guest.toml");
    fs::write(&file, guest).expect("the guest's file");
    file.to_str().expect("a UTF-8 path").to_string()
}

/// A ticket of a case's own, which fetches and builds nothing: One kernel
/// that is an image by the kernel's own scheduler.
pub fn ticket_file(name: &str) -> String {
    let dir = path_dir(&format!("vm-{name}"));
    let image = dir.join("vmlinuz");
    fs::write(&image, "an image no boot reads\n").expect("the kernel's image");
    let ticket = format!(
        "[ticket]\nid = \"prism-cli/{name}#1\"\n[run]\nphases = [\"attach\"]\n[[kernel]]\nlabel = \"stock\"\nkind = \"image\"\nimage = \"{}\"\n\
         [[scheduler]]\nlabel = \"eevdf\"\nkind = \"none\"\n[[expect]]\nkernels = [\"*\"]\nschedulers = [\"eevdf\"]\nattach = \"skip\"\n",
        image.display()
    );
    let file = dir.join("ticket.toml");
    fs::write(&file, ticket).expect("the ticket's file");
    file.to_str().expect("a UTF-8 path").to_string()
}

/// The two made sets and what montauk's comparison answered over them, kept
/// with the capture lane's tests.
pub fn made() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../lanes/capture/tests/fixtures/compare")
}

/// A PATH for prism compare: A montauk that answers the file `rows`, and
/// the sublimation the tests' own PATH finds.
pub fn compare_path(name: &str, rows: &Path) -> PathBuf {
    let dir = path_dir(name);
    program(&dir.join("montauk"), &format!("#!/bin/sh\nwhile IFS= read -r line || [ -n \"$line\" ]; do printf '%s\\n' \"$line\"; done < '{}'\n", rows.display()));
    link(&dir, "sublimation");
    dir
}

/// The program `name` the tests' own PATH finds, linked into `dir` under
/// its name: A case's PATH that holds the box's own of it.
pub fn link(dir: &Path, name: &str) {
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).map(|dir| dir.join(name)).find(|file| file.is_file());
    let link = dir.join(name);
    let _ = fs::remove_file(&link);
    symlink(real.unwrap_or_else(|| panic!("{name} is on PATH")), &link).unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// A program that spins on a CPU under a name of its own, as many of it as
/// asked, until this goes. The kernel ends each after 20 s of CPU time
/// where nothing else does, so none outlives a case that is killed.
pub struct Spinner(Vec<Child>);

impl Spinner {
    pub fn start(dir: &Path, name: &str, many: usize) -> Spinner {
        let path = dir.join(name);
        program(&path, "#!/bin/sh\nulimit -c 0\nulimit -t 20\nwhile :; do :; done\n");
        let start = Instant::now();
        let spin = || loop {
            match Command::new(&path).stdin(Stdio::null()).spawn() {
                // A sibling case's fork holds the file open to write until
                // its child execs.
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && start.elapsed() < Duration::from_secs(2) => std::thread::sleep(Duration::from_millis(5)),
                spun => return spun.expect("the spinner starts"),
            }
        };
        Spinner((0..many).map(|_| spin()).collect())
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        for spun in &mut self.0 {
            let _ = spun.kill();
            let _ = spun.wait();
        }
    }
}

/// A montauk in `dir` that answers --processes as montauk does, the PRISM
/// that asks a row of each answer: Its first is the box as a run begins,
/// and each after holds the montauk that asks under that PRISM and `began`,
/// the rows of what began under the run, each after a comma.
pub fn listing_montauk(dir: &Path, began: &str) {
    const ROWS: &str = r#"#!/bin/sh
[ "$*" = --processes ] || { echo "montauk: unrecognized argument '$1' (see --help)" >&2; exit 2; }
stood='{"pid":1,"ppid":0,"state":"S","age_s":%s,"user":"root","name":"systemd","cmd":"/sbin/init"},{"pid":50,"ppid":1,"state":"S","age_s":%s,"user":"mod","name":"bash","cmd":"bash"},{"pid":%s,"ppid":50,"state":"S","age_s":%s,"user":"mod","name":"prism","cmd":"prism"}'
if [ -e "$0.asked" ]; then
  printf "{\"processes\":[$stood,{\"pid\":%s,\"ppid\":%s,\"state\":\"R\",\"age_s\":0,\"user\":\"mod\",\"name\":\"montauk\",\"cmd\":\"montauk --processes\"}"'@BEGAN@'"]}\n" 960.5 950.5 "$PPID" 2.5 "$$" "$PPID"
else
  : > "$0.asked"
  printf "{\"processes\":[$stood]}\n" 900.5 890.5 "$PPID" 1.5
fi
"#;
    let _ = fs::remove_file(dir.join("montauk.asked"));
    program(&dir.join("montauk"), &ROWS.replace("@BEGAN@", began));
}

/// What a run says ran beside it, `N% of one CPU (a N%, b N%)`: The share
/// of everything, and the share of `program` among what it names.
pub fn beside(said: &str, program: &str) -> (f64, f64) {
    let (all, named) = said.split_once("% of one CPU (").unwrap_or_else(|| panic!("a share and the programs behind it: {said}"));
    let own = named.trim_end_matches(')').split(", ").find_map(|one| one.strip_prefix(program)?.trim().strip_suffix('%'));
    let read = |share: &str| share.parse::<f64>().unwrap_or_else(|_| panic!("{said}"));
    (read(all), read(own.unwrap_or_else(|| panic!("{program} is named: {said}"))))
}
