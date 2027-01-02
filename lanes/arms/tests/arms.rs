#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{fixture, program};
use prism_arms::{FieldArm, field, field_of_builds, parse_spec, rotation, rounds_refusal, split, version_of};
use prism_core::tools::{quote, single_quoted};
use prism_core::user::User;

#[test]
fn a_program_s_version_is_the_first_line_it_answers_within_its_bound() {
    let dir = fixture("arms-version");
    let me = User::invoking().expect("the user the suite runs as");
    let asked = |name: &str, body: &str, bound: Duration| {
        let path = dir.join(name);
        program(&path, &format!("#!/bin/sh\n{body}\n"));
        version_of(&path, &me, bound)
    };
    let long = Duration::from_secs(20);
    // The first line that says something, and it alone of what is printed.
    assert_eq!(asked("says", "[ \"$1\" = --version ] || exit 9\necho 'sched 1.2.3'\necho 'built for this box'", long), Ok("sched 1.2.3".into()));
    assert_eq!(asked("late-line", "echo\nprintf '  \\033[1msched 2\\033[0m \\r\\n'", long), Ok("[1msched 2[0m".into()));
    // One that prints past what a pipe holds is read to its end, and answers.
    let much = "echo 'sched 9'\ni=0\nwhile [ $i -lt 4000 ]; do echo 'a line of padding, eighty characters or so of it, to fill a pipe past its size'; i=$((i+1)); done";
    assert_eq!(asked("much", much, long), Ok("sched 9".into()));
    // One that answers nothing, and one that answers where no answer goes.
    assert_eq!(asked("mute", "exit 0", long), Err("it printed nothing".into()));
    assert_eq!(asked("aside", "echo 'sched 3' >&2", long), Err("it printed nothing".into()));
    // One that takes the word for none is not believed for what it prints.
    assert_eq!(asked("refuses", "echo 'unexpected argument --version'\nexit 2", long), Err("it exited 2".into()));
    // One that never answers is stopped at its bound, as one that prints
    // without end is, and neither is left running.
    let short = Duration::from_millis(300);
    for (name, body) in [("deaf", "echo $$ > \"$0.pid\"\nexec sleep 300"), ("endless", "echo $$ > \"$0.pid\"\nwhile :; do echo 'sched 4'; done")] {
        let began = Instant::now();
        assert_eq!(asked(name, body, short), Err("it gave no answer within 0.3 s and was stopped".into()), "{name}");
        assert!(began.elapsed() < Duration::from_secs(10), "{name} took {:?}", began.elapsed());
        let pid: u32 = fs::read_to_string(dir.join(format!("{name}.pid"))).unwrap().trim().parse().unwrap();
        assert!(common::wait_for(Duration::from_secs(5), Duration::from_millis(10), || common::gone(pid)), "{name} runs on as {pid}");
    }
    // One that is no program.
    let none = version_of(&dir.join("absent"), &me, long).unwrap_err();
    assert!(none.starts_with("it did not start: "), "{none}");
}

#[test]
fn every_arm_takes_every_place_equally() {
    assert_eq!(rotation(3, 0), vec![0, 1, 2]);
    assert_eq!(rotation(3, 1), vec![1, 2, 0]);
    assert_eq!(rotation(3, 2), vec![2, 0, 1]);
    assert_eq!(rotation(3, 3), vec![0, 1, 2]);
    assert_eq!(rotation(0, 4), Vec::<usize>::new());
    let arms = 4;
    let mut places = vec![vec![0; arms]; arms];
    for it in 0..arms * 5 {
        for (place, arm) in rotation(arms, it).into_iter().enumerate() {
            places[arm][place] += 1;
        }
    }
    assert!(places.iter().flatten().all(|&n| n == 5), "{places:?}");
}

#[test]
fn a_pass_in_rounds_takes_two_or_more_arm_flags_alone_turning_evenly() {
    assert_eq!(rounds_refusal(6, false, true, 3), None);
    assert_eq!(rounds_refusal(2, false, true, 2), None);
    let says = |r: Option<String>| r.expect("a refusal");
    assert!(says(rounds_refusal(2, true, true, 2)).starts_with("--rounds and --iterations cannot be used together"));
    assert!(says(rounds_refusal(2, false, false, 2)).starts_with("--rounds takes a field of two or more --arm flags"));
    assert!(says(rounds_refusal(2, false, true, 1)).starts_with("--rounds takes a field of two or more --arm flags"));
    assert_eq!(says(rounds_refusal(4, false, true, 3)), "--rounds 4: 3 arms take a multiple of 3 rounds, so each arm runs in each place as often");
}

