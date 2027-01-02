//! The old tree: A project's folder as it stood before a change, copied once
//! as git sees it, uncommitted work included, for the change's code to be
//! run against. One a project, edited by no one, replaced by the next
//! change's and cleared by a boot with the folder it stands in. It holds a
//! record of itself: Where it came from, the commit it stood on and every
//! file's digest, the digest of them all its name. What it built can be kept
//! past it under that name, the programs alone, and a program found in
//! either says which tree it was built from.

use std::fs::{self, DirBuilder, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use prism_core::child::Captured;
use prism_core::user::{self, User};
use prism_core::{paths, sha256, tools};

/// The file an old tree and a build kept of one hold of themselves.
pub const RECORD: &str = ".prism-old";

/// The record's first line.
const HEAD: &str = "prism-old 1";

/// What a tree was made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Made {
    /// The folder it is a copy of.
    pub from: PathBuf,
    /// Seconds since the epoch at its copy.
    pub when: u64,
    /// The commit the folder's repository stood at: Empty with none yet.
    pub commit: String,
    /// Whether the folder held work its repository had not committed.
    pub dirty: bool,
    /// The digest of the tree: Every file's path, mode and content.
    pub tree: String,
}

/// One file of a tree: Its content's digest, or its target's where it is a
/// link, and its mode, 644, 755 or link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub digest: String,
    pub mode: String,
    pub path: String,
}

/// An old tree, or a build kept of one, as its record reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Old {
    /// The folder it stands in.
    pub at: PathBuf,
    /// Whether it is a build kept of a tree: The tree itself otherwise.
    pub kept: bool,
    pub made: Made,
    /// Every file copied into a tree, or every program kept of one.
    pub files: Vec<Entry>,
}

/// What a project is called: Its folder's own name in lowercase, of
/// letters, digits, '-', '_' and '.'.
pub fn project(folder: &Path) -> Result<String, String> {
    let real = fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let name = real.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let plain = !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    match plain {
        true => Ok(name),
        false => Err(format!("{}: a project's folder is named in letters, digits, '-', '_' and '.'", real.display())),
    }
}

/// Where a project's old tree stands under `root`.
pub fn place(root: &Path, project: &str) -> PathBuf {
    root.join(format!("{project}-old"))
}

/// Where the builds kept of a project's old trees stand under `home`, each
/// in a folder named by its tree's digest.
pub fn kept_under(home: &Path, project: &str) -> PathBuf {
    paths::old_kept(home).join(project)
}

/// What git answered `what` with.
fn said(what: &str, out: io::Result<Captured>) -> Result<String, String> {
    let out = out.map_err(|e| format!("git did not run: {e}"))?;
    if out.ended.code != Some(0) {
        return Err(format!("git {what} {}: {}", out.ended, String::from_utf8_lossy(&out.stderr).trim()));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("git {what}: a path that is not UTF-8 goes in no record"))
}

/// The files of `folder` as git sees them, tracked or not, without what it
/// ignores: Each a path from the folder.
fn seen(folder: &Path, me: &User) -> Result<Vec<String>, String> {
    let listed = said("ls-files", tools::git(folder, &["ls-files", "-co", "--exclude-standard", "-z"], me).answer())?;
    Ok(listed.split('\0').filter(|n| !n.is_empty()).map(String::from).collect())
}

/// Whether `name` is a path that stays in the folder it is joined to.
fn inside(name: &str) -> bool {
    !name.is_empty() && Path::new(name).components().all(|c| matches!(c, Component::Normal(_)))
}

/// What stands at a path of a tree.
enum Stands {
    /// A file or a link, as a record lists it.
    File(Entry),
    /// A folder: Where git names one, a repository of its own.
    Folder,
    Nothing,
}

