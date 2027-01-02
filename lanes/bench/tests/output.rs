mod common;

use std::fs;

use prism_bench::{Scan, excerpt, scan};

use common::fixture;

#[test]
fn a_scan_flags_each_line_once_in_order_less_its_exceptions() {
    let dir = fixture("scan");
    let file = dir.join("out.log");
    let lines = [
        "starting",
        "BUG: kernel NULL",
        "bug: lowercase is no BUG",
        "an ERROR, any case",
        "SPECTRE V2: an error the exceptions take whole",
        "WARNING: and a stall, flagged once",
        "Timeout",
        "--x-- a line that reads as an option",
    ];
    fs::write(&file, lines.join("\n") + "\n").unwrap();
    let s = |fail: &[&str], any: &[&str], except: &[&str]| Scan {
        fail: fail.iter().map(|p| p.to_string()).collect(),
        any_case: any.iter().map(|p| p.to_string()).collect(),
        except: except.iter().map(|p| p.to_string()).collect(),
    };
    let ci = s(&["BUG:", "WARNING:"], &["error", "stall", "timeout"], &["spectre", "mitigation"]);
    let flagged = scan(&file, &ci).expect("the scan runs");
    let at: Vec<usize> = flagged.iter().map(|(n, _)| *n).collect();
    assert_eq!(at, [2, 4, 6, 7], "line 3's bug: is not BUG: as spelled, and line 5 is an exception's whole: {flagged:?}");
    assert_eq!(flagged[0].1, "BUG: kernel NULL");
    assert_eq!(flagged[2].1, "WARNING: and a stall, flagged once");
    let flagged = scan(&file, &s(&["--x--"], &[], &[])).expect("a pattern that reads as an option");
    assert_eq!(flagged, [(8, "--x-- a line that reads as an option".to_string())]);
    assert!(scan(&file, &s(&["nothing here"], &[], &[])).expect("no match").is_empty(), "no line flagged is no failure");
    assert!(scan(&dir.join("absent.log"), &ci).is_err(), "a file that does not read fails the scan");
}

#[test]
fn an_excerpt_is_the_head_and_the_tail_and_what_lies_between() {
    let dir = fixture("excerpt");
    let file = dir.join("out.log");
    fs::write(&file, "1\n2\n3\n4\n5\n6\n").unwrap();
    let own = |ls: &[&str]| ls.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(excerpt(&file, 2, 1).unwrap(), (own(&["1", "2"]), 3, own(&["6"])));
    assert_eq!(excerpt(&file, 4, 2).unwrap(), (own(&["1", "2", "3", "4", "5", "6"]), 0, Vec::new()), "all of it when it fits");
    assert_eq!(excerpt(&file, 0, 2).unwrap(), (Vec::new(), 4, own(&["5", "6"])));
    assert!(excerpt(&dir.join("absent.log"), 1, 1).is_err());
}
