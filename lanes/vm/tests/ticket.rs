mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{fixture, load_ticket};
use prism_vm::guest;
use prism_vm::{
    ENDING_PHASES, Expect, HOTPLUG_PHASES, Overrides, Scheduler, Ticket, TicketBench, is_ticket, overlaid, parse_kernel, parse_scheduler, read_ticket, shown, slug,
    ticket_of, to_toml, validate_ticket,
};

const HOME: &str = "/home/tester";
const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn home() -> &'static Path {
    Path::new(HOME)
}

fn written(dir: &Path, name: &str, text: &str) -> PathBuf {
    let path = dir.join(name);
    fs::write(&path, text).unwrap();
    path
}

/// One git kernel and the kernel's own scheduler: The least a ticket holds.
fn base() -> String {
    format!("[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"k\"\nkind = \"git\"\nurl = \"https://example.org/linux.git\"\nsha = \"{SHA}\"\n[[scheduler]]\nlabel = \"s\"\nkind = \"none\"\n")
}

fn refusal(t: Result<Ticket, String>) -> String {
    t.expect_err("refused")
}

#[test]
fn one_mistake_reads_alike_in_a_ticket_and_in_a_guest_file() {
    let ticket = |run: &str| refusal(ticket_of(format!("{}[run]\n{run}\n", base()).as_bytes(), Path::new("/w/t.toml"), home()));
    let guest = |run: &str| guest::guest_of(&format!("name = \"g\"\n[image]\n[machine]\nmemory = \"2G\"\ncpus = 2\n[run]\n{run}\n"), Path::new("/w/guest.toml"), home()).expect_err("refused");
    for (in_ticket, in_guest, wrong, kind) in [("reps", "bound", "\"3\"", "a whole number"), ("pin_vcpus", "root", "1", "true or false"), ("mem", "into", "7", "a string")] {
        assert_eq!(ticket(&format!("{in_ticket} = {wrong}")), format!("[run] {in_ticket} = {wrong}: write it as {kind}"));
        assert_eq!(guest(&format!("{in_guest} = {wrong}")), format!("[run] {in_guest} = {wrong}: write it as {kind}"));
    }
    let head = |said: String| said.split_once(": Its keys are ").expect("the keys it has follow").0.to_string();
    assert_eq!(head(ticket("zeta = 1")), "[run] holds a key no ticket has, zeta");
    assert_eq!(head(guest("zeta = 1")), "[run] holds a key no guest has, zeta");
    assert_eq!(head(ticket("zeta = 1\nalpha = 2")), "[run] holds keys no ticket has, alpha, zeta");
    assert_eq!(head(guest("zeta = 1\nalpha = 2")), "[run] holds keys no guest has, alpha, zeta");
}

#[test]
fn a_whole_ticket_shows_whole_and_still_reads_as_a_ticket() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ticket.toml");
    let t = load_ticket(&path, home()).expect("the ticket holds");
    let source = fs::canonicalize(&path).unwrap().display().to_string();
    let want = include_str!("fixtures/show.txt").replace("# source = SOURCE", &format!("# source = {source}"));
    assert_eq!(shown(&t), want);
    assert_eq!(t.cells().len(), 12);
    let read: toml::Table = toml::from_str(&shown(&t)).expect("the whole still reads as a ticket");
    assert_eq!(read["ticket"]["id"].as_str(), Some("example/sched#12"));
}

#[test]
fn a_scheduler_s_presets_are_paths_of_its_crate_or_of_this_box_and_need_objects_to_verify() {
    let with = |scheduler: &str| base().replace("[[scheduler]]\nlabel = \"s\"\nkind = \"none\"\n", &format!("[[scheduler]]\nlabel = \"s\"\n{scheduler}\n"));
    let read = |scheduler: &str| ticket_of(with(scheduler).as_bytes(), Path::new("/w/t.toml"), home());
    let cargo = "kind = \"cargo\"\nworktree = \"/w\"\nbinary = \"thing\"\n";
    let binary = "kind = \"binary\"\nbinary = \"/w/thing\"\n";
    let t = read(&format!("{cargo}presets = [\"veristat\", \"more/deck.json\"]")).unwrap();
    assert_eq!(t.schedulers[0].presets, ["veristat", "more/deck.json"]);
    assert_eq!(ticket_of(shown(&t).as_bytes(), Path::new("/w/t.toml"), home()).unwrap(), t, "the effective ticket is the ticket");
    let t = read(&format!("{binary}objects = [\"/w/main.bpf.o\"]\npresets = \"~/deck.json\"")).unwrap();
    assert_eq!(t.schedulers[0].presets, [home().join("deck.json").display().to_string()], "~ is the user's home, and one is one word");
    for (scheduler, says) in [
        (format!("{cargo}presets = [\"/etc/deck.json\"]"), "scheduler s: preset '/etc/deck.json': a path under the crate"),
        (format!("{cargo}presets = [\"../deck.json\"]"), "scheduler s: preset '../deck.json': a path under the crate"),
        (format!("{cargo}presets = [\"\"]"), "scheduler s: preset '': a path under the crate"),
        (format!("{binary}objects = [\"/w/main.bpf.o\"]\npresets = [\"deck.json\"]"), "scheduler s: preset 'deck.json': a path from / or ~"),
        (format!("{binary}presets = [\"/w/deck.json\"]"), "scheduler s: presets are set for veristat over its objects, and it names none"),
        ("kind = \"none\"\npresets = [\"/w/deck.json\"]".to_string(), "scheduler s: presets are set for veristat over its objects, and it names none"),
    ] {
        assert_eq!(refusal(read(&scheduler)), says);
    }
    let s = parse_scheduler("s=cargo:/w,bin=thing,preset=veristat,preset=more", home()).unwrap();
    assert_eq!(s.presets, ["veristat", "more"]);
}

#[test]
fn a_later_expectation_replaces_an_earlier_one_field_by_field_and_an_empty_field_asserts_nothing() {
    let mut t = Ticket::new("t");
    t.expects = vec![
        Expect { veristat: "success".into(), attach: "ok".into(), ..Expect::default() },
        Expect { kernels: vec!["k1".into()], attach: "fail".into(), error: "too complex".into(), ..Expect::default() },
        Expect { kernels: vec!["k1".into()], schedulers: vec!["other".into()], veristat: "failure".into(), ..Expect::default() },
    ];
    let k1 = t.expectation("k1", "s");
    assert_eq!((k1.veristat.as_str(), k1.attach.as_str(), k1.error.as_str()), ("success", "fail", "too complex"));
    assert_eq!((k1.kernels, k1.schedulers), (vec!["k1".to_string()], vec!["s".to_string()]));
    let k2 = t.expectation("k2", "s");
    assert_eq!((k2.veristat.as_str(), k2.attach.as_str(), k2.error.as_str(), k2.phases.as_str()), ("success", "ok", "", ""));
    assert_eq!(t.expectation("k1", "other").veristat, "failure");
}

