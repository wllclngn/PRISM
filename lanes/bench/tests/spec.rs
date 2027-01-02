mod common;

use prism_bench::spec::Scaled;
use prism_bench::{Bench, Cell, Columns, Copies, Order, Proc, Stat, StopSignal, Widths, map_words, parse};

use common::one_cell;

const SCALE: &str = include_str!("../../../benches/scale.toml");
const MEDIA: &str = include_str!("../../../benches/media.toml");
const FORK_THREAD: &str = include_str!("../../../benches/fork_thread.toml");
const PCPU: &str = include_str!("../../../benches/pcpu.toml");
const COLDWAKE: &str = include_str!("../../../benches/coldwake.toml");
const CONTENTION: &str = include_str!("../../../benches/contention.toml");
const SCX: &str = include_str!("../../../benches/scx.toml");
const SYS: &str = include_str!("../../../benches/sys.toml");
const WORKLOAD: &str = include_str!("../../../benches/workload.toml");
const POWER: &str = include_str!("../../../benches/power.toml");
const PROFILE: &str = include_str!("../../../benches/profile.toml");
const MIGRATION: &str = include_str!("../../../benches/migration.toml");
const ARM: &str = include_str!("../../../benches/arm.toml");

/// Every bench file PRISM carries.
fn carried() -> Vec<Bench> {
    [SCALE, MEDIA, FORK_THREAD, PCPU, COLDWAKE, CONTENTION, SCX, SYS, WORKLOAD, POWER, PROFILE, MIGRATION, ARM].map(|text| parse(text).expect("a bench PRISM carries parses")).into()
}

/// Each text is refused, and says why.
fn refused(cases: &[(String, &str)]) {
    for (text, want) in cases {
        match parse(text) {
            Ok(_) => panic!("parsed, but should fail with {want:?}:\n{text}"),
            Err(e) => assert!(e.contains(want), "wanted {want:?}, got {e:?} from:\n{text}"),
        }
    }
}

/// The word after `flag` in a process's command.
fn after<'a>(run: &'a [String], flag: &str) -> Option<&'a str> {
    run.iter().position(|w| w == flag).and_then(|i| run.get(i + 1)).map(String::as_str)
}

/// What a cell's recorded draw runs, its workers and then each phase's
/// processes by the words a draw runs: The whole of its load, the series it
/// reads left out.
fn drawn_load(c: &Cell) -> Vec<String> {
    let proc = |p: &Proc| {
        format!(
            "{:?} copies={:?} each_cpu={} first={:?} at={} stop={} {:?} until={:?} timeout={:?} user={}",
            p.draw.as_ref().unwrap_or(&p.run),
            p.copies,
            p.each_cpu,
            p.first_cpus,
            p.at,
            p.stop,
            p.signal,
            p.until,
            p.timeout,
            p.as_user
        )
    };
    let mut load: Vec<String> = c.background.iter().map(|p| format!("worker {}", proc(p))).collect();
    for ph in &c.phases {
        load.push(format!("phase {} {:?} {:?}", ph.name, ph.needs, ph.seconds));
        load.extend(ph.procs.iter().map(proc));
    }
    load
}

/// The profile records each bench's own draw: A bench whose draw changes and
/// leaves the profile's behind would have the two read alike and measure
/// apart. It alone installs montauk and leads with a comparison.
#[test]
fn the_profile_s_draws_are_their_benches_own() {
    let b = parse(PROFILE).expect("profile parses");
    assert!(b.redact, "a report its user may send on");
    for other in carried() {
        assert_eq!((other.install_montauk, other.comparison.is_some()), (other.name == "profile", other.name == "profile"), "{}", other.name);
    }
    let sources = [
        ("thread_g24", FORK_THREAD, "thread_g24"),
        ("proc_g24", FORK_THREAD, "proc_g24"),
        ("ipc", SCALE, "ipc"),
        ("burst", PCPU, "burst"),
        ("sojourn_pressure", CONTENTION, "sojourn_pressure"),
        ("cold_wake", COLDWAKE, "cold"),
    ];
    let named: Vec<&str> = sources.iter().map(|(name, _, _)| *name).chain(["storm"]).collect();
    assert_eq!(b.cells.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), named, "each cell a bench's, but for the storm, which is the profile's own");
    for (name, bench, source) in sources {
        let from = parse(bench).expect("its bench parses");
        let s = from.cells.iter().find(|c| c.name == source).expect("its bench's cell");
        let c = b.cells.iter().find(|c| c.name == name).expect("the profile's cell");
        assert_eq!(drawn_load(c), drawn_load(s), "{name}: the draw {} records", from.name);
        assert_eq!(c.governor, s.governor, "{name}");
        let (t, st) = (c.trace.as_ref().unwrap(), s.trace.as_ref().unwrap());
        assert_eq!((&t.classes, t.sched_detail, &t.probes, &t.comm), (&st.classes, st.sched_detail, &st.probes, &st.comm), "{name}: traced as {} traces it", from.name);
        let pattern = if name == "burst" { "prism-,{scheduler}" } else { st.pattern.as_str() };
        assert_eq!(t.pattern, pattern, "{name}: pcpu's burst traces the stream it plays, and the profile plays none");
    }
}

/// What a bench file works out from its own words, held to those words: A
/// cap changed without the bound it sets, or a load without the count it
/// divides by, reads wrong and fails nothing.
#[test]
fn a_number_a_bench_file_works_out_follows_the_words_it_came_from() {
    let (mut capped, mut messages) = (0, 0);
    for bench in carried() {
        for cell in &bench.cells {
            let run = &cell.phases.iter().flat_map(|p| &p.procs).next().map(|p| p.run.clone()).unwrap_or_default();
            let reading = |name: &str| cell.readings.iter().find(|r| r.name == name);
            let at = format!("{} {}", bench.name, cell.name);
            if let Some(hz) = after(run, "--cap-hz") {
                let late = reading("late_pct").unwrap_or_else(|| panic!("{at}: a capped game says how many frames came late"));
                let bound = 1.1e9 / hz.parse::<f64>().expect("the cap");
                assert!((late.over.expect("its bound") - bound).abs() < 1e-3, "{at}: late past 110% of the period of {hz} Hz, {bound}: {:?}", late.over);
                capped += 1;
            }
            if let Some(each) = reading("j_per_message") {
                let count = |flag: &str| after(run, flag).expect(flag).parse::<f64>().expect(flag);
                // Twenty senders and twenty receivers a group, each pair a message a loop.
                let sent = count("--groups") * 20.0 * 20.0 * count("--loops");
                assert!((each.scale.expect("the messages as a scale") * sent - 1e6).abs() < 1e-3, "{at}: joules over {sent} messages, in uJ");
                messages += 1;
            }
        }
    }
    assert_eq!((capped, messages), (3, 1), "the capped cells and the message storm that were checked");
}

/// montauk gives a histogram's buckets to each gauge whose name goes on from
/// its own at a '_', and it narrows some reports to a process and no other.
#[test]
fn a_histogram_has_its_p99_beside_it_and_only_what_montauk_narrows_is_read_per_process() {
    let mut hists = 0;
    for bench in carried() {
        for cell in &bench.cells {
            for h in cell.readings.iter().filter(|r| r.stat == Stat::Hist) {
                let beside = |r: &&prism_bench::Reading| r.stat != Stat::Hist && r.name.starts_with(&format!("{}_", h.name)) && r.name.contains("p99");
                assert!(cell.readings.iter().any(|r| beside(&r)), "{} {}: histogram {} has no p99 beside it", bench.name, cell.name, h.name);
                hists += 1;
            }
        }
        for r in bench.draw_readings.iter().filter(|r| r.per_pid) {
            let narrows = ["sched", "dispatch-stall"].contains(&r.report.as_deref().unwrap_or("")) || !r.query.is_empty();
            assert!(narrows, "{}: {} is read per process from a report montauk does not narrow", bench.name, r.name);
        }
    }
    assert!(hists >= 7, "{hists} histograms were checked");
}

