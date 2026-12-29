mod common;

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{as_a_user, as_helper, fixture, program, role, through};
use prism_core::user::{self, User};

/// What puts the first folder it is given over the second, in a mount
/// namespace nothing else sees, and starts the rest of its words as the
/// user again: What the box's root holds reads there as another account's.
const UNDER: &str = r#"mount --bind "$1" "$2" || exit 99
u=$3; g=$4; shift 4
exec unshare -U --map-user="$u" --map-group="$g" "$@""#;

/// What puts the first folder it is given over the second in such a
/// namespace and starts the rest of its words as that namespace's root:
/// What the box's root holds reads there as another account's, and to a
/// PRISM that is root.
const AS_ROOT_UNDER: &str = r#"mount --bind "$1" "$2" || exit 99
shift 2
exec "$@""#;

#[test]
fn helper() {
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's folder"));
    match role.as_str() {
        "make" => match user::make_dirs(&dir, None) {
            Ok(()) => println!("MADE"),
            Err(e) => println!("REFUSED {:?} {e}", e.kind()),
        },
        "ask" => match user::refused(&dir, None) {
            None => println!("HELD"),
            Some(why) => println!("REFUSED {why}"),
        },
        "program" => match user::changeable(&dir, None) {
            None => println!("KEPT"),
            Some(why) => println!("CHANGEABLE {why}"),
        },
        other => panic!("no role {other}"),
    }
}

/// A folder anyone may make names in, as /tmp is: Open to all and sticky.
fn open_to_all(dir: &Path) -> PathBuf {
    let open = dir.join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    open
}

/// The only way PRISM takes a folder that stands in `open`.
fn only_as(open: &Path) -> String {
    format!("PRISM takes a folder in {}, where anyone may make one, only as a real folder of root's or your own that no one else can write to", open.display())
}