#[test]
fn a_ticket_file_is_refused_where_it_breaks_a_rule() {
    let at = fixture("refused");
    let b = base();
    let kernel = format!("[[kernel]]\nlabel = \"k\"\nkind = \"git\"\nurl = \"u\"\nsha = \"{SHA}\"\n[[scheduler]]");
    let cases: Vec<(String, String)> = vec![
        (b.replace("kind = \"git\"", "kind = \"git\"\nzeta = 1\nalpha = 2"), "kernel k holds keys no ticket has, alpha, zeta: Its keys are label, kind, url, sha, ref, mirrors, config, cc, env, image, modules, note".into()),
        (b.clone() + "[run]\nsmpp = 4\n", "[run] holds a key no ticket has, smpp: Its keys are smp, threads, sockets, numa, mem, duration, reps, phases, attach_hold_s, sysrq_after_ms, timeout, stall_s, pin_vcpus, append, scratch".into()),
        (b.clone() + "[run]\nsmp = 4.5\n", "[run] smp = 4.5: write it as a whole number".into()),
        (b.clone() + "[run]\npin_vcpus = 1\n", "[run] pin_vcpus = 1: write it as true or false".into()),
        (b.replace("id = \"t\"", ""), "ticket.id is required".into()),
        ("[ticket]\nid = \"t\"\n[kernel]\nlabel = \"k\"\n".into(), "kernel: write each one as a [[kernel]] table".into()),
        ("ticket = 5\n".into(), "ticket PATH: [ticket], [run] and [bench] are tables".into()),
        ("bench = \"scale\"\n".to_string() + &b, "ticket PATH: [ticket], [run] and [bench] are tables".into()),
        (b.replace("[[scheduler]]", &kernel), "duplicate kernel labels: k".into()),
        (
            b.clone() + "[[expect]]\nkernels = [\"k\", \"q\"]\nschedulers = [\"p\"]\nattach = \"ok\"\n",
            "expect names unknown labels: p and q".into(),
        ),
        (b.replace("[ticket]\nid = \"t\"\n", "[ticket]\nid = \"t\"\n[run]\nsmp = 6\nthreads = 4\n"), "run.smp 6 is not a multiple of numa*threads = 4".into()),
        (b.clone() + "[run]\nsmp = 12\nthreads = 2\nsockets = 4\n", "run.smp 12 is not a multiple of sockets*threads = 8".into()),
        (b.clone() + "[run]\nsmp = 12\nthreads = 2\nnuma = 2\nsockets = 3\n", "run.sockets 3 is not a multiple of run.numa 2: A node holds whole sockets".into()),
        (b.clone() + "[run]\nsockets = -2\n", "run.sockets -2 is the guest's sockets, or 0 for one a NUMA node".into()),
        (b.replace("kind = \"none\"", "kind = \"none\"\ninputs = [\"/a\"]"), "scheduler s: inputs are for cargo builds".into()),
        (b.replace("kind = \"none\"", "kind = \"rpm\""), "scheduler s: kind is cargo, binary or none".into()),
        (b.clone() + "[run]\nscratch = \"xfs\"\n", "[run] scratch = \"xfs\": write it as a table".into()),
        (b.clone() + "[run]\nscratch = { fs = \"xfs\", size = \"4G\" }\n", "[run.scratch] holds a key no ticket has, size: Its keys are fs, iops".into()),
        (b.clone() + "[run]\nscratch = { fs = \"btrfs\" }\n", "run.scratch.fs 'btrfs' is no file system PRISM makes on the scratch disk: ext4 or xfs".into()),
        (b.clone() + "[run]\nscratch = { iops = -1 }\n", "run.scratch.iops -1 is the operations a second the scratch disk is throttled to, or 0 for no throttle".into()),
        (b.clone() + "[run]\nscratch = { fs = \"xfs\" }\n", "k: run.scratch.fs is xfs, which a kernel built here mounts only with CONFIG_XFS_FS=y among its config lines".into()),
        (b.clone() + "[run]\nappend = \"quiet vmm.phases=detach\"\n", "run.append 'vmm.phases=detach': The vmm. words are PRISM's own to the guest's first process".into()),
        (b.clone() + "[run]\nappend = \"quiet\\nsplash\"\n", "run.append is the kernel's own words on one line".into()),
    ];
    // A CPU can go offline where another stays.
    let offline = |cpus: u32| b.clone() + &format!("[run]\nsmp = {cpus}\nthreads = 1\nphases = [\"attach\", \"offline\", \"detach\"]\n");
    assert_eq!(refusal(load_ticket(&written(&at, "one.toml", &offline(1)), home())), "phases offline take a CPU offline, and run.smp is 1");
    assert_eq!(load_ticket(&written(&at, "two.toml", &offline(2)), home()).expect("one of two").run.smp, 2);
    // A build from a commit names both the commit and where it is, and one
    // from a worktree none of what a commit's build names.
    let cargo = |more: &str| b.replace("kind = \"none\"", &format!("kind = \"cargo\"\nbinary = \"b\"\n{more}"));
    let commit = format!("commit = \"{SHA}\"");
    let by_commit = [commit.as_str(), "repo = \"/r\"", "url = \"u\""];
    let by_worktree = [commit.as_str(), "repo = \"/r\"", "url = \"u\"", "mirrors = [\"m\"]", "ref = \"main\""];
    let cases = cases
        .into_iter()
        .chain(by_commit.map(|key| (cargo(key), "scheduler s: cargo needs a commit with repo or url, or a worktree".into())))
        .chain(by_worktree.map(|key| (cargo(&format!("worktree = \"/w\"\n{key}")), "scheduler s: a worktree builds as it stands; repo, url, mirrors, ref and commit belong to a commit build".into())));
    for (i, (text, says)) in cases.enumerate() {
        let path = written(&at, &format!("{i}.toml"), &text);
        let says = says.replace("PATH", &path.display().to_string());
        assert_eq!(refusal(load_ticket(&path, home())), says, "{text}");
    }
    let absent = at.join("absent.toml");
    assert_eq!(refusal(load_ticket(&absent, home())), format!("ticket {}: No such file or directory", absent.display()));
    let broken = written(&at, "broken.toml", "[ticket\n");
    assert!(refusal(load_ticket(&broken, home())).starts_with(&format!("ticket {} is not valid TOML: ", broken.display())));
    let scalars = written(&at, "scalars.toml", &(b.clone() + "[[expect]]\nkernels = \"k\"\nschedulers = \"s\"\nattach = \"ok\"\n[run]\nphases = \"veristat\"\n"));
    let t = load_ticket(&scalars, home()).expect("a list field takes a scalar");
    assert_eq!((t.run.phases.clone(), t.expects[0].kernels.clone()), (vec!["veristat".to_string()], vec!["k".to_string()]));
    assert_eq!((t.run.append.as_str(), t.run.scratch_fs.as_str(), t.run.scratch_iops), ("", "ext4", 0), "a ticket that names neither boots as it always did");
    // The kernel's own words and a scratch disk of another file system,
    // which a kernel built here takes with that file system in it.
    let with_xfs = b.replace("kind = \"git\"", "kind = \"git\"\nconfig = [\"CONFIG_XFS_FS=y\"]") + "[run]\nappend = \"nohz_full=1-11\"\nscratch = { fs = \"xfs\", iops = 50 }\n";
    let t = load_ticket(&written(&at, "xfs.toml", &with_xfs), home()).expect("a kernel built with xfs in it takes an xfs scratch disk");
    assert_eq!((t.run.append.as_str(), t.run.scratch_fs.as_str(), t.run.scratch_iops), ("nohz_full=1-11", "xfs", 50));
}