#[test]
fn a_phase_holds_for_duration_only_where_its_cell_or_it_needs_it() {
    let session = |needs: &str, seconds: &str| one_cell("", &format!("{needs}[[cell.phase]]\nname = \"p\"\nseconds = {seconds}\n"));
    parse(&session("needs = \"duration\"\n", "\"{duration}\"")).expect("a cell that needs it");
    parse(&one_cell("", "[[cell.phase]]\nname = \"p\"\nneeds = \"duration\"\nseconds = \"{duration}\"\n")).expect("a phase that needs it");
    refused(&[
        (session("", "\"{duration}\""), "seconds '{duration}': its cell or phase needs = \"duration\""),
        (session("needs = \"cmd\"\n", "\"{cmd}\""), "seconds '{cmd}': a number, or {duration}, the seconds --duration gives"),
        (session("needs = \"duration\"\n", "\"ten\""), "seconds 'ten': a number, or {duration}"),
        (session("needs = \"duration\"\n", "-1"), "seconds: above 0"),
    ]);
}

#[test]
fn an_arm_table_is_refused_with_what_is_wrong() {
    let arm = |body: &str| format!("name = \"t\"\ntitle = \"T\"\n[arm]\nhold = 1\n{body}\n");
    let cases: Vec<(String, &str)> = vec![
        ("name = \"t\"\ntitle = \"T\"\n[arm]\nexit = [0]\n".into(), "no [[cell]], and no [arm] hold"),
        (arm("under = []"), "arm: under names no command"),
        (arm("under = [\"\"]"), "arm: under names no command"),
        (arm("under = [\"x\", \"{cmd}\"]"), "arm: under: '{cmd}' names {cmd}, and its words take {cpus} alone"),
        (arm("under = [\"x\", \"{cpus\"]"), "arm: under: '{cpus' opens a { it does not close"),
        (arm("stop = \"SIGHUP\""), "unknown variant `SIGHUP`"),
        (arm("bound = 0"), "arm: bound: above 0"),
        (arm("exit = []"), "arm: exit: one or more exit statuses"),
        (arm("exit = [256]"), "arm: exit: one or more exit statuses"),
        (arm("exit = [0, 256]"), "arm: exit: one or more exit statuses"),
        (arm("[arm.scan]\nexcept = [\"x\"]"), "arm: scan: fail or any_case names a pattern"),
        (arm("[arm.scan]\nfail = [\"\"]"), "arm: scan: each pattern one line"),
        (arm("head = 1001"), "arm: head and tail: at most 1000 lines each"),
        (arm("colour = 1"), "unknown field `colour`"),
        ("name = \"t\"\ntitle = \"T\"\n[arm]\nhold = 0\n".into(), "arm: hold: above 0"),
        ("name = \"t\"\ntitle = \"T\"\n[arm]\nhold = 86401\n".into(), "arm: hold: above 0 and at most 86400 seconds"),
    ];
    refused(&cases);
    parse("name = \"t\"\ntitle = \"T\"\n[arm]\nhold = 86400\n").expect("a day is the longest hold");
    let bare = parse("name = \"t\"\ntitle = \"T\"\n[arm]\nhold = 2\n").expect("a hold alone");
    let a = bare.arm.expect("[arm]");
    assert_eq!((a.stop, a.bound_s(), a.exit.is_none(), a.reads_output()), (StopSignal::Int, 3.0, true, false), "a load's own stop unless the table says");
    for own in ["head = 1", "tail = 1", "[arm.scan]\nfail = [\"BUG\"]"] {
        assert!(parse(&arm(own)).expect(own).arm.is_some_and(|a| a.reads_output()), "{own} alone reads what it prints");
    }
    let named = parse(&format!("{}[[cell.reading]]\nname = \"stop_held\"\nof = \"s\"\nstat = \"count\"\n", one_cell("", "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"true\"], series = \"s\" }]\n")));
    assert!(named.err().is_some_and(|e| e.contains("stop_held")), "a reading may not take a name the prom writes itself");
}

#[test]
fn a_draw_runs_each_process_s_draw_words_in_place_of_its_run() {
    let traced = "[cell.trace]\npattern = \"x\"\n";
    let worker = "background = [{ run = [\"bg\", \"--n\", \"{cpus}\"], draw = [\"bg\", \"--n\", \"1\"] }]\n";
    let phase = "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"w\", \"--out\", \"{series:s}\", \"--loops\", \"6\"], draw = [\"w\", \"--out\", \"{series:s}\", \"--loops\", \"2\"] }, { run = [\"v\"], series = \"t\" }]\n";
    let b = parse(&one_cell("", &format!("{worker}{traced}{phase}"))).expect("a cell whose draw runs other words");
    let cell = b.cell("c").expect("c");
    let drawn = cell.drawn();
    assert_eq!(drawn.background[0].run, ["bg", "--n", "1"]);
    assert_eq!(drawn.phases[0].procs[0].run, ["w", "--out", "{series:s}", "--loops", "2"]);
    assert_eq!(drawn.phases[0].procs[1].run, ["v"], "a process with no draw words runs its own");
    assert!(drawn.background.iter().chain(&drawn.phases[0].procs).all(|p| p.draw.is_none()));
    assert_eq!(cell.phases[0].procs[0].run, ["w", "--out", "{series:s}", "--loops", "6"], "the cell itself is left as it was");

    let with = |draw: &str, trace: &str| one_cell("", &format!("{trace}[[cell.phase]]\nname = \"p\"\nproc = [{{ run = [\"w\", \"{{series:s}}\"], draw = {draw} }}]\n"));
    let cases = [
        (with("[\"w\", \"{series:s}\"]", ""), "a process has draw words, and the cell takes no recorded draw"),
        (with("[]", traced), "draw names no command"),
        (with("[\"\"]", traced), "draw names no command"),
        (with("[\"w\", \"{nope}\"]", traced), "draw: '{nope}' names {nope}"),
        (with("[\"w\", \"{series:s}\", \"{series:u}\"]", traced), "draw writes series 'u', which run does not"),
    ];
    refused(&cases);
    parse(&with("[\"w\"]", traced)).expect("a draw may write fewer series than its run");
}

const PHASE: &str = "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"true\"], series = \"s\" }]\n";

/// A bench says whose work it stands on in one sentence, and media says
/// whose its frame half does. One that says none has none.
#[test]
fn a_bench_says_whose_work_it_stands_on_in_one_sentence() {
    let media = parse(MEDIA).expect("media parses");
    assert_eq!(media.credit.as_deref(), Some("The frame half of PRISM's media bench is based off and adapted from work done by Devs at Igalia for scx_lavd."));
    let said = parse(&one_cell("credit = \"After the work of others.\"", PHASE)).expect("a bench with a credit parses");
    assert_eq!(said.credit.as_deref(), Some("After the work of others."));
    assert_eq!(parse(&one_cell("", PHASE)).expect("a bench parses").credit, None);
}

#[test]
fn a_run_reads_the_counters_the_stream_gates_only_while_it_plays() {
    let series = |cell: &Cell, playing: bool| -> Vec<String> { cell.counted(playing).iter().map(|c| c.series.clone()).collect() };
    let media = parse(MEDIA).expect("media parses");
    for cell in &media.cells {
        assert_eq!(series(cell, true), ["stream_missed", "driver_missed", "node_missed"], "{}: the stream's count, its driver's and every node's", cell.name);
        assert!(series(cell, false).is_empty(), "{}: no stream, no count of it", cell.name);
    }
    let fork = parse(FORK_THREAD).expect("fork_thread parses");
    assert_eq!(series(&fork.cells[0], false).len(), 5, "a counter no stream gates is read with no stream playing");
}

