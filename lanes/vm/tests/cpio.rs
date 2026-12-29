mod common;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, SystemTime};

use common::{Entry, archive, fixture};
use prism_vm::cpio::{CONSOLE, Node, files, pack};

fn put(root: &Path, path: &str, body: &[u8], mode: u32) {
    let at = root.join(path);
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::write(&at, body).unwrap();
    fs::set_permissions(&at, fs::Permissions::from_mode(mode)).unwrap();
}


fn packed(root: &Path, nodes: &[Node]) -> Vec<u8> {
    let mut out = Vec::new();
    pack(root, nodes, &mut out).unwrap();
    out
}

fn tree(root: &Path) {
    put(root, "init", b"\x7fELF the first process", 0o755);
    put(root, "etc/vmm/sched.conf", b"kind=cargo\n", 0o644);
    put(root, "bin/pand-strand-load", b"12345", 0o755);
    put(root, "bin-extra", b"", 0o600);
    symlink("pand-strand-load", root.join("bin/strand")).unwrap();
    for empty in ["proc", "sys/fs/bpf", "dev"] {
        fs::create_dir_all(root.join(empty)).unwrap();
    }
    fs::set_permissions(root.join("proc"), fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn a_tree_packs_as_the_archive_a_kernel_unpacks() {
    let root = fixture("tree");
    tree(&root);
    let mut out = Vec::new();
    let count = pack(&root, &[CONSOLE], &mut out).unwrap();
    let (entries, taken) = archive(&out);
    assert_eq!((count, taken), (entries.len(), out.len()), "the count is the entries short of the trailer, and nothing follows it");
    let listed: Vec<(&str, u32, u32)> = entries.iter().map(|e| (e.name.as_str(), e.mode, e.nlink)).collect();
    assert_eq!(
        listed,
        [
            ("bin", 0o040_755, 2),
            ("bin/pand-strand-load", 0o100_755, 1),
            ("bin/strand", 0o120_777, 1),
            ("bin-extra", 0o100_600, 1),
            ("dev", 0o040_755, 2),
            ("dev/console", 0o020_600, 1),
            ("etc", 0o040_755, 2),
            ("etc/vmm", 0o040_755, 2),
            ("etc/vmm/sched.conf", 0o100_644, 1),
            ("init", 0o100_755, 1),
            ("proc", 0o040_755, 2),
            ("sys", 0o040_755, 2),
            ("sys/fs", 0o040_755, 2),
            ("sys/fs/bpf", 0o040_755, 2),
        ],
        "in path order, a directory ahead of what it holds, a directory 0755 whatever the tree's"
    );
    let body = |name: &str| entries.iter().find(|e| e.name == name).unwrap().body.as_slice();
    assert_eq!(body("init"), b"\x7fELF the first process");
    assert_eq!(body("bin/pand-strand-load"), b"12345", "a body no multiple of four");
    assert_eq!((body("bin/strand"), body("bin-extra"), body("proc")), (&b"pand-strand-load"[..], &b""[..], &b""[..]), "a link's body is where it points");
    let console = entries.iter().find(|e| e.name == "dev/console").unwrap();
    assert_eq!(console.rdev, (5, 1), "the console's device");
    assert!(entries.iter().all(|e| e.name == "dev/console" || e.rdev == (0, 0)));
}

#[test]
fn the_same_tree_packs_to_the_same_bytes_whenever_and_however_it_was_made() {
    let (one, two) = (fixture("same-one"), fixture("same-two"));
    tree(&one);
    // The second is made in another order, and its files carry another day.
    for empty in ["dev", "sys/fs/bpf", "proc"] {
        fs::create_dir_all(two.join(empty)).unwrap();
    }
    symlink("pand-strand-load", {
        fs::create_dir_all(two.join("bin")).unwrap();
        two.join("bin/strand")
    })
    .unwrap();
    put(&two, "bin-extra", b"", 0o600);
    put(&two, "bin/pand-strand-load", b"12345", 0o755);
    put(&two, "etc/vmm/sched.conf", b"kind=cargo\n", 0o644);
    put(&two, "init", b"\x7fELF the first process", 0o755);
    let then = SystemTime::UNIX_EPOCH + Duration::from_secs(86_400 * 365 * 30);
    for path in ["init", "bin/pand-strand-load", "etc/vmm/sched.conf"] {
        fs::File::options().write(true).open(two.join(path)).unwrap().set_modified(then).unwrap();
    }
    let (a, b) = (packed(&one, &[CONSOLE]), packed(&two, &[CONSOLE]));
    assert_eq!(a, b, "the same bytes");
    assert_eq!(a, packed(&one, &[CONSOLE]), "and the same again");

    put(&two, "init", b"\x7fELF the first process!", 0o755);
    assert_ne!(a, packed(&two, &[CONSOLE]), "another body is another archive");
    put(&two, "init", b"\x7fELF the first process", 0o700);
    assert_ne!(a, packed(&two, &[CONSOLE]), "and so is another mode");
}

#[test]
fn archives_laid_end_to_end_read_as_one_after_another() {
    let (base, sched) = (fixture("end-base"), fixture("end-sched"));
    put(&base, "init", b"abc", 0o755);
    put(&sched, "etc/vmm/sched.conf", b"kind=none\n", 0o644);
    let (a, b) = (packed(&base, &[CONSOLE]), packed(&sched, &[]));
    assert_eq!((a.len() % 4, b.len() % 4), (0, 0), "each ends on a fourth byte, where the kernel takes the next");
    let both = [a.as_slice(), b.as_slice()].concat();
    let (first, taken) = archive(&both);
    let (second, rest) = archive(&both[taken..]);
    assert_eq!(taken + rest, both.len());
    assert_eq!(first.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["dev/console", "init"], "a node whose folder the tree does not hold stands alone");
    assert_eq!(second.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["etc", "etc/vmm", "etc/vmm/sched.conf"]);

    let empty = fixture("end-empty");
    let mut out = Vec::new();
    assert_eq!(pack(&empty, &[], &mut out).unwrap(), 0);
    assert_eq!(archive(&out), (vec![], out.len()), "an empty tree is a trailer alone");
}

#[test]
fn files_alone_are_an_archive_laid_after_the_image_that_holds_their_folders() {
    let (toml, words) = (&b"name = \"scale\"\n"[..], &b"--cells\nipc\n"[..]);
    let mut out = Vec::new();
    files(&[("etc/vmm/bench.toml", toml), ("etc/vmm/bench.words", words), ("etc/vmm/empty", b"")], &mut out).unwrap();
    assert_eq!(out.len() % 4, 0, "it ends on a fourth byte, as any does");
    let (entries, taken) = archive(&out);
    assert_eq!(taken, out.len());
    let file = |name: &str, body: &[u8]| Entry { name: name.into(), mode: 0o100644, nlink: 1, rdev: (0, 0), body: body.to_vec() };
    assert_eq!(entries, [file("etc/vmm/bench.toml", toml), file("etc/vmm/bench.words", words), file("etc/vmm/empty", b"")], "each a plain file at its path, and no folder of its own");

    // After a tree that holds their folder the two read one after the
    // other, as the kernel takes an image and what is laid after it.
    let base = fixture("files-base");
    put(&base, "etc/vmm/sched.conf", b"kind=none\n", 0o644);
    let both = [packed(&base, &[]), out.clone()].concat();
    let (first, at) = archive(&both);
    assert!(first.iter().any(|entry| entry.name == "etc/vmm" && entry.mode == 0o040755), "{first:?}");
    assert_eq!(archive(&both[at..]), (entries, out.len()));

    let mut none = Vec::new();
    files(&[], &mut none).unwrap();
    assert_eq!(archive(&none), (vec![], none.len()), "no file is a trailer alone");
}

#[test]
fn what_an_archive_cannot_carry_is_refused_by_name() {
    let twice = fixture("refuse-twice");
    put(&twice, "dev/console", b"", 0o600);
    let err = pack(&twice, &[CONSOLE], &mut Vec::new()).unwrap_err().to_string();
    assert!(err.contains("dev/console") && err.contains("both"), "{err}");

    let socket = fixture("refuse-socket");
    let _held = UnixListener::bind(socket.join("s")).unwrap();
    let err = pack(&socket, &[], &mut Vec::new()).unwrap_err().to_string();
    assert!(err.contains("/s: no file, directory or link"), "{err}");

    let unnamed = fixture("refuse-name");
    fs::write(unnamed.join(OsStr::from_bytes(b"a\xffb")), b"").unwrap();
    let err = pack(&unnamed, &[], &mut Vec::new()).unwrap_err().to_string();
    assert!(err.contains("a name that is no text"), "{err}");

    assert!(pack(&fixture("refuse-absent").join("gone"), &[], &mut Vec::new()).is_err(), "a tree that is not there");
}