#[test]
fn a_kernel_or_scheduler_is_held_to_its_kind_s_rules() {
    let at = fixture("kinds");
    let image = written(&at, "bzImage", "");
    let modules = at.join("modules");
    fs::create_dir_all(&modules).unwrap();
    let t = |kernel: &str, scheduler: &str| -> Result<Ticket, String> {
        let over = Overrides {
            kernels: vec![parse_kernel(kernel, home())?],
            schedulers: vec![parse_scheduler(scheduler, home())?],
            ..Overrides::default()
        };
        overlaid(Ticket::new("t"), &over)
    };
    let git = format!("k=git:https://e@{SHA}");
    let cases: Vec<(String, String, String)> = vec![
        ("k=git:https://e@abc".into(), "s=none".into(), "kernel k: sha must be the full 40-hex commit".into()),
        (format!("k=git:{SHA}"), "s=none".into(), "kernel k: git kernels need url".into()),
        (format!("{git},cc=icc"), "s=none".into(), "kernel k: cc is gcc or clang".into()),
        (format!("{git},env=1X=y"), "s=none".into(), "kernel k: env '1X=y': VAR=VALUE".into()),
        (format!("{git},env=KCC"), "s=none".into(), "kernel k: env 'KCC': VAR=VALUE".into()),
        ("k=image:/nonexistent/bzImage".into(), "s=none".into(), "kernel k: image '/nonexistent/bzImage' not found".into()),
        (format!("k=image:{},modules=/nonexistent", image.display()), "s=none".into(), "kernel k: modules '/nonexistent' not a directory".into()),
        (git.clone(), "s=cargo:,bin=b".into(), "scheduler s: cargo needs a commit with repo or url, or a worktree".into()),
        (git.clone(), "s=cargo:https://github.com/x/y@abcdef1,bin=b".into(), "scheduler s: commit must be the full 40-hex SHA".into()),
        (git.clone(), format!("s=cargo:/r@{SHA}"), "scheduler s: cargo needs the built binary name".into()),
        (
            git.clone(),
            "s=cargo:/tree,bin=b,ref=main".into(),
            "scheduler s: a worktree builds as it stands; repo, url, mirrors, ref and commit belong to a commit build".into(),
        ),
        (format!("a__b=git:https://e@{SHA}"), "s=none".into(), "kernel label 'a__b': '__' separates the kernel from the scheduler in run directory names".into()),
        (format!("=git:https://e@{SHA}"), "s=none".into(), "a kernel has no label".into()),
    ];
    for (kernel, scheduler, says) in cases {
        assert_eq!(refusal(t(&kernel, &scheduler)), says, "{kernel} {scheduler}");
    }
    let ok = t(&format!("k=image:{},modules={}", image.display(), modules.display()), "s=none").expect("an image kernel boots as it is");
    assert_eq!(ok.kernels[0].image, image.display().to_string());
    let clash = Overrides {
        kernels: vec![parse_kernel(&format!("a b=git:https://e@{SHA}"), home()).unwrap(), parse_kernel(&format!("a-b=git:https://e@{SHA}"), home()).unwrap()],
        schedulers: vec![parse_scheduler("s=none", home()).unwrap()],
        ..Overrides::default()
    };
    assert_eq!(refusal(overlaid(Ticket::new("t"), &clash)), "kernel labels 'a b' and 'a-b' share the run directory name 'a-b'");
    assert_eq!(refusal(overlaid(Ticket::new("t"), &Overrides::default())), "no kernels in the matrix");
    assert_eq!(refusal(validate_ticket(Ticket::new(""))), "ticket.id is required");
}

#[test]
fn a_kernel_and_a_scheduler_parse_from_their_command_line_specs() {
    let k = parse_kernel(&format!("x=git:https://e/l.git@{SHA}#main,mirror=https://m1,mirror=https://m2,config=CONFIG_X=y,env=KCFLAGS=-O2,cc=clang,cc=gcc,note=n"), home()).unwrap();
    assert_eq!((k.label.as_str(), k.kind.as_str(), k.url.as_str(), k.sha.as_str(), k.branch.as_str()), ("x", "git", "https://e/l.git", SHA, "main"));
    assert_eq!((k.mirrors.len(), k.config[0].as_str(), k.env[0].as_str(), k.cc.as_str(), k.note.as_str()), (2, "CONFIG_X=y", "KCFLAGS=-O2", "gcc", "n"));
    let k = parse_kernel("x=image:~/bzImage,modules=~/mods/./7.4//", home()).unwrap();
    assert_eq!((k.image.as_str(), k.modules.as_str()), ("/home/tester/bzImage", "/home/tester/mods/7.4"));
    assert_eq!(
        parse_kernel("x=git:u@s,bogus=1,cc=clang", home()).unwrap_err(),
        "'x=git:u@s,bogus=1,cc=clang': unknown option 'bogus=1'; known: cc, config, env, mirror, note"
    );
    for wrong in ["x=tarball:/a", "x=runningly", "x=running:/a"] {
        let says = format!("--kernel '{wrong}': LABEL=git:URL@SHA[#REF][,opt]..., LABEL=image:PATH[,opt]... or LABEL=running[,opt]");
        assert_eq!(parse_kernel(wrong, home()).unwrap_err(), says);
    }

    let pins = parse_scheduler(&format!("s=cargo:https://github.com/x/y@{SHA}:sub/dir,bin=b,pkg=p,ref=r,arg=-a,arg=-b,sha256=z.c:00,sha256=a.c:11,sha256=z.c:22,mirror=https://m,input=~/x.h"), home()).unwrap();
    let want = Scheduler {
        label: "s".into(),
        kind: "cargo".into(),
        url: "https://github.com/x/y".into(),
        mirrors: vec!["https://m".into()],
        branch: "r".into(),
        commit: SHA.into(),
        path: "sub/dir".into(),
        package: "p".into(),
        binary: "b".into(),
        args: vec!["-a".into(), "-b".into()],
        sha256: vec![("a.c".into(), "11".into()), ("z.c".into(), "22".into())],
        inputs: vec!["/home/tester/x.h".into()],
        ..Scheduler::default()
    };
    assert_eq!(pins, want);
    let from = |spec: &str| parse_scheduler(spec, home()).unwrap();
    let scp = from(&format!("s=cargo:git@github.com:x/y@{SHA},bin=b"));
    assert_eq!((scp.url.as_str(), scp.repo.as_str(), scp.path.as_str()), ("git@github.com:x/y", "", "."));
    let local = from(&format!("s=cargo:~/repo@{SHA}:sub,bin=b"));
    assert_eq!((local.repo.as_str(), local.url.as_str(), local.path.as_str()), ("/home/tester/repo", "", "sub"));
    // What is no commit's 7 digits or more to the end or to a colon is the
    // name of a folder, and a scheme opens with a letter.
    for named in ["/r@abc", "/r@abcdef1x", "@abcdef1"] {
        let held = from(&format!("s=cargo:{named},bin=b"));
        assert_eq!((held.worktree.as_str(), held.commit.as_str()), (named, ""));
    }
    let odd = from(&format!("s=cargo:1a://h/x@{SHA},bin=b"));
    assert_eq!((odd.repo.as_str(), odd.url.as_str()), ("1a:/h/x", ""));
    let tree = from("s=cargo:./tree//x/,bin=b");
    assert_eq!((tree.worktree.as_str(), tree.commit.as_str()), ("tree/x", ""));
    let binary = from("s=binary:~/sched,obj=~/a.bpf.o,obj=/b.bpf.o,arg=x");
    assert_eq!((binary.binary.as_str(), binary.objects.clone()), ("/home/tester/sched", vec!["/home/tester/a.bpf.o".to_string(), "/b.bpf.o".to_string()]));
    let own = from("s=none,arg=-v,ops=eevdf");
    assert_eq!((own.kind.as_str(), own.args.clone(), own.ops.as_str()), ("none", vec!["-v".to_string()], "eevdf"));
    assert_eq!(parse_scheduler("x=none,bin=b", home()).unwrap_err(), "'x=none,bin=b': unknown option 'bin=b'; known: arg, note, ops");
    assert_eq!(parse_scheduler("x=docker:img", home()).unwrap_err(), "--scheduler 'x=docker:img': kind is cargo, binary or none");
    assert_eq!(parse_scheduler("x=binary:/a,sha256=:ff", home()).unwrap_err(), "'x=binary:/a,sha256=:ff': sha256=':ff' is RELPATH:HEX");
}