#[test]
fn a_run_s_widths_ascend_once_each_within_the_box_and_a_line_s_own_are_the_ones_it_names() {
    let of = |widths: &str| parse(&one_cell(widths, PHASE)).expect("the bench");
    let sweep = [2, 4, 8, 12];
    let swept = of("");
    assert_eq!(swept.widths(None, 12, &sweep), sweep, "no --cores, the bench's own: The box's sweep");
    assert_eq!(swept.widths(Some(&[8, 4, 4]), 12, &sweep), [4, 8], "--cores ascending and once, and no width beside them");
    assert_eq!(swept.widths(Some(&[12, 3]), 12, &sweep), [3, 12], "the box's own where it is named");
    assert_eq!(swept.widths(Some(&[1, 2, 64]), 12, &sweep), [2], "a width the box cannot be is left out, and so is one CPU");
    assert!(swept.widths(Some(&[64]), 12, &sweep).is_empty());
    let listed = of("widths = [16, 4, 2]");
    assert_eq!(listed.widths(None, 12, &sweep), [2, 4], "a bench's own list within the box");
    assert_eq!(listed.widths(Some(&[8]), 12, &sweep), [8], "--cores in its place");
    let boxed = of("widths = \"max\"");
    assert!(boxed.at_max() && !swept.at_max() && !listed.at_max());
    assert_eq!(boxed.widths(None, 12, &sweep), [12]);
    assert_eq!(boxed.widths(Some(&[4, 8]), 12, &sweep), [12], "a bench of the box's width takes no --cores");
}

#[test]
fn copies_scale_with_the_width_between_their_bounds() {
    let scaled = |per_cpu, at_least, at_most| Copies::Scaled(Scaled { per_cpu, plus: 0.0, at_least, at_most });
    assert_eq!(Copies::Fixed(3).count(64), 3);
    assert_eq!(Copies::default().count(64), 1);
    assert_eq!(scaled(4.0, Some(8), None).count(1), 8);
    assert_eq!(scaled(4.0, Some(8), None).count(3), 12);
    assert_eq!(scaled(0.5, Some(4), None).count(13), 6);
    assert_eq!(scaled(0.5, None, None).count(1), 0);
    assert_eq!(scaled(1.0, None, Some(4)).count(3), 3);
    assert_eq!(scaled(1.0, Some(2), Some(4)).count(1), 2);
}

#[test]
fn a_bench_s_own_placeholders_hold_in_any_word_and_its_counters_follow_one_another() {
    let text = r#"name = "t"
title = "T"
order = "rotate"
columns = "arms"
[[scaled]]
name = "workers"
per_cpu = 1
plus = -2
at_least = 2
[[scaled]]
name = "hogs"
per_cpu = 0.5
at_least = 1
[calibrate]
run = ["game", "--calibrate"]
gives = ["ipu"]
drift = 0.05
[stream]
node = "prism-stream"
[[cell]]
name = "plain"
title = "PLAIN"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell]]
name = "heavy"
title = "HEAVY"
opt_in = true
[[cell.phase]]
name = "run"
proc = [{ run = ["game", "--ipu", "{ipu}", "--workers", "{workers}", "--bg-hogs", "{hogs}", "--out", "{series:frames}"], summary = ["measured_s"] }]
[[cell.counter]]
series = "stream_missed"
family = "montauk_pipewire_node_xruns_total"
labels = { node = "prism-stream" }
stream = true
[[cell.counter]]
series = "driver_missed"
family = "montauk_pipewire_node_xruns_total"
labels = { node = "{stream_missed.driver}" }
stream = true
[[cell.reading]]
name = "missed"
of = "driver_missed"
stat = "sum"
[[cell.reading]]
name = "fps"
of = "frames"
stat = "count"
per = "missed"
"#;
    let b = parse(text).expect("the keys a frame bench takes");
    assert_eq!((b.order, b.columns), (Order::Rotate, Columns::Arms));
    assert_eq!(b.given(), ["workers", "hogs", "ipu"]);
    let (workers, hogs) = (&b.scaled[0], &b.scaled[1]);
    assert_eq!([workers.value(16), workers.value(4), workers.value(3)], [14, 2, 2], "max(2, cpus - 2)");
    assert_eq!([hogs.value(16), hogs.value(3), hogs.value(1)], [8, 1, 1], "max(1, cpus / 2)");
    let c = b.calibrate.as_ref().expect("calibrate");
    assert_eq!((c.gives.as_slice(), c.drift), (&["ipu".to_string()][..], Some(0.05)));
    assert_eq!(b.stream.as_ref().map(|s| s.node.as_str()), Some("prism-stream"));
    let heavy = b.cell("heavy").expect("heavy");
    assert!(heavy.opt_in && !b.cells[0].opt_in);
    assert_eq!(heavy.phases[0].procs[0].printed(), ["measured_s", "frames"]);
    assert_eq!(heavy.counters[1].labels["node"], "{stream_missed.driver}");
    assert!(heavy.counters.iter().all(|c| c.stream));
    let read = |series: &str, label: &str| (series, label).eq(&("stream_missed", "driver")).then(|| "alsa.x".to_string());
    let pair = |k: &str, v: &str| vec![(k.to_string(), v.to_string())];
    assert_eq!(heavy.counters[0].labels_with(read), Some(pair("node", "prism-stream")), "a label with no placeholder as given");
    assert_eq!(heavy.counters[1].labels_with(read), Some(pair("node", "alsa.x")), "the driver the stream's series named");
    assert_eq!(heavy.counters[1].labels_with(|_, _| None), None, "nothing read before it");
    let defaults = parse(&one_cell("", PHASE)).expect("defaults");
    assert_eq!((defaults.order, defaults.columns), (Order::Arm, Columns::Readings));
    assert!(defaults.given().is_empty() && defaults.calibrate.is_none() && defaults.stream.is_none());
}

#[test]
fn the_bench_s_readings_and_counters_lead_each_cell_s_own() {
    let text = r#"name = "t"
title = "T"
[stream]
node = "n"
[[reading]]
name = "frames"
of = "frames"
stat = "count"
[[counter]]
series = "missed"
family = "montauk_x_total"
stream = true
[[cell]]
name = "plain"
title = "PLAIN"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "frames" }]
[[cell]]
name = "paced"
title = "PACED"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "frames" }]
[[cell.counter]]
series = "late_n"
family = "montauk_y_total"
[[cell.reading]]
name = "late"
of = "frames"
stat = "above"
over = 7
per = "frames"
"#;
    let b = parse(text).expect("shared readings");
    assert!(b.readings.is_empty() && b.counters.is_empty(), "a parse moves them into the cells");
    let names = |c: &prism_bench::Cell| c.readings.iter().map(|r| r.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&b.cells[0]), ["frames"]);
    assert_eq!(names(&b.cells[1]), ["frames", "late"], "a cell's own after the bench's, so its per can name one");
    let series: Vec<&str> = b.cells[1].counters.iter().map(|c| c.series.as_str()).collect();
    assert_eq!(series, ["missed", "late_n"]);
    let unread = text.replace("series = \"frames\" }]\n[[cell]]", "series = \"other\" }]\n[[cell]]");
    let err = parse(&unread).expect_err("a cell that prints no frames");
    assert!(err.contains("cell 'plain': reading 'frames' reads 'frames', which no process gives"), "{err}");
}

