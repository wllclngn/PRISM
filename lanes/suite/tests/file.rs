mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{fixture, parsed, project};
use prism_suite::file::{self, Found, Hold, Kept, Need, Step};

fn pair(name: &str, value: &str) -> (String, String) {
    (name.into(), value.into())
}

#[test]
fn a_file_reads_as_its_project_wrote_it() {
    let read = parsed(
        "demiurge",
        r#"
project = "demiurge"
env = { CARGO_TARGET_DIR = "/tmp/demiurge-build" }

[[step]]
name = "image"
run = ["prism", "vm", "build", "tests/qemu/guest.toml"]
limit = "30m"
box = "wait"

[[step]]
name = "cargo"
run = ["python3", "tests/suite.py", "cargo", ""]
limit = "1h30m"
after = ["image", "quark:build"]
needs = { programs = ["cargo", "tools/check"], paths = ["core"], devices = ["/dev/kvm"], hosts = ["github.com"], pipewire = true, guests = ["tests/qemu/guest.toml", ["--only-kernel", "host", "~/ticket.toml"]] }
warn = [3]
skip = [77, 78]
box = "hold"
scratch = true
env = { RUST_BACKTRACE = "1" }

[[step]]
name = "card"
run = ["python3", "tests/qemu/card_suite.py"]
limit = "50m"
held = "it ends the desktop session"

[[step]]
name = "media"
run = ["prism", "bench", "media"]
limit = "90s"
bench = "it loads the box for a minute"
"#,
    );
    assert_eq!(read.faults, Vec::<String>::new());
    assert!(read.parsed);
    assert_eq!((read.project.name.as_str(), read.project.root.as_path()), ("demiurge", Path::new("/work/demiurge")));
    assert_eq!(read.project.env, [pair("CARGO_TARGET_DIR", "/tmp/demiurge-build")]);
    let [image, cargo, card, media] = read.project.steps.as_slice() else { panic!("four steps: {:?}", read.project.steps) };
    assert_eq!(
        image,
        &Step {
            name: "image".into(),
            run: ["prism", "vm", "build", "tests/qemu/guest.toml"].map(String::from).to_vec(),
            limit: Duration::from_secs(1800),
            hold: Hold::Wait,
            ..Step::default()
        }
    );
    assert_eq!(
        cargo,
        &Step {
            name: "cargo".into(),
            // An empty word is a command's to have.
            run: ["python3", "tests/suite.py", "cargo", ""].map(String::from).to_vec(),
            limit: Duration::from_secs(5400),
            after: vec!["image".into(), "quark:build".into()],
            needs: vec![
                Need::Program("cargo".into()),
                Need::Program("/work/demiurge/tools/check".into()),
                Need::Path("/work/demiurge/core".into()),
                Need::Device("/dev/kvm".into()),
                Need::Host("github.com".into()),
                Need::PipeWire,
                Need::Guest(vec!["/work/demiurge/tests/qemu/guest.toml".into()]),
                Need::Guest(["--only-kernel", "host", "/home/u/ticket.toml"].map(String::from).to_vec()),
            ],
            warn: vec![3],
            skip: vec![77, 78],
            hold: Hold::Hold,
            scratch: true,
            kept: None,
            env: vec![pair("RUST_BACKTRACE", "1")],
        }
    );
    assert_eq!(card.kept, Some(Kept::Held("it ends the desktop session".into())));
    assert_eq!((media.kept.as_ref(), media.limit), (Some(&Kept::Bench("it loads the box for a minute".into())), Duration::from_secs(90)));
    assert_eq!((card.hold, card.scratch), (Hold::None, false), "a step that says neither is light and takes no folder");
}

