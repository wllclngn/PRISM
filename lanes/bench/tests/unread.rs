mod common;

use std::fs;
use std::os::fd::BorrowedFd;
use std::path::Path;
use std::time::Duration;

use prism_bench::{Holds, Kept, KeptMap, Machine, Mapped, PASS, Unread, UnreadCell, UnreadDraw, Value, run_cell, take_readings};

use common::{bench, ctx, fixture, one_cell, values};

/// An arm that holds, and tells of nothing.
struct Stays;

impl Holds for Stays {
    fn left(&mut self) -> Option<String> {
        None
    }

    fn events(&self) -> Vec<BorrowedFd<'_>> {
        Vec::new()
    }

    fn ask(&self, wait: Duration) -> Duration {
        wait
    }
}

const CELL: &str = r#"[[cell.phase]]
name = "p"
proc = [
  { run = ["sh", "-c", "printf '4\n5\n9\n'"], series = "a" },
  { run = ["sh", "-c", "echo said; echo aloud >&2"], output = true },
  { run = ["sh", "-c", "exit 3"], status = "st" },
]

[[cell.reading]]
name = "a_mean"
of = "a"
stat = "mean"

[[cell.reading]]
name = "ended"
of = "st"
stat = "max"
"#;

fn number(readings: &[(String, Value)], name: &str) -> f64 {
    readings.iter().find(|(n, _)| n == name).and_then(|(_, v)| v.num()).unwrap_or_else(|| panic!("no number under {name}: {readings:?}"))
}

#[test]
fn a_pass_kept_in_its_folder_reads_the_same_wherever_the_folder_lies() {
    let b = bench(&one_cell("", CELL));
    let cell = &b.cells[0];
    let root = fixture("unread").join("ran");
    let (drawn, timed) = (root.join("c").join("draw"), root.join("c").join("1"));
    let draw = run_cell(cell, &ctx(&[0], &[]), &drawn, &mut Stays);
    let mut run = run_cell(cell, &ctx(&[0], &[]), &timed, &mut Stays);
    assert!(draw.failures.is_empty() && run.failures.is_empty(), "{:?} {:?}", draw.failures, run.failures);
    run.failures.push("p: sh exited 3\np stderr:\naloud".into());
    run.left.push(prism_core::child::Left { pid: 41, name: "stray".into() });
    let there = take_readings(cell, &run.series, &[]).expect("the readings where it ran");

    let machine = Machine { release: "7.3.11-rolling".into(), cpus: 12, threads: 2, level: 3, caches: vec!["0-2,6-8".into(), "3-5,9-11".into()], nodes: 1 };
    assert_eq!(machine.said(), "Linux 7.3.11-rolling, 12 CPUs, 2 threads a core, 2 L3s (0-2,6-8 and 3-5,9-11), 1 NUMA node");
    let lone = Machine { release: "6.13.0".into(), cpus: 1, threads: 1, level: 0, caches: Vec::new(), nodes: 1 };
    assert_eq!(lone.said(), "Linux 6.13.0, 1 CPU, 1 thread a core, no cache shown, 1 NUMA node");
    let pass = Unread {
        machine,
        scheduler: "eevdf".into(),
        cells: vec![
            UnreadCell {
                cell: "c".into(),
                skipped: None,
                draws: vec![UnreadDraw {
                    load: 1,
                    drain: Some(1),
                    pinned: None,
                    not_recorded: None,
                    beside: vec![2, 3],
                    stream: Some(0),
                    montauk: None,
                    ran: Kept::of(&draw, &drawn, &root, None).unwrap(),
                }],
                iterations: vec![Kept::of(&run, &timed, &root, Some("the arm gave way".into())).unwrap()],
            },
            UnreadCell { cell: "d".into(), skipped: Some("it needs --cmd".into()), ..UnreadCell::default() },
        ],
        ejected: Some("the arm gave way".into()),
    };
    fs::write(root.join(PASS), pass.text()).unwrap();
    let text = fs::read_to_string(root.join(PASS)).unwrap();
    assert!(!text.contains(root.to_str().unwrap()), "no path of the machine that ran it:\n{text}");

    // The folder is another's now, as a guest's is on the box.
    let here = root.with_file_name("read");
    fs::rename(&root, &here).unwrap();
    let read = Unread::read(&here).unwrap();
    assert_eq!(read, pass, "what was kept is what is read");
    let kept = &read.cells[0].iterations[0];
    assert_eq!(kept.dir(&here).unwrap(), here.join("c").join("1"));
    let back = kept.run(&here).unwrap();
    assert_eq!(back.series.keys().collect::<Vec<_>>(), run.series.keys().collect::<Vec<_>>());
    for file in back.series.values().chain(std::iter::once(&back.outputs)).flatten() {
        assert!(file.starts_with(&here) && file.is_file(), "{} lies under the folder as it stands", file.display());
    }
    assert_eq!(values(&back.series["a"][0]), [4.0, 5.0, 9.0]);
    assert_eq!(fs::read_to_string(&back.outputs[0]).unwrap(), "said\naloud\n");
    assert_eq!((&back.failures, &back.pids, &back.statuses), (&run.failures, &run.pids, &run.statuses));
    assert_eq!(back.statuses["st"], [3]);
    assert_eq!((back.left[0].pid, back.left[0].name.as_str()), (41, "stray"));
    assert_eq!(kept.gone.as_deref(), Some("the arm gave way"));

    let here_read = take_readings(cell, &back.series, &[]).expect("the readings where it lies");
    assert_eq!(number(&here_read.readings, "a_mean"), 6.0);
    assert_eq!(number(&here_read.readings, "a_mean"), number(&there.readings, "a_mean"));
    assert_eq!(number(&here_read.readings, "ended"), 3.0);
    let draw_back = read.cells[0].draws[0].ran.run(&here).unwrap();
    assert_eq!(values(&draw_back.series["a"][0]), [4.0, 5.0, 9.0]);
    assert!(draw_back.series["a"][0].starts_with(here.join("c").join("draw")));
}