#[test]
fn a_cell_like_another_says_only_what_differs() {
    let text = r#"name = "t"
title = "T"
[[reading]]
name = "all"
of = "s"
stat = "count"
[[cell]]
name = "a"
title = "A"
governor = "performance"
rest = 2.0
least_width = 2
primed = true
background = [{ run = ["work", "burn"] }]
[cell.trace]
pattern = "x"
[[cell.phase]]
name = "p"
proc = [{ run = ["true"], series = "s" }]
[[cell.reading]]
name = "r"
of = "s"
stat = "count"
[[cell]]
name = "b"
title = "B"
like = "a"
[[cell.phase]]
name = "q"
proc = [{ run = ["false"], series = "s" }]
[[cell]]
name = "c"
title = "C"
like = "a"
governor = "powersave"
[[cell.reading]]
name = "mine"
of = "s"
stat = "sum"
"#;
    let b = parse(text).expect("a cell like another");
    let said = |c: &Cell| {
        let phases: Vec<&str> = c.phases.iter().map(|p| p.name.as_str()).collect();
        let readings: Vec<&str> = c.readings.iter().map(|r| r.name.as_str()).collect();
        format!("{} {phases:?} {readings:?} {:?} {:?} {:?} {} {} {:?}", c.title, c.governor, c.rest, c.least_width, c.primed, c.background.len(), c.trace.as_ref().map(|t| t.pattern.as_str()))
    };
    assert_eq!(said(&b.cells[0]), r#"A ["p"] ["all", "r"] Some("performance") Some(2.0) Some(2) true 1 Some("x")"#);
    assert_eq!(said(&b.cells[1]), r#"B ["q"] ["all", "r"] Some("performance") Some(2.0) Some(2) true 1 Some("x")"#, "its own phase, and the rest the other's");
    assert_eq!(said(&b.cells[2]), r#"C ["p"] ["all", "mine"] Some("powersave") Some(2.0) Some(2) true 1 Some("x")"#, "its own readings whole and its own governor");
    refused(&[
        (text.replace("name = \"b\"\ntitle = \"B\"\nlike = \"a\"", "name = \"b\"\ntitle = \"B\"\nlike = \"zz\""), "cell 'b': like 'zz': the file holds no cell of that name"),
        (text.replace("name = \"c\"\ntitle = \"C\"\nlike = \"a\"", "name = \"c\"\ntitle = \"C\"\nlike = \"b\""), "cell 'c': like 'b', which is like another itself: A cell is like one that says itself whole"),
        (text.replace("name = \"b\"\ntitle = \"B\"\nlike = \"a\"", "name = \"b\"\ntitle = \"B\"\nlike = \"b\""), "cell 'b': like 'b', which is like another itself"),
    ]);
}

#[test]
fn a_bad_counter_is_refused_with_what_is_wrong() {
    let counter = |c: &str| one_cell("", &format!("{PHASE}[[cell.counter]]\n{c}\n"));
    let cases: Vec<(String, &str)> = vec![
        (counter("series = \"m\"\nfamily = \"9montauk_x\""), "family '9montauk_x': a montauk metric family's name"),
        (counter("series = \"m\"\nfamily = \"montauk-x\""), "family 'montauk-x': a montauk metric family's name"),
        (counter("series = \"M\"\nfamily = \"montauk_x_total\""), "counter 'M': its series"),
        (counter("series = \"s\"\nfamily = \"montauk_x_total\""), "another counter or a process gives that series"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { \"1n\" = \"x\" }"), "label '1n'"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { \"n-1\" = \"x\" }"), "label 'n-1'"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { node = \"{d.driver}\" }"), "SERIES an earlier counter's"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { node = \"{m.driver}\" }"), "SERIES an earlier counter's"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nstream = true"), "the bench has no [stream]"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\ncolour = 1"), "unknown field `colour`"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\neach = \"node\""), "each: its line under the cell's table takes a label"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabel = \"L\""), "label: a counter has a line of its own only with each"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\neach = \"1n\"\nlabel = \"L\""), "each '1n': a label's name"),
        (counter("series = \"m\"\nfamily = \"montauk_x_total\"\neach = \"node\"\nlabel = \" \""), "label: what its line is headed, and it is empty"),
        (
            counter("series = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { node = \"a\" }\neach = \"node\"\nlabel = \"L\""),
            "each 'node': labels holds it to one value, and nothing is told apart by it",
        ),
        (
            counter("series = \"m\"\nfamily = \"montauk_x\"\neach = \"node\"\nlabel = \"L\""),
            "each: a _total counter's rise is summed under a label's value, and montauk_x is a gauge, read by its mean",
        ),
    ];
    refused(&cases);
}

#[test]
fn a_counter_read_by_each_value_of_a_label_gives_a_line_and_no_series() {
    let by_node = "[[cell.counter]]\nseries = \"m\"\nfamily = \"montauk_x_total\"\nlabels = { driver = \"alsa\" }\neach = \"node\"\nlabel = \"MISSED BY NODE\"\n";
    let b = parse(&one_cell("", &format!("{PHASE}{by_node}"))).expect("a counter read by a label");
    let c = &b.cells[0].counters[0];
    assert_eq!((c.each.as_deref(), c.label.as_deref()), (Some("node"), Some("MISSED BY NODE")));
    assert_eq!(c.labels_with(|_, _| None), Some(vec![("driver".to_string(), "alsa".to_string())]), "the labels it holds its series to are a counter's");
    assert_eq!(b.cells[0].counted(true).len(), 1, "it is read as any counter is, under the run's recording");
    let plain = parse(&one_cell("", &format!("{PHASE}[[cell.counter]]\nseries = \"m\"\nfamily = \"montauk_x_total\"\n"))).expect("a counter");
    assert_eq!((plain.cells[0].counters[0].each.as_deref(), plain.cells[0].counters[0].label.as_deref()), (None, None));

    // It joins no series: No reading is of it, no later counter's label
    // follows it, and its name is still its own.
    let refused = |more: &str| parse(&one_cell("", &format!("{PHASE}{by_node}{more}"))).expect_err("refused");
    let read = refused("[[cell.reading]]\nname = \"r\"\nof = \"m\"\nstat = \"sum\"\n");
    assert!(read.contains("reading 'r' reads 'm', which no process gives"), "{read}");
    let followed = refused("[[cell.counter]]\nseries = \"d\"\nfamily = \"montauk_x_total\"\nlabels = { node = \"{m.driver}\" }\n");
    assert!(followed.contains("counter 'd': label 'node' names {m.driver}: {SERIES.LABEL}, SERIES an earlier counter's"), "{followed}");
    for again in ["[[cell.counter]]\nseries = \"m\"\nfamily = \"montauk_y_total\"\n", "[[cell.counter]]\nseries = \"m\"\nfamily = \"montauk_y_total\"\neach = \"cpu\"\nlabel = \"L\"\n"] {
        let twice = refused(again);
        assert!(twice.contains("counter 'm': another counter or a process gives that series"), "{twice}");
    }
    let taken = parse(&one_cell("", &format!("{PHASE}[[cell.counter]]\nseries = \"s\"\nfamily = \"montauk_x_total\"\neach = \"node\"\nlabel = \"L\"\n"))).expect_err("a process's series");
    assert!(taken.contains("counter 's': another counter or a process gives that series"), "{taken}");
}

#[test]
fn a_cell_names_the_fields_of_its_scheduler_s_maps_it_reads() {
    let with = |maps: &str| one_cell("", &format!("maps = [{maps}]\n{PHASE}"));
    let b = parse(&with("\"knobs.slice_ns\", \"domain_of\", \"ring.head.at\"")).expect("a cell with maps");
    assert_eq!(b.cells[0].maps, ["knobs.slice_ns", "domain_of", "ring.head.at"]);
    // The command line's stand after the cell's own, one the cell names
    // already read once.
    let given = ["domain_of".to_string(), "knobs.batch_ns".to_string()];
    assert_eq!(b.cells[0].mapped(&given), ["knobs.slice_ns", "domain_of", "ring.head.at", "knobs.batch_ns"]);
    let plain = parse(&one_cell("", PHASE)).expect("a cell with none");
    assert!(plain.cells[0].maps.is_empty());
    assert_eq!(plain.cells[0].mapped(&given), given);
    let no_word = "a map's field is MAP or MAP.FIELD, as the scheduler's source names them";
    refused(&[
        (with("\"knobs.\""), "cell 'c': maps: 'knobs.': a map's field is MAP or MAP.FIELD"),
        (with("\"\""), "cell 'c': maps: '': a map's field"),
        (with("\"two words\""), no_word),
        (with("\"9lives.x\""), no_word),
        (with("\"a.b\", \"c\", \"a.b\""), "cell 'c': maps: 'a.b' is named twice"),
    ]);

    assert_eq!(map_words("knobs.slice_ns, domain_of,,_x9"), Ok(vec!["knobs.slice_ns".to_string(), "domain_of".to_string(), "_x9".to_string()]));
    assert_eq!(map_words(" , "), Err("it names no field of a map, as in MAP.FIELD".to_string()));
    assert_eq!(map_words("a.b,a.b"), Err("'a.b' is named twice".to_string()));
    assert_eq!(map_words("a-b"), Err(format!("'a-b': {no_word}")));
    assert_eq!(map_words("a..b"), Err(format!("'a..b': {no_word}")));
}