fn stands(at: &Path, path: &str) -> io::Result<Stands> {
    let full = at.join(path);
    let Ok(meta) = fs::symlink_metadata(&full) else { return Ok(Stands::Nothing) };
    let (digest, mode) = if meta.file_type().is_symlink() {
        (sha256::hex(fs::read_link(&full)?.as_os_str().as_encoded_bytes()), "link")
    } else if meta.is_file() {
        (sha256::hex_of_file(&full)?, if meta.permissions().mode() & 0o111 != 0 { "755" } else { "644" })
    } else if meta.is_dir() {
        return Ok(Stands::Folder);
    } else {
        return Ok(Stands::Nothing);
    };
    Ok(Stands::File(Entry { digest, mode: mode.to_string(), path: path.to_string() }))
}

fn line(e: &Entry) -> String {
    format!("{} {} {}\n", e.digest, e.mode, e.path)
}

/// The digest of a tree of `files`, in their paths' order.
pub fn tree_digest(files: &[Entry]) -> String {
    let mut sorted: Vec<&Entry> = files.iter().collect();
    sorted.sort_by(|a, b| a.path.cmp(&b.path));
    sha256::hex(sorted.into_iter().map(line).collect::<String>().as_bytes())
}

fn written(old: &Old) -> String {
    let m = &old.made;
    let kind = if old.kept { "kept" } else { "tree" };
    let mut text = format!("{HEAD}\nkind {kind}\nfrom {}\nwhen {}\ncommit {}\ndirty {}\ntree {}\n", m.from.display(), m.when, m.commit, u8::from(m.dirty), m.tree);
    text.extend(old.files.iter().map(line));
    text
}

/// The old tree or kept build that stands in `at`, by its record.
pub fn read_record(at: &Path) -> Result<Old, String> {
    let path = at.join(RECORD);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let wrong = || format!("{} is no record of an old tree", path.display());
    let mut lines = text.lines();
    if lines.next() != Some(HEAD) {
        return Err(wrong());
    }
    let mut field = |name: &str| lines.next().and_then(|l| l.strip_prefix(name)).and_then(|l| l.strip_prefix(' ')).map(String::from).ok_or_else(wrong);
    let kept = match field("kind")?.as_str() {
        "tree" => false,
        "kept" => true,
        _ => return Err(wrong()),
    };
    let from = PathBuf::from(field("from")?);
    let when = field("when")?.parse().map_err(|_| wrong())?;
    let commit = field("commit")?;
    let dirty = field("dirty")? == "1";
    let tree = field("tree")?;
    let files = lines
        .map(|l| {
            let mut parts = l.splitn(3, ' ');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(digest), Some(mode), Some(path)) => Ok(Entry { digest: digest.into(), mode: mode.into(), path: path.into() }),
                _ => Err(wrong()),
            }
        })
        .collect::<Result<Vec<Entry>, String>>()?;
    Ok(Old { at: at.to_path_buf(), kept, made: Made { from, when, commit, dirty, tree }, files })
}

/// What stands where a project's old tree goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Nothing,
    Tree(Old),
    /// Something PRISM made no tree of, with what its record reads as where
    /// it holds one.
    Other(Option<String>),
}

pub fn standing(at: &Path, me: &User) -> Standing {
    if fs::symlink_metadata(at).is_err() {
        return Standing::Nothing;
    }
    // Whoever makes a name in a place open to all holds what stands there,
    // its record too: A tree is PRISM's only in a folder that is `me`'s.
    if let Some(why) = user::not_held(at, Some(me)) {
        return Standing::Other(Some(why));
    }
    let record = at.join(RECORD);
    match read_record(at) {
        Ok(old) if !old.kept => Standing::Tree(old),
        Ok(_) => Standing::Other(Some(format!("{} is the record of a build PRISM kept", record.display()))),
        Err(_) if fs::symlink_metadata(&record).is_err() => Standing::Other(None),
        Err(e) => Standing::Other(Some(e)),
    }
}

