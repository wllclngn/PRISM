//! The archive a guest's image is made of: A newc cpio the kernel unpacks as
//! its first root. It is written the same from the same tree on any day and
//! by any user, its entries in path order, each owned by root with no time
//! of its own and numbered in that order, so an image's hash names what is
//! in it. It is not compressed: The kernel takes it as it is, and several
//! laid end to end as one.

use std::fs;
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

const DIR: u32 = 0o040_000;
const FILE: u32 = 0o100_000;
const LINK: u32 = 0o120_000;
const CHAR: u32 = 0o020_000;
/// The name that ends an archive.
const TRAILER: &str = "TRAILER!!!";

/// A character device the archive carries without the tree holding one,
/// which only root could make there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node<'a> {
    pub path: &'a str,
    /// Its permission bits.
    pub mode: u32,
    pub major: u32,
    pub minor: u32,
}

/// The console a kernel hands its first process, for one built without its
/// own default first root.
pub const CONSOLE: Node = Node { path: "dev/console", mode: 0o600, major: 5, minor: 1 };

enum What {
    Tree,
    Node(u32, u32, u32),
}

fn bad(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

fn field(v: u64, of: &str) -> io::Result<u32> {
    u32::try_from(v).map_err(|_| bad(format!("{of}: past what the archive's form can carry")))
}

fn entry(out: &mut impl Write, ino: u32, name: &str, mode: u32, nlink: u32, rdev: (u32, u32), body: &[u8]) -> io::Result<()> {
    let size = field(body.len() as u64, name)?;
    let named = field(name.len() as u64 + 1, name)?;
    let fields = [ino, mode, 0, 0, nlink, 0, size, 0, 0, rdev.0, rdev.1, named, 0];
    let mut head = String::with_capacity(110);
    head.push_str("070701");
    for v in fields {
        head.push_str(&format!("{v:08X}"));
    }
    out.write_all(head.as_bytes())?;
    out.write_all(name.as_bytes())?;
    out.write_all(&[0; 4][..1 + (4 - (head.len() + name.len() + 1) % 4) % 4])?;
    out.write_all(body)?;
    out.write_all(&[0; 3][..(4 - body.len() % 4) % 4])
}

fn walk(root: &Path, at: &Path, found: &mut Vec<(Vec<String>, What)>) -> io::Result<()> {
    for item in fs::read_dir(root.join(at))? {
        let item = item?;
        let below = at.join(item.file_name());
        let parts = below.iter().map(|part| part.to_str().map(String::from)).collect::<Option<Vec<_>>>();
        let parts = parts.ok_or_else(|| bad(format!("{}: a name that is no text", below.display())))?;
        found.push((parts, What::Tree));
        if item.file_type()?.is_dir() {
            walk(root, &below, found)?;
        }
    }
    Ok(())
}

/// Write `files` alone to `out` as one archive, each a file of mode 0644
/// at its path: What is laid after an image whose tree holds the folders
/// they go in.
pub fn files(files: &[(&str, &[u8])], out: &mut impl Write) -> io::Result<()> {
    let mut ino = 0;
    for (name, body) in files {
        ino += 1;
        entry(out, ino, name, FILE | 0o644, 1, (0, 0), body)?;
    }
    entry(out, ino + 1, TRAILER, 0, 1, (0, 0), &[])
}

/// Write the tree under `root` and each of `nodes` to `out` as one archive,
/// and say how many entries it holds. A directory is 0755 and a link 0777; a
/// file keeps its own permission bits. Anything else in the tree is refused,
/// as is a node at a path the tree holds.
pub fn pack(root: &Path, nodes: &[Node], out: &mut impl Write) -> io::Result<usize> {
    let mut found = Vec::new();
    walk(root, Path::new(""), &mut found)?;
    for node in nodes {
        let parts: Vec<String> = node.path.split('/').map(String::from).collect();
        if found.iter().any(|(held, _)| *held == parts) {
            return Err(bad(format!("{}: in the tree and a node of the archive both", node.path)));
        }
        found.push((parts, What::Node(CHAR | (node.mode & 0o7777), node.major, node.minor)));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    let mut ino = 0;
    for (parts, what) in &found {
        ino += 1;
        let name = parts.join("/");
        let path: PathBuf = root.join(&name);
        match what {
            What::Node(mode, major, minor) => entry(out, ino, &name, *mode, 1, (*major, *minor), &[])?,
            What::Tree => {
                let meta = fs::symlink_metadata(&path)?;
                let kind = meta.file_type();
                if kind.is_dir() {
                    entry(out, ino, &name, DIR | 0o755, 2, (0, 0), &[])?;
                } else if kind.is_symlink() {
                    entry(out, ino, &name, LINK | 0o777, 1, (0, 0), fs::read_link(&path)?.as_os_str().as_bytes())?;
                } else if kind.is_file() {
                    entry(out, ino, &name, FILE | (meta.permissions().mode() & 0o7777), 1, (0, 0), &fs::read(&path)?)?;
                } else {
                    return Err(bad(format!("{}: no file, directory or link", path.display())));
                }
            }
        }
    }
    entry(out, ino + 1, TRAILER, 0, 1, (0, 0), &[])?;
    Ok(found.len())
}