#[test]
fn a_variable_runs_where_its_cell_or_phase_needs_it() {
    let cell_needs = one_cell(
        "",
        "needs = \"cmd\"\n[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"sh\", \"-c\", \"{cmd}\"], span = \"w\" }]\n",
    );
    parse(&cell_needs).expect("the cell needs cmd");
    let phase_needs = one_cell(
        "",
        "[[cell.phase]]\nname = \"p\"\nneeds = \"clean_cmd\"\nproc = [{ run = [\"sh\", \"-c\", \"{clean_cmd}\"] }]\n",
    );
    parse(&phase_needs).expect("the phase needs clean_cmd");
    let each = one_cell("", "background = [{ run = [\"x\", \"{cpu}\", \"{cpus}\"], each_cpu = true }]\n[[cell.phase]]\nname = \"p\"\nseconds = 1\n");
    parse(&each).expect("{cpu} with each_cpu");
    // A worker an arm holds beside its command is the one a file writes, run
    // as the invoking user and stopped by SIGTERM.
    let plain = parse(&one_cell("", &format!("background = [{{ run = [\"x\", \"y\"], as_user = true, signal = \"SIGTERM\" }}]\n{PHASE}"))).expect("a worker");
    assert_eq!(format!("{:?}", plain.cells[0].background), format!("{:?}", [Proc::worker(vec!["x".into(), "y".into()])]));
}