#[test]
fn a_path_is_the_projects_own_unless_it_opens_with_the_home_or_names_the_folder_beside() {
    let read = parsed(
        "vector",
        r#"
project = "vector"
env = { CACHE = "~/.cache/vector", HERE = "build" }
[[step]]
name = "suite"
run = ["~/bin/run", "-DROOT={beside}/montauk/build", "{beside}/serpent/tests/guest.toml", "a~/b", "~"]
limit = "1m"
needs = { paths = ["~/models", "{beside}/serpent", "/dev/shm", "fixtures"], programs = ["~/bin/run"] }
"#,
    );
    assert_eq!(read.faults, Vec::<String>::new());
    assert_eq!(read.project.env, [pair("CACHE", "/home/u/.cache/vector"), pair("HERE", "build")]);
    let step = &read.project.steps[0];
    assert_eq!(step.run, ["/home/u/bin/run", "-DROOT=/work/montauk/build", "/work/serpent/tests/guest.toml", "a~/b", "/home/u"]);
    assert_eq!(
        step.needs,
        [
            Need::Program("/home/u/bin/run".into()),
            Need::Path("/home/u/models".into()),
            Need::Path("/work/serpent".into()),
            Need::Path("/dev/shm".into()),
            Need::Path("/work/vector/fixtures".into()),
        ]
    );
}

#[test]
fn one_read_names_every_fault_of_a_file() {
    let read = parsed(
        "demiurge",
        r#"
project = "a project"
include = "other.toml"
env = { "1X" = "y", PRISM_LOG = "z", N = 3 }

[[step]]
run = ["true"]
limit = "1m"

[[step]]
name = "a:b"
run = "make test"
limit = 30

[[step]]
name = "build"
run = []
limit = "30"
only_if = "linux"
retries = 2
box = "held"
warn = [0]
skip = "77"
scratch = "yes"

[[step]]
name = "build"
run = ["", "x"]
after = ["", "x"]
env = 3
needs = { programs = "cargo", files = ["x"], pipewire = 1, guests = [["--only-kernel"]] }

[[step]]
name = "test"
run = [1]
limit = "0m"
after = ["a:b:c"]
warn = [3, 77]
skip = [77]
bench = ""
held = "why"
scratch = true
env = { TMPDIR = "/tmp" }
needs = ["cargo"]
"#,
    );
    let codes = "Write it as a list of exit codes from 1 to 255, such as [77]: 0 is a pass";
    let time = "Write it as a time in h, m and s, such as \"30m\" or \"1h30m\"";
    let label = "A name holds no blank, comma or colon and does not open with a dash";
    assert_eq!(
        read.faults,
        [
            "the file: include is no word of a suite's: Its words are project, env and step".to_string(),
            format!("project = \"a project\": {label}"),
            "the file: env holds \"1X\", which is no variable's name".into(),
            "the file: env N = 3: Write it as a string".into(),
            "the file: env sets PRISM_LOG, which PRISM sets for every step itself".into(),
            "step 1: name is not given".into(),
            format!("step 2: name = \"a:b\": {label}"),
            "step 2: run = \"make test\": Write it as a list of words and never as a shell line, such as [\"python3\", \"tests/run.py\"]".into(),
            format!("step 2: limit = 30: {time}"),
            "step build: only_if and retries are no words of a step's: Its words are name, run, limit, after, needs, warn, skip, box, scratch, env, bench and held".into(),
            "step build: run holds no command".into(),
            format!("step build: limit = \"30\": {time}"),
            format!("step build: warn = [0]: {codes}"),
            format!("step build: skip = \"77\": {codes}"),
            "step build: box = \"held\": Write it as \"hold\", where PRISM holds the box for the step, or \"wait\", where the step's command takes the box itself".into(),
            "step build: scratch = \"yes\": Write it as true or false".into(),
            "step build: run names no program: Its first word is empty".into(),
            "step build: limit is not given: The time the step gets, such as limit = \"30m\"".into(),
            "step build: after holds an empty word".into(),
            "step build needs: files is no word of a step's needs: Its words are programs, paths, devices, hosts, pipewire and guests".into(),
            "step build needs: programs = \"cargo\": Write it as a list of strings".into(),
            "step build needs: pipewire = 1: Write it as true or false".into(),
            "step build needs: guests = [[\"--only-kernel\"]]: Write it as a list, each a guest's file or a ticket, or the words prism vm check takes for one, such as [\"--only-kernel\", \"host\", \"tests/ticket.toml\"]".into(),
            "step build: env = 3: Write it as a table, such as { NAME = \"value\" }".into(),
            "step test: run = [1]: Write it as a list of strings".into(),
            format!("step test: limit = \"0m\": {time}"),
            "step test: after holds \"a:b:c\": It names a step of this file, or another project's as PROJECT:STEP".into(),
            "step test: needs = [\"cargo\"]: Write it as a table, such as { programs = [\"cargo\"] }".into(),
            "step test: bench is empty: It says why the step waits until it is named".into(),
            "step test: bench and held are both given: A step has one reason to wait until it is named".into(),
            "step test: exit 77 stands under warn and under skip: One code says one thing".into(),
            "step test: env sets TMPDIR, which scratch hands the step itself".into(),
            "2 steps are named build: A name stands once in the file".into(),
        ]
    );
    assert_eq!(read.project.name, "demiurge", "a name that is none falls back to the folder's");
    assert_eq!(read.project.steps.len(), 5, "a step with a fault is still among the steps");
}