/// Why no form takes the place of what stands at `at`, which PRISM did not
/// make.
pub fn not_made(at: &Path, why: Option<&str>) -> String {
    let why = why.map(|why| format!(" ({why})")).unwrap_or_default();
    format!("{} stands already and PRISM did not make it{why}: PRISM removes only a tree it made", at.display())
}

/// Refused where anything stands at `at`, where a tree is about to be made.
fn free(at: &Path, me: &User) -> Result<(), String> {
    match standing(at, me) {
        Standing::Nothing => Ok(()),
        Standing::Tree(_) => Err(format!("{} stands already: One old tree a project, and --replace puts this folder in its place", at.display())),
        Standing::Other(why) => Err(not_made(at, why.as_deref())),
    }
}

/// Each of `with` as a file of `folder`, by its path from there.
fn extras(folder: &Path, with: &[String]) -> Result<Vec<String>, String> {
    match with.iter().find(|extra| !inside(extra) || !folder.join(extra).is_file()) {
        Some(extra) => Err(format!("--with {extra}: no file of {}, by its path from there", folder.display())),
        None => Ok(with.to_vec()),
    }
}

/// Refused where a record could not list `names` of `folder`, each on a
/// line of its own, or one of them is the record's own name.
fn recordable(folder: &Path, names: &[String]) -> Result<(), String> {
    if let Some(bad) = names.iter().find(|n| n.contains('\n') || !inside(n)) {
        return Err(format!("{bad:?}: a path of that kind goes in no record"));
    }
    if names.iter().any(|n| n == RECORD) || folder.to_string_lossy().contains('\n') {
        return Err(format!("{}: {RECORD} is the name of the tree's own record", folder.display()));
    }
    Ok(())
}

/// Make the folder a tree is about to be written in, `me`'s and closed to
/// everyone else. Nothing stood at `at` a moment ago, so what stands there
/// by now is someone else's: It is left as it is and no tree is made.
fn begun(at: &Path, me: &User) -> Result<(), String> {
    let above = at.parent().map_or(Ok(()), |above| user::make_dirs(above, Some(me)));
    above.and_then(|()| DirBuilder::new().mode(0o755).create(at)).and_then(|()| user::give(at, Some(me))).map_err(|e| format!("{}: {e}", at.display()))
}

/// Copy the file or link at `from` to `to`, its mode and its time kept.
fn copied(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return symlink(fs::read_link(from)?, to);
    }
    fs::copy(from, to)?;
    File::options().write(true).open(to)?.set_modified(meta.modified()?)
}

/// Make `folder`'s old tree at `at`, `me`'s: Every file git sees there and
/// each of `with`, a file it ignores that the tree needs, copied with its
/// mode and its time, then read back against the folder's own. Refused
/// where anything stands at `at`, and what a copy that fails had made is
/// removed. Also the folders git names that hold a repository of their own,
/// which no copy follows.
pub fn make(folder: &Path, at: &Path, with: &[String], me: &User) -> Result<(Old, Vec<String>), String> {
    let folder = fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    free(at, me)?;
    let mut names = seen(&folder, me)?;
    names.extend(extras(&folder, with)?);
    names.sort();
    names.dedup();
    recordable(&folder, &names)?;
    let commit = said("rev-parse", tools::git(&folder, &["rev-parse", "--verify", "--quiet", "HEAD"], me).answer()).map(|c| c.trim().to_string()).unwrap_or_default();
    let dirty = !said("status", tools::git(&folder, &["status", "--porcelain", "--", "."], me).answer())?.trim().is_empty();
    let copy = || -> Result<(Old, Vec<String>), String> {
        let (mut files, mut folders) = (Vec::with_capacity(names.len()), Vec::new());
        for name in &names {
            let theirs = match stands(&folder, name).map_err(|e| format!("{}: {e}", folder.join(name).display()))? {
                Stands::File(theirs) => theirs,
                Stands::Folder => {
                    folders.push(name.clone());
                    continue;
                }
                // A file git lists and the folder no longer holds is no part
                // of the folder as it stands.
                Stands::Nothing => continue,
            };
            copied(&folder.join(name), &at.join(name)).map_err(|e| format!("{}: {e}", at.join(name).display()))?;
            match stands(at, name).map_err(|e| format!("{}: {e}", at.join(name).display()))? {
                Stands::File(ours) if ours == theirs => files.push(ours),
                _ => return Err(format!("{name} did not copy as it stands in {}", folder.display())),
            }
        }
        let when = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let old = Old { at: at.to_path_buf(), kept: false, made: Made { from: folder.clone(), when, commit, dirty, tree: tree_digest(&files) }, files };
        fs::write(at.join(RECORD), written(&old)).map_err(|e| format!("{}: {e}", at.join(RECORD).display()))?;
        user::give_tree(at, Some(me)).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok((old, folders))
    };
    begun(at, me)?;
    let made = copy();
    if made.is_err() {
        let _ = fs::remove_dir_all(at);
    }
    made
}

