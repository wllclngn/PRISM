mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use common::{as_helper, fixture, logged, message, role};
use prism_core::carry;
use prism_core::child::{self, Spawn};
use prism_core::user::User;

/// What a child prints of the environment it was started in.
const SAYS: &str = "echo \"$HOME|$OWN|$PRISM_CHILD\"";

fn printed(spawn: Spawn) -> String {
    String::from_utf8_lossy(&spawn.output().unwrap().stdout).trim().to_string()
}

/// Where this user's PRISMs leave an environment, and None on a box whose
/// users have no runtime directory.
fn place() -> Option<PathBuf> {
    let uid = fs::metadata("/proc/self").unwrap().uid();
    let run = PathBuf::from(format!("/run/user/{uid}"));
    run.is_dir().then(|| run.join("prism/env"))
}

/// The file of this process there.
fn own_file() -> PathBuf {
    let pid = std::process::id();
    place().unwrap().join(format!("{pid}-{}", child::start_time(pid).unwrap()))
}

#[test]
fn helper() {
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let me = User::invoking().unwrap();
    match role.as_str() {
        // The PRISM that elevates: It leaves its environment and another
        // program takes its place, as sudo does, started with nothing of it.
        "leave" => {
            carry::leave().expect("an environment left");
            println!("FILE {}", own_file().display());
            let err = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "helper", "--nocapture", "--test-threads=1", "--quiet"])
                .env_clear()
                .env("PATH", "/usr/bin:/bin")
                .env("PRISM_TEST_ROLE", "take")
                .env("PRISM_TEST_DIR", &dir)
                .env("XDG_RUNTIME_DIR", &dir)
                .exec();
            panic!("the helper did not start again: {err}");
        }
        "take" => {
            carry::take();
            println!("USERS {}", printed(Spawn::new(["sh", "-c", SAYS]).as_user(&me)));
            println!("PRISMS {}", printed(Spawn::new(["sh", "-c", SAYS])));
        }
        // What stands where the file would be and is no regular file is
        // refused, and the file itself is then taken.
        "refused" => {
            let file = own_file();
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            let users = || printed(Spawn::new(["sh", "-c", SAYS]).as_user(&me));
            let elsewhere = dir.join("environment");
            fs::write(&elsewhere, b"HOME=/linked\0OWN=linked\0").unwrap();
            let _ = fs::remove_file(&file);
            symlink(&elsewhere, &file).unwrap();
            carry::take();
            println!("LINK {}", users());
            fs::remove_file(&file).unwrap();
            assert!(Command::new("mkfifo").arg(&file).status().unwrap().success());
            carry::take();
            println!("PIPE {}", users());
            fs::remove_file(&file).unwrap();
            fs::write(&file, b"HOME=/left\0OWN=a = b\0=nameless\0novalue\0").unwrap();
            carry::take();
            println!("FILE {}", users());
            fs::remove_file(&file).unwrap();
        }
        other => panic!("no such role: {other}"),
    }
}

fn said(text: &str, what: &str) -> String {
    text.lines().find_map(|l| l.strip_prefix(what)).unwrap_or_else(|| panic!("{what}: {text}")).to_string()
}

/// Why a box cannot run these: An environment crosses sudo there.
const NO_PLACE: &str = "the suite runs as a user with a runtime directory of its own, as a login gives one";

/// The environment a PRISM leaves is taken by the program that takes its
/// process's place with an environment of its own, for the children it
/// starts as the invoking user and for no other.
#[test]
fn an_environment_left_is_the_invoking_users_childrens_and_no_other_childs() {
    assert!(place().is_some(), "{NO_PLACE}");
    let dir = fixture("carry");
    let leave = || {
        as_helper("leave")
            .env("PRISM_TEST_DIR", &dir)
            .env("XDG_RUNTIME_DIR", &dir)
            .env("HOME", dir.join("home"))
            .env("OWN", "kept = across")
            .env_remove("SUDO_USER")
            .output()
            .unwrap()
    };
    let out = leave();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(said(&text, "USERS "), format!("{}|kept = across|1", dir.join("home").display()), "{text}");
    assert_eq!(said(&text, "PRISMS "), "||1", "a child that runs as PRISM does takes none of it: {text}");
    let file = PathBuf::from(said(&text, "FILE "));
    let meta = fs::metadata(&file).expect("the file stays, its user's alone");
    assert_eq!((meta.permissions().mode() & 0o777, meta.uid()), (0o600, fs::metadata("/proc/self").unwrap().uid()));

    // The next PRISM that elevates removes what a process that is gone left.
    let next = PathBuf::from(said(&String::from_utf8_lossy(&leave().stdout), "FILE "));
    assert!(!file.exists() && next.exists(), "{} is swept and {} stays", file.display(), next.display());
    fs::remove_file(next).unwrap();
}

#[test]
fn what_is_no_regular_file_of_the_users_own_is_refused_and_said() {
    assert!(place().is_some(), "{NO_PLACE}");
    let dir = fixture("carry-refused");
    let out = as_helper("refused")
        .env("PRISM_TEST_DIR", &dir)
        .env("XDG_RUNTIME_DIR", &dir)
        .env("HOME", "/own")
        .env("OWN", "own")
        .env_remove("SUDO_USER")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(said(&text, "LINK "), "/own|own|1", "a link is not followed: {text}");
    assert_eq!(said(&text, "PIPE "), "/own|own|1", "a pipe is not waited on: {text}");
    assert_eq!(said(&text, "FILE "), "/left|a = b|1", "a value keeps what follows its first =, and a pair with no name or no = is no variable: {text}");
    let refused: Vec<String> = logged(&out.stdout).into_iter().filter(|l| message(l).starts_with("the environment left at ")).collect();
    assert_eq!(refused.len(), 2, "{text}");
    assert!(refused[1].contains("[WARN]") && refused[1].ends_with("is not taken: it is not a file of the invoking user's own"), "{}", refused[1]);
}