#[test]
fn the_command_line_replaces_a_label_in_place_narrows_the_matrix_and_lays_each_run_field_over_the_ticket() {
    let at = fixture("overlaid");
    let text = base().replace("[[scheduler]]", &format!("[[kernel]]\nlabel = \"k2\"\nkind = \"git\"\nurl = \"u\"\nsha = \"{SHA}\"\n[[scheduler]]"))
        + "[[scheduler]]\nlabel = \"s2\"\nkind = \"none\"\n[[expect]]\nkernels = [\"k2\"]\nschedulers = [\"s\", \"s2\"]\nattach = \"ok\"\n[[expect]]\nkernels = [\"k\"]\nphases = \"ok\"\n";
    let t = load_ticket(&written(&at, "t.toml", &text), home()).unwrap();
    let over = Overrides {
        kernels: vec![parse_kernel(&format!("k=git:https://other@{SHA},note=replaced"), home()).unwrap(), parse_kernel(&format!("k3=git:https://e@{SHA}"), home()).unwrap()],
        only_kernels: vec!["k".into(), "k3".into()],
        only_schedulers: vec!["s2".into()],
        reps: Some(3),
        smp: Some(4),
        threads: Some(1),
        mem: Some("2048M".into()),
        phases: Some(vec!["veristat".into(), "attach".into()]),
        stall_s: Some(0),
        ..Overrides::default()
    };
    let o = overlaid(t.clone(), &over).unwrap();
    let kernels: Vec<(&str, &str)> = o.kernels.iter().map(|k| (k.label.as_str(), k.note.as_str())).collect();
    assert_eq!(kernels, [("k", "replaced"), ("k3", "")]);
    assert_eq!(o.schedulers.iter().map(|s| s.label.as_str()).collect::<Vec<_>>(), ["s2"]);
    assert_eq!(o.expects.len(), 1, "the expect naming k2 alone goes with it");
    assert_eq!((o.expects[0].kernels.clone(), o.expects[0].schedulers.clone()), (vec!["k".to_string()], vec!["*".to_string()]));
    assert_eq!((o.run.reps, o.run.smp, o.run.threads, o.run.mem.as_str(), o.run.stall_s), (3, 4, 1, "2048M", 0));
    assert_eq!((o.run.duration, o.run.timeout, o.run.pin_vcpus), (20, 1800, false), "a field not given keeps the ticket's");
    let unknown = Overrides { only_kernels: vec!["nope".into(), "k".into(), "also".into()], ..Overrides::default() };
    assert_eq!(refusal(overlaid(t.clone(), &unknown)), "--only-kernel: unknown labels also and nope; known: k, k2");
    let run = |o: Overrides| refusal(overlaid(t.clone(), &o));
    let known = "veristat, attach, strand, ioflood, idleping, lockblock, affinity, mixed, detach, and where named narrow, offline, flap, widen, stall, sysrq";
    assert_eq!(run(Overrides { phases: Some(Vec::new()), ..Overrides::default() }), format!("run.phases is empty; name at least one of {known}"));
    assert_eq!(run(Overrides { phases: Some(vec!["attach".into(), "warp".into(), "boot".into()]), ..Overrides::default() }), format!("unknown phases boot and warp; known: {known}"));
    // A hotplug phase runs where it is named, and is held to what it needs:
    // A detach for flap to race, a narrow for widen to undo, a second CPU to
    // take offline and, under a scheduler of the ticket's, its attach.
    let named = |phases: &[&str]| Overrides { phases: Some(phases.iter().map(|phase| phase.to_string()).collect()), ..Overrides::default() };
    assert!(!t.run.phases.iter().any(|phase| HOTPLUG_PHASES.contains(&phase.as_str())), "a ticket that names no phase runs none of them");
    // The kernel's own scheduler is attached as it boots, and a matrix of it
    // alone needs no attach.
    for phases in [&["attach", "offline", "detach"][..], &["narrow", "attach", "strand", "detach", "widen"], &["attach", "flap", "detach"], &["narrow", "attach"], &["strand", "offline"]] {
        assert_eq!(overlaid(t.clone(), &named(phases)).unwrap().run.phases, phases);
    }
    assert_eq!(run(named(&["attach", "flap"])), "flap takes a CPU offline and back while the scheduler's detach runs: Add detach");
    assert_eq!(run(named(&["attach", "detach", "widen"])), "widen brings back the CPUs narrow took offline: Add narrow");
    assert_eq!(run(Overrides { smp: Some(1), threads: Some(1), ..named(&["narrow", "attach", "offline", "detach"]) }), "phases narrow, offline take a CPU offline, and run.smp is 1");
    let unattached = Overrides { schedulers: vec![parse_scheduler(&format!("s=cargo:/r@{SHA},bin=b"), home()).unwrap()], ..named(&["offline", "flap", "detach"]) };
    assert_eq!(run(unattached), "phases offline, flap, detach run only under an attached scheduler: Add attach, or a cargo or binary scheduler skips every one of them");
    let gated = Overrides {
        schedulers: vec![parse_scheduler(&format!("s=cargo:/r@{SHA},bin=b"), home()).unwrap()],
        phases: Some(vec!["veristat".into(), "strand".into(), "detach".into()]),
        ..Overrides::default()
    };
    assert_eq!(run(gated), "phases strand, detach run only under an attached scheduler: Add attach, or a cargo or binary scheduler skips every one of them");
    assert_eq!(run(Overrides { stall_s: Some(30), ..Overrides::default() }), "run.stall_s is 0 (off) or at least 60 seconds");
    assert_eq!(overlaid(t.clone(), &Overrides { stall_s: Some(60), ..Overrides::default() }).unwrap().run.stall_s, 60, "the least window is one");
    assert_eq!(run(Overrides { mem: Some("4X".into()), ..Overrides::default() }), "run.mem '4X' is not a size such as 4G or 4096M");
    assert_eq!(run(Overrides { duration: Some(86_401), ..Overrides::default() }), "run.duration 86401 is outside 1..86400 seconds");
    assert_eq!(run(Overrides { numa: Some(-1), ..Overrides::default() }), "run.numa must be at least 1");
    for mem in ["4G", "4096M", "4gib", "512KB", "8", "2iB"] {
        assert!(overlaid(t.clone(), &Overrides { mem: Some(mem.into()), ..Overrides::default() }).is_ok(), "{mem}");
    }
}

