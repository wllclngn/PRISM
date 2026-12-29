#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;

use common::{fixture, program};
use prism_arms::{FieldArm, field, parse_spec, rotation, rounds_refusal, split};
use prism_core::tools::{quote, single_quoted};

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
        ("no-equals", "write NAME=/path/to/scheduler"),
        ("=/bin/sh", "write NAME=/path/to/scheduler"),
        ("x=  ", "write NAME=/path/to/scheduler"),
        ("bad label=/bin/sh", "a label is letters, digits"),
        ("-dash=/bin/sh", "a label is letters, digits"),
        ("EEVDF=/bin/sh", "EEVDF is the kernel's own arm"),
        ("eevdf=/bin/sh", "EEVDF is the kernel's own arm"),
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
    let eevdf = || FieldArm { name: "eevdf".into(), mode: None, argv: None };
    let named = |path: &str, name: &str| FieldArm { name: name.into(), mode: None, argv: Some(vec![path.into()]) };
    let armed = |path: &str, name: &str, mode: &str| FieldArm { name: name.into(), mode: Some(mode.into()), argv: Some(vec![path.into()]) };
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

    let refused = |only: Option<&str>, schedulers: Option<&str>, arms: &[String]| of(only, schedulers, arms).unwrap_err();
    assert_eq!(refused(Some("eevdf"), Some(&one), &[]), "--only and --schedulers each name the field; give one");
    assert_eq!(refused(None, None, &specs(&[("a", &one), ("a", &two)])), "--arm a: the mode is given twice");
    assert_eq!(refused(Some("nonesuch_sched_q"), None, &[]), "the field holds no arm: none of nonesuch_sched_q is on PATH");
    assert!(refused(None, None, &specs(&[("a", "/nonexistent/prism/sched")])).contains("is not an executable file"));
}
