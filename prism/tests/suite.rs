//! prism suite as a user runs it, over projects a case writes in the build's
//! own folder. A case's run is no run of the box's: What it leaves in the
//! box's folders of reports and logs is removed.
mod common;

use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::{PRISM, on_its_own, text};

/// A fresh folder for one case, with an empty one in it for its PATH.
fn fixture(name: &str) -> PathBuf {
    let dir = common::fixture(name);
    fs::create_dir_all(dir.join("empty")).expect("the case's folder");
    dir
}

/// The project `name` in `dir`, its suite the words of `suite` after its
/// name: Its folder.
fn project(dir: &Path, name: &str, suite: &str) -> String {
    let root = dir.join(name);
    fs::create_dir_all(root.join("tests")).expect("the project's folder");
    fs::write(root.join("tests/suite.toml"), format!("project = \"{name}\"\n{suite}")).expect("the project's file");
    root.to_string_lossy().into_owned()
}

/// A step that runs `script` in sh, with `more` words of its own.
fn step(name: &str, script: &str, more: &str) -> String {
    format!("[[step]]\nname = \"{name}\"\nrun = [\"/bin/sh\", \"-c\", '''{script}''']\nlimit = \"1m\"\n{more}\n")
}

/// PRISM as `cmd` starts it for the case in `dir`: Its PATH holds nothing,
/// and it is no child of another PRISM's.
fn clean(cmd: &mut Command, dir: &Path) {
    on_its_own(cmd.env("PATH", dir.join("empty")).env("XDG_RUNTIME_DIR", dir));
}

fn suite(dir: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new(PRISM);
    cmd.arg("suite").args(args);
    clean(&mut cmd, dir);
    let out = cmd.output().expect("prism runs");
    drop_run(&text(&out.stdout));
    drop_run(&text(&out.stderr));
    out
}