#[test]
fn a_ticket_s_sockets_are_its_own_or_one_a_node_and_show_only_where_it_names_them() {
    let read = |run: &str| ticket_of((base() + "[run]\n" + run).as_bytes(), Path::new("/w/t.toml"), home()).unwrap();
    // One a node unless the ticket names them.
    let t = read("smp = 12\nthreads = 2\nnuma = 3\n");
    assert_eq!((t.run.sockets, t.run.socket_count()), (0, 3));
    assert!(!to_toml(&t).contains("sockets"), "a ticket that names none shows none: {}", to_toml(&t));
    // More of them than nodes, each a last-level cache of its own.
    let t = read("smp = 12\nthreads = 2\nsockets = 2\n");
    assert_eq!((t.run.sockets, t.run.socket_count(), t.run.numa), (2, 2, 1));
    assert!(to_toml(&t).contains("smp = 12\nthreads = 2\nsockets = 2\nnuma = 1\n"), "{}", to_toml(&t));
    assert_eq!(ticket_of(shown(&t).as_bytes(), Path::new("/w/t.toml"), home()).unwrap(), t, "the effective ticket is the ticket");
    // The command line lays them over the ticket's, and is held to the same.
    let over = |o: Overrides| overlaid(read("smp = 12\nthreads = 2\n"), &o);
    assert_eq!(over(Overrides { sockets: Some(6), numa: Some(2), ..Overrides::default() }).unwrap().run.socket_count(), 6);
    assert_eq!(refusal(over(Overrides { sockets: Some(4), ..Overrides::default() })), "run.smp 12 is not a multiple of sockets*threads = 8");
    assert_eq!(refusal(over(Overrides { sockets: Some(3), numa: Some(2), ..Overrides::default() })), "run.sockets 3 is not a multiple of run.numa 2: A node holds whole sockets");
}

/// stall and sysrq end the scheduler in detach's place: A ticket names one of
/// the three, after an attach, and stall has a CPU to hold beside the one the
/// guest goes on with.
#[test]
fn a_phase_that_ends_the_scheduler_stands_in_detachs_place() {
    let read = |more: &str| ticket_of((base() + more).as_bytes(), Path::new("/w/t.toml"), home());
    let run = |phases: &str| read(&format!("[run]\nphases = [{phases}]\n"));
    assert!(!read("").unwrap().run.phases.iter().any(|phase| ENDING_PHASES.contains(&phase.as_str())), "a ticket that names no phase runs neither");
    for phases in ["\"attach\", \"stall\"", "\"narrow\", \"attach\", \"strand\", \"offline\", \"sysrq\", \"widen\""] {
        assert_eq!(run(phases).unwrap().run.phases.join("\", \""), phases.trim_matches('"'));
    }
    assert_eq!(refusal(run("\"attach\", \"detach\", \"stall\"")), "phases stall, detach each end the scheduler: Name one of them");
    assert_eq!(refusal(run("\"attach\", \"stall\", \"sysrq\"")), "phases stall, sysrq each end the scheduler: Name one of them");
    let loaded = base().replace("kind = \"none\"", &format!("kind = \"cargo\"\nrepo = \"/r\"\ncommit = \"{SHA}\"\nbinary = \"b\"")) + "[run]\nphases = [\"stall\"]\n";
    assert_eq!(
        refusal(ticket_of(loaded.as_bytes(), Path::new("/w/t.toml"), home())),
        "phases stall run only under an attached scheduler: Add attach, or a cargo or binary scheduler skips every one of them"
    );
    assert_eq!(refusal(read("[run]\nsmp = 1\nthreads = 1\nphases = [\"attach\", \"stall\"]\n")), "stall holds a CPU by a real-time thread, and run.smp is 1");
    // A bench runs ahead of the one that ends its scheduler.
    let benched = read("[run]\nphases = [\"attach\", \"strand\", \"sysrq\"]\n[bench]\nname = \"scale\"\n").unwrap();
    assert_eq!(benched.run.phases, ["attach", "bench", "sysrq"]);
}

#[test]
fn a_ticket_s_hold_on_a_load_is_its_own_seconds_and_shows_only_where_it_names_them() {
    let read = |run: &str| ticket_of((base() + "[run]\n" + run).as_bytes(), Path::new("/w/t.toml"), home());
    let t = read("").unwrap();
    assert!(t.run.attach_hold_s == 0 && !to_toml(&t).contains("attach_hold_s"), "{}", to_toml(&t));
    let t = read("phases = [\"attach\", \"detach\"]\nattach_hold_s = 15\n").unwrap();
    assert!(to_toml(&t).contains("phases = [\"attach\", \"detach\"]\nattach_hold_s = 15\ntimeout = 1800\n"), "{}", to_toml(&t));
    assert_eq!((t.run.attach_hold_s, ticket_of(shown(&t).as_bytes(), Path::new("/w/t.toml"), home()).unwrap()), (15, t.clone()), "the effective ticket is the ticket");
    for (run, held, timeout) in [("attach_hold_s = -1\n", -1, 1800), ("attach_hold_s = 90\ntimeout = 90\n", 90, 90)] {
        assert_eq!(refusal(read(run)), format!("run.attach_hold_s {held} is the seconds a scheduler's load is held still, 0 for none and under run.timeout {timeout}"));
    }
    assert_eq!(refusal(read("phases = [\"veristat\"]\nattach_hold_s = 5\n")), "run.attach_hold_s holds a scheduler's load still in its attach: Add attach");
}

#[test]
fn a_ticket_says_how_long_after_its_attach_a_scheduler_is_put_out() {
    let read = |run: &str| ticket_of((base() + "[run]\n" + run).as_bytes(), Path::new("/w/t.toml"), home());
    let t = read("phases = [\"attach\", \"sysrq\"]\n").unwrap();
    assert!(t.run.sysrq_after_ms == 0 && !to_toml(&t).contains("sysrq_after_ms"), "at once where it says nothing: {}", to_toml(&t));
    let t = read("phases = [\"attach\", \"sysrq\"]\nsysrq_after_ms = 100\n").unwrap();
    assert!(to_toml(&t).contains("phases = [\"attach\", \"sysrq\"]\nsysrq_after_ms = 100\ntimeout = 1800\n"), "{}", to_toml(&t));
    assert_eq!((t.run.sysrq_after_ms, ticket_of(shown(&t).as_bytes(), Path::new("/w/t.toml"), home()).unwrap()), (100, t.clone()), "the effective ticket is the ticket");
    for (ms, timeout) in [(-1, 1800), (90_000, 90), (i64::MAX, 1800)] {
        let run = format!("phases = [\"attach\", \"sysrq\"]\nsysrq_after_ms = {ms}\ntimeout = {timeout}\n");
        assert_eq!(refusal(read(&run)), format!("run.sysrq_after_ms {ms} is the ms from a scheduler's attach to its SysRq-S, 0 for at once and under run.timeout {timeout} s"));
    }
    assert!(read("phases = [\"attach\", \"sysrq\"]\nsysrq_after_ms = 89999\ntimeout = 90\n").is_ok());
    assert_eq!(refusal(read("phases = [\"attach\", \"detach\"]\nsysrq_after_ms = 10\n")), "run.sysrq_after_ms is when the phase sysrq sends SysRq-S: Add sysrq");
}