fn id(flag: &str) -> String {
    let out = Command::new("id").arg(flag).output().expect("id runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn the_invoking_user_is_the_one_id_names() {
    as_a_user();
    let me = User::invoking().unwrap();
    assert_eq!(me.name, id("-un"));
    assert_eq!(me.uid.to_string(), id("-u"));
    assert_eq!(me.gid.to_string(), id("-g"));
    assert_eq!(User::by_name(&me.name).unwrap(), Some(me.clone()));
    assert_eq!(User::by_uid(me.uid).unwrap(), Some(me.clone()));
    assert!(me.home.is_absolute());
}

#[test]
fn an_unknown_account_is_none() {
    assert_eq!(User::by_name("prism-no-such-user").unwrap(), None);
    assert_eq!(User::by_uid(4_000_000_000).unwrap(), None);
}

#[test]
fn the_groups_are_the_ones_id_names() {
    as_a_user();
    let me = User::invoking().unwrap();
    let groups: BTreeSet<u32> = me.groups().unwrap().into_iter().collect();
    assert!(groups.contains(&me.gid));
    let listed: BTreeSet<u32> = id("-G").split_whitespace().map(|g| g.parse().unwrap()).collect();
    assert_eq!(groups, listed);
}

/// Who opens a file to read and write is read from its mode and its owners as
/// the kernel reads them: One set of bits a user, whatever the others say.
#[test]
fn a_user_opens_what_the_mode_and_the_owners_say() {
    as_a_user();
    let me = User::invoking().unwrap();
    let root = User::by_uid(0).unwrap().unwrap();
    let member = User { uid: 4_000_000_000, ..me.clone() };
    let nobody = User::by_name("nobody").unwrap().unwrap();
    let file = fixture("opens").join("file");
    fs::write(&file, "").unwrap();
    for (mode, own, group, rest) in [
        (0o600, true, false, false),
        (0o660, true, true, false),
        (0o666, true, true, true),
        (0o644, true, false, false),
        (0o442, false, false, false),
        (0o066, false, true, true),
        (0o606, true, false, true),
    ] {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
        let opens = [&me, &member, &nobody, &root].map(|user| user.opens(&file));
        assert_eq!(opens, [own, group, rest, true].map(Some), "{mode:o}");
    }
    assert_eq!(me.opens(Path::new("/nonexistent/prism")), None);
}

/// A file system that keeps a quota for the user says what it leaves, and
/// takes what is written from it. One that keeps none says nothing.
#[test]
fn what_a_users_quota_leaves_is_read_from_the_file_system() {
    let me = User::invoking().unwrap();
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
    let tmp = mounts.lines().rfind(|line| line.split(' ').nth(4) == Some("/tmp")).unwrap_or("");
    assert_eq!(me.quota_left("/tmp".as_ref()).is_some(), tmp.contains("usrquota"), "{tmp}");
    assert_eq!(me.quota_left("/proc".as_ref()), None);
    assert_eq!(me.quota_left("/nonexistent".as_ref()), None);
    // The rest of the box writes there too, so one reading in several is
    // enough to see this write and nothing much beside it.
    let file = fixture("quota").join("filled");
    let taken = || {
        let before = me.quota_left("/tmp".as_ref())?;
        fs::write(&file, vec![1u8; 32 << 20]).unwrap();
        let after = me.quota_left("/tmp".as_ref())?;
        fs::remove_file(&file).unwrap();
        Some(before.saturating_sub(after))
    };
    if file.starts_with("/tmp") && tmp.contains("usrquota") {
        assert!((0..20).filter_map(|_| taken()).any(|taken| (32 << 20..34 << 20).contains(&taken)), "32 MiB written are 32 MiB of the quota");
    }
}

#[test]
fn a_users_environment_is_its_own() {
    let me = User::invoking().unwrap();
    let env = me.env();
    let get = |key: &str| env.iter().find(|(k, _)| *k == key).map(|(_, v)| v.clone());
    assert_eq!(get("HOME"), Some(me.home.clone().into_os_string()));
    assert_eq!(get("USER").unwrap(), me.name.as_str());
    assert_eq!(get("LOGNAME").unwrap(), me.name.as_str());
    let run = format!("/run/user/{}", me.uid);
    assert_eq!(get("XDG_RUNTIME_DIR").is_some(), std::path::Path::new(&run).is_dir());
}

#[test]
fn a_users_home_is_written_as_a_tilde_where_a_path_begins_with_it() {
    let someone = User { name: "someone".into(), uid: 1234, gid: 1234, home: "/home/someone".into() };
    assert_eq!(
        someone.tilde("REPORT /home/someone/.cache/prism/run.log, (/home/someone) and\n\"/home/someone\""),
        "REPORT ~/.cache/prism/run.log, (~) and\n\"~\""
    );
    for other in ["/home/someone2/x", "/home/someone.old/x", "/srv/home/someone/x", "/tmp/prism/someone/x"] {
        assert_eq!(someone.tilde(other), other, "{other} is not the home");
    }
    let rootless = User { home: "/".into(), ..someone };
    assert_eq!(rootless.tilde("/home/someone/x"), "/home/someone/x", "a home of / is no path's beginning");
}

#[test]
fn files_append_and_directories_nest() {
    let dir = fixture("user-files").join("a/b/c");
    user::make_dirs(&dir, None).unwrap();
    assert!(dir.is_dir());
    user::make_dirs(&dir, None).unwrap();
    let file = dir.join("d/log");
    user::append_file(&file, None).unwrap().write_all(b"one\n").unwrap();
    user::append_file(&file, None).unwrap().write_all(b"two\n").unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), "one\ntwo\n");
}