/// The index git writes a commit's files out from, in the tree being made
/// and gone from it before its record is written.
const INDEX: &str = ".prism-old.index";

/// A commit as a tree is made of it: Its hash, the top of the repository,
/// the folder's own tree in it by a name git reads, and that tree's every
/// entry as git lists them.
struct Commit {
    commit: String,
    top: PathBuf,
    tree: String,
    listed: String,
}

/// The commit `named` in the repository `folder` stands in, and the
/// folder's own tree in it: The whole of it where the folder is the
/// repository's, its path from the top otherwise.
fn commit_of(folder: &Path, named: &str, me: &User) -> Result<Commit, String> {
    let none = || format!("--commit {named}: no commit of the repository {} stands in", folder.display());
    if named.is_empty() || named.starts_with('-') {
        return Err(none());
    }
    let asked = |what: &str, words: &[&str]| said(what, tools::git(folder, words, me).answer());
    let commit = asked("rev-parse", &["rev-parse", "--verify", "--quiet", &format!("{named}^{{commit}}")]).map_err(|_| none())?.trim().to_string();
    let top = PathBuf::from(asked("rev-parse", &["rev-parse", "--show-toplevel"])?.trim_end_matches('\n'));
    let under = asked("rev-parse", &["rev-parse", "--show-prefix"])?;
    let under = under.trim_end_matches('\n').trim_end_matches('/');
    let tree = if under.is_empty() { format!("{commit}^{{tree}}") } else { format!("{commit}:{under}") };
    let listed = asked("ls-tree", &["ls-tree", "-r", "-z", "--full-tree", &tree]).map_err(|_| format!("--commit {named}: {} is no folder of that commit", folder.display()))?;
    Ok(Commit { commit, top, tree, listed })
}

/// Whether a tree of `folder` can be made as asked, for the asking ahead
/// of removing the one that stands: The commit where one is `named`, and
/// each of `with`.
pub fn asks(folder: &Path, named: Option<&str>, with: &[String], me: &User) -> Result<(), String> {
    let folder = fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    if let Some(named) = named {
        commit_of(&folder, named, me)?;
    }
    extras(&folder, with).map(|_| ())
}