#[test]
fn a_ticket_says_how_a_scheduler_s_program_ends_by_status_or_signal() {
    let read = |exit: &str| ticket_of((base() + "[[expect]]\nattach = \"ok\"\n[[expect]]\nschedulers = [\"s\"]\nexit = " + exit + "\n").as_bytes(), Path::new("/w/t.toml"), home());
    let t = read("\"nonzero\"").unwrap();
    let e = t.expectation("k", "s");
    assert_eq!((e.attach.as_str(), e.exit.as_str()), ("ok", "nonzero"), "laid over the one before it field by field");
    assert!(to_toml(&t).ends_with("schedulers = [\"s\"]\nexit = \"nonzero\"\n"), "{}", to_toml(&t));
    assert_eq!(ticket_of(shown(&t).as_bytes(), Path::new("/w/t.toml"), home()).unwrap(), t);
    // The table of merged expectations has a column for it, and only here.
    let header = |t: &Ticket| shown(t).lines().find(|line| line.starts_with("# kernel ")).expect("the table's header").to_string();
    assert!(header(&t).ends_with("detach  exit") && shown(&t).ends_with("-       nonzero\n"), "{}", shown(&t));
    assert!(header(&ticket_of(base().as_bytes(), Path::new("/w/t.toml"), home()).unwrap()).ends_with("detach"));

    // nonzero is a status of the program's own and no signal, and any other
    // word is the end it names.
    let ends = |exit: &str, got: &str| read(&format!("\"{exit}\"")).unwrap().expectation("k", "s").exited(got);
    for (exit, held, not) in [("nonzero", &["1", "101", "255"][..], &["0", "sig6", "running", ""][..]), ("0", &["0"], &["1", "sig2", ""]), ("3", &["3"], &["0", "1", "sig3"]), ("sig6", &["sig6"], &["6", "sig9", "1"])] {
        assert!(held.iter().all(|got| ends(exit, got)) && !not.iter().any(|got| ends(exit, got)), "{exit}");
    }
    for word in ["zero", "fail", "-1", "256", "+1", "01", "sig", "sig0", "SIGABRT", " 0"] {
        assert_eq!(refusal(read(&format!("\"{word}\""))), format!("expect.exit '{word}' is how a scheduler's program ends: 0, nonzero, another status or a signal such as sig6"));
    }
    assert!(read("1").is_err(), "a status is written as text, as every field of an expectation is");
}

#[test]
fn a_ticket_s_bench_stands_in_the_load_phases_place_and_is_held_to_its_rules() {
    let b = base();
    let read = |more: &str| ticket_of((b.clone() + more).as_bytes(), Path::new("/w/t.toml"), home());
    // A [bench] table, a list field taking one word: Its phase stands where
    // the six load phases did, ahead of whatever follows them.
    let t = read("[bench]\nname = \"scale\"\ncells = [\"ipc\", \"burst\"]\niterations = 3\nprobes = \"storm\"\nmaps = [\"knobs.slice_ns\", \"domain_of\"]\n").expect("a ticket with a bench");
    let maps = vec!["knobs.slice_ns".to_string(), "domain_of".to_string()];
    assert_eq!(t.bench, Some(TicketBench { name: "scale".into(), cells: vec!["ipc".into(), "burst".into()], iterations: 3, probes: vec!["storm".into()], maps: maps.clone(), trace: true }));
    assert_eq!(t.run.phases, ["veristat", "attach", "bench", "detach"]);
    let phased = |phases: &str| read(&format!("[run]\nphases = [{phases}]\n[bench]\nname = \"scale\"\n")).unwrap().run.phases;
    assert_eq!(phased("\"narrow\", \"attach\", \"strand\", \"mixed\", \"offline\", \"flap\", \"detach\", \"widen\""), ["narrow", "attach", "bench", "offline", "flap", "detach", "widen"]);
    assert_eq!(phased("\"veristat\", \"attach\""), ["veristat", "attach", "bench"], "with nothing after the loads it runs last");
    assert_eq!(phased("\"attach\", \"detach\", \"bench\""), ["attach", "bench", "detach"], "and named out of its place it is put in it");
    // A bare table but for its name runs the bench's own cells and
    // iterations with each draw recorded, and a file's path may open with ~.
    let t2 = read("[bench]\nname = \"~/b/scale.toml\"\ntrace = false\n").unwrap();
    assert_eq!(t2.bench, Some(TicketBench { name: format!("{HOME}/b/scale.toml"), cells: Vec::new(), iterations: 0, probes: Vec::new(), maps: Vec::new(), trace: false }));

    // The effective ticket says the bench after its run, and is the ticket.
    let text = to_toml(&t);
    assert!(text.contains("scratch = { fs = \"ext4\", iops = 0 }\n\n[bench]\nname = \"scale\"\ncells = [\"ipc\", \"burst\"]\niterations = 3\nprobes = [\"storm\"]\nmaps = [\"knobs.slice_ns\", \"domain_of\"]\ntrace = true\n\n[[kernel]]\n"), "{text}");
    assert_eq!(read_back(&t), t);
    assert_eq!(read_back(&t2), t2);
    assert!(!to_toml(&read("").unwrap()).contains("bench"), "a ticket that names none says none");

    // What a file's bench may not be.
    let bench = |table: &str| refusal(read(&format!("[bench]\n{table}\n")));
    assert_eq!(bench("name = \"\""), "bench.name is one of PRISM's benches by its name, or a bench file's path");
    assert_eq!(bench("cells = [\"ipc\"]"), "bench.name is one of PRISM's benches by its name, or a bench file's path");
    assert_eq!(bench("name = \"scale\"\nzeta = 1"), "[bench] holds a key no ticket has, zeta: Its keys are name, cells, iterations, probes, maps, trace");
    assert_eq!(bench("name = \"scale\"\niterations = \"3\""), "[bench] iterations = \"3\": write it as a whole number");
    assert_eq!(bench("name = \"scale\"\ncells = [\"a b\"]"), "bench.cells 'a b': A cell is named by one word");
    assert_eq!(bench("name = \"scale\"\ncells = [\"a,b\"]"), "bench.cells 'a,b': A cell is named by one word");
    assert_eq!(bench("name = \"scale\"\nprobes = [\"\"]"), "bench.probes '': A probe set is named by one word");
    assert_eq!(bench("name = \"scale\"\nmaps = [\"knobs slice_ns\"]"), "bench.maps 'knobs slice_ns': A map's field is named by one word, MAP or MAP.FIELD");
    // The maps a run reads are read over its timed runs too, so a ticket
    // that records no draw may still name them.
    assert_eq!(read("[bench]\nname = \"scale\"\ntrace = false\nmaps = \"knobs.slice_ns\"\n").unwrap().bench.unwrap().maps, ["knobs.slice_ns"]);
    assert_eq!(bench("name = \"scale\"\niterations = -1"), "bench.iterations -1 is the timed runs of each cell, or 0 for the bench's own");
    assert_eq!(bench("name = \"scale\"\ntrace = false\nprobes = [\"dsq\"]"), "bench.probes arms the recorded draws, which trace = false takes away");
    assert_eq!(refusal(read("[run]\nreps = 2\n[bench]\nname = \"scale\"\n")), "a ticket's bench runs every iteration of a cell in one boot, and run.reps is 2: Give the runs as bench.iterations");
    assert_eq!(refusal(read("[run]\nphases = [\"attach\", \"bench\", \"detach\"]\n")), "bench is the phase a ticket's bench runs in, and this ticket names no bench: Add --bench NAME or a [bench]");
    // A scheduler the ticket loads is attached ahead of the bench.
    let loaded = b.replace("kind = \"none\"", "kind = \"binary\"\nbinary = \"/w/sched\"") + "[run]\nphases = [\"veristat\", \"detach\"]\n[bench]\nname = \"scale\"\n";
    assert_eq!(refusal(ticket_of(loaded.as_bytes(), Path::new("/w/t.toml"), home())), "phases bench, detach run only under an attached scheduler: Add attach, or a cargo or binary scheduler skips every one of them");
    // A ticket made by hand is held to the phases a read one is given.
    let by_hand = |phases: &[&str]| refusal(validate_ticket(Ticket { run: prism_vm::TicketRun { phases: phases.iter().map(|phase| phase.to_string()).collect(), ..t.run.clone() }, ..t.clone() }));
    assert_eq!(by_hand(&["attach", "detach"]), "a ticket's bench runs in its bench phase, which run.phases does not name");
    assert_eq!(by_hand(&["attach", "bench", "mixed", "detach"]), "a ticket's bench runs in the load phases' place, and run.phases names mixed");

    // The command line names a bench where the ticket has none, renames the
    // ticket's, and lays each of its fields over it.
    let plain = read("[run]\nphases = [\"attach\", \"strand\", \"ioflood\", \"detach\"]\n").unwrap();
    assert_eq!(plain.run.phases, ["attach", "strand", "ioflood", "detach"], "a ticket with no bench runs the loads it names");
    let named = overlaid(plain.clone(), &Overrides { bench: Some("fork_thread".into()), ..Overrides::default() }).unwrap();
    assert_eq!(named.bench, Some(TicketBench { name: "fork_thread".into(), cells: Vec::new(), iterations: 0, probes: Vec::new(), maps: Vec::new(), trace: true }));
    assert_eq!(named.run.phases, ["attach", "bench", "detach"]);
    let over = Overrides { bench: Some("other".into()), bench_cells: Some(vec!["thread_g24".into()]), bench_iterations: Some(5), bench_probes: Some(vec!["storm".into(), "dsq".into()]), ..Overrides::default() };
    assert_eq!(overlaid(t.clone(), &over).unwrap().bench, Some(TicketBench { name: "other".into(), cells: vec!["thread_g24".into()], iterations: 5, probes: vec!["storm".into(), "dsq".into()], maps, trace: true }));
    let remapped = overlaid(t.clone(), &Overrides { bench_maps: Some(vec!["ring".into()]), ..Overrides::default() }).unwrap();
    assert_eq!(remapped.bench.unwrap().maps, ["ring"], "the command line's maps stand in the ticket's place");
    let untraced = overlaid(t2.clone(), &Overrides { bench_cells: Some(Vec::new()), ..Overrides::default() }).unwrap();
    assert_eq!((untraced.bench.as_ref().unwrap().trace, untraced.run.phases.join(",")), (false, "veristat,attach,bench,detach".to_string()), "a field not given keeps the ticket's");
    assert!(!overlaid(t.clone(), &Overrides { bench_trace: Some(false), bench_probes: Some(Vec::new()), ..Overrides::default() }).unwrap().bench.unwrap().trace);
    assert_eq!(refusal(overlaid(t.clone(), &Overrides { bench_trace: Some(false), ..Overrides::default() })), "bench.probes arms the recorded draws, which trace = false takes away");
    assert_eq!(refusal(overlaid(t.clone(), &Overrides { reps: Some(3), ..Overrides::default() })), "a ticket's bench runs every iteration of a cell in one boot, and run.reps is 3: Give the runs as bench.iterations");
    // A bench's own option, with no bench for it to be of.
    for (flag, o) in [
        ("--cells", Overrides { bench_cells: Some(vec!["ipc".into()]), ..Overrides::default() }),
        ("--iterations", Overrides { bench_iterations: Some(2), ..Overrides::default() }),
        ("--probes", Overrides { bench_probes: Some(vec!["dsq".into()]), ..Overrides::default() }),
        ("--maps", Overrides { bench_maps: Some(vec!["ring".into()]), ..Overrides::default() }),
        ("--no-trace", Overrides { bench_trace: Some(false), ..Overrides::default() }),
    ] {
        assert_eq!(refusal(overlaid(plain.clone(), &o)), format!("{flag} goes with a ticket's bench, and this ticket names none: Add --bench NAME"));
    }
}

