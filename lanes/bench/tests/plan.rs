mod common;

use std::collections::BTreeMap;

use prism_bench::plan::{Ask, Span, Took, plan};
use prism_bench::{Bench, Order, parse};

use common::{bench, one_cell};

/// What a command line gives a bench's words.
type Vars = [(String, String)];

/// A bench no run of which is on disk.
static NO_RUN: BTreeMap<(String, usize), Took> = BTreeMap::new();

fn vars(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn span(least: f64, most: Option<f64>) -> Span {
    Span { least, most }
}

#[test]
fn a_phase_lasts_its_seconds_and_as_long_as_what_it_waits_for() {
    let duration = vars(&[("duration", "60")]);
    let cases: [(&str, &str, usize, &Vars, Span); 10] = [
        ("a pause", "seconds = 2", 4, &[], span(2.0, Some(2.0))),
        ("one it waits for, bounded", "proc = [{ run = [\"x\"], timeout = 180 }]", 4, &[], span(0.0, Some(180.0))),
        ("one it waits for, unbounded", "proc = [{ run = [\"x\"] }]", 4, &[], span(0.0, None)),
        ("its seconds under one it waits for", "seconds = 5\nproc = [{ run = [\"x\"], timeout = 3 }]", 4, &[], span(5.0, Some(5.0))),
        ("one it stops", "seconds = 5\nproc = [{ run = [\"x\"], stop = true }]", 4, &[], span(5.0, Some(5.0))),
        ("a start past its seconds", "seconds = 2\nproc = [{ run = [\"x\"], stop = true, at = 3 }]", 4, &[], span(3.0, Some(3.0))),
        ("a timeout counted from its start", "seconds = 1\nproc = [{ run = [\"x\"], at = 2, timeout = 10 }]", 4, &[], span(2.0, Some(12.0))),
        ("the seconds the run gives", "needs = \"duration\"\nseconds = \"{duration}\"", 4, &duration, span(60.0, Some(60.0))),
        ("no copy of the one it waits for", "seconds = 4\nproc = [{ run = [\"x\"], copies = { per_cpu = 0.25 } }]", 2, &[], span(4.0, Some(4.0))),
        ("a copy of it at a wider width", "seconds = 4\nproc = [{ run = [\"x\"], copies = { per_cpu = 0.25 } }]", 4, &[], span(4.0, None)),
    ];
    for (what, phase, cpus, given, want) in cases {
        let b = bench(&one_cell("", &format!("[[cell.phase]]\nname = \"p\"\n{phase}\n")));
        assert_eq!(b.cells[0].phases[0].span(cpus, given), want, "{what}");
    }
}

#[test]
fn a_run_of_a_cell_is_each_phase_the_run_gives_what_it_needs() {
    let body = "[[cell.phase]]\nname = \"warm\"\nseconds = 2\n\
                [[cell.phase]]\nname = \"clean\"\nneeds = \"clean_cmd\"\nseconds = 7\n\
                [[cell.phase]]\nname = \"work\"\nproc = [{ run = [\"x\"], timeout = 30 }]\n";
    let b = bench(&one_cell("", body));
    assert_eq!(b.cells[0].span(4, &[]), span(2.0, Some(32.0)));
    assert_eq!(b.cells[0].span(4, &vars(&[("clean_cmd", "true")])), span(9.0, Some(39.0)));
    let unbounded = bench(&one_cell("", &format!("{body}[[cell.phase]]\nname = \"more\"\nproc = [{{ run = [\"x\"] }}]\n")));
    assert_eq!(unbounded.cells[0].span(4, &[]), span(2.0, None), "one phase with no bound leaves the run none");
}

#[test]
fn a_cell_sits_out_the_width_a_run_would_skip_it_at() {
    let phase = "[[cell.phase]]\nname = \"p\"\nseconds = 1\n";
    let drained = format!("draw_only = true\n[cell.trace]\npattern = \"x\"\ndrain = true\n{phase}");
    let cases: [(&str, String, usize, bool, Option<&str>); 7] = [
        ("a variable it runs only with", format!("needs = \"cmd\"\n{phase}"), 4, true, Some("no --cmd given")),
        ("a width below its least", format!("least_width = 4\n{phase}"), 2, true, Some("it runs at 4 cores or more")),
        ("its least width", format!("least_width = 4\n{phase}"), 4, true, None),
        ("its draw alone, and no draws", drained.clone(), 4, false, Some("it runs as its recorded draw alone, which --no-trace takes away")),
        ("its draw alone, at a width too narrow", drained.clone(), 2, true, Some("a draw takes two CPUs for its load and one for montauk")),
        ("its draw alone, at a width that fits", drained, 3, true, None),
        ("a cell with nothing against it", phase.to_string(), 2, false, None),
    ];
    for (what, body, cores, draws, want) in cases {
        let b = bench(&one_cell("", &body));
        let cells: Vec<_> = b.cells.iter().collect();
        let arms = [("a".to_string(), true)];
        let p = plan(&Ask { bench: &b, cells: &cells, vars: &[], arms: &arms, widths: &[cores], iterations: 1, order: Order::Arm, settle: 0.0, draws, quiet: 3.0, took: &NO_RUN });
        assert_eq!(p.widths[0].1[0].sits_out.as_deref(), want, "{what}");
        let ran = p.rows[0].draws + p.rows[0].timed;
        assert_eq!(ran == 0, want.is_some(), "{what}: a cell that sits out runs nothing, and one that does not runs");
    }
}

/// A bench of two cells: `timed` rests 1s and runs 10s, drawn with montauk
/// alone on a CPU, and `first` runs 4s once ahead of the run's first.
fn two_cells(top: &str) -> Bench {
    let text = format!(
        "name = \"t\"\ntitle = \"T\"\nsettle = 5\n{top}\n\
         [[cell]]\nname = \"timed\"\ntitle = \"TIMED\"\nrest = 1\n[cell.trace]\npattern = \"x\"\ndrain = true\n\
         [[cell.phase]]\nname = \"p\"\nseconds = 10\nproc = [{{ run = [\"x\"], stop = true }}]\n\
         [[cell]]\nname = \"first\"\ntitle = \"FIRST\"\nprimed = true\n\
         [[cell.phase]]\nname = \"p\"\nseconds = 4\n"
    );
    parse(&text).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

#[test]
fn a_plan_counts_each_load_draw_and_run_as_the_run_makes_them() {
    let b = two_cells("");
    let cells: Vec<_> = b.cells.iter().collect();
    let arms = [("eevdf".to_string(), false), ("s/new".to_string(), true)];
    let ask = |order, draws| Ask { bench: &b, cells: &cells, vars: &[], arms: &arms, widths: &[2, 4], iterations: 3, order, settle: 5.0, draws, quiet: 3.0, took: &NO_RUN };
    // In the arms' order a scheduler is loaded once a width. At 2 CPUs the
    // draw is too narrow and the timed runs go on; at 4 each arm draws once,
    // its rest, its 10s and the recording's 3s more.
    let p = plan(&ask(Order::Arm, true));
    let rows: Vec<(usize, &str, usize, usize, usize, usize, f64)> =
        p.rows.iter().map(|r| (r.cores, r.arm.as_str(), r.loads, r.primed, r.draws, r.timed, r.span.least)).collect();
    assert_eq!(
        rows,
        [
            (2, "eevdf", 0, 1, 0, 6, 3.0 * 11.0 + 4.0 + 3.0 * 4.0),
            (2, "s/new", 1, 0, 0, 6, 5.0 + 3.0 * 11.0 + 3.0 * 4.0),
            (4, "eevdf", 0, 0, 1, 6, 14.0 + 3.0 * 11.0 + 3.0 * 4.0),
            (4, "s/new", 1, 0, 1, 6, 5.0 + 14.0 + 3.0 * 11.0 + 3.0 * 4.0),
        ]
    );
    assert!(p.widths[0].1[0].narrow && p.widths[0].1[0].sits_out.is_none(), "a timed cell too narrow to draw still runs");
    assert!(p.rows.iter().all(|r| r.span.fixed()), "every phase here has one length");
    assert_eq!(p.span().least, rows.iter().map(|r| r.6).sum::<f64>());
    // A bench that rotates loads a scheduler once an iteration, and draws
    // in the first alone.
    let turned = plan(&ask(Order::Rotate, true));
    assert_eq!(turned.rows.iter().map(|r| r.loads).collect::<Vec<_>>(), [0, 3, 0, 3]);
    assert_eq!(turned.rows.iter().map(|r| r.draws).collect::<Vec<_>>(), [0, 0, 1, 1]);
    assert_eq!(turned.rows.iter().map(|r| r.primed).collect::<Vec<_>>(), [1, 0, 0, 0]);
    assert_eq!(turned.rows[3].span.least, 3.0 * 5.0 + 14.0 + 3.0 * 11.0 + 3.0 * 4.0);
    // With no draws taken the timed runs are all there is.
    let bare = plan(&ask(Order::Arm, false));
    assert!(bare.rows.iter().all(|r| r.draws == 0));
    assert_eq!(bare.rows[3].span.least, 5.0 + 3.0 * 11.0 + 3.0 * 4.0);
}

/// ABOUT is what each run took as its cell last ran at the width, or the
/// length its file fixes, and is not known while either is of no run.
#[test]
fn a_plan_says_about_how_long_a_run_lasts_by_what_each_cell_last_took() {
    let b = two_cells("");
    let cells: Vec<_> = b.cells.iter().collect();
    let arms = [("eevdf".to_string(), false), ("s/new".to_string(), true)];
    let took = BTreeMap::from([(("timed".to_string(), 4), Took { timed: Some(12.5), draw: Some(20.0) })]);
    let ask = |took, arms| plan(&Ask { bench: &b, cells: &cells, vars: &[], arms, widths: &[2, 4], iterations: 3, order: Order::Arm, settle: 5.0, draws: true, quiet: 3.0, took });
    let p = ask(&took, &arms);
    let fixed = 3.0 * 11.0 + 3.0 * 4.0;
    let last = 20.0 + 3.0 * 12.5 + 3.0 * 4.0;
    assert_eq!(p.rows.iter().map(|r| r.about).collect::<Vec<_>>(), [Some(4.0 + fixed), Some(5.0 + fixed), Some(last), Some(5.0 + last)]);
    assert_eq!(p.about(), Some(4.0 + 5.0 + 5.0 + 2.0 * fixed + 2.0 * last));
    // One that ended sooner than the file now allows was of another length.
    let took = BTreeMap::from([(("timed".to_string(), 4), Took { timed: Some(10.5), draw: Some(6.0) })]);
    assert_eq!(ask(&took, &arms).rows.iter().map(|r| r.about).collect::<Vec<_>>()[2..], [Some(14.0 + fixed), Some(5.0 + 14.0 + fixed)]);
    let none = ask(&NO_RUN, &arms);
    assert!(none.rows.iter().all(|r| r.about.is_none()) && none.about().is_none(), "no run on disk says how long any takes");

    // Work that runs to its end has no length until it has run at the width,
    // and the command line's own work none from another line's.
    let work = "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"x\"], timeout = 30 }]\n";
    let took = BTreeMap::from([(("c".to_string(), 4), Took { timed: Some(7.0), draw: None })]);
    for (body, want) in [(work.to_string(), [None, Some(2.0 * 7.0)]), (format!("needs = \"cmd\"\n{work}"), [None, None])] {
        let b = bench(&one_cell("", &body));
        let cells: Vec<_> = b.cells.iter().collect();
        let p = plan(&Ask { bench: &b, cells: &cells, vars: &vars(&[("cmd", "make")]), arms: &arms[..1], widths: &[2, 4], iterations: 2, order: Order::Rotate, settle: 5.0, draws: false, quiet: 3.0, took: &took });
        assert_eq!(p.rows.iter().map(|r| r.about).collect::<Vec<_>>(), want, "{body}");
        assert_eq!(p.about(), None, "{body}");
    }
}

#[test]
fn a_load_lasts_as_long_as_its_bench_holds_one() {
    let held = parse("name = \"t\"\ntitle = \"T\"\nsettle = 2\n[arm]\nhold = 30\n").expect("a bench of loads alone");
    let arms = [("s".to_string(), true)];
    let p = plan(&Ask { bench: &held, cells: &[], vars: &[], arms: &arms, widths: &[4, 12], iterations: 1, order: Order::Arm, settle: 2.0, draws: false, quiet: 3.0, took: &NO_RUN });
    assert_eq!(p.rows.iter().map(|r| (r.loads, r.span)).collect::<Vec<_>>(), [(1, span(30.0, Some(30.0))), (1, span(30.0, Some(30.0)))]);
    assert_eq!(p.span(), span(60.0, Some(60.0)));
    // Cells that outlast the hold are the load's length.
    let long = two_cells("[arm]\nhold = 30");
    let cells: Vec<_> = long.cells.iter().collect();
    let p = plan(&Ask { bench: &long, cells: &cells, vars: &[], arms: &arms, widths: &[4], iterations: 3, order: Order::Arm, settle: 5.0, draws: false, quiet: 3.0, took: &NO_RUN });
    assert_eq!(p.rows[0].span.least, 5.0 + 4.0 + 3.0 * 11.0 + 3.0 * 4.0);
    // A run shorter than the hold lasts as long as it, by ABOUT too.
    let took = BTreeMap::from([(("timed".to_string(), 4), Took { timed: Some(11.5), draw: None })]);
    let p = plan(&Ask { bench: &long, cells: &cells[..1], vars: &[], arms: &arms, widths: &[4], iterations: 1, order: Order::Arm, settle: 5.0, draws: false, quiet: 3.0, took: &took });
    assert_eq!((p.rows[0].span, p.rows[0].about), (span(30.0, Some(30.0)), Some(30.0)));
}

#[test]
fn every_bench_prism_carries_plans_to_a_length() {
    let carried = [
        include_str!("../../../benches/scale.toml"),
        include_str!("../../../benches/media.toml"),
        include_str!("../../../benches/fork_thread.toml"),
        include_str!("../../../benches/pcpu.toml"),
        include_str!("../../../benches/coldwake.toml"),
        include_str!("../../../benches/contention.toml"),
        include_str!("../../../benches/scx.toml"),
        include_str!("../../../benches/sys.toml"),
        include_str!("../../../benches/workload.toml"),
        include_str!("../../../benches/power.toml"),
        include_str!("../../../benches/profile.toml"),
        include_str!("../../../benches/migration.toml"),
    ];
    let given = vars(&[("cmd", "true"), ("clean_cmd", "true"), ("duration", "60")]);
    let arms = [("eevdf".to_string(), false), ("s".to_string(), true)];
    for text in carried {
        let b = bench(text);
        let cells: Vec<_> = b.cells.iter().collect();
        let p = plan(&Ask { bench: &b, cells: &cells, vars: &given, arms: &arms, widths: &[2, 12], iterations: b.iterations, order: b.order, settle: b.settle, draws: true, quiet: 3.0, took: &NO_RUN });
        assert_eq!(p.rows.len(), 4, "{}", b.name);
        let whole = p.span();
        assert!(whole.least > 0.0, "{}: a run takes time", b.name);
        assert!(whole.most.is_none_or(|most| most >= whole.least), "{}: its most is no less than its least", b.name);
        for (cores, here) in &p.widths {
            for at in here.iter().filter(|at| at.sits_out.is_none()) {
                assert!(at.timed.is_some() || at.draw.is_some(), "{} {} at {cores}: a cell that runs is timed or drawn", b.name, at.cell);
            }
        }
    }
}
