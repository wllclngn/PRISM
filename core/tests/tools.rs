mod common;

use std::ffi::OsStr;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{as_helper, fixture, program, role};
use prism_core::tools;
use prism_core::user::User;

/// The one the cases below run again, with an environment of its own.
#[test]
fn helper() {
    match role().as_deref() {
        None => {}
        Some("git") => {
            let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the repository"));
            let out = tools::git(&dir, &["ls-files"], &User::invoking().unwrap()).output().unwrap();
            println!("LISTED {}", String::from_utf8_lossy(&out.stdout).trim());
        }
        Some("asks") => {
            let lines = |text: &str| {
                let mut file = tools::unnamed().unwrap();
                file.write_all(text.as_bytes()).unwrap();
                file.seek(SeekFrom::Start(0)).unwrap();
                Some(file)
            };
            println!("ANSWERED {:?}", tools::sublimation(["count", "-"], lines("a\nb\n"), "count").map(|bytes| String::from_utf8(bytes).unwrap()));
            println!("NOTHING {:?}", tools::sublimation(["none"], None, "none").map(|bytes| String::from_utf8(bytes).unwrap()));
            println!("REFUSED {:?}", tools::sublimation(["refuses"], None, "refuses, here"));
        }
        Some("unnamed") => {
            // The name such a file once took for a moment, taken ahead of it.
            let taken = std::env::temp_dir().join(format!("prism-lines-{}-0", std::process::id()));
            fs::write(taken, "another's\n").unwrap();
            let made = tools::unnamed().and_then(|file| file.metadata()).map(|meta| (meta.nlink(), meta.mode() & 0o7777));
            println!("UNNAMED {made:?}");
        }
        Some(other) => panic!("unknown role {other}"),
    }
}

#[test]
fn a_program_is_the_first_of_its_name_that_runs_or_the_path_it_is() {
    let dir = fixture("tools-path");
    for folder in ["shut", "first", "second"] {
        program(&dir.join(folder).join("tool"), "#!/bin/sh\n");
    }
    fs::set_permissions(dir.join("shut/tool"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::create_dir_all(dir.join("shut/folder")).unwrap();
    let path = ["none", "shut", "first", "second"].map(|folder| dir.join(folder).display().to_string()).join(":");
    let found = |name: &str| tools::found(name, Some(OsStr::new(&path)));
    assert_eq!(found("tool"), Some(dir.join("first/tool")));
    assert_eq!((found("folder"), found("gone"), found("")), (None, None, None));
    let (shut, second) = (dir.join("shut/tool"), dir.join("second/tool"));
    assert_eq!((found(shut.to_str().unwrap()), found(second.to_str().unwrap())), (None, Some(second.clone())));
    assert_eq!(tools::found("tool", None), None, "no PATH, and nothing to look in");
    assert!(tools::on_path("sh").is_some_and(|sh| sh.ends_with("sh") && tools::runs(&sh)));
}

#[test]
fn a_shell_reads_each_word_back_as_it_was() {
    let words = ["plain-word_1.0/x:y,z=@%+", "two words", "it's", "$(true)", "", "~", "a\nb", "*", "back\\slash", "\u{e9}", "'"];
    for word in words {
        for written in [tools::quote(word), tools::single_quoted(word)] {
            let out = Command::new("sh").args(["-c", &format!("printf %s {written}")]).output().unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), word, "{written}");
        }
    }
    assert_eq!(tools::quote(words[0]), words[0]);
    assert_eq!((tools::quote("$(true)"), tools::quote("")), ("'$(true)'".into(), "''".into()));
    // Bare, the shell reads the one as its own and the other as an assignment.
    assert_eq!((tools::single_quoted("time"), tools::single_quoted("A=1")), ("'time'".into(), "'A=1'".into()));
}

/// A repository at `dir`/`name` that tracks one file.
fn repository(dir: &Path, name: &str) -> PathBuf {
    let at = dir.join(name);
    fs::create_dir_all(&at).unwrap();
    fs::write(at.join(format!("{name}.txt")), "").unwrap();
    for words in [&["init", "-q"][..], &["add", "-A"]] {
        let mut git = Command::new("git");
        git.arg("-C").arg(&at).args(words).env("GIT_CONFIG_GLOBAL", "/dev/null");
        for name in tools::GIT_REDIRECT {
            git.env_remove(name);
        }
        assert!(git.status().expect("git is on PATH").success());
    }
    at
}

#[test]
fn git_reads_the_repository_it_is_asked_of_under_a_hook_of_another() {
    let dir = fixture("tools-git");
    let (own, other) = (repository(&dir, "own"), repository(&dir, "other"));
    let mut helper = as_helper("git");
    helper.env("PRISM_TEST_DIR", &own).env("GIT_DIR", other.join(".git")).env("GIT_INDEX_FILE", other.join(".git/index")).env("GIT_WORK_TREE", &other);
    let out = helper.output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "LISTED own.txt"), "{said}");
}

#[test]
fn a_file_with_no_name_is_read_back_and_leaves_none() {
    let mut file = tools::unnamed().unwrap();
    file.write_all(b"a\nb\n").unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    assert_eq!((text.as_str(), file.metadata().unwrap().nlink()), ("a\nb\n", 0));
}

/// The file is made under no name at all, so a name another user took in
/// the folder for temporary files neither stops it nor is handed it, and
/// no one else opens it while it is written.
#[test]
fn a_file_with_no_name_takes_none_another_took() {
    let dir = fixture("tools-unnamed");
    let out = as_helper("unnamed").env("TMPDIR", &dir).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(said.lines().any(|line| line == "UNNAMED Ok((0, 384))"), "{said}");
    let left: Vec<PathBuf> = fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(fs::read_to_string(&left[0]).unwrap(), "another's\n");
}

/// An answer to nothing matched is an answer, and any other end is an error
/// in sublimation's own words.
#[test]
fn sublimation_is_asked_for_json_and_its_refusal_is_told() {
    let dir = fixture("tools-asked");
    program(
        &dir.join("bin/sublimation"),
        "#!/bin/sh\ncase \"$*\" in\n'count - --json') printf 'json %s' \"$(cat | tr '\\n' ,)\" ;;\n'none --json') printf empty ; exit 1 ;;\n*) echo \"no such verb: $*\" >&2 ; exit 2 ;;\nesac\n",
    );
    let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap_or_default());
    let out = as_helper("asks").env("PATH", path).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    for line in [
        "ANSWERED Ok(\"json a,b,\")",
        "NOTHING Ok(\"empty\")",
        "REFUSED Err(\"sublimation refuses, here: exited 2: no such verb: refuses --json\")",
    ] {
        assert!(said.lines().any(|said| said == line), "{line} in:\n{said}");
    }
}