/// The effective ticket of `t`, read as the ticket it is.
fn read_back(t: &Ticket) -> Ticket {
    ticket_of(shown(t).as_bytes(), Path::new(&t.source), home()).expect("the effective ticket reads")
}

#[test]
fn a_ticket_loads_whatever_the_box_holds_of_it_and_a_narrowed_matrix_is_held_to_its_own_files_alone() {
    let at = fixture("narrowed");
    let image = written(&at, "vmlinuz", "");
    let binary = written(&at, "sched", "");
    let gone = at.join("gone");
    let text = format!(
        "[ticket]\nid = \"t\"\n\
         [[kernel]]\nlabel = \"here\"\nkind = \"image\"\nimage = \"{image}\"\n\
         [[kernel]]\nlabel = \"gone\"\nkind = \"image\"\nimage = \"{gone}/vmlinuz\"\n\
         [[kernel]]\nlabel = \"bare\"\nkind = \"image\"\nimage = \"{image}\"\nmodules = \"{gone}/modules\"\n\
         [[scheduler]]\nlabel = \"s\"\nkind = \"binary\"\nbinary = \"{binary}\"\n\
         [[scheduler]]\nlabel = \"lost\"\nkind = \"binary\"\nbinary = \"{gone}/sched\"\n",
        image = image.display(),
        gone = gone.display(),
        binary = binary.display(),
    );
    let path = written(&at, "t.toml", &text);
    // One read serves both questions asked of a file: Whether it is a
    // ticket, and the ticket it is.
    let bytes = read_ticket(&path).expect("the file reads");
    assert!(is_ticket(&bytes), "a [ticket] table makes a ticket");
    for other in [&b"name = \"g\"\n[image]\n"[..], b"ticket = 5\n", b"[ticket\n", &[0xff, 0xfe]] {
        assert!(!is_ticket(other), "{}", String::from_utf8_lossy(other));
    }
    // A ticket's own words are all its loading holds it to. What the box
    // holds of it is asked once the matrix is narrowed, of what is left.
    let t = ticket_of(&bytes, &path, home()).expect("a ticket loads whatever the box holds of it");
    assert_eq!(load_ticket(&path, home()).unwrap(), t);
    let only = |kernels: &[&str], schedulers: &[&str]| Overrides {
        only_kernels: kernels.iter().map(|k| k.to_string()).collect(),
        only_schedulers: schedulers.iter().map(|s| s.to_string()).collect(),
        ..Overrides::default()
    };
    assert_eq!(refusal(overlaid(t.clone(), &Overrides::default())), format!("kernel gone: image '{}/vmlinuz' not found", gone.display()));
    // An update takes a kernel's files with it, and what stands there since
    // is named.
    fs::create_dir_all(at.join("newer")).unwrap();
    written(&at.join("newer"), "vmlinuz", "");
    assert_eq!(
        refusal(overlaid(t.clone(), &Overrides::default())),
        format!("kernel gone: image '{}/vmlinuz' not found: {} holds newer, as an update leaves it until a reboot", gone.display(), at.display())
    );
    assert_eq!(refusal(overlaid(t.clone(), &only(&["here", "bare"], &["s"]))), format!("kernel bare: modules '{}/modules' not a directory", gone.display()));
    // A scheduler's program that is not there breaks no rule of the ticket:
    // It is still to be built, and named as what the box lacks.
    let unbuilt = overlaid(t.clone(), &only(&["here"], &[])).expect("a ticket is sound whose program is still to be built");
    assert_eq!(prism_vm::unbuilt(&unbuilt), [format!("scheduler lost: binary '{}/sched' not found", gone.display())]);
    let left = overlaid(t.clone(), &only(&["here"], &["s"])).expect("what the narrowing leaves out is not looked for");
    assert_eq!((left.kernels.len(), left.kernels[0].label.as_str(), left.schedulers.len(), left.schedulers[0].label.as_str()), (1, "here", 1, "s"));
    assert!(prism_vm::unbuilt(&left).is_empty());
    // A kernel the command line replaces is looked for where it is now.
    let replaced = Overrides { kernels: vec![parse_kernel(&format!("gone=image:{}", image.display()), home()).unwrap()], ..only(&["here", "gone"], &["s"]) };
    assert_eq!(overlaid(t.clone(), &replaced).expect("the replaced kernel's image is here").kernels.len(), 2);
    // An image kernel that names no image breaks a rule of the ticket's own.
    let unnamed = written(&at, "unnamed.toml", &text.replace(&format!("image = \"{}/vmlinuz\"\n", gone.display()), ""));
    assert_eq!(refusal(load_ticket(&unnamed, home())), "kernel gone: image '' not found");
}