#[test]
fn a_bad_bench_is_refused_with_what_is_wrong() {
    let reading = |r: &str| one_cell("hist_edges = [1, 2]", &format!("{PHASE}[[cell.reading]]\nname = \"r\"\nof = \"s\"\n{r}\n"));
    let phase = |p: &str| one_cell("", &format!("[[cell.phase]]\nname = \"p\"\n{p}\n"));
    let proc = |p: &str| phase(&format!("seconds = 1\nproc = [{{ run = [\"true\"], {p} }}]"));
    let read = |name: &str, of: &str, stat: &str| format!("[[cell.reading]]\nname = \"{name}\"\nof = \"{of}\"\nstat = \"{stat}\"\n");
    let named = |name: &str, stat: &str| one_cell("hist_edges = [1, 2]", &format!("{PHASE}{}", read(name, "s", stat)));
    let cases: Vec<(String, &str)> = vec![
        (format!("name = \"Bad\"\ntitle = \"T\"\n[[cell]]\nname = \"c\"\ntitle = \"C\"\n{PHASE}"), "name 'Bad'"),
        (one_cell("iterations = 0", PHASE), "iterations"),
        (one_cell("credit = \"\"", PHASE), "credit: a sentence on one line"),
        (one_cell("credit = \" \"", PHASE), "credit: a sentence on one line"),
        (one_cell("credit = \"Its first line.\\nAnd a second.\"", PHASE), "credit: a sentence on one line"),
        (one_cell("widths = \"wide\"", PHASE), "widths 'wide'"),
        (one_cell("widths = [2, 0]", PHASE), "widths: a list"),
        (one_cell("settle = 601", PHASE), "settle"),
        (one_cell("hist_edges = [2, 1]", PHASE), "hist_edges"),
        ("name = \"t\"\ntitle = \"T\"\ncell = []\n".into(), "no [[cell]]"),
        (format!("{}[[cell]]\nname = \"c\"\ntitle = \"D\"\n{PHASE}", one_cell("", PHASE)), "cell 'c' is named twice"),
        (one_cell("", &format!("colour = \"red\"\n{PHASE}")), "unknown field `colour`"),
        (one_cell("", ""), "cell 'c': no [[cell.phase]]"),
        (one_cell("", &format!("needs = \"nope\"\n{PHASE}")), "needs 'nope'"),
        (one_cell("", &format!("background = [{{ run = [\"true\"], series = \"x\" }}]\n{PHASE}")), "takes no series"),
        (one_cell("", &format!("background = [{{ run = [\"true\"] }}, {{ run = [\"true\"], stop = true }}]\n{PHASE}")), "background 2: a worker runs the whole cell and takes no series"),
        (phase("proc = [{ run = [\"true\"], stop = true }]"), "needs seconds"),
        (phase(""), "needs seconds"),
        (phase("seconds = 0"), "seconds: above 0"),
        (one_cell("", &format!("{PHASE}{PHASE}")), "phase 'p' is named twice"),
        (proc("at = -1"), "at: 0 or later"),
        (proc("timeout = 0"), "timeout: above 0"),
        (proc("copies = 0"), "copies: at least 1"),
        (proc("copies = { per_cpu = 0 }"), "per_cpu above 0"),
        (proc("copies = { per_cpu = 1, at_least = 5, at_most = 2 }"), "at_least above at_most"),
        (proc("copies = { per_cpu = 1, at_leest = 5 }"), "did not match any variant"),
        (proc("each_cpu = true, copies = 2"), "each_cpu sets the copies"),
        (proc("stop = true, span = \"w\""), "no span of its own"),
        (proc("series = \"Bad\""), "series 'Bad'"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{nope}\"] }]"), "names {nope}"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{cpu}\"] }]"), "names {cpu}"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{cpus\"] }]"), "does not close"),
        (phase("seconds = 1\nproc = [{ run = [\"sh\", \"-c\", \"{cmd}\"] }]"), "does not need"),
        (phase("seconds = 1\nproc = [{ run = [] }]"), "names no command"),
        (reading("stat = \"count\"\n[[cell.reading]]\nname = \"r\"\nof = \"s\"\nstat = \"max\""), "named twice"),
        (one_cell("", &format!("{PHASE}[[cell.reading]]\nname = \"r\"\nof = \"nope\"\nstat = \"count\"\n")), "which no process gives"),
        (reading("stat = \"median\""), "unknown variant `median`"),
        (reading("stat = \"quantile\""), "takes q"),
        (reading("stat = \"quantile\"\nq = 1.5"), "takes q"),
        (reading("stat = \"quantile\"\nq = 0"), "takes q"),
        (reading("stat = \"above\""), "takes over"),
        (reading("stat = \"share_above\""), "takes over"),
        (reading("stat = \"hist\"\npool = \"mean\""), "pools as a series"),
        (one_cell("", &format!("{PHASE}[[cell.reading]]\nname = \"r\"\nof = \"s\"\nstat = \"hist\"\n")), "hist_edges"),
        (reading("stat = \"hist\"\nscale = 2"), "a hist takes no per, invert, scale, at_least or at_most"),
        (reading("stat = \"hist\"\nat_least = 2"), "a hist takes no per, invert, scale, at_least or at_most"),
        (reading("stat = \"hist\"\nat_most = 2"), "a hist takes no per, invert, scale, at_least or at_most"),
        (reading("stat = \"count\"\nat_least = nan"), "at_least a number"),
        (reading("stat = \"count\"\nat_most = inf"), "at_most a number"),
        (reading("stat = \"count\"\nat_least = 3\nat_most = 2"), "at_least above at_most"),
        (reading("stat = \"count\"\nvoid = true"), "void goes with at_least or at_most"),
        (proc("first_cpus = 2"), "first_cpus counts the CPUs each_cpu runs a copy on, and it has no each_cpu"),
        (proc("each_cpu = true, first_cpus = 0"), "first_cpus: at least 1"),
        (proc("each_cpu = true, first_cpus = { per_cpu = 0 }"), "first_cpus: per_cpu above 0"),
        (proc("until = 2"), "until is when PRISM stops it, and only a process with stop is stopped"),
        (proc("stop = true, at = 2, until = 2"), "until: after its at"),
        (proc("stop = true, until = nan"), "until: after its at"),
        (one_cell("", &format!("least_width = 0\n{PHASE}")), "least_width: 1 or more"),
        (one_cell("", &format!("rest = 0\n{PHASE}")), "rest: above 0"),
        (one_cell("", &format!("governor = \"Power Save\"\n{PHASE}")), "governor 'Power Save': a cpufreq governor's name"),
        (
            one_cell("", &format!("background = [{{ run = [\"true\"], stop = true, until = 1 }}]\n{PHASE}")),
            "takes no series, summary, span, status, output, at, stop, until or timeout",
        ),
        (one_cell("", &format!("background = [{{ run = [\"true\"], output = true }}]\n{PHASE}")), "takes no series, summary, span, status, output"),
        (one_cell("", &format!("background = [{{ run = [\"true\"], status = \"st\" }}]\n{PHASE}")), "takes no series, summary, span, status, output"),
        (one_cell("", &format!("background = [{{ run = [\"true\"], span = \"st\", cpu_time = \"cpu\" }}]\n{PHASE}")), "takes no series, summary, span, status, output"),
        (one_cell("", "background = [{ run = [\"true\"], cpu_time = \"cpu\" }]\n[[cell.phase]]\nname = \"p\"\nseconds = 1\n"), "background 1: cpu_time counts over the phases that give a series, and none does"),
        (proc("span = \"cpu\", cpu_time = \"cpu\""), "series 'cpu' is given twice by the one process"),
        (proc("timeout = \"{cmd}\""), "timeout '{cmd}': a number, or {duration}, the seconds --duration gives"),
        (proc("timeout = \"ten\""), "timeout 'ten': a number, or {duration}"),
        (proc("timeout = -1"), "timeout: above 0"),
        (proc("stop = true, timeout = 1"), "timeout bounds a process the phase waits for, and a process with stop is stopped"),
        (proc("output = true, series = \"s\""), "output takes its stdout, which its series or summary reads"),
        (proc("output = true, summary = [\"k\"]"), "output takes its stdout, which its series or summary reads"),
        (proc("signal = \"SIGHUP\""), "unknown variant `SIGHUP`"),
        (proc("status = \"Bad\""), "series 'Bad'"),
        (reading("stat = \"equal\""), "Equal takes over"),
        (reading("stat = \"count\"\nout_of = \"r\""), "out_of 'r' is no reading of the cell before it"),
        (reading("stat = \"tail_mean\""), "TailMean takes q"),
        (reading("stat = \"mean\"\nscale = 0"), "scale a number other than 0"),
        (reading("stat = \"mean\"\nper = \"r\""), "per 'r' is no reading of the cell before it"),
        (named("survived", "count"), "a metric of PRISM's own takes the name"),
        (named("held", "count"), "a metric of PRISM's own takes the name"),
        (named("other_work_pct", "count"), "a metric of PRISM's own takes the name"),
        (named("counted", "count"), "a metric of PRISM's own takes the name"),
        (named("took_s", "count"), "a metric of PRISM's own takes the name"),
        (named("served", "count"), "a metric of PRISM's own takes the name"),
        (named("recorded_n", "count"), "the recorded draws' metrics take recorded_*"),
        (named("cpu", "hist"), "PRISM's own cpu_max_c"),
        (
            format!("{}[[cell]]\nname = \"d\"\ntitle = \"D\"\n{PHASE}[[cell.reading]]\nname = \"r\"\nof = \"s\"\nstat = \"count\"\n", named("r", "hist")),
            "cell 'd': reading 'r' is a hist in another cell",
        ),
        (
            one_cell("hist_edges = [1, 2]", &format!("{PHASE}{}{}", read("lat", "s", "hist"), read("lat_count", "s", "count"))),
            "takes a sample name of histogram 'lat'",
        ),

        (proc("series = \"s\", summary = [\"k\"]"), "a series or a summary, not both"),
        (proc("summary = [\"K\"]"), "series 'K'"),
        (proc("summary = [\"k\", \"k\"]"), "series 'k' is given twice by the one process"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{series:s}\"], series = \"s\" }]"), "series 's' is given twice"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{series:S}\"] }]"), "series 'S'"),
        (one_cell("", &format!("background = [{{ run = [\"x\", \"{{series:w}}\"] }}]\n{PHASE}")), "takes no series, summary"),
        (one_cell("", &format!("background = [{{ run = [\"x\"], summary = [\"k\"] }}]\n{PHASE}")), "takes no series, summary"),
        (one_cell("", &format!("opt_in = true\n{PHASE}")), "every cell is opt_in"),
        (one_cell("[[scaled]]\nname = \"cpus\"\nper_cpu = 1", PHASE), "scaled 'cpus': another placeholder"),
        (one_cell("[[scaled]]\nname = \"w\"\nper_cpu = -1", PHASE), "scaled 'w': per_cpu 0 or more"),
        (one_cell("[[scaled]]\nname = \"w\"\nper_cpu = 1\nat_least = 3\nat_most = 2", PHASE), "at_least at most at_most"),
        (one_cell("[calibrate]\nrun = [\"x\", \"{cpus}\"]\ngives = [\"k\"]", PHASE), "a calibration's words take none"),
        (one_cell("[calibrate]\nrun = [\"x\"]\ngives = []", PHASE), "gives names no key"),
        (one_cell("[calibrate]\nrun = [\"x\"]\ngives = [\"cmd\"]", PHASE), "another placeholder has the name"),
        (one_cell("[calibrate]\nrun = [\"x\"]\ngives = [\"k\"]\ndrift = 0", PHASE), "drift above 0"),
        (one_cell("[[scaled]]\nname = \"k\"\nper_cpu = 1\n[calibrate]\nrun = [\"x\"]\ngives = [\"k\"]", PHASE), "another placeholder has the name"),
        (one_cell("[stream]\nnode = \"a b\"", PHASE), "stream: node 'a b'"),
        (phase("seconds = 1\nproc = [{ run = [\"x\", \"{ipu}\"] }]"), "names {ipu}"),
    ];
    refused(&cases);
    // What stands at a bound is within it.
    parse(&proc("copies = { per_cpu = 1, at_least = 2, at_most = 2 }")).expect("two copies at every width");
    parse(&one_cell("[[scaled]]\nname = \"w\"\nper_cpu = 0\nplus = 3", PHASE)).expect("a number no width moves");
}