/// What is nearly a word is refused as what is none: One of blanks alone, one
/// in a list that is no string and a name a shell takes for none.
#[test]
fn a_word_that_is_only_nearly_one_is_refused_too() {
    let faults = |step: &str| parsed("x", &format!("project = \"x\"\n[[step]]\nname = \"a\"\nlimit = \"1s\"\n{step}")).faults;
    assert_eq!(faults("run = [\" \", \"x\"]"), ["step a: run names no program: Its first word is empty"]);
    assert_eq!(faults("run = [\"echo\", 5]"), ["step a: run = [\"echo\", 5]: Write it as a list of strings"]);
    assert_eq!(faults("run = [\"true\"]\nenv = { \"NO-GO\" = \"1\" }"), ["step a: env holds \"NO-GO\", which is no variable's name"]);
    let guests = faults("run = [\"true\"]\nneeds = { guests = [\" \"] }");
    assert!(guests.len() == 1 && guests[0].starts_with("step a needs: guests = [\" \"]: Write it as a list, each a guest's file or a ticket"), "{guests:?}");
}

#[test]
fn a_file_with_no_step_a_step_that_is_no_list_and_a_file_that_is_no_toml_are_each_refused() {
    let faults = |text: &str| parsed("x", text).faults;
    let none = "no [[step]] is given: A suite holds one step or more";
    assert_eq!(faults("project = \"x\""), [none]);
    assert_eq!(faults("project = \"x\"\nstep = []"), [none]);
    assert_eq!(faults("project = \"x\"\n[step]\nname = \"a\""), ["step is a list: Each step is written under [[step]]"]);
    assert_eq!(faults("project = \"x\"\nstep = [3]"), ["step 1 = 3: Each step is written under [[step]]"]);
    assert_eq!(faults("[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\""), ["project is not given: project = \"NAME\" is what its steps are reported under"]);
    let read = parsed("x", "project = ");
    assert!(!read.parsed);
    assert_eq!((read.faults.len(), read.project.name.as_str()), (1, "x"));
    assert!(read.faults[0].starts_with("it is not valid TOML: "), "{:?}", read.faults);
}

#[test]
fn a_time_is_hours_minutes_and_seconds_in_that_order_and_reads_back_as_it_is_said() {
    let limit = |s: &str| {
        let read = parsed("x", &format!("project = \"x\"\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"{s}\""));
        read.faults.is_empty().then(|| read.project.steps[0].limit.as_secs())
    };
    for (written, seconds) in [("1s", 1), ("90s", 90), ("30m", 1800), ("2h", 7200), ("1h30m", 5400), ("1h0m5s", 3605)] {
        assert_eq!(limit(written), Some(seconds), "{written}");
    }
    for none in ["", "30", "m", "0s", "1m1h", "-1m", "+1m", "1.5h", "1 m", "1m ", "99999999999999999999h", "9999999999999999h"] {
        assert_eq!(limit(none), None, "{none:?}");
    }
    assert_eq!([1, 90, 1800, 5400, 3605].map(|s| file::timed(Duration::from_secs(s))), ["1s", "1m30s", "30m", "1h30m", "1h5s"]);
}