/// A package puts a kernel's image beside its modules or in /boot, and a box
/// that has it in both is read from the first.
#[test]
fn an_installed_kernel_is_found_beside_its_modules_or_in_boot() {
    let root = fixture("installed");
    let (beside, boot) = (root.join("usr/lib/modules/7.4.0-x/vmlinuz"), root.join("boot/vmlinuz-7.4.0-x"));
    let found = || prism_vm::installed(&root, "7.4.0-x");
    let at = |image: &Path| (image.display().to_string(), root.join("usr/lib/modules/7.4.0-x").display().to_string());
    assert_eq!(found(), at(&beside), "one that is nowhere is looked for where a package puts it");
    for image in [&boot, &beside] {
        fs::create_dir_all(image.parent().unwrap()).unwrap();
        fs::write(image, "").unwrap();
        assert_eq!(found(), at(image));
    }
}

#[test]
fn a_ticket_names_the_kernel_the_box_runs_and_its_effective_form_the_files_of_it() {
    let at = fixture("running");
    let release = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap();
    let modules = format!("/usr/lib/modules/{}", release.trim());
    let text = |more: &str| format!("[ticket]\nid = \"t\"\n[[kernel]]\nlabel = \"host\"\nkind = \"running\"\nnote = \"n\"\n{more}[[scheduler]]\nlabel = \"s\"\nkind = \"none\"\n");
    let t = load_ticket(&written(&at, "t.toml", &text("")), home()).unwrap();
    let host = &t.kernels[0];
    assert_eq!((host.label.as_str(), host.kind.as_str(), host.modules.as_str(), host.note.as_str()), ("host", "image", modules.as_str(), "n"));
    assert!([format!("{modules}/vmlinuz"), format!("/boot/vmlinuz-{}", release.trim())].contains(&host.image), "{}", host.image);
    assert_eq!(&parse_kernel("host=running,note=n", home()).unwrap(), host, "the command line names it alike");
    let effective = to_toml(&t);
    assert!(effective.contains(&format!("kind = \"image\"\ncc = \"gcc\"\nimage = \"{}\"\nmodules = \"{modules}\"\n", host.image)), "{effective}");
    for (more, key) in [("image = \"/x\"\n", "image"), ("sha = \"0\"\n", "sha"), ("config = [\"CONFIG_X=y\"]\n", "config")] {
        let refused = refusal(load_ticket(&written(&at, "more.toml", &text(more)), home()));
        assert_eq!(refused, format!("kernel host: running is the kernel this box runs, found by its release, and takes no {key}"));
    }
}

#[test]
fn the_effective_ticket_escapes_what_toml_must_and_reads_back_as_the_same_ticket() {
    let at = fixture("effective");
    let image = written(&at, "vmlinuz", "");
    let binary = written(&at, "sched", "");
    let over = Overrides {
        kernels: vec![
            parse_kernel(&format!("a=git:https://e@{SHA}#main,mirror=https://m,config=CONFIG_X=y,env=V=1,note=x\u{1}y\u{7f}z\tw"), home()).unwrap(),
            parse_kernel(&format!("b=image:{}", image.display()), home()).unwrap(),
        ],
        schedulers: vec![
            parse_scheduler(&format!("s=binary:{},obj=/o.bpf.o,arg=--x,sha256=z:2,sha256=a:1,ops=q", binary.display()), home()).unwrap(),
            parse_scheduler(&format!("c=cargo:~/r@{SHA}:sub,bin=b,input=~/h"), home()).unwrap(),
        ],
        ..Overrides::default()
    };
    let mut t = overlaid(Ticket::new("id \"q\" \\ back"), &over).unwrap();
    t.expects = vec![Expect { kernels: vec!["a".into()], fail_progs: vec!["p".into()], veristat: "failure".into(), ..Expect::default() }];
    t.run.append = "nohz_full=1-11 dyndbg=\"file a.c +p\"".into();
    t.run.scratch_iops = 50;
    let text = to_toml(&t);
    assert!(text.contains("pin_vcpus = false\nappend = \"nohz_full=1-11 dyndbg=\\\"file a.c +p\\\"\"\nscratch = { fs = \"ext4\", iops = 50 }\n\n[[kernel]]\n"), "{text}");
    assert!(text.starts_with("[ticket]\nid = \"id \\\"q\\\" \\\\ back\"\nurl = \"\"\ntitle = \"\"\n# source = cli\n\n[run]\n"), "{text}");
    assert!(text.contains("note = \"x\\u0001y\\u007fz\\tw\"\n"), "{text}");
    assert!(text.contains("[[scheduler]]\nlabel = \"s\"\nkind = \"binary\"\npath = \".\"\n"), "{text}");
    assert!(text.contains("ops = \"q\"\n[scheduler.sha256]\n\"a\" = \"1\"\n\"z\" = \"2\"\n"), "{text}");
    let back = load_ticket(&written(&at, "back.toml", &shown(&t)), home()).expect("the effective ticket loads");
    assert_eq!(Ticket { source: t.source.clone(), ..back }, t);
}

#[test]
fn a_slug_names_a_run_directory() {
    assert_eq!(slug("sched-ext/scx#3966"), "sched-ext-scx-3966");
    assert_eq!(slug("a  b__c.d"), "a-b__c.d");
    assert_eq!(slug("/#/"), "x");
}