#[test]
fn a_bad_draw_is_refused_with_what_is_wrong() {
    let reading = "[[cell.reading]]\nname = \"n\"\nof = \"s\"\nstat = \"count\"\n";
    let trace = |t: &str| one_cell("", &format!("{PHASE}{reading}[cell.trace]\n{t}\n"));
    let drawn = |extra: &str| format!("{}\n{extra}\n", trace("pattern = \"x\""));
    let row = |r: &str| drawn(&format!("[[draw_reading]]\n{r}"));
    let cases: Vec<(String, &str)> = vec![
        (trace("pattern = \"\""), "pattern: process names"),
        (trace("pattern = \"a,,b\""), "pattern: process names"),
        (trace("pattern = \"a, ,b\""), "pattern: process names"),
        (trace("pattern = \"{scheduler}\""), "a name beside {scheduler}"),
        (trace("pattern = \"x,{sched}\""), "names {sched}"),
        (trace("pattern = \"x\"\npid = \"nope\""), "pid 'nope'"),
        (
            one_cell("", "[[cell.phase]]\nname = \"p\"\nproc = [{ run = [\"true\"], span = \"w\" }]\n[cell.trace]\npattern = \"x\"\npid = \"w\"\n"),
            "pid 'w': no process prints that series",
        ),
        (trace("pattern = \"x\"\nclasses = \"sched,\""), "classes"),
        (trace("pattern = \"x\"\nsyscalls = \"futex,\""), "syscalls: names or numbers"),
        (trace("pattern = \"x\"\ndrain = true\npinned = true"), "drain and pinned: montauk alone with the draw kept off its CPU, or pinned"),
        (trace("pattern = \"x\"\ncolour = 1"), "unknown field `colour`"),
        (trace("sched_detail = true"), "missing field `pattern`"),
        (trace("pattern = \"x\"\npid = \"s\"\ncomm = \"x\""), "pid and comm: A per-process reading narrows to one process or to one thread name"),
        (trace("pattern = \"x\"\ncomm = \"\""), "comm '': a thread name of 1 to 15 bytes"),
        (trace("pattern = \"x\"\ncomm = \"prism-ipc-socket\""), "comm 'prism-ipc-socket': a thread name of 1 to 15 bytes"),
        (row("name = \"Bad\"\nlabel = \"L\"\ncapture = \"x\""), "draw_reading 'Bad'"),
        (row("name = \"r\"\nlabel = \"L\""), "a report and its gauge, a capture field or a query"),
        (row("name = \"r\"\nlabel = \"L\"\nreport = \"sched\""), "a report and its gauge, a capture field or a query"),
        (row("name = \"r\"\nlabel = \"L\"\nreport = \"sched\"\ngauge = \"g\"\ncapture = \"x\""), "a report and its gauge, a capture field or a query"),
        (
            row("name = \"r\"\nlabel = \"L\"\nreport = \"sched\"\ngauge = \"g\"\nquery = [\"--select\", \"sched.wakeup\"]\nstat = \"n\""),
            "a report and its gauge, a capture field or a query",
        ),
        (row("name = \"r\"\nlabel = \"L\"\ncapture = \"x\"\nper_pid = true"), "with no labels"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched.wakeup\"]"), "draw_reading 'r': stat: montauk's n, sum, min, max, mean, age or pNN"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched.wakeup\"]\nstat = \"p\""), "stat: montauk's n"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched.wakeup\"]\nstat = \"median\""), "stat: montauk's n"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"sched.wakeup\"]\nstat = \"n\""), "a query opens with --select, and no word of it is empty"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"\"]\nstat = \"n\""), "no word of it is empty"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched\", \"--json\"]\nstat = \"n\""), "the query takes no --json: PRISM gives it one"),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched\", \"--stats\", \"n\"]\nstat = \"n\""), "the query takes no --stats"),
        (
            row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched\", \"--intersect\", \"comm\"]\nstat = \"n\"\nper_pid = true"),
            "a per-process query takes no --intersect: Its narrowing is montauk's one set operator",
        ),
        (row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched\"]\nstat = \"n\"\nlabels = 'q=\"1\"'"), "labels are a gauge's"),
        (row("name = \"r\"\nlabel = \"L\"\ncapture = \"x\"\nstat = \"n\""), "draw_reading 'r': stat is a query's"),
        (row("name = \"r\"\nlabel = \"L\"\ncapture = \"x\"\nscale = 0.0"), "scale, a finite factor other than 0"),
        (row("name = \"cpu_max_c\"\nlabel = \"L\"\ncapture = \"x\""), "the draw's temperature"),
        (row("name = \"n\"\nlabel = \"L\"\ncapture = \"x\""), "a reading of cell 'c' over its draw"),
        (
            drawn("[[draw_reading]]\nname = \"r\"\nlabel = \"L\"\ncapture = \"x\"\n[[draw_reading]]\nname = \"r\"\nlabel = \"M\"\ncapture = \"y\""),
            "draw_reading 'r' is named twice",
        ),
        (drawn("[[draw_verdict]]\nlabel = \"v\"\nreport = \"\""), "a label and a report"),
        (
            drawn("[[draw_verdict]]\nlabel = \"v\"\nreport = \"storm\"\nprobes = [\"storm\"]"),
            "draw_verdict 'v': no cell's draw arms the probe set 'storm', so it stands under none",
        ),
        (drawn("[[draw_report]]\nlabel = \"\"\nreport = \"thread-ledger\""), "draw_report '': a label and one report or the digest"),
        (drawn("[[draw_report]]\nlabel = \"L\"\nreport = \"sched,wakers\""), "draw_report 'L': a label and one report or the digest"),
        (drawn("[[draw_report]]\nlabel = \"L\""), "draw_report 'L': a label and one report or the digest"),
        (drawn("[[draw_report]]\nlabel = \"L\"\nreport = \"sched\"\ndigest = true"), "draw_report 'L': a label and one report or the digest"),
        (drawn("[[draw_report]]\nlabel = \"L\"\nreport = \"sched\"\nper_pid = true"), "unknown field `per_pid`"),
        (trace("pattern = \"{program:cmd}\""), "trace: pattern names {program:cmd}, and the cell runs without cmd: give it needs = \"cmd\""),
        (trace("pattern = \"x,{program:duration}\""), "names {program:duration}: {scheduler}, {program:cmd} or {program:clean_cmd} alone"),
        (one_cell("", &format!("draw_only = true\n{PHASE}")), "draw_only: the cell runs as its recorded draw alone, and it has no [cell.trace]"),
        (
            one_cell("", &format!("draw_only = true\n{PHASE}[[cell.counter]]\nseries = \"k\"\nfamily = \"montauk_x_total\"\n[cell.trace]\npattern = \"x\"\n")),
            "draw_only: a counter rises over a timed run, and a draw-only cell has none",
        ),
        (
            one_cell("", &format!("draw_only = true\nprimed = true\n{PHASE}[cell.trace]\npattern = \"x\"\n")),
            "primed: the run goes ahead of a timed one, and a draw-only cell has none",
        ),
        (drawn("[comparison]\nreading = \"w\"\ncompleteness = \"k\""), "comparison: reading 'w' is no draw_reading"),
        (
            drawn("[[draw_reading]]\nname = \"w\"\nlabel = \"W\"\nreport = \"sched\"\ngauge = \"g\"\n[comparison]\nreading = \"w\"\ncompleteness = \"w\""),
            "comparison: completeness 'w' is no draw_reading of a capture's own number",
        ),
        (drawn("[[draw_reading]]\nname = \"w\"\nlabel = \"W\"\nreport = \"sched\"\ngauge = \"g\"\n[comparison]\nreading = \"w\""), "missing field `completeness`"),
    ];
    refused(&cases);
    parse(&trace("pattern = \"x,{scheduler}\"\npid = \"s\"\ndrain = true\nprobes = [\"dsq\"]")).expect("a draw narrowed to the series s");
    parse(&trace("pattern = \"x\"\ncomm = \"prism-ipc\"")).expect("a draw narrowed to the threads named prism-ipc");
    parse(&trace("pattern = \"x\"\ncomm = \"prism-ipc-socke\"")).expect("a name of the 15 bytes the kernel keeps");
    parse(&one_cell("", &format!("needs = \"cmd\"\n{PHASE}{reading}[cell.trace]\npattern = \"{{program:cmd}},{{scheduler}}\"\n")))
        .expect("a draw of the process --cmd runs, in a cell that needs it");
    let alone = parse(&one_cell("", &format!("draw_only = true\ngovernor = \"performance\"\n{PHASE}[cell.trace]\npattern = \"x\"\n")))
        .expect("a draw-only cell under performance");
    assert!(alone.cells[0].draw_only && alone.cells[0].governor.as_deref() == Some("performance"));
    let asked = parse(&row("name = \"r\"\nlabel = \"L\"\nquery = [\"--select\", \"sched.wakeup\", \"--pair\", \"wake2run\"]\nstat = \"p999\"\nscale = 0.001\nper_pid = true"))
        .expect("a query's p99.9 in us");
    assert_eq!((asked.draw_readings[0].stat.as_deref(), asked.draw_readings[0].scale), (Some("p999"), Some(0.001)));
}