/// A folder anyone may make names in holds a name for whoever makes it
/// first: PRISM makes its own there closed to everyone else, and writes
/// under one that stands only where it is a real folder of the user's that
/// no one else can write to. Nothing is made under one it refuses.
#[test]
fn a_folder_where_anyone_may_make_one_is_taken_only_as_the_user_s_own() {
    as_a_user();
    let open = open_to_all(&fixture("user-held"));
    let only = only_as(&open);
    let refused = |dir: &Path| {
        let e = user::make_dirs(dir, None).expect_err("a folder that is not the user's own is written under");
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "{e}");
        e.to_string()
    };
    // One that does not stand is PRISM's to make, and what it made it takes
    // again.
    let ours = open.join("ours");
    user::make_dirs(&ours.join("a/b"), None).unwrap();
    assert_eq!(fs::metadata(&ours).unwrap().mode() & 0o022, 0, "closed to its group and to others");
    user::make_dirs(&ours.join("a/b/c"), None).unwrap();
    assert!(ours.join("a/b/c").is_dir());
    // Open to its group, to others or to both, as the last folder and as
    // one on the way.
    for mode in [0o777, 0o775, 0o757] {
        let loose = open.join(format!("loose-{mode:o}"));
        fs::create_dir(&loose).unwrap();
        fs::set_permissions(&loose, fs::Permissions::from_mode(mode)).unwrap();
        let said = format!("{} can be written by its group or by others: {only}", loose.display());
        assert_eq!(refused(&loose), said);
        assert_eq!(refused(&loose.join("x/y")), said);
        assert!(!loose.join("x").exists());
    }
    // A link, to a folder of the user's own and to nothing.
    let link = open.join("link");
    symlink(&ours, &link).unwrap();
    assert_eq!(refused(&link.join("x")), format!("{} is a link: {only}", link.display()));
    assert!(!ours.join("x").exists());
    let dangling = open.join("dangling");
    symlink(open.join("nowhere"), &dangling).unwrap();
    assert_eq!(refused(&dangling), format!("{} is a link: {only}", dangling.display()));
    assert_eq!(refused(&dangling.join("x")), format!("{} is a link: {only}", dangling.display()));
    assert!(!open.join("nowhere").exists());
    // A file where the folder would be.
    let file = open.join("file");
    fs::write(&file, "").unwrap();
    assert_eq!(refused(&file.join("x")), format!("{} is no folder: {only}", file.display()));
    // A folder open to all that is not sticky keeps a name for no one.
    let bare = ours.join("bare");
    fs::create_dir(&bare).unwrap();
    fs::set_permissions(&bare, fs::Permissions::from_mode(0o777)).unwrap();
    let said = format!("{} lies where anyone may rename it: {} is open to all and lacks the sticky bit, and PRISM writes under nothing there", bare.join("x").display(), bare.display());
    assert_eq!(refused(&bare.join("x/y")), said);
    assert!(!bare.join("x").exists());
}

/// What PRISM makes it takes again: A folder made under a mask that closes
/// nothing is closed to its group and to others all the same.
#[test]
fn a_folder_made_under_an_open_mask_is_closed_to_everyone_else() {
    let open = open_to_all(&fixture("user-mask"));
    let dir = open.join("made/deep");
    let mut unmasked = Command::new("sh");
    unmasked.args(["-c", "umask 000; exec \"$@\"", "sh"]);
    let mut helper = as_helper("make");
    helper.env("PRISM_TEST_DIR", &dir);
    let out = through(unmasked, &helper).output().expect("sh runs");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "MADE"), "{said}{}", String::from_utf8_lossy(&out.stderr));
    for made in [&open.join("made"), &dir] {
        assert_eq!(fs::metadata(made).unwrap().mode() & 0o7777, 0o755, "{}", made.display());
    }
    user::make_dirs(&dir.join("er"), None).unwrap();
}