/// Remove what a run said it left: Its log, its report and its steps' own
/// folder, each only where a run of PRISM's puts it.
fn drop_run(said: &str) {
    let ours = |path: &Path| path.starts_with("/tmp/prism") || path.parent().is_some_and(|dir| dir.ends_with(".cache/prism"));
    for line in said.lines() {
        for key in ["LOG: ", "REPORT: "] {
            if let Some(path) = line.split_once(key).map(|(_, path)| Path::new(path)).filter(|path| ours(path)) {
                let _ = fs::remove_file(path);
            }
        }
        if let Some(folder) = line.split_once("printed to ").and_then(|(_, path)| Path::new(path).parent()).filter(|dir| dir.starts_with("/tmp/prism/suite")) {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

/// The messages of a log, each past its stamp and with its level, the time a
/// step took as T.
fn said(log: &str) -> Vec<String> {
    let timed = |line: &str| match line.split_once(" in ").and_then(|(head, rest)| rest.split_once(" s").map(|(took, tail)| (head, took, tail))) {
        Some((head, took, tail)) if took.parse::<f64>().is_ok() => format!("{head} in T s{tail}"),
        _ => line.to_string(),
    };
    log.lines().filter(|line| line.starts_with('[') && line.len() >= 20).map(|line| timed(&format!("{} {}", line[12..].split(']').next().unwrap_or(""), &line[20..]))).collect()
}

fn has(lines: &[String], line: &str) -> bool {
    lines.iter().any(|said| said == line)
}

#[test]
fn one_check_names_every_fault_of_every_file_and_a_run_starts_nothing_over_one() {
    let dir = fixture("faults");
    let one = project(
        &dir,
        "one",
        "[[step]]\nname = \"a\"\nrun = \"make test\"\nlimit = \"1m\"\nonly_if = \"linux\"\nafter = [\"two:c\"]\n[[step]]\nname = \"b\"\nrun = [\"true\"]\nlimit = 5\nafter = [\"gone\"]\n[[step]]\nname = \"b\"\nrun = [\"true\"]\nlimit = \"1m\"\n",
    );
    let two = project(&dir, "two", &step("c", "echo ran > ran", "after = [\"one:a\"]"));
    let three = project(&dir, "three", "[[step]");
    let whole = dir.to_string_lossy().into_owned();
    let at = |project: &str| format!("ERROR FAULT: {project}/tests/suite.toml: ");
    for form in ["check", "list", "run"] {
        let out = suite(&dir, &[form, &whole]);
        assert_eq!(out.status.code(), Some(2), "{form}");
        let lines = said(&text(&out.stdout));
        let toml = lines.iter().position(|line| line.starts_with(&format!("{}it is not valid TOML: ", at(&three)))).unwrap_or_else(|| panic!("{lines:?}"));
        assert_eq!(lines[0], format!("INFO prism suite {form} v{}", env!("CARGO_PKG_VERSION")));
        assert_eq!(
            lines[1..toml],
            [
                format!("{}step a: only_if is no word of a step's: Its words are name, run, limit, after, needs, warn, skip, box, scratch, env, bench and held", at(&one)),
                format!("{}step a: run = \"make test\": Write it as a list of words and never as a shell line, such as [\"python3\", \"tests/run.py\"]", at(&one)),
                format!("{}step b: limit = 5: Write it as a time in h, m and s, such as \"30m\" or \"1h30m\"", at(&one)),
                format!("{}2 steps are named b: A name stands once in the file", at(&one)),
            ],
            "{form}"
        );
        assert!(has(&lines, "ERROR FAULT: one:b is after one:gone, and one has no step of that name"), "{form}: {lines:?}");
        assert!(has(&lines, "ERROR FAULT: no step of a loop can go first: one:a is after two:c is after one:a"), "{form}: {lines:?}");
        assert!(!Path::new(&two).join("ran").exists(), "{form} ran a step");
        assert!(!text(&out.stdout).contains("LOG: "), "{form} wrote a log");
    }
}

#[test]
fn a_check_names_what_the_box_lacks_for_each_step_and_exits_1() {
    let dir = fixture("lacks");
    let lacking = [
        step("ready", "exit 1", ""),
        step("tools", "true", "needs = { programs = [\"prism-no-such-program\"], paths = [\"gone\"] }"),
        step("guest", "true", "needs = { guests = [\"tests/guest.toml\"] }"),
    ]
    .concat();
    let x = project(&dir, "x", &lacking);
    let out = suite(&dir, &["check", &x]);
    assert_eq!(out.status.code(), Some(1));
    let lines = said(&text(&out.stdout));
    assert_eq!(
        lines[1..],
        [
            "ERROR LACK: x:tools: prism-no-such-program is not on PATH".to_string(),
            format!("ERROR LACK: x:tools: {x}/gone is not there"),
            format!("ERROR LACK: x:guest: ticket {x}/tests/guest.toml: No such file or directory"),
            "INFO 2 of 3 steps lack something here, and a run skips each of them unless a step before it mends that".into(),
        ]
    );
    let y = project(&dir, "y", &step("ready", "exit 1", ""));
    let out = suite(&dir, &["check", &y]);
    assert_eq!((out.status.code(), said(&text(&out.stdout))[1..].to_vec()), (Some(0), vec!["INFO 1 step can run on this box".to_string()]));
}

#[test]
fn a_check_warns_of_a_limit_that_ends_a_guest_ahead_of_its_own_bound() {
    let dir = fixture("tight");
    let guest = |bound: &str| format!("name = \"suite-case\"\n[image]\n[machine]\nmemory = \"1G\"\ncpus = 1\n[run]\n{bound}\n");
    let x = project(&dir, "x", &[step("short", "true", "needs = { guests = [\"long.toml\"] }"), step("even", "true", "needs = { guests = [\"even.toml\"] }")].concat());
    fs::write(Path::new(&x).join("long.toml"), guest("")).unwrap();
    fs::write(Path::new(&x).join("even.toml"), guest("bound = 60")).unwrap();
    let lines = said(&text(&suite(&dir, &["check", &x]).stdout));
    let tight: Vec<&String> = lines.iter().filter(|line| line.contains("TIGHT: ")).collect();
    assert_eq!(tight, ["WARN TIGHT: x:short: its limit of 1m ends its guest ahead of that guest's own bound of 1h, and what the guest holds is not brought back"]);
}

/// Two projects with a step of every kind that needs nothing of the box.
fn mixed(dir: &Path) {
    let one = [
        step("late", "echo late", "after = [\"build\"]"),
        step("build", "echo built", "box = \"hold\""),
        step("card", "echo card", "held = \"it ends the session\""),
    ];
    project(dir, "one", &format!("env = {{ WHERE = \"{{beside}}\" }}\nwrites = {{ \"/tmp/one-build\" = \"build\", \"/var/tmp/one-*\" = false }}\n{}", one.concat()));
    project(dir, "two", &[step("suite", "echo suite", "after = [\"one:build\", \"three:guest\"]\nbox = \"wait\""), step("media", "echo media", "bench = \"it loads the box\"")].concat());
}

#[test]
fn a_list_shows_the_steps_in_the_order_a_run_takes_them_and_runs_none() {
    let dir = fixture("list");
    mixed(&dir);
    let whole = dir.to_string_lossy().into_owned();
    let out = suite(&dir, &["list", &whole]);
    assert_eq!(out.status.code(), Some(0));
    let stdout = text(&out.stdout);
    let (_, shown) = stdout.split_once('\n').expect("the intro and the list");
    assert_eq!(
        shown,
        format!(
            "STEP                               RUNS      LIMIT        BOX
one:build                           yes         1m       hold
one:late                            yes         1m         --
one:card                           held         1m         --
two:suite                           yes         1m       wait
two:media                         bench         1m         --

COMMANDS
one:build: WHERE={whole} /bin/sh -c 'echo built'
one:late: WHERE={whole} /bin/sh -c 'echo late'
one:card: WHERE={whole} /bin/sh -c 'echo card'
two:suite: /bin/sh -c 'echo suite'
two:media: /bin/sh -c 'echo media'

AFTER
one:late: one:build
two:suite: one:build, three:guest, which no project here holds

RUNS ONLY WHERE NAMED
one:card: held, it ends the session
two:media: bench, it loads the box

WRITES
one: /tmp/one-build, made again by build
one: /var/tmp/one-*, which no step makes again
"
        )
    );
    let out = suite(&dir, &["list", "--only", "late,card", &whole]);
    let stdout = text(&out.stdout);
    let rows: Vec<&str> = stdout.lines().skip(2).take_while(|line| !line.is_empty()).map(|line| line.split_whitespace().next().unwrap_or("")).collect();
    assert_eq!(rows, ["one:build", "one:late", "one:card"]);
    assert!(stdout.contains("one:card                            yes"), "a step named runs: {stdout}");
}

#[test]
fn a_run_takes_each_step_in_its_order_and_a_failure_stops_only_what_is_after_it() {
    let dir = fixture("run");
    let one = [
        step("on", "echo on >> ../order", "after = [\"bad\"]"),
        step("bad", "echo bad >> ../order; echo first line; echo last line >&2; exit 4", ""),
        step("further", "echo further >> ../order", "after = [\"on\"]"),
        step("good", "echo good >> ../order", ""),
        step("asks", "exit 77", "skip = [77]"),
        step("looks", "exit 3", "warn = [3]"),
        step("card", "echo card >> ../order", "held = \"it ends the session\""),
        step("tools", "echo tools >> ../order", "needs = { programs = [\"prism-no-such-program\"] }"),
    ];
    let x = project(&dir, "x", &one.concat());
    let out = suite(&dir, &["run", &x]);
    assert_eq!(out.status.code(), Some(1), "{}", text(&out.stdout));
    assert_eq!(fs::read_to_string(dir.join("order")).unwrap(), "bad\ngood\n");
    let stdout = text(&out.stdout);
    let lines = said(&stdout);
    for line in [
        "INFO x:bad: RUN",
        "ERROR FAIL: x:bad in T s, exited 4",
        "WARN SKIP: x:on, it is after x:bad, which failed",
        "WARN SKIP: x:further, it is after x:bad, which failed",
        "INFO PASS: x:good in T s",
        "WARN SKIP: x:asks in T s, exited 77, its own word that it did not run",
        "WARN WARN: x:looks in T s, exited 3",
        "INFO HELD: x:card, it ends the session",
        "WARN SKIP: x:tools, prism-no-such-program is not on PATH",
    ] {
        assert!(has(&lines, line), "{line}\nin\n{stdout}");
    }
    assert!(stdout.contains("\nfirst line\nlast line\n["), "a step that failed shows its last lines: {stdout}");
    let report = stdout.split_once("PRISM SUITE\n").map(|(_, report)| report).unwrap_or_else(|| panic!("{stdout}"));
    assert!(report.contains("\nSTEPS:       1 passed, 1 warned, 1 failed, 4 skipped, 1 held\n"), "{report}");
    assert!(report.contains("\nFAILED\nx:bad exited 4: /tmp/prism/suite/") && report.contains("/x-bad.log\nnot run for it: x:on and x:further\n\nSTEP "), "{report}");
    let log = report.lines().find_map(|line| line.strip_prefix("x:bad exited 4: ")).unwrap();
    assert!(!Path::new(log).exists(), "the case's own files are gone: {log}");
}

#[test]
fn a_run_that_holds_exits_0_and_one_no_step_of_which_ran_exits_2() {
    let dir = fixture("holds");
    let x = project(&dir, "x", &[step("a", "exit 0", ""), step("b", "exit 3", "warn = [3]")].concat());
    let out = suite(&dir, &["run", &x]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(!text(&out.stdout).contains("\nFAILED\n"));
    let y = project(&dir, "y", &[step("a", "exit 77", "skip = [77]"), step("b", "exit 0", "held = \"why\"")].concat());
    let out = suite(&dir, &["run", &y]);
    assert_eq!(out.status.code(), Some(2));
    assert!(has(&said(&text(&out.stdout)), "ERROR no step ran: Each was skipped or held"), "{}", text(&out.stdout));
    let out = suite(&dir, &["run", "--with", "b", &y]);
    assert_eq!(out.status.code(), Some(0), "a held step runs where it is named: {}", text(&out.stdout));
}

#[test]
fn a_run_over_the_folder_projects_sit_in_takes_them_in_one_order_and_says_what_it_took_as_it_stands() {
    let dir = fixture("folder");
    fs::create_dir_all(dir.join("no suite")).unwrap();
    project(&dir, "b", &step("on", "echo b:on $PWD >> ../order", "after = [\"c:build\", \"gone:step\"]"));
    project(&dir, "c", &step("build", "echo c:build $PWD >> ../order", ""));
    let whole = dir.to_string_lossy().into_owned();
    let out = suite(&dir, &["run", &whole]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert_eq!(fs::read_to_string(dir.join("order")).unwrap(), format!("c:build {whole}/c\nb:on {whole}/b\n"));
    assert!(text(&out.stdout).contains("\nTAKEN AS IT STANDS\nb:on is after gone:step, which no project of this run holds\n"), "{}", text(&out.stdout));
    // The project alone leans on the other's step as it stands.
    let out = suite(&dir, &["run", &format!("{whole}/b")]);
    assert!(text(&out.stdout).contains("\nb:on is after c:build and gone:step, which no project of this run holds\n"), "{}", text(&out.stdout));
}

/// A step can run by itself once what it is after passed in a run before: That
/// one is named as passed, does not run again, and is said to have been taken
/// at that word.
#[test]
fn a_step_runs_by_itself_after_one_that_passed_in_a_run_before() {
    let dir = fixture("passed");
    let install = step("install", "echo install >> order", "held = \"about 15 min\"");
    let x = project(&dir, "x", &[install, step("setup", "echo setup >> order", "after = [\"install\"]"), step("update", "echo update >> order", "after = [\"setup\"]")].concat());
    let order = || fs::read_to_string(Path::new(&x).join("order")).unwrap_or_default();
    assert_eq!(suite(&dir, &["run", "--only", "install", &x]).status.code(), Some(0));
    let out = suite(&dir, &["run", "--only", "update", "--passed", "install", &x]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert_eq!(order(), "install\nsetup\nupdate\n", "the held one is not run again");
    assert!(text(&out.stdout).contains("\nTAKEN AS IT STANDS\nx:setup is after x:install, said to have passed in a run before\n"), "{}", text(&out.stdout));

    let out = suite(&dir, &["run", "--json", "--only", "update", "--passed", "setup", &x]);
    assert_eq!(order(), "install\nsetup\nupdate\nupdate\n", "nor what the one named was after");
    assert!(text(&out.stdout).contains("],\"untested\":[\"x:setup\"],\"report\":\"/"), "{}", text(&out.stdout));
    let out = suite(&dir, &["list", "--only", "update", "--passed", "setup", &x]);
    assert!(text(&out.stdout).ends_with("\nAFTER\nx:update: x:setup, said to have passed\n"), "{}", text(&out.stdout));
}

#[test]
fn a_step_with_scratch_gets_a_folder_of_its_own_that_goes_with_it() {
    let dir = fixture("scratch");
    let script = "echo kept > \"$TMPDIR/file\"; echo \"$TMPDIR\" > \"$PWD/where\"";
    let x = project(&dir, "x", &step("a", script, "scratch = true"));
    assert_eq!(suite(&dir, &["run", &x]).status.code(), Some(0));
    let where_ = fs::read_to_string(Path::new(&x).join("where")).unwrap();
    assert!(where_.starts_with("/tmp/prism/scratch/"), "{where_}");
    assert!(!Path::new(where_.trim()).exists(), "gone with the step");
}

#[test]
fn a_runs_json_is_one_document_on_stdout_alone() {
    let dir = fixture("json");
    let x = project(&dir, "x", &[step("bad", "exit 4", ""), step("on", "true", "after = [\"bad\", \"gone:step\"]"), step("free", "true", "after = [\"gone:step\"]")].concat());
    let out = suite(&dir, &["run", "--json", &x]);
    assert_eq!(out.status.code(), Some(1));
    let doc = text(&out.stdout);
    assert_eq!(doc.lines().count(), 1, "{doc}");
    assert!(doc.starts_with("{\"steps\":[{\"project\":\"x\",\"step\":\"bad\",\"verdict\":\"FAIL\",\"note\":\"exited 4\",\"seconds\":"), "{doc}");
    assert!(doc.contains(",\"exit\":{\"code\":4,\"signal\":null,\"sent\":null},\"cause\":null,\"log\":\"/tmp/prism/suite/"), "{doc}");
    assert!(doc.contains("{\"project\":\"x\",\"step\":\"on\",\"verdict\":\"SKIP\",\"note\":\"it is after x:bad, which failed\",\"seconds\":null,\"exit\":null,\"cause\":\"x:bad\",\"log\":null}"), "{doc}");
    assert!(doc.contains("],\"untested\":[\"gone:step\"],\"report\":\"/"), "{doc}");
    // What ran beside the steps is the box's own: A share, and no program
    // where the case's PATH holds no sublimation to name one.
    let beside = doc.rsplit_once(".log\",\"held\":false,\"other_work_pct\":").and_then(|(_, rest)| rest.split_once(",\"beside\":[],\"left\":null,\"added\":["));
    assert!(beside.is_some_and(|(share, _)| share.parse::<f64>().is_ok()) && doc.ends_with("}\n"), "{doc}");
    assert!(text(&out.stderr).contains("PRISM SUITE\n"), "the log and the report are on stderr");
}

/// A run's report says what other work took the CPUs beside its steps, its
/// share of one CPU with the programs behind it, and its document holds the
/// same.
#[test]
fn a_runs_report_names_a_program_that_spins_beside_its_steps() {
    let dir = fixture("beside");
    common::link(&dir.join("empty"), "sublimation");
    let x = project(&dir, "x", &step("waits", "/usr/bin/sleep 0.5", ""));
    let _spins = common::Spinner::start(&dir, "spins-for-suite");
    let out = suite(&dir, &["run", &x]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let stdout = text(&out.stdout);
    let report = stdout.split_once("PRISM SUITE\n").map(|(_, report)| report).unwrap_or_else(|| panic!("{stdout}"));
    let head: Vec<&str> = report.lines().take_while(|line| !line.is_empty()).collect();
    let said = head.iter().find_map(|line| line.strip_prefix("OTHER WORK:  ")).unwrap_or_else(|| panic!("{report}"));
    let (all, spun) = common::beside(said, "spins-for-suite");
    assert!(spun >= 10.0 && all >= 10.0, "it spins beside a step that sleeps: {said}");
    let doc = text(&suite(&dir, &["run", "--json", &x]).stdout);
    assert!(doc.contains(",\"held\":true,\"other_work_pct\":") && doc.contains("{\"comm\":\"spins-for-suite\",\"cpu_pct\":") && doc.contains("}],\"left\":null,\"added\":["), "{doc}");
}

/// A run's report says what its steps left behind, what montauk reads alive
/// as the steps end and did not as the first began, and its document holds
/// the same.
#[test]
fn a_runs_report_names_what_its_steps_left_behind() {
    let dir = fixture("left");
    let x = project(&dir, "x", &step("leaves", "true", ""));
    let began = r#",{"pid":4242,"ppid":1,"state":"S","age_s":75.0,"user":"mod","name":"serve","cmd":"serve --port 1"}"#;
    common::listing_montauk(&dir.join("empty"), began);
    let out = suite(&dir, &["run", &x]);
    assert_eq!(out.status.code(), Some(0), "what is left fails no step: {}", text(&out.stdout));
    let stdout = text(&out.stdout);
    let report = stdout.split_once("PRISM SUITE\n").map(|(_, report)| report).unwrap_or_else(|| panic!("{stdout}"));
    let head: Vec<&str> = report.lines().take_while(|line| !line.is_empty()).collect();
    assert!(head.contains(&"LEFT BEHIND: serve (pid 4242), asleep under systemd for 1m 15s"), "{report}");
    common::listing_montauk(&dir.join("empty"), began);
    let doc = text(&suite(&dir, &["run", "--json", &x]).stdout);
    let left = ",\"left\":[{\"pid\":4242,\"name\":\"serve\",\"cmd\":\"serve --port 1\",\"state\":\"S\",\"age_s\":75,\"under\":\"systemd\",\"below\":0}],\"added\":[";
    assert!(doc.contains(left), "{doc}");
    common::listing_montauk(&dir.join("empty"), "");
    let stdout = text(&suite(&dir, &["run", &x]).stdout);
    assert!(stdout.contains("\nLEFT BEHIND: none\nON DISK:     "), "{stdout}");
}

/// A run says what it added on disk: What each path its project declares
/// gained from the run's start to its end, whatever a step wrote and emptied
/// between, and nothing of what is written beside it. An arm started in the
/// project's folder says the same.
#[test]
fn a_run_says_what_it_added_to_each_path_its_project_declares() {
    let dir = fixture("added");
    let at = |name: &str| dir.join(name);
    fs::create_dir(at("built-1")).unwrap();
    fs::write(at("built-1/before"), vec![1; 500_000]).unwrap();
    let fills = |name: &str| format!("/usr/bin/head -c 3000000 /dev/zero > {0}/built-1/{name}; /usr/bin/head -c 3000000 /dev/zero > {0}/built-1/emptied; : > {0}/built-1/emptied", dir.display());
    let writes = format!("writes = {{ \"{0}/built-*\" = \"build\", \"{0}/built-1/in\" = false }}\n", dir.display());
    let x = project(&dir, "x", &(writes + &step("build", &fills("kept"), "")));
    let writes_beside = |run: &mut dyn FnMut() -> Output| {
        let (stop, folder) = (AtomicBool::new(false), at("beside"));
        fs::create_dir_all(&folder).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| (0..).take_while(|_| !stop.load(Ordering::Relaxed)).for_each(|n| fs::write(folder.join((n % 50).to_string()), vec![1; 200_000]).unwrap()));
            let out = run();
            stop.store(true, Ordering::Relaxed);
            out
        })
    };
    let added = |doc: &str| {
        let of = format!("{{\"path\":\"{}/built-*\",\"bytes\":", dir.display());
        doc.split_once(&of).and_then(|(_, rest)| rest.split('}').next()).unwrap_or_else(|| panic!("{doc}")).parse::<i64>().unwrap()
    };

    let out = writes_beside(&mut || suite(&dir, &["run", &x]));
    let stdout = text(&out.stdout);
    let line = stdout.lines().find(|line| line.starts_with("ON DISK:     ")).unwrap_or_else(|| panic!("{stdout}"));
    assert!(line.contains(&format!("+2.9 MiB in {}/built-*", dir.display())), "{line}");
    assert!(!line.contains("built-1/in") && !line.contains("beside"), "one under another is counted there: {line}");

    let doc = text(&writes_beside(&mut || suite(&dir, &["run", "--json", &x])).stdout);
    assert_eq!(added(&doc), 0, "a second run writes the same again: {doc}");
    let arm = || {
        let mut cmd = Command::new(PRISM);
        clean(cmd.args(["arm", "--no-lock", "--json", "/bin/sh", "-c", &fills("more")]).current_dir(Path::new(&x).join("tests")), &dir);
        let out = cmd.output().expect("prism runs");
        drop_run(&text(&out.stderr));
        out
    };
    let doc = text(&writes_beside(&mut || arm()).stdout);
    assert!((3_000_000..3_100_000).contains(&added(&doc)), "{doc}");
}

/// A run names each program of its own that crashed, by the journal, which is
/// asked for what is filed since the run began: A record of another run's is
/// none of it, and a run none of whose programs did says no word of it.
#[test]
fn a_run_names_what_of_it_crashed() {
    const JOURNAL: &str = r#"#!/bin/sh
echo "$*" > "$0.asked"
record='{"COREDUMP_PID":"%s","COREDUMP_COMM":"sh","COREDUMP_SIGNAL_NAME":"SIGSEGV","COREDUMP_CGROUP":"/user.slice/prism-%s-3"}\n'
printf "$record" 77 "$PPID" 78 1
"#;
    let dir = fixture("crashed");
    let x = project(&dir, "x", &step("fine", "true", ""));
    let said = |out: &Output| text(&out.stdout).lines().filter(|line| line.contains("CRASHED")).map(String::from).collect::<Vec<_>>();
    common::program(&dir.join("empty/journalctl"), JOURNAL);
    let out = suite(&dir, &["run", &x]);
    assert_eq!(out.status.code(), Some(0), "what crashed fails no step: {}", text(&out.stdout));
    assert_eq!(said(&out), ["CRASHED:     1: sh (pid 77) by SIGSEGV"], "{}", text(&out.stdout));
    let asked = fs::read_to_string(dir.join("empty/journalctl.asked")).unwrap();
    assert!(asked.starts_with("--quiet --since=@") && asked.contains(" MESSAGE_ID=fc2e22bc6ee647b6b90729ab34a250b1 --output=json "), "{asked}");
    let doc = text(&suite(&dir, &["run", "--json", &x]).stdout);
    assert!(doc.ends_with(",\"crashed\":[{\"pid\":77,\"name\":\"sh\",\"signal\":\"SIGSEGV\"}]}\n"), "{doc}");
    common::program(&dir.join("empty/journalctl"), "#!/bin/sh\n");
    assert_eq!(said(&suite(&dir, &["run", &x])), Vec::<String>::new());
    assert!(text(&suite(&dir, &["run", "--json", &x]).stdout).ends_with(",\"crashed\":[]}\n"));
}

#[test]
fn a_run_that_is_stopped_ends_its_step_and_still_reports_what_ran() {
    let dir = fixture("stopped");
    let x = project(&dir, "x", &[step("a", "exit 0", ""), step("b", "echo $$ > pid; exec /usr/bin/sleep 600", ""), step("c", "exit 0", "")].concat());
    let mut cmd = Command::new(PRISM);
    cmd.args(["suite", "run", &x]).stdout(Stdio::piped()).stderr(Stdio::null());
    clean(&mut cmd, &dir);
    let mut run = cmd.spawn().expect("prism runs");
    let mut lines = BufReader::new(run.stdout.take().expect("its stdout")).lines().map_while(Result::ok);
    let mut stdout: Vec<String> = lines.by_ref().take_while(|line| !line.ends_with("x:b: RUN")).collect();
    let pid = Path::new(&x).join("pid");
    while fs::read_to_string(&pid).unwrap_or_default().trim().is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(Command::new("kill").arg("-INT").arg(run.id().to_string()).status().expect("kill runs").success());
    stdout.extend(lines);
    let status = run.wait().expect("prism ends");
    let stdout = stdout.join("\n");
    drop_run(&stdout);
    assert_ne!(status.code(), Some(0), "a run that was stopped is no success");
    let step = fs::read_to_string(&pid).unwrap();
    assert!(!Path::new("/proc").join(step.trim()).exists(), "its step is ended");
    assert!(stdout.contains("\nSTEPS:       1 passed\n") && stdout.contains("\nSTOPPED:     before x:b and x:c\n"), "{stdout}");
    // The report an exit writes holds the share of what ran beside the
    // steps and names no program: sublimation is asked nothing on the way
    // out.
    let beside = stdout.lines().find_map(|line| line.strip_prefix("OTHER WORK:  ")).unwrap_or_else(|| panic!("{stdout}"));
    assert!(beside.strip_suffix("% of one CPU").is_some_and(|share| share.parse::<f64>().is_ok()), "{beside}");
    assert!(stdout.contains("REPORT: "), "{stdout}");
}

/// A run stopped while montauk still lists what is alive ahead of its first
/// step ends, the montauk it asked with it, and reports that nothing ran.
#[test]
fn a_run_stopped_as_montauk_lists_what_is_alive_ends_and_reports() {
    let dir = fixture("stopped-listing");
    let pid = dir.join("pid");
    common::program(&dir.join("empty/montauk"), &format!("#!/bin/sh\necho $$ > '{}'\nexec /usr/bin/sleep 600\n", pid.display()));
    let x = project(&dir, "x", &step("a", "exit 0", ""));
    let mut cmd = Command::new(PRISM);
    cmd.args(["suite", "run", &x]).stdout(Stdio::piped()).stderr(Stdio::null());
    clean(&mut cmd, &dir);
    let mut run = cmd.spawn().expect("prism runs");
    let asked = || fs::read_to_string(&pid).unwrap_or_default().trim().to_string();
    let (bound, beat) = (Duration::from_secs(10), Duration::from_millis(10));
    assert!(common::wait_for(bound, beat, || !asked().is_empty()), "montauk is asked what is alive");
    assert!(Command::new("kill").arg("-INT").arg(run.id().to_string()).status().expect("kill runs").success());
    let ended = common::wait_for(bound, beat, || run.try_wait().expect("prism's status").is_some());
    if !ended {
        let _ = run.kill();
        let _ = run.wait();
    }
    assert!(ended, "a run that was stopped is still there after {bound:?}");
    let mut stdout = String::new();
    run.stdout.take().expect("its stdout").read_to_string(&mut stdout).expect("what it printed");
    drop_run(&stdout);
    assert!(stdout.contains("\nSTOPPED:     before x:a\n") && stdout.contains("REPORT: "), "{stdout}");
    assert!(!Path::new("/proc").join(asked()).exists(), "the montauk it asked is ended");
}

/// Whether the process `holder` is this one or one it descends from.
fn above(holder: &str) -> bool {
    let mut pid = std::process::id().to_string();
    while pid != "0" {
        if pid == holder {
            return true;
        }
        let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap_or_default();
        pid = status.lines().find_map(|line| line.strip_prefix("PPid:")).unwrap_or("0").trim().to_string();
    }
    false
}

/// Under a hold of the box, flock's here or one these tests run in, a step
/// PRISM holds the box for goes under it, and one that takes the box itself
/// would wait on it with no end.
#[test]
fn under_a_hold_of_the_box_a_step_that_takes_it_itself_is_told_so_and_does_not_start() {
    assert!(std::env::var_os("SUDO_USER").is_none(), "the suite runs as a user under no sudo: The box lock is in that user's home");
    let dir = fixture("held");
    let x = project(&dir, "x", &[step("holds", "exit 0", "box = \"hold\""), step("takes", "echo ran > ran", "box = \"wait\""), step("light", "exit 0", "")].concat());
    let lock = PathBuf::from(std::env::var_os("HOME").expect("HOME")).join(".cache/prism/box.lock");
    fs::create_dir_all(lock.parent().unwrap()).expect("the lock's folder");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut state = Command::new(PRISM);
    clean(state.args(["state", "--json"]), &dir);
    let doc = text(&state.output().expect("prism runs").stdout);
    let holder = doc.split_once("\"box\":{").and_then(|(_, held)| held.split_once("\"pid\":")).map(|(_, pid)| pid.split(',').next().unwrap_or("").to_string());
    let out = match holder.is_some_and(|pid| above(&pid)) {
        // These tests run in the run that holds the box, whose hold PRISM
        // goes under as under flock's.
        true => suite(&dir, &["run", &x]),
        // flock waits its turn at the box, as every run does.
        false => {
            let mut cmd = Command::new("flock");
            cmd.arg(&lock).args([PRISM, "suite", "run", &x]);
            clean(&mut cmd, &dir);
            cmd.env("PATH", path).output().expect("flock, of util-linux, is on PATH")
        }
    };
    let stdout = text(&out.stdout);
    drop_run(&stdout);
    let lines = said(&stdout);
    assert_eq!(out.status.code(), Some(1), "{stdout}");
    assert!(has(&lines, "INFO PASS: x:holds in T s") && has(&lines, "INFO PASS: x:light in T s"), "{stdout}");
    assert!(lines.iter().any(|line| line.starts_with("ERROR ERROR: x:takes, ") && line.ends_with(" started this run and holds the box, and the step takes the box itself")), "{stdout}");
    assert!(!Path::new(&x).join("ran").exists(), "the step never started");
}

/// montauk as a trace starts it and asks it: A recording under the name the
/// step starts by, held until Ctrl+C, and the rows the case wrote for the
/// step at that place. It lists no process.
const MONTAUK: &str = r#"#!/bin/sh
case "$1" in
--processes) echo '{"processes":[]}' ;;
--analyze)
  at=${2%.recording/*}; at=${at##*x}
  case "$*" in
  *'--select fork '*) echo '{"columns":[],"rows":[]}' ;;
  *'--select exec '*) echo '{"columns":[],"rows":[]}' ;;
  *'--select syscall '*) read -r rows < "@DIR@/rows-$at"; echo "{\"columns\":[\"timestamp_ns\",\"pid\",\"nr\",\"arg0\",\"arg1\",\"arg2\",\"result\",\"path\",\"path2\",\"n\"],\"rows\":[$rows]}" ;;
  *) read -r lost < "@DIR@/lost-$at"; echo "{\"schema_version\":1,\"trace\":{\"dropped_events\":$lost},\"reports\":[]}" ;;
  esac ;;
*)
  for word in "$@"; do
    case "$before" in --trace) name=$word ;; --log) log=$word ;; --trace-out) out=$word ;; esac
    before=$word
  done
  echo "$name $*" >> "@DIR@/recorded"
  trap 'read -r code < "@DIR@/ends"; exit "$code"' INT
  : > "$out"; : > "$log/montauk_1.prom"
  while :; do /usr/bin/sleep 0.02; done ;;
esac
"#;

/// A trace runs each step under a recording of its own and names what that
/// shows and no file says. It is said of the step, never held against it: The
/// step passed, and the trace is what did not.
#[test]
fn a_trace_names_the_lean_nobody_wrote_and_nothing_once_it_is_written() {
    let dir = fs::canonicalize(fixture("traced")).unwrap();
    let bin = dir.join("empty");
    common::program(&bin.join("montauk"), &MONTAUK.replace("@DIR@", dir.to_str().unwrap()));
    for program in ["env", "sublimation"] {
        common::link(&bin, program);
    }
    let row = |at: u64, path: &str, flags: u32| format!("[{at},9,\"openat\",4294967196,1,{flags},3,\"{path}\",\"\",1]");
    // Step 0 writes a file its own way and step 1 reads it back.
    fs::write(dir.join("rows-0"), row(1, "../lib/out", 0o1101) + "\n").unwrap();
    fs::write(dir.join("rows-1"), format!("{},{}\n", row(1, "out", 0o2_000_000), row(2, "/usr/include/stdio.h", 0o2_000_000))).unwrap();
    let lost = |events: [u32; 2]| events.iter().enumerate().for_each(|(at, n)| fs::write(dir.join(format!("lost-{at}")), format!("{n}\n")).unwrap());
    lost([0, 0]);
    fs::write(dir.join("ends"), "0\n").unwrap();
    let of = |after: &str| {
        project(&dir, "lib", &step("make", "echo made > out", ""));
        project(&dir, "user", &step("use", "test -d ../lib", after));
        fs::write(dir.join("rows-1"), format!("{}\n", row(1, "../lib/out", 0o2_000_000))).unwrap();
        let out = suite(&dir, &["trace", dir.to_str().unwrap()]);
        (out.status.code(), said(&text(&out.stdout)))
    };

    let (code, lines) = of("");
    let unsaid = format!("WARN UNSAID: user:use reads a file that lib:make writes, and neither goes after the other: {}/lib/out", dir.display());
    assert_eq!(code, Some(1), "{lines:#?}");
    assert!(has(&lines, "INFO PASS: lib:make in T s") && has(&lines, "INFO PASS: user:use in T s") && has(&lines, &unsaid), "{lines:#?}");
    // Each step was recorded apart, under a name no other process has.
    let recorded = fs::read_to_string(dir.join("recorded")).unwrap();
    let names: Vec<&str> = recorded.lines().filter_map(|line| line.split(' ').next()).collect();
    assert!(names.len() == 2 && names[0] != names[1] && names.iter().all(|name| name.starts_with("ps") && name.len() <= 15), "{recorded}");
    assert!(recorded.lines().all(|line| line.contains(" --trace-path-bytes 4095") && line.contains(" --trace-classes syscall,fork,exec ")), "{recorded}");

    let (code, lines) = of("after = [\"lib:make\"]");
    assert_eq!(code, Some(0), "{lines:#?}");
    assert!(has(&lines, "INFO SAID: 2 steps did nothing with a file that no project's file says"), "{lines:#?}");

    // A recording that lost events gives no clean bill.
    lost([0, 7]);
    let (code, lines) = of("after = [\"lib:make\"]");
    assert_eq!(code, Some(1), "{lines:#?}");
    assert!(has(&lines, "WARN PARTIAL: user:use: montauk dropped 7 events, so a file can be missing from what is said of it"), "{lines:#?}");
    assert!(has(&lines, "WARN PARTIAL: nothing unsaid was seen, and not every step was seen whole"), "{lines:#?}");

    lost([0, 0]);
    project(&dir, "user", &step("use", "true", ""));
    let out = suite(&dir, &["trace", "--json", dir.to_str().unwrap()]);
    let doc = text(&out.stdout);
    let want = format!("\"trace\":{{\"steps\":2,\"partial\":[],\"findings\":[{{\"kind\":\"unsaid\",\"step\":\"user:use\",\"wrote\":\"lib:make\",\"files\":[\"{}/lib/out\"]}}]}}", dir.display());
    assert!(out.status.code() == Some(1) && doc.contains(&want), "{doc}");

    // One montauk could not write whole, as on a full disk, gives no clean
    // bill either: It says so by its exit.
    lost([0, 0]);
    fs::write(dir.join("ends"), "2\n").unwrap();
    let (code, lines) = of("after = [\"lib:make\"]");
    assert_eq!(code, Some(1), "{lines:#?}");
    for name in ["lib:make", "user:use"] {
        assert!(has(&lines, &format!("WARN PARTIAL: {name}: montauk exited 2 (PRISM sent signal 2) on its stop, so its recording is not whole")), "{lines:#?}");
    }
    assert!(has(&lines, "INFO PASS: user:use in T s"), "the steps are judged as ever: {lines:#?}");

    // Two steps that write one file in no order are said to, and not where
    // what each writes goes with it.
    fs::write(dir.join("ends"), "0\n").unwrap();
    for at in [0, 1] {
        fs::write(dir.join(format!("rows-{at}")), row(1, "out", 0o1101) + "\n").unwrap();
    }
    let both = |more: &str| {
        let lib = project(&dir, "lib", &["make", "again"].map(|name| step(name, "echo made > out", more)).concat());
        let out = suite(&dir, &["trace", &lib]);
        (out.status.code(), said(&text(&out.stdout)))
    };
    let (code, lines) = both("");
    assert!(code == Some(1) && lines.iter().any(|line| line.starts_with("WARN BOTH: lib:make and lib:again write ")), "{lines:#?}");
    let (code, lines) = both("scratch = \"all\"");
    assert!(code == Some(0) && has(&lines, "INFO SAID: 2 steps did nothing with a file that no project's file says"), "{lines:#?}");
}

/// A trace that cannot be made is refused ahead of its first step.
#[test]
fn a_trace_without_montauk_starts_nothing() {
    let dir = fixture("untraced");
    let x = project(&dir, "x", &step("a", "echo ran > ran", ""));
    let out = suite(&dir, &["trace", "-v", &x]);
    let lines = said(&text(&out.stdout));
    assert!(out.status.code() == Some(2) && has(&lines, "ERROR montauk is not on PATH: prism suite trace records each step with it"), "{lines:?}");
    assert!(!Path::new(&x).join("ran").exists());
    // The folder made for what its steps would print goes with it. Its name
    // is the first one free in its second, so a run beside this case may
    // hold it again for as long as that run lasts.
    let folder = lines.iter().find_map(|line| line.strip_prefix("DEBUG the steps print under ")).expect("the run's folder, said to a verbose run");
    assert!(folder.starts_with("/tmp/prism/suite/"), "{folder}");
    let (bound, step) = (std::time::Duration::from_secs(30), std::time::Duration::from_millis(50));
    assert!(common::wait_for(bound, step, || !Path::new(folder).exists()), "{folder}");
}

#[test]
fn a_usage_error_names_itself_and_exits_2() {
    let dir = fixture("usage");
    let x = project(&dir, "x", &[step("a", "true", ""), step("card", "true", "held = \"why\""), step("on", "true", "after = [\"card\"]")].concat());
    let cases: [(&[&str], &str); 11] = [
        (&[], "no form given: check, list, run or trace"),
        (&["watch"], "unknown form watch: check, list, run or trace"),
        (&["run", "--lock"], "unknown option --lock"),
        (&["run", "--only"], "--only takes a value"),
        (&["run", "--only", ","], "--only names no step"),
        (&["run", "--passed"], "--passed takes a value"),
        (&["list", "--json"], "--json goes with run and trace, not list"),
        (&["check", "--after", "a"], "--after goes with run and trace, not check"),
        (&["list", "--later"], "--later goes with run and trace, not list"),
        (&["check", "--only", "a"], "--only, --with and --passed go with list, run and trace: check reads every step"),
        (&["check", "--passed", "a"], "--only, --with and --passed go with list, run and trace: check reads every step"),
    ];
    for (args, says) in cases {
        let out = suite(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(text(&out.stderr).starts_with(&format!("prism suite: {says}\n\nusage: prism suite FORM")), "{args:?}: {}", text(&out.stderr));
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let refused = |args: &[&str]| {
        let out = suite(&dir, args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        said(&text(&out.stdout)).last().cloned().unwrap_or_default()
    };
    assert_eq!(refused(&["run", "--only", "gone", &x]), "ERROR no step or project gone is in this run: prism suite list names each");
    assert_eq!(refused(&["run", "--only", "on", &x]), "ERROR x:on is after x:card, which is held until it is named (why): Name it too");
    let empty = dir.join("empty").to_string_lossy().into_owned();
    assert_eq!(refused(&["check", &empty]), format!("ERROR {empty} holds no tests/suite.toml, and neither does a folder in it"));
    let help = suite(&dir, &["--help"]);
    assert_eq!(help.status.code(), Some(0));
    assert!(text(&help.stdout).starts_with("usage: prism suite FORM [OPTIONS] [FOLDER...]"));
    let mut late = Command::new(PRISM);
    clean(late.args(["-v", "suite", "run"]), &dir);
    let out = late.output().expect("prism runs");
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: suite comes first and its options after it, as in prism suite run -v FOLDER\n"), "{}", text(&out.stderr));
}

#[test]
fn a_folder_left_out_is_the_current_one() {
    let dir = fixture("here");
    let x = project(&dir, "x", &step("a", "exit 0", ""));
    let mut cmd = Command::new(PRISM);
    cmd.args(["suite", "check"]).current_dir(&x);
    clean(&mut cmd, &dir);
    let out = cmd.output().expect("prism runs");
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
}
