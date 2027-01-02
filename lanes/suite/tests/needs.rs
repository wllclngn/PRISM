mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixListener;
use std::path::Path;

use common::{as_helper, fixture, program};
use prism_core::user::User;
use prism_suite::file;
use prism_suite::needs;

/// What this box lacks of `needs`, the words of a step's needs, for a
/// project at `root` whose step starts with `env`.
fn lacks(root: &Path, needs: &str, env: &str) -> Vec<String> {
    let text = format!("project = \"x\"\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\"\nneeds = {{ {needs} }}\nenv = {{ {env} }}");
    let read = file::suite_of(&text, root, Path::new("/home/u"));
    assert_eq!(read.faults, Vec::<String>::new());
    let asked = |words: &[String]| vec![format!("asked of {}", words.join(" "))];
    needs::unmet(&read.project, &read.project.steps[0], &User::invoking().unwrap(), &asked)
}

#[test]
fn helper() {
    let Some(role) = std::env::var_os("PRISM_TEST_ROLE") else { return };
    assert_eq!(role, "pipewire");
    println!("LACKS {:?}", lacks(Path::new("/"), "pipewire = true", ""));
}

#[test]
fn a_step_with_everything_it_needs_lacks_nothing() {
    let dir = fixture("has");
    program(&dir.join("tool"), "#!/bin/sh\n");
    // One that is its owner's alone, who the step runs as.
    fs::write(dir.join("own"), "").unwrap();
    fs::set_permissions(dir.join("own"), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(lacks(&dir, "programs = [\"sh\", \"./tool\"], paths = [\"tool\", \"/usr\"], devices = [\"/dev/null\", \"own\"], hosts = [\"localhost\"]", ""), Vec::<String>::new());
    assert_eq!(lacks(&dir, "", ""), Vec::<String>::new());
}

#[test]
fn each_lack_is_named_in_the_files_order() {
    let dir = fixture("lacks");
    fs::write(dir.join("plain"), "").unwrap();
    fs::write(dir.join("shut"), "").unwrap();
    fs::set_permissions(dir.join("shut"), fs::Permissions::from_mode(0o200)).unwrap();
    let me = User::invoking().unwrap().name;
    let at = dir.display();
    assert_eq!(
        lacks(
            &dir,
            "guests = [\"guest.toml\", [\"--only-kernel\", \"host\", \"ticket.toml\"]], hosts = [\"no-such-host.invalid\"], devices = [\"/dev/prism-none\", \"shut\"], paths = [\"gone\"], programs = [\"prism-no-such-program\", \"./plain\"]",
            "",
        ),
        [
            "prism-no-such-program is not on PATH".to_string(),
            format!("{at}/./plain is no program that runs"),
            format!("{at}/gone is not there"),
            "/dev/prism-none is not there".into(),
            format!("{at}/shut is not {me}'s to read and write"),
            "no-such-host.invalid does not resolve: The step reaches it over the network".into(),
            format!("asked of {at}/guest.toml"),
            format!("asked of --only-kernel host {at}/ticket.toml"),
        ]
    );
}

#[test]
fn a_program_is_looked_for_on_the_path_the_step_starts_with() {
    let dir = fixture("path");
    program(&dir.join("prism-own-tool"), "#!/bin/sh\n");
    let path = format!("PATH = \"{}\"", dir.display());
    assert_eq!(lacks(&dir, "programs = [\"prism-own-tool\"]", &path), Vec::<String>::new());
    assert_eq!(lacks(&dir, "programs = [\"prism-own-tool\"]", ""), ["prism-own-tool is not on PATH"]);
    assert_eq!(lacks(&dir, "programs = [\"sh\"]", &path), ["sh is not on PATH"], "the step's own PATH stands in PRISM's place");
}

#[test]
fn a_pipewire_session_is_one_that_answers_at_its_socket() {
    let dir = fixture("pipewire");
    let said = || {
        let out = as_helper("pipewire").env("XDG_RUNTIME_DIR", &dir).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let socket = dir.join("pipewire-0");
    let none = format!("LACKS [\"no PipeWire session answers at {}\"]", socket.display());
    assert!(said().contains(&none), "{}", said());
    let up = UnixListener::bind(&socket).unwrap();
    assert!(said().contains("LACKS []"), "{}", said());
    // The socket's file outlives its session.
    drop(up);
    assert!(socket.exists() && said().contains(&none), "{}", said());
}