/// A folder held to another account is refused by that account's name.
/// What the box's root holds reads as another account's to a user in a
/// namespace of their own, so /usr stands there as the other's folder.
#[test]
fn a_folder_held_to_another_owner_is_refused_by_the_owner_s_name() {
    as_a_user();
    let me = User::invoking().unwrap();
    let open = open_to_all(&fixture("user-theirs"));
    let theirs = open.join("theirs");
    fs::create_dir(&theirs).unwrap();
    let mut under = Command::new("unshare");
    under.args(["-Urm", "sh", "-c", UNDER, "sh", "/usr"]).arg(&theirs).arg(me.uid.to_string()).arg(me.gid.to_string());
    let mut helper = as_helper("make");
    helper.env("PRISM_TEST_DIR", theirs.join("x"));
    let out = through(under, &helper).output().expect("unshare, of util-linux");
    let unmapped: u32 = fs::read_to_string("/proc/sys/kernel/overflowuid").unwrap().trim().parse().unwrap();
    let holder = User::by_uid(unmapped).unwrap().map_or_else(|| format!("uid {unmapped}"), |holder| holder.name);
    let said = String::from_utf8_lossy(&out.stdout);
    let want = format!("REFUSED PermissionDenied {} is {holder}'s: {}", theirs.display(), only_as(&open));
    assert!(said.lines().any(|line| line == want), "{said}{}", String::from_utf8_lossy(&out.stderr));
}

/// A PRISM that runs as root runs for the user who started it: That user's
/// folder is taken with no owner named, as it is for the log of what PRISM
/// starts as root, and another account's is refused all the same. Root of a
/// namespace of the user's own reads the box's root as another account, so
/// /usr stands there as that account's folder and sudo's word names it.
#[test]
fn root_takes_the_folder_of_the_user_who_ran_it_and_no_other_account_s() {
    as_a_user();
    let open = open_to_all(&fixture("user-ran"));
    let theirs = open.join("theirs");
    fs::create_dir(&theirs).unwrap();
    let unmapped: u32 = fs::read_to_string("/proc/sys/kernel/overflowuid").unwrap().trim().parse().unwrap();
    let holder = User::by_uid(unmapped).unwrap().expect("an account under the kernel's overflow uid, as nobody is");
    let asked = |ran_by: Option<&str>| {
        let mut under = Command::new("unshare");
        under.args(["-Urm", "sh", "-c", AS_ROOT_UNDER, "sh", "/usr"]).arg(&theirs);
        let mut helper = as_helper("ask");
        helper.env("PRISM_TEST_DIR", theirs.join("x/y"));
        match ran_by {
            Some(name) => helper.env("SUDO_USER", name),
            None => helper.env_remove("SUDO_USER"),
        };
        let out = through(under, &helper).output().expect("unshare, of util-linux");
        let said = String::from_utf8_lossy(&out.stdout);
        let answer = said.lines().find(|line| *line == "HELD" || line.starts_with("REFUSED "));
        answer.unwrap_or_else(|| panic!("{said}{}", String::from_utf8_lossy(&out.stderr))).to_string()
    };
    let theirs_alone = format!("REFUSED {} is {}'s: {}", theirs.display(), holder.name, only_as(&open));
    assert_eq!(asked(Some(&holder.name)), "HELD", "the folder of the user sudo names");
    assert_eq!(asked(None), theirs_alone, "root that no user started");
    assert_eq!(asked(Some("root")), theirs_alone, "root started by root");
}