#[test]
fn no_path_of_a_pass_steps_outside_its_folder() {
    let root = fixture("unread-outside");
    let (inside, outside) = (root.join("pass"), root.join("elsewhere"));
    fs::create_dir_all(inside.join("c")).unwrap();
    let mut run = prism_bench::Run::default();
    run.series.insert("a".into(), vec![outside.join("a.txt")]);
    let refused = Kept::of(&run, &inside.join("c"), &inside, None).unwrap_err();
    assert!(refused.contains("lies outside the pass's folder"), "{refused}");
    assert!(Kept::of(&prism_bench::Run::default(), &outside, &inside, None).unwrap_err().contains("lies outside"));

    // A pass that came from another machine is that machine's word.
    for stray in ["../elsewhere/a.txt", "/etc/hostname", "c/../../elsewhere/a.txt", "./c/a.txt"] {
        let kept = Kept { dir: "c".into(), series: [("a".to_string(), vec![stray.to_string()])].into(), ..Kept::default() };
        let refused = kept.run(&inside).unwrap_err();
        assert!(refused.contains("steps outside the pass's folder"), "{stray}: {refused}");
        let kept = Kept { dir: "c".into(), outputs: vec![stray.to_string()], ..Kept::default() };
        assert!(kept.run(&inside).is_err(), "{stray} as an output");
        assert!(Kept { dir: stray.into(), ..Kept::default() }.dir(&inside).is_err(), "{stray} as a folder");
    }
    let kept = Kept { dir: "c".into(), series: [("a".to_string(), vec!["c/p-a-0.txt".to_string()])].into(), ..Kept::default() };
    assert_eq!(kept.run(&inside).unwrap().series["a"], [inside.join("c").join("p-a-0.txt")]);
}

#[test]
fn a_run_keeps_what_it_read_of_its_scheduler_s_maps_as_the_files_of_its_samples() {
    let root = fixture("unread-maps");
    let (inside, outside) = (root.join("pass"), root.join("elsewhere"));
    let dir = inside.join("c").join("1");
    fs::create_dir_all(dir.join("maps")).unwrap();
    let samples = dir.join("maps").join("knobs.slice_ns.txt");
    fs::write(&samples, "0.000 0 0 5\n").unwrap();
    let read = [
        Mapped { of: "knobs.slice_ns".into(), file: Some(samples.clone()), said: None, unread: None },
        Mapped { of: "knobs.nope".into(), file: None, said: None, unread: Some("knobs has no field 'nope'".into()) },
    ];
    let kept = Kept::of(&prism_bench::Run::default(), &dir, &inside, None).unwrap().with_maps(&read, &inside).unwrap();
    assert_eq!(
        kept.mapped,
        [
            KeptMap { of: "knobs.slice_ns".into(), file: Some("c/1/maps/knobs.slice_ns.txt".into()), unread: None },
            KeptMap { of: "knobs.nope".into(), file: None, unread: Some("knobs has no field 'nope'".into()) },
        ]
    );
    // The pass reads back wherever its folder lies, as its series do.
    let pass = Unread { cells: vec![UnreadCell { cell: "c".into(), iterations: vec![kept], ..UnreadCell::default() }], ..Unread::default() };
    let here = root.join("moved");
    fs::rename(&inside, &here).unwrap();
    fs::write(here.join(PASS), pass.text()).unwrap();
    let back = Unread::read(&here).unwrap();
    assert_eq!(back, pass);
    let maps = back.cells[0].iterations[0].maps(&here);
    assert_eq!(maps[0], Mapped { of: "knobs.slice_ns".into(), file: Some(here.join("c/1/maps/knobs.slice_ns.txt")), said: None, unread: None });
    assert_eq!(fs::read_to_string(maps[0].file.as_ref().unwrap()).unwrap(), "0.000 0 0 5\n");
    assert_eq!((maps[1].file.clone(), maps[1].unread.as_deref()), (None, Some("knobs has no field 'nope'")));

    // A file outside the pass is refused as it is kept, and one a pass from
    // another machine names is unread, never opened.
    let stray = [Mapped { of: "m".into(), file: Some(outside.join("m.txt")), ..Mapped::default() }];
    assert!(Kept::default().with_maps(&stray, &here).unwrap_err().contains("lies outside the pass's folder"));
    let kept = Kept { mapped: vec![KeptMap { of: "m".into(), file: Some("../elsewhere/m.txt".into()), unread: None }], ..Kept::default() };
    let maps = kept.maps(&here);
    assert_eq!(maps[0].file, None);
    assert!(maps[0].unread.as_deref().is_some_and(|why| why.contains("steps outside the pass's folder")), "{maps:?}");
    // A pass kept before a run read any map names none.
    let old: Kept = serde_json::from_str(r#"{"dir":"c","series":{},"failures":[],"pids":{},"outputs":[],"statuses":{},"left":[],"gone":null}"#).unwrap();
    assert!(old.maps(&here).is_empty());
}

#[test]
fn a_folder_that_holds_no_pass_says_which_file_it_lacks_or_cannot_read() {
    let root = fixture("unread-none");
    let none = Unread::read(&root).unwrap_err();
    assert!(none.starts_with(&root.join(PASS).display().to_string()), "{none}");
    fs::write(root.join(PASS), "{\"cells\": 3}").unwrap();
    let not_one = Unread::read(&root).unwrap_err();
    assert!(not_one.contains("is no pass PRISM kept"), "{not_one}");
    assert!(Path::new(&root).join(PASS).is_file());
}
