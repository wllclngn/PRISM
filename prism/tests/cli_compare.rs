//! prism compare as a user types it, over runs made ahead and a montauk
//! that answers the rows kept with them.

mod common;

use std::fs;

use common::{compare_path, made, path_dir, prism, prism_on, text};

/// A pass's rounds are read from its folder as the pass reads them at its
/// end: Here one stopped after two of its rounds, over rows montauk would
/// answer for their two proms.
#[test]
fn compare_reads_the_rounds_a_pass_finished_from_its_folder() {
    let dir = path_dir("rounds");
    let pass = dir.join("pass");
    fs::create_dir_all(&pass).expect("the pass's folder");
    let prom = |k: usize| dir.join(format!("prism-media-{k}.prom")).display().to_string();
    let row = |metric: &str, arm: &str, k: usize, value: f64| {
        format!(
            "{{\"metric\":\"{metric}\",\"labels\":{{\"cell\":\"game\",\"scheduler\":\"scx_x ({arm})\"}},\"capture\":\"prism-media-{k}\",\"version\":\"unknown\",\"commit\":\"unknown\",\"kind\":\"gauge\",\"value\":{value},\"scrapes\":1,\"file\":\"{}\"}}",
            prom(k)
        )
    };
    // The arm b reads above a in the first round and below it in the
    // second. What an iteration keeps of its recordings is no reading.
    let rows = [
        row("prism_media_fps", "a", 1, 400.0),
        row("prism_media_fps", "b", 1, 410.0),
        row("prism_media_fps", "b", 2, 401.0),
        row("prism_media_fps", "a", 2, 405.0),
        row("prism_media_served", "a", 1, 1.0),
        row("prism_media_served", "b", 1, 2.0),
        row("prism_arm", "a", 1, 1.0),
        row("prism_arm", "b", 1, 1.0),
    ];
    let answer = dir.join("rows.json");
    fs::write(&answer, format!("{{\"schema_version\":1,\"rows\":[{}]}}\n", rows.join(","))).expect("the rows");
    let round = |k: usize, order: &str| format!("{{\"round\":{k},\"order\":[{order}],\"prom\":\"{}\"}}", prom(k));
    let manifest = format!(
        "{{\"bench\":\"media\",\"arms\":[\"scx_x (a)\",\"scx_x (b)\"],\"rounds\":[{},{}],\"kept\":[\"prism_media_counted\",\"prism_media_served\"],\"completeness\":null,\"captured\":[]}}\n",
        round(1, "\"scx_x (a)\",\"scx_x (b)\""),
        round(2, "\"scx_x (b)\",\"scx_x (a)\"")
    );
    fs::write(pass.join("manifest.json"), manifest).expect("the manifest");
    let path = compare_path("rounds", &answer);
    let folder = pass.display().to_string();
    let out = prism_on(&path, &["compare", "--rounds", &folder]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    assert!(
        said.starts_with(
            "PRISM ROUNDS media\narms: scx_x (a), scx_x (b)\nrounds: 2\n\n  round 1: scx_x (a) then scx_x (b): prism-media-1.prom\n  round 2: scx_x (b) then scx_x (a): prism-media-2.prom\n\nPOOLED  (the pass's 2 proms and no others)\n"
        ),
        "{said}"
    );
    assert!(said.contains("PAIRED BY ROUND  (2 rounds, each read against itself)"), "{said}");
    // b above a once and below it once.
    let counted = "    ABOVE BELOW LEVEL  LOST WITHHELD  ROW\n        1     1     0     0        0  prism_media_fps  [cell=game commit=unknown version=unknown]\n";
    assert!(said.ends_with(counted), "{said}");
    assert!(!said.contains("served"), "{said}");
    assert!(!said.contains("prism_arm"), "an arm's build is no reading: {said}");
    assert_eq!(fs::read_to_string(pass.join("report.txt")).expect("the read is kept"), said);
    assert_eq!(fs::read_to_string(pass.join("pairs.txt")).unwrap(), "0 400 410\n0 405 401\n");
    assert!(fs::read_to_string(pass.join("pooled.json")).unwrap().starts_with("{\"schema_version\":1,\"compare\":{\"files\":2,\"by\":\"scheduler\","));

    let out = prism_on(&path, &["compare", "--rounds", &folder, "--by", "version"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism compare: --rounds reads a pass as the pass reads itself, and takes no --by beside it\n"), "{}", text(&out.stderr));
    let empty = dir.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let out = prism_on(&path, &["compare", "--rounds", &empty.display().to_string()]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains(&format!("[ERROR]  {}/manifest.json: No such file or directory", empty.display())), "{}", text(&out.stderr));
}

#[test]
fn compare_answers_runs_as_text_and_as_one_document_on_stdout_alone() {
    let path = compare_path("compare-big", &made().join("big.rows.json"));
    let set = made().join("big");
    let set = set.to_str().unwrap();
    let out = prism_on(&path, &["compare", set, "--pairs", "all"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let answered = fs::read_to_string(made().join("answers/syn-big.scheduler.all.txt")).unwrap();
    assert_eq!(text(&out.stdout), answered, "what montauk's comparison answered over the same runs");
    assert!(text(&out.stderr).contains("[INFO]   12 file(s) by scheduler, lower the better"), "{}", text(&out.stderr));
    let out = prism_on(&path, &["compare", "--json", "--seed=2501", "--higher-better", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert_eq!(doc.lines().count(), 1, "one document: {doc}");
    let head = concat!(
        r#"{"schema_version":1,"compare":{"files":12,"by":"scheduler","better":"higher","pairs":"all","seed":2501,"skipped":0,"warnings":[],"#,
        r#""metrics":[{"metric":"syn_wait_us","cells":[{"cell":"cell=heavy commit=unknown version=unknown","#,
        r#""labels":{"cell":"heavy","commit":"unknown","version":"unknown"},"groups":[{"group":"eevdf","n":12,"mean":97.25,"#
    );
    assert!(doc.starts_with(head), "{doc}");
    assert!(doc.contains(r#""rank":null,"compared":true,"pairs":[{"a":"eevdf","b":"other (bpf)","cliff":-0.5972222222222222,"magnitude":"large","#), "{doc}");
    assert!(doc.trim_end().ends_with(r#""games_howell":null}]}]}}"#), "{doc}");
    let out = prism_on(&path, &["compare", set, "--drop-label", "cell"]);
    assert_eq!(out.status.code(), Some(2), "a run that would count twice is refused as asked wrong");
    assert!(text(&out.stderr).contains("holds two rows of one run under scheduler eevdf"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
    let out = prism_on(&path, &["compare", set, "--by", "backend"]);
    assert_eq!(out.status.code(), Some(1), "no series carries the axis, so nothing is answered");
    let log = text(&out.stderr);
    assert!(log.contains("48 series left out: no backend on them") && log.contains("[WARN]   no row to compare by backend"), "{log}");
    assert!(out.stdout.is_empty());
}

/// Each arm's build is a sample of a run's prom and no reading of it: A
/// comparison reads none along any axis, where its labels would stand each
/// arm's in a cell of its own.
#[test]
fn compare_reads_no_arm_s_build_along_any_axis() {
    let dir = path_dir("compare-build");
    let prom = |k: usize| dir.join(format!("run-{k}.prom"));
    let row = |metric: &str, labels: &str, k: usize, value: f64| {
        format!(
            "{{\"metric\":\"{metric}\",\"labels\":{{{labels}}},\"capture\":\"run-{k}\",\"version\":\"{k}.0.0\",\"commit\":\"c{k}\",\"kind\":\"gauge\",\"value\":{value},\"scrapes\":1,\"file\":\"{}\"}}",
            prom(k).display()
        )
    };
    let mut rows = Vec::new();
    for k in [1, 2] {
        fs::write(prom(k), "").expect("a prom to name");
        for (arm, value) in [("old", 10.0), ("new", 12.0)] {
            rows.push(row("prism_t_wait", &format!("\"cell\":\"c\",\"scheduler\":\"s ({arm})\""), k, value + k as f64));
            rows.push(row("prism_arm", &format!("\"scheduler\":\"s ({arm})\",\"binary\":\"{arm}{k}\""), k, 1.0));
        }
    }
    let answer = dir.join("rows.json");
    fs::write(&answer, format!("{{\"schema_version\":1,\"rows\":[{}]}}\n", rows.join(","))).expect("the rows");
    let path = compare_path("compare-build", &answer);
    let (one, two) = (prom(1).display().to_string(), prom(2).display().to_string());
    for axis in ["scheduler", "version", "capture"] {
        let out = prism_on(&path, &["compare", "--by", axis, &one, &two]);
        let (said, log) = (text(&out.stdout), text(&out.stderr));
        assert_eq!(out.status.code(), Some(0), "{axis}: {log}");
        assert!(said.contains("METRIC prism_t_wait") && !said.contains("prism_arm"), "{axis}: {said}");
        assert!(!log.contains("binary"), "{axis}: {log}");
    }
}

/// A run names its kernel on its .prom's _info and on no row, so two runs a
/// kernel apart part along --by kernel by what each file says of itself.
#[test]
fn compare_parts_runs_a_kernel_apart_by_what_each_one_s_info_names() {
    let dir = path_dir("compare-kernel");
    let prom = |k: usize| dir.join(format!("run-{k}.prom"));
    let mut rows = Vec::new();
    for (k, kernel) in [(1, "7.3.10-arch1-1"), (2, "7.3.10-arch1-1"), (3, "7.3.11-arch1-2"), (4, "7.3.11-arch1-2")] {
        fs::write(prom(k), format!("prism_t_info{{prism_version=\"0.2.0\",kernel=\"{kernel}\",iteration=\"1\",iterations=\"1\"}} 1\n")).expect("a run's prom");
        rows.push(format!(
            "{{\"metric\":\"prism_t_wait\",\"labels\":{{\"cell\":\"c\",\"scheduler\":\"eevdf\"}},\"capture\":\"run-{k}\",\"version\":\"unknown\",\"commit\":\"unknown\",\"kind\":\"gauge\",\"value\":{},\"scrapes\":1,\"file\":\"{}\"}}",
            10 + k,
            prom(k).display()
        ));
    }
    let answer = dir.join("rows.json");
    fs::write(&answer, format!("{{\"schema_version\":1,\"rows\":[{}]}}\n", rows.join(","))).expect("the rows");
    let path = compare_path("compare-kernel", &answer);
    let files: Vec<String> = (1..=4).map(|k| prom(k).display().to_string()).collect();
    let words: Vec<&str> = ["compare", "--by", "kernel"].into_iter().chain(files.iter().map(String::as_str)).collect();
    let out = prism_on(&path, &words);
    let (said, log) = (text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "{log}");
    assert!(said.contains("METRIC prism_t_wait") && said.contains("7.3.10-arch1-1 vs 7.3.11-arch1-2 [N=2/2]: mean 11.5 "), "{said}");
    assert!(log.contains("4 file(s) by kernel") && !log.contains("left out"), "{log}");
}

#[test]
fn compare_scans_a_trajectory_along_the_versions() {
    let path = compare_path("compare-traj", &made().join("traj.rows.json"));
    let set = made().join("traj");
    let set = set.to_str().unwrap();
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--perms", "1999", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(text(&out.stdout), fs::read_to_string(made().join("answers/syn-traj.trajectory.perms1999.txt")).unwrap());
    assert!(text(&out.stderr).contains("[INFO]   36 file(s) by version, scanned along it"), "{}", text(&out.stderr));
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--json", set]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let doc = text(&out.stdout);
    assert!(doc.starts_with(r#"{"schema_version":1,"trajectory":{"files":36,"by":"version","seed":1729,"skipped":0,"metrics":[{"metric":"syn_latency_us","#), "{doc}");
    assert!(doc.contains(r#""top":[{"cell":"cell=a","labels":{"cell":"a"},"cliff":-1.0}"#), "{doc}");
    let out = prism_on(&path, &["compare", "--by", "version", "--trajectory", "--drop-label", "cell", set]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out.stderr));
    assert!(text(&out.stderr).contains("holds two rows of one run under version 1.0.0"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
}

#[test]
fn compare_refuses_a_usage_error_with_its_own_usage() {
    let cases: [(&[&str], &str); 11] = [
        (&["compare"], "no PATH given"),
        (&["compare", "--by", "version", "--group", "a=x"], "--by and --group are two axes: give one"),
        (&["compare", "--group", "a", "x"], "--group a: write NAME=PATH"),
        (&["compare", "--group", "a=x", "y"], "--group names every file read, and y is in no group"),
        (&["compare", "x", "--pairs", "some"], "--pairs some: all, adjacent or vs-best"),
        (&["compare", "x", "--perms", "99"], "--perms, --alpha and --min-effect are --trajectory's"),
        (&["compare", "x", "--trajectory", "--pairs", "all"], "--pairs compares groups and --trajectory scans along them: give one"),
        (&["compare", "x", "--seed", "-1"], "--seed -1: a whole number"),
        (&["compare", "x", "--trajectory", "--alpha", "2"], "--alpha 2: a number between 0 and 1"),
        (&["compare", "x", "--metric"], "--metric takes a value"),
        (&["compare", "x", "--nope"], "unknown option --nope"),
    ];
    for (args, says) in cases {
        let out = prism(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = text(&out.stderr);
        assert!(err.starts_with(&format!("prism compare: {says}\n\nusage: prism compare [OPTIONS] [PATH...]")), "{args:?}: {err}");
        assert!(out.stdout.is_empty(), "{args:?}");
    }
    let out = prism(&["compare", "--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).starts_with("usage: prism compare [OPTIONS] [PATH...]"), "{}", text(&out.stdout));
    let out = prism(&["--json", "compare", "x"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).starts_with("prism: compare comes first and its options after it, as in prism compare --json PATH"), "{}", text(&out.stderr));
}

#[test]
fn compare_without_montauk_or_without_a_path_it_names_is_a_setup_error() {
    let out = prism(&["compare", "/nowhere/run.prom"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  montauk is not on PATH: prism compare reads its rows"), "{}", text(&out.stderr));
    let path = compare_path("compare-setup", &made().join("big.rows.json"));
    let out = prism_on(&path, &["compare", "/nowhere/run.prom"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("[ERROR]  /nowhere/run.prom: no such file or directory"), "{}", text(&out.stderr));
    assert!(out.stdout.is_empty());
}