/// A folder of root's that anyone may make names in is taken as it stands
/// where it stands in another: A guest's /tmp does, its first root left
/// open to all and sticky by the kernel. A name in it is its maker's to
/// keep, so the one under it is asked as any is in such a place. Root of a
/// namespace of the user's own holds the user's folders as root's.
#[test]
fn a_folder_of_root_s_that_anyone_may_make_names_in_is_taken_as_it_stands() {
    as_a_user();
    let first = open_to_all(&fixture("user-first"));
    let tmp = open_to_all(&first);
    let as_root = |role: &str, dir: &Path| {
        let mut under = Command::new("unshare");
        under.arg("-Ur");
        let mut helper = as_helper(role);
        helper.env("PRISM_TEST_DIR", dir).env_remove("SUDO_USER");
        let out = through(under, &helper).output().expect("unshare, of util-linux");
        let said = String::from_utf8_lossy(&out.stdout);
        let answer = said.lines().find(|line| ["HELD", "MADE"].contains(line) || line.starts_with("REFUSED "));
        answer.unwrap_or_else(|| panic!("{said}{}", String::from_utf8_lossy(&out.stderr))).to_string()
    };
    assert_eq!(as_root("ask", &tmp.join("vmm/bench")), "HELD");
    assert_eq!(as_root("make", &tmp.join("vmm/bench")), "MADE");
    assert_eq!(fs::metadata(tmp.join("vmm")).unwrap().mode() & 0o7777, 0o755, "what PRISM made there is closed");
    // The name under it is asked: A folder there that others can write to
    // is refused by its own name.
    let open = |at: &Path, above: &Path| format!("{} can be written by its group or by others: {}", at.display(), only_as(above));
    let loose = tmp.join("loose");
    fs::create_dir(&loose).unwrap();
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o777)).unwrap();
    assert_eq!(as_root("ask", &loose.join("x")), format!("REFUSED {}", open(&loose, &tmp)));
    // Sticky and open to its group alone, a folder is no place the next
    // name is asked in, so it is refused as any open folder is.
    let group = first.join("group");
    fs::create_dir(&group).unwrap();
    fs::set_permissions(&group, fs::Permissions::from_mode(0o1775)).unwrap();
    assert_eq!(as_root("ask", &group.join("x")), format!("REFUSED {}", open(&group, &first)));
    // The user's own is not root's: Open to all, it is refused.
    let e = user::make_dirs(&tmp.join("x"), None).expect_err("the user's own folder, open to all, is written under");
    assert_eq!(e.to_string(), open(&tmp, &first));
}

/// What root runs is a program no other user could have changed: The file,
/// every folder on the way to it and every link followed there is the
/// user's own or root's, and none is open to its group or to others. The
/// box's own /tmp, root's and sticky, is on the way to each of these and
/// is taken as it stands.
#[test]
fn a_program_is_kept_where_no_one_else_can_write_it_a_folder_or_a_link_on_its_way() {
    as_a_user();
    let dir = fixture("user-program");
    let tool = dir.join("held/bin/tool");
    program(&tool, "#!/bin/sh\n");
    assert_eq!(user::changeable(&tool, None), None);
    assert_eq!(user::changeable(&dir.join("held/bin/../bin/./tool"), None), None, "by a step up and a step in place");
    assert_eq!(user::changeable(Path::new("/usr/bin/env"), None), None, "a program of root's");
    // Links on the way, each to a name beside it, to a whole path and to a
    // link: As the kernel walks them.
    symlink("tool", dir.join("held/bin/beside")).unwrap();
    symlink(&tool, dir.join("held/whole")).unwrap();
    symlink("held/bin", dir.join("folder")).unwrap();
    symlink("folder/beside", dir.join("twice")).unwrap();
    for linked in ["held/bin/beside", "held/whole", "folder/tool", "twice"] {
        assert_eq!(user::changeable(&dir.join(linked), None), None, "{linked}");
    }
    symlink("round", dir.join("round")).unwrap();
    assert_eq!(user::changeable(&dir.join("round"), None), Some(format!("{} is reached through more than 40 links", dir.join("round").display())));
    // What is no program: A folder, a file on the way and a name that is gone.
    assert_eq!(user::changeable(&dir.join("held/bin"), None), Some(format!("{} is no file", dir.join("held/bin").display())));
    assert_eq!(user::changeable(&tool.join("x"), None), Some(format!("{} is no folder", tool.display())));
    let said = user::changeable(&dir.join("held/gone"), None).expect("a name that is gone is no program");
    assert!(said.starts_with(&format!("{} is not there to ask: ", dir.join("held/gone").display())), "{said}");
    // Open to its group, to others or to both: The file, the folder it
    // stands in and one further up, which a link reaches as any name does.
    let open = |at: &Path| format!("{} can be written by its group or by others", at.display());
    for mode in [0o775, 0o757, 0o777] {
        for loose in [tool.clone(), dir.join("held/bin"), dir.join("held")] {
            let before = fs::metadata(&loose).unwrap().permissions();
            fs::set_permissions(&loose, fs::Permissions::from_mode(mode)).unwrap();
            let said = [&tool, &dir.join("twice")].map(|named| user::changeable(named, None));
            fs::set_permissions(&loose, before).unwrap();
            assert_eq!(said, [Some(open(&loose)), Some(open(&loose))], "{mode:o}");
        }
    }
    // A link that stands where others can write leads where they say, to a
    // program that is kept as to any other.
    fs::create_dir(dir.join("loose")).unwrap();
    fs::set_permissions(dir.join("loose"), fs::Permissions::from_mode(0o777)).unwrap();
    symlink(&tool, dir.join("loose/link")).unwrap();
    assert_eq!(user::changeable(&dir.join("loose/link"), None), Some(open(&dir.join("loose"))));
    // A sticky folder keeps a name for its maker under root alone: The
    // user's own, open to all, is open.
    let sticky = open_to_all(&dir);
    program(&sticky.join("tool"), "#!/bin/sh\n");
    assert_eq!(user::changeable(&sticky.join("tool"), None), Some(open(&sticky)));
}