/// What prism arm records under the box as it stands: Its command as
/// workload's draw records one, and a program already running for a length,
/// each its draw alone and each read as workload's draw is.
#[test]
fn the_arm_bench_records_a_command_as_workload_s_draw_does_and_a_running_program_for_a_length() {
    let (b, w) = (parse(ARM).expect("arm parses"), parse(WORKLOAD).expect("workload parses"));
    assert_eq!((b.name.as_str(), b.iterations, b.settle), ("arm", 1, 0.0), "one draw, and nothing loaded to settle");
    assert!(matches!(&b.widths, Widths::Named(w) if w == "max"));
    assert!(b.arm.is_none() && b.stream.is_none() && !b.install_montauk);
    let cells: Vec<(&str, bool, bool)> = b.cells.iter().map(|c| (c.name.as_str(), c.opt_in, c.draw_only)).collect();
    assert_eq!(cells, [("command", false, true), ("running", true, true)], "the command, unless a running program is named");
    let traced = |c: &Cell| {
        let t = c.trace.as_ref().expect("a recorded draw");
        (t.pattern.clone(), t.classes.clone(), t.sched_detail, t.probes.clone(), t.drain, t.pinned)
    };
    let (command, running, source) = (&b.cells[0], &b.cells[1], &w.cells[0]);
    assert_eq!(drawn_load(command), drawn_load(source), "the command's draw is workload's");
    assert_eq!(traced(command), traced(source), "traced as workload traces it");
    assert_eq!(traced(running), traced(source), "and a running program by its name, the same way");
    assert_eq!(running.needs.as_deref(), Some("cmd"), "the program's name");
    let held: Vec<(&str, Option<&str>, usize)> = running.phases.iter().map(|p| (p.name.as_str(), p.needs.as_deref(), p.procs.len())).collect();
    assert_eq!(held, [("running", Some("duration"), 0)], "held for its length, and nothing started");
    assert_eq!(format!("{:?}", b.draw_readings), format!("{:?}", w.draw_readings).replace("the command's tree", "the traced tree"));
    assert_eq!(format!("{:?}", b.draw_reports), format!("{:?}", w.draw_reports));
}

/// The migration bench prices a move with nothing beside it and reads carry
/// beside neighbours that stay where they are: A counter over a hop would put
/// montauk beside the one walk timed, and a neighbour free to move would
/// count its own moves among carry's.
#[test]
fn the_migration_bench_prices_a_move_alone_and_runs_carry_beside_pinned_neighbours() {
    let b = parse(MIGRATION).expect("migration parses");
    assert!(b.at_max() && b.order == Order::Rotate && b.columns == Columns::Arms, "the box's width, the arms in turn");
    let sizes = [("16k", "16384"), ("256k", "262144"), ("4m", "4194304")];
    let mem_of = |size: &str| sizes.iter().find(|(named, _)| *named == size).map(|(_, mem)| *mem);
    let names: Vec<&str> = b.cells.iter().map(|c| c.name.as_str()).collect();
    let want = ["price", "room_16k_50us", "room_256k_50us", "room_4m_50us", "room_16k_2ms", "room_256k_2ms", "room_4m_2ms", "full_16k", "full_256k", "full_4m", "turn"];
    assert_eq!(names, want);

    let price = &b.cells[0];
    assert!(price.trace.is_none() && price.counters.is_empty() && price.background.is_empty(), "nothing of montauk's and no worker beside a hop");
    assert_eq!(price.governor.as_deref(), Some("performance"), "no core clocked under the one a hop left");
    let hops: Vec<(String, String)> = ["sibling", "l3", "far"]
        .iter()
        .flat_map(|to| sizes.iter().map(move |(size, mem)| (format!("{to}-{size}"), format!("load hop --to {to} --mem {mem} --rounds 200"))))
        .collect();
    let priced: Vec<(String, String)> = price.phases.iter().map(|p| (p.name.clone(), p.procs.iter().map(|hop| hop.run.join(" ")).collect::<Vec<_>>().join(" beside "))).collect();
    assert_eq!(priced, hops, "each distance at each size, one hop at a time");
    assert_eq!(price.readings.len(), price.phases.len());
    for (phase, reading) in price.phases.iter().zip(&price.readings) {
        assert_eq!(phase.procs[0].series.as_deref(), Some(reading.of.as_str()), "{}", phase.name);
        assert!(reading.stat == Stat::Quantile && reading.q == Some(0.5), "{}: its median", reading.name);
    }

    for cell in &b.cells[1..] {
        let name = &cell.name;
        let t = cell.trace.as_ref().unwrap_or_else(|| panic!("{name}: a recorded draw"));
        assert!(t.pattern == "prism-carry" && t.drain, "{name}: its draw traces carry alone, montauk off the load's CPUs");
        assert!(t.sched_detail && t.probes == ["dsq"], "{name}: every switch-in for the moves, the queue events for what made each");
        assert!(cell.governor.is_none(), "{name}: under the box's own governor");
        let counted: Vec<&str> = cell.counters.iter().map(|c| c.family.as_str()).collect();
        assert_eq!(counted, ["montauk_pmu_cpu_migrations_total", "montauk_pmu_cache_misses_total"], "{name}");
        assert!(cell.background.is_empty() && cell.phases.len() == 1, "{name}: its neighbours print, so they are a phase's own");
        let (pulse, carries) = cell.phases[0].procs.split_first().unwrap_or_else(|| panic!("{name}: its processes"));
        assert!(pulse.run[..2] == ["load", "pulse"] && pulse.each_cpu && after(&pulse.run, "--core") == Some("{cpu}"), "{name}: a neighbour pinned to each CPU");
        assert_eq!(pulse.series.as_deref(), Some("neighbour"), "{name}");
        for carry in carries {
            assert!(carry.run[..2] == ["load", "carry"] && !carry.each_cpu, "{name}: carry is pinned nowhere");
            assert_eq!((after(&carry.run, "--gap-us"), after(&carry.run, "--seconds")), (Some("2000"), Some("10")), "{name}");
            assert_eq!((carry.count(12), carry.count(11), carry.count(1)), (6, 5, 1), "{name}: half a carry a CPU, and one at least");
        }
        let beat = (after(&pulse.run, "--on-us"), after(&pulse.run, "--off-us"));
        let mems: Vec<Option<&str>> = carries.iter().map(|c| after(&c.run, "--mem")).collect();
        let starts: Vec<f64> = carries.iter().map(|c| c.at).collect();
        match name.split('_').collect::<Vec<_>>()[..] {
            ["room", size, stretch] => {
                let us = if stretch == "50us" { "50" } else { "2000" };
                assert_eq!(beat, (Some(us), Some(us)), "{name}: busy half of the time");
                assert_eq!((mems, starts), (vec![mem_of(size)], vec![0.0]), "{name}");
            }
            ["full", size] => {
                assert_eq!(beat.1, Some("0"), "{name}: a neighbour that never sleeps");
                assert_eq!((mems, starts), (vec![mem_of(size)], vec![0.0]), "{name}");
            }
            ["turn"] => {
                assert_eq!(beat, (Some("2000"), Some("2000")), "{name}");
                assert_eq!(mems, [mem_of("16k"), mem_of("4m"), mem_of("16k")], "{name}: small, large, then small again");
                assert_eq!(starts, [0.0, 10.5, 21.0], "{name}: one stretch after another");
                let up: f64 = after(&pulse.run, "--seconds").and_then(|s| s.parse().ok()).expect("the neighbours' seconds");
                assert!(up >= 31.0, "{name}: the neighbours outlast the last stretch");
                let read: Vec<&str> = carries.iter().filter_map(|c| c.series.as_deref()).collect();
                assert_eq!(read, ["before", "large", "after"], "{name}: each stretch a series of its own");
            }
            _ => panic!("{name}: a cell of no kind the bench has"),
        }
    }
}