#[test]
fn a_folder_is_a_project_where_it_holds_a_file_and_the_one_projects_sit_in_otherwise() {
    let dir = fixture("folders");
    let suite = "project = \"x\"";
    let (b, a) = (project(&dir, "b", suite), project(&dir, "a", suite));
    // A project within a project is that one's own to run.
    project(&a, "within", suite);
    fs::create_dir_all(dir.join("none/tests")).unwrap();
    fs::write(dir.join("a file"), "").unwrap();
    let found = |folders: &[&Path]| {
        let found = file::projects(&folders.iter().map(PathBuf::from).collect::<Vec<_>>())?;
        assert!(found.iter().all(|at| at.file == at.root.join("tests/suite.toml")), "{found:?}");
        Ok(found.into_iter().map(|at| at.root).collect::<Vec<_>>())
    };
    assert_eq!(found(&[&dir]), Ok(vec![a.clone(), b.clone()]), "by name, whatever order they were made in");
    assert_eq!(found(&[&b, &a]), Ok(vec![b.clone(), a.clone()]), "in the order they are handed over");
    assert_eq!(found(&[&b, &dir, &b.join("tests/..")]), Ok(vec![b.clone(), a.clone()]), "each of them once");
    assert_eq!(found(&[&b.join("tests")]), Ok(vec![b.clone()]), "the folder a project keeps its tests in is that project's");
    assert_eq!(found(&[&dir.join("none")]), Err(format!("{} holds no tests/suite.toml, and neither does a folder in it", dir.join("none").display())));
    assert_eq!(found(&[&dir.join("gone")]), Err(format!("{}: No such file or directory", dir.join("gone").display())));
    let file = dir.join("a file");
    assert_eq!(found(&[&file]), Err(format!("{} is no folder: A suite is handed over by its project's folder, which holds tests/suite.toml", file.display())));
}

#[test]
fn a_folder_with_a_file_of_its_own_is_a_suite_apart_that_no_other_folder_takes_in() {
    let dir = fixture("apart");
    let own = project(&dir, "own", "project = \"own\"");
    let research = own.join("tests/research");
    fs::create_dir_all(&research).unwrap();
    fs::write(research.join("suite.toml"), "project = \"own-research\"\n[[step]]\nname = \"a\"\nrun = [\"true\"]\nlimit = \"1s\"\nneeds = { paths = [\"probes\"] }").unwrap();
    let found = |folder: &Path| file::projects(&[folder.to_path_buf()]).unwrap();
    let apart = Found { root: research.clone(), file: research.join("suite.toml") };
    assert_eq!(found(&research), std::slice::from_ref(&apart));
    assert_eq!(found(&dir), [Found { root: own.clone(), file: own.join("tests/suite.toml") }], "a run over every project leaves it out");
    let read = file::suite_at(&apart, Path::new("/home/u"));
    assert_eq!((read.faults.len(), read.project.name.as_str(), &read.project.root), (0, "own-research", &research));
    assert_eq!(read.project.steps[0].needs, [Need::Path(research.join("probes"))], "its paths are its own folder's");
}

#[test]
fn a_projects_file_is_read_from_its_folder() {
    let dir = fixture("read");
    let root = project(&dir, "x", "project = \"y\"\n[[step]]\nname = \"a\"\nrun = [\"{beside}/z\"]\nlimit = \"1s\"");
    let at = Found { file: root.join("tests/suite.toml"), root };
    let read = file::suite_at(&at, Path::new("/home/u"));
    assert_eq!((read.faults.len(), read.project.name.as_str()), (0, "y"));
    assert_eq!(read.project.steps[0].run, [dir.join("z").to_string_lossy()]);
    fs::write(&at.file, b"project = \"\xff\"").unwrap();
    let read = file::suite_at(&at, Path::new("/home/u"));
    assert!(read.faults[0].starts_with("it is not valid TOML: "), "{:?}", read.faults);
}