/// A program another account holds is that account's to change, and so is
/// one under a folder of its. What the box's root holds reads as another
/// account's in a namespace of the user's own, the root folder first, and
/// to root there it is the folder of the user sudo names.
#[test]
fn a_program_another_account_holds_is_changeable_by_its_name() {
    as_a_user();
    let me = User::invoking().unwrap();
    let unmapped: u32 = fs::read_to_string("/proc/sys/kernel/overflowuid").unwrap().trim().parse().unwrap();
    let holder = User::by_uid(unmapped).unwrap().expect("an account under the kernel's overflow uid, as nobody is");
    let asked = |words: &[String], ran_by: Option<&str>| {
        let mut under = Command::new("unshare");
        under.args(words);
        let mut helper = as_helper("program");
        helper.env("PRISM_TEST_DIR", "/usr/bin/env");
        match ran_by {
            Some(name) => helper.env("SUDO_USER", name),
            None => helper.env_remove("SUDO_USER"),
        };
        let out = through(under, &helper).output().expect("unshare, of util-linux");
        let said = String::from_utf8_lossy(&out.stdout);
        let answer = said.lines().find(|line| *line == "KEPT" || line.starts_with("CHANGEABLE "));
        answer.unwrap_or_else(|| panic!("{said}{}", String::from_utf8_lossy(&out.stderr))).to_string()
    };
    let as_user = ["-U".to_string(), format!("--map-user={}", me.uid), format!("--map-group={}", me.gid)];
    let as_root = ["-Ur".to_string()];
    let theirs = format!("CHANGEABLE / is {}'s", holder.name);
    assert_eq!(asked(&as_user, None), theirs, "a user, of what the box's root holds");
    assert_eq!(asked(&as_root, None), theirs, "root that no user started");
    assert_eq!(asked(&as_root, Some(&holder.name)), "KEPT", "the folder of the user sudo names");
}

/// A link at a file's name leads where its maker chose: PRISM appends
/// through none, to a file that stands or to one it would make.
#[test]
fn a_file_is_appended_to_through_no_link() {
    let dir = fixture("user-links");
    let kept = dir.join("kept");
    fs::write(&kept, "kept\n").unwrap();
    for (name, to) in [("link", kept.clone()), ("dangling", dir.join("unmade"))] {
        let link = dir.join(name);
        symlink(&to, &link).unwrap();
        let e = user::append_file(&link, None).expect_err("a link is appended through");
        assert_eq!((e.kind(), e.to_string()), (io::ErrorKind::InvalidInput, format!("{} is a link, and PRISM appends through none", link.display())));
    }
    assert_eq!(fs::read_to_string(&kept).unwrap(), "kept\n");
    assert!(!dir.join("unmade").exists());
    user::append_file(&kept, None).unwrap().write_all(b"more\n").unwrap();
    assert_eq!(fs::read_to_string(&kept).unwrap(), "kept\nmore\n");
}