/// Make the old tree at `at` of `folder` as the commit `named` holds it,
/// with nothing the folder holds since: For the release before, where
/// `make` is for the change in hand. git writes every file of the commit
/// under the folder out from an index of the tree's own, the repository's
/// index and its files left as they are, and reads the tree back against
/// that index. Each of `with` is the folder's file as it stands now.
/// Refused where anything stands at `at`, and what a copy that fails had
/// made is removed. Also the folders the commit names that hold a
/// repository of their own, which no copy follows.
pub fn make_of(folder: &Path, named: &str, at: &Path, with: &[String], me: &User) -> Result<(Old, Vec<String>), String> {
    let folder = fs::canonicalize(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    free(at, me)?;
    let Commit { commit, top, tree, listed } = commit_of(&folder, named, me)?;
    let (mut names, mut folders) = (Vec::new(), Vec::new());
    for entry in listed.split('\0').filter(|entry| !entry.is_empty()) {
        // Each is its mode, its kind and its object, then a tab and its path.
        let (head, path) = entry.split_once('\t').ok_or_else(|| format!("git ls-tree: {entry:?} is no entry of a tree"))?;
        match head.split(' ').nth(1) {
            Some("blob") => names.push(path.to_string()),
            _ => folders.push(path.to_string()),
        }
    }
    let extra = extras(&folder, with)?;
    recordable(&folder, &names)?;
    recordable(&folder, &extra)?;
    if names.iter().chain(&extra).any(|n| n == INDEX) {
        return Err(format!("{}: {INDEX} is the name of the index the tree is written out from", folder.display()));
    }
    let copy = || -> Result<Old, String> {
        let index = at.join(INDEX);
        let own = |what: &str, words: &[&str]| said(what, tools::git(&top, words, me).env("GIT_INDEX_FILE", &index).env("GIT_WORK_TREE", at).answer());
        own("read-tree", &["read-tree", &tree])?;
        own("checkout-index", &["checkout-index", "--all", "--force", &format!("--prefix={}/", at.display())])?;
        // git's own word that the tree is the commit's, file by file.
        own("update-index", &["update-index", "-q", "--refresh"])?;
        own("diff-files", &["diff-files", "--quiet"]).map_err(|e| format!("{} did not come out as {named} holds it: {e}", at.display()))?;
        fs::remove_file(&index).map_err(|e| format!("{}: {e}", index.display()))?;
        for name in &extra {
            copied(&folder.join(name), &at.join(name)).map_err(|e| format!("{}: {e}", at.join(name).display()))?;
        }
        let mut all: Vec<&String> = names.iter().chain(&extra).collect();
        all.sort();
        all.dedup();
        let mut files = Vec::with_capacity(all.len());
        for name in all {
            match stands(at, name).map_err(|e| format!("{}: {e}", at.join(name).display()))? {
                Stands::File(ours) => files.push(ours),
                _ => return Err(format!("{name} did not come out of {named}")),
            }
        }
        let when = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let old = Old { at: at.to_path_buf(), kept: false, made: Made { from: folder.clone(), when, commit: commit.clone(), dirty: false, tree: tree_digest(&files) }, files };
        fs::write(at.join(RECORD), written(&old)).map_err(|e| format!("{}: {e}", at.join(RECORD).display()))?;
        user::give_tree(at, Some(me)).map_err(|e| format!("{}: {e}", at.display()))?;
        Ok(old)
    };
    begun(at, me)?;
    let made = copy();
    if made.is_err() {
        let _ = fs::remove_dir_all(at);
    }
    made.map(|old| (old, folders))
}

impl Old {
    /// Each file it no longer holds as its record lists it: Changed, gone
    /// or of another mode. What stands beside them in a tree is its builds'.
    pub fn changed(&self) -> Vec<String> {
        let same = |e: &&Entry| matches!(stands(&self.at, &e.path), Ok(Stands::File(now)) if now == **e);
        self.files.iter().filter(|e| !same(e)).map(|e| e.path.clone()).collect()
    }

    /// Why the program at `path`, which stands in it, is not known to be of
    /// its tree: A kept build vouches for the programs it kept as it kept
    /// them, and a tree for what stands in it while every file it copied is
    /// as it was copied.
    pub fn vouches(&self, path: &Path) -> Result<(), String> {
        if !self.kept {
            return match self.changed().len() {
                0 => Ok(()),
                n => Err(format!("{} no longer holds {n} of its files as copied", self.at.display())),
            };
        }
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match self.changed().contains(&name) || !self.files.iter().any(|f| f.path == name) {
            true => Err(format!("{} is not as PRISM kept it", path.display())),
            false => Ok(()),
        }
    }

    /// Keep `programs` of what the tree built in a folder of `dir` named by
    /// its digest, `me`'s, each a path from the tree, under a record of the
    /// tree they came from: The folder.
    pub fn keep(&self, programs: &[String], dir: &Path, me: &User) -> Result<PathBuf, String> {
        let to = dir.join(&self.made.tree);
        let mut named = Vec::with_capacity(programs.len());
        for program in programs {
            let name = Path::new(program).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            if !inside(program) || !self.at.join(program).is_file() || name == RECORD {
                return Err(format!("--keep {program}: no file of {}, by its path from there", self.at.display()));
            }
            if named.contains(&name) {
                return Err(format!("--keep {program}: two programs called {name} do not keep in one folder"));
            }
            named.push(name);
        }
        user::make_dirs(&to, Some(me)).map_err(|e| format!("{}: {e}", to.display()))?;
        let mut files = Vec::with_capacity(programs.len());
        for (program, name) in programs.iter().zip(&named) {
            let _ = fs::remove_file(to.join(name));
            copied(&self.at.join(program), &to.join(name)).map_err(|e| format!("{}: {e}", to.join(name).display()))?;
            match stands(&to, name).map_err(|e| format!("{}: {e}", to.join(name).display()))? {
                Stands::File(kept) => files.push(kept),
                _ => return Err(format!("{} did not keep", to.join(name).display())),
            }
        }
        let record = Old { at: to.clone(), kept: true, made: self.made.clone(), files };
        fs::write(to.join(RECORD), written(&record)).map_err(|e| format!("{}: {e}", to.join(RECORD).display()))?;
        user::give_tree(&to, Some(me)).map_err(|e| format!("{}: {e}", to.display()))?;
        Ok(to)
    }

    /// Remove it. A tree goes whole, with what it built. Of a kept build go
    /// the programs its record names and the record, and its folder where
    /// that leaves it empty.
    pub fn remove(self) -> Result<(), String> {
        if !self.kept {
            return fs::remove_dir_all(&self.at).map_err(|e| format!("{}: {e}", self.at.display()));
        }
        for name in self.files.iter().map(|f| f.path.as_str()).chain([RECORD]) {
            let _ = fs::remove_file(self.at.join(name));
        }
        fs::remove_dir(&self.at).map_err(|e| format!("{}: {e}", self.at.display()))
    }
}

/// The builds kept in `dir`, the latest tree's first.
pub fn kept(dir: &Path) -> Vec<Old> {
    let mut found: Vec<Old> = fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|kept| read_record(&kept.path()).ok()).filter(|old| old.kept).collect();
    found.sort_by(|a, b| b.made.when.cmp(&a.made.when).then_with(|| a.made.tree.cmp(&b.made.tree)));
    found
}

/// The old tree, or the build kept of one, that the program at `path`
/// stands in.
pub fn of_program(path: &Path) -> Option<Old> {
    let real = fs::canonicalize(path).ok()?;
    real.ancestors().skip(1).find(|dir| dir.join(RECORD).is_file()).and_then(|dir| read_record(dir).ok())
}

/// The build the program at `path` is: Its digest, and the tree it was
/// built in. That is None where it stands in no tree PRISM made, and why
/// where the one it stands in does not vouch for it or stands in a folder
/// that is not `me`'s to trust.
pub fn build_of(path: &Path, me: &User) -> io::Result<(String, Result<Option<Made>, String>)> {
    let binary = sha256::hex_of_file(path)?;
    let tree = match of_program(path) {
        Some(old) => match user::not_held(&old.at, Some(me)) {
            Some(why) => Err(why),
            None => old.vouches(path).map(|()| Some(old.made)),
        },
        None => Ok(None),
    };
    Ok((binary, tree))
}