#[test]
fn a_command_splits_as_a_shell_splits_it() {
    assert_eq!(split("a  b\tc").unwrap(), vec!["a", "b", "c"]);
    assert_eq!(
        split(r#"run 'two words' "say \"hi\" \\ \n" back\ slash"#).unwrap(),
        vec!["run", "two words", r#"say "hi" \ \n"#, "back slash"]
    );
    assert_eq!(split("''").unwrap(), vec![""]);
    assert_eq!(split("a'b'\"c\"").unwrap(), vec!["abc"]);
    assert_eq!(split("").unwrap(), Vec::<String>::new());
    assert_eq!(split("'open").unwrap_err(), "no closing quotation");
    assert_eq!(split("\"open").unwrap_err(), "no closing quotation");
    assert_eq!(split("trailing\\").unwrap_err(), "no escaped character");
}

fn executable(path: &Path) {
    program(path, "#!/bin/sh\nexit 0\n");
}

#[test]
fn an_arm_spec_names_its_binary_absolutely() {
    let home = fixture("spec-home");
    executable(&home.join("bin/sched"));
    let (label, argv) = parse_spec("one=~/bin/sched --flag 'two words'", &home).unwrap();
    assert_eq!(label, "one");
    assert_eq!(argv, vec![home.join("bin/sched").to_string_lossy().into_owned(), "--flag".into(), "two words".into()]);

    let (_, argv) = parse_spec("two=sh -c true", &home).unwrap();
    assert!(Path::new(&argv[0]).is_absolute() && argv[0].ends_with("/sh"), "{argv:?}");
    let abs = home.join("bin/sched");
    let (_, argv) = parse_spec(&format!("v1.2_x={}", abs.display()), &home).unwrap();
    assert_eq!(argv, vec![abs.to_string_lossy().into_owned()]);
}

#[test]
fn a_bad_arm_spec_says_what_to_write() {
    let home = fixture("spec-bad");
    let plain = home.join("plain");
    fs::write(&plain, "not executable").unwrap();
    let cases = [
        ("no-equals", "write NAME=COMMAND"),
        ("=/bin/sh", "write NAME=COMMAND"),
        ("x=  ", "write NAME=COMMAND"),
        ("bad label=/bin/sh", "a label is letters, digits"),
        ("-dash=/bin/sh", "a label is letters, digits"),
        ("EEVDF=/bin/sh", "--arm EEVDF=/bin/sh: EEVDF is the kernel's own arm and takes no command: --arm eevdf alone names it"),
        ("eevdf=eevdf", "--arm eevdf=eevdf: EEVDF is the kernel's own arm"),
        ("x=/nonexistent/prism/sched", "is not an executable file"),
        ("x=prism-no-such-scheduler", "is not on PATH"),
        ("x='unclosed", "no closing quotation"),
    ];
    for (spec, says) in cases {
        let err = parse_spec(spec, &home).unwrap_err();
        assert!(err.contains(says), "{spec}: {err}");
    }
    let err = parse_spec(&format!("x={}", plain.display()), &home).unwrap_err();
    assert!(err.contains("is not an executable file"), "{err}");
}

#[test]
fn a_quoted_word_splits_back_whole() {
    let words = ["plain", "two words", "it's", "\"double\"", "back\\slash", "{cpus}", "", "'", "a'b'c"];
    for written in [quote, single_quoted] {
        for word in words {
            assert_eq!(split(&written(word)).unwrap(), [word], "{word:?}");
        }
        let joined: Vec<String> = words.iter().map(|w| written(w)).collect();
        assert_eq!(split(&joined.join(" ")).unwrap(), words);
    }
}

#[test]
fn the_field_is_eevdf_against_the_schedulers_named_exactly_the_ones_only_names_or_the_arms_alone() {
    let home = fixture("field");
    let (one, two) = (home.join("bin/scx_one"), home.join("bin/scx_two"));
    executable(&one);
    executable(&two);
    let (one, two) = (one.to_string_lossy().into_owned(), two.to_string_lossy().into_owned());
    let eevdf = || FieldArm { name: "eevdf".into(), mode: None, argv: None, cmd: None };
    let named = |path: &str, name: &str| FieldArm { name: name.into(), mode: None, argv: Some(vec![path.into()]), cmd: None };
    let armed = |path: &str, name: &str, mode: &str| FieldArm { name: name.into(), mode: Some(mode.into()), argv: Some(vec![path.into()]), cmd: None };
    let specs = |pairs: &[(&str, &str)]| -> Vec<String> { pairs.iter().map(|(m, p)| format!("{m}={p}")).collect() };
    let of = |only: Option<&str>, schedulers: Option<&str>, arms: &[String]| field(only, schedulers, arms, &home);

    assert_eq!(of(None, None, &[]).unwrap(), (vec![eevdf()], vec![]), "no name, the kernel's own");
    let listed = format!("{one}, nonesuch_sched_q,{one},EEVDF");
    assert_eq!(
        of(None, Some(&listed), &[]).unwrap(),
        (vec![eevdf(), named(&one, "scx_one")], vec!["nonesuch_sched_q".to_string()]),
        "EEVDF against each scheduler named once, the names no program answers apart"
    );
    assert_eq!(of(Some(&one), None, &[]).unwrap().0, [named(&one, "scx_one")], "--only is exactly the field");
    assert_eq!(of(Some(&format!("{two},eevdf")), None, &[]).unwrap().0, [eevdf(), named(&two, "scx_two")], "EEVDF where --only names it, first");

    let ab = specs(&[("a", &one), ("b", &two)]);
    assert_eq!(of(None, None, &ab).unwrap().0, [armed(&one, "scx_one", "a"), armed(&two, "scx_two", "b")], "the arms alone are the whole field");
    assert_eq!(of(Some("eevdf"), None, &ab[..1]).unwrap().0, [eevdf(), armed(&one, "scx_one", "a")], "an arm beside --only eevdf");
    assert_eq!(
        of(None, Some(&two), &ab[..1]).unwrap().0,
        [eevdf(), named(&two, "scx_two"), armed(&one, "scx_one", "a")],
        "an arm beside --schedulers keeps EEVDF"
    );
    // By its name alone EEVDF is an arm like any other, in its place among
    // them and once.
    let among = |specs: &[&str]| -> Vec<FieldArm> { of(None, None, &specs.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap().0 };
    assert_eq!(among(&[&ab[0], "eevdf"]), [armed(&one, "scx_one", "a"), eevdf()]);
    assert_eq!(among(&["EEVDF", &ab[0], "eevdf"]), [eevdf(), armed(&one, "scx_one", "a")]);
    assert_eq!(of(None, Some(&two), &["eevdf".to_string()]).unwrap().0, [eevdf(), named(&two, "scx_two")]);

    let refused = |only: Option<&str>, schedulers: Option<&str>, arms: &[String]| of(only, schedulers, arms).unwrap_err();
    assert_eq!(refused(Some("eevdf"), Some(&one), &[]), "--only and --schedulers each name the field; give one");
    assert_eq!(refused(None, None, &specs(&[("a", &one), ("a", &two)])), "--arm a: the mode is given twice");
    assert_eq!(refused(Some("nonesuch_sched_q"), None, &[]), "the field holds no arm: none of nonesuch_sched_q is on PATH");
    assert!(refused(None, None, &specs(&[("a", "/nonexistent/prism/sched")])).contains("is not an executable file"));
}

/// A command the cells run is the shell's to read, so it is kept as written:
/// An assignment, a path not there yet and a quote of its own among its
/// words.
#[test]
fn builds_of_the_cells_program_are_arms_under_what_the_box_runs() {
    let build = |mode: &str, cmd: &str| FieldArm { name: "own".into(), mode: Some(mode.into()), argv: None, cmd: Some(cmd.into()) };
    let specs = ["old= A=1 /tmp/x-old/build/x --n 2".to_string(), "new=cd sub && ./x 'two words'".to_string()];
    assert_eq!(field_of_builds(&specs, "own").unwrap(), [build("old", "A=1 /tmp/x-old/build/x --n 2"), build("new", "cd sub && ./x 'two words'")]);
    let refused = |specs: &[&str]| field_of_builds(&specs.iter().map(|s| s.to_string()).collect::<Vec<_>>(), "own").unwrap_err();
    assert_eq!(refused(&["a=x", "a=y"]), "--arm a: the mode is given twice");
    assert_eq!(refused(&["make"]), "--arm 'make': write NAME=COMMAND, with its flags if any");
    assert!(refused(&["a b=x"]).contains("a label is letters, digits"));
}
