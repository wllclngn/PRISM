//! What is named of a traced suite: What a step was seen to do with files and
//! no project's file says.

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use common::parsed;
use prism_suite::graph::{self, Suite};
use prism_suite::trace::{Finding, Shared, findings, undeclared};

/// Projects under /work, each a name and its steps, each step a name and the
/// rest of its words.
fn suite(projects: &[(&str, &[(&str, &str)])]) -> Suite {
    let read: Vec<_> = projects
        .iter()
        .map(|(name, steps)| {
            let steps: String = steps.iter().map(|(step, more)| format!("[[step]]\nname = \"{step}\"\nlimit = \"1m\"\n{}{more}\n", if more.contains("run = ") { "" } else { "run = [\"true\"]\n" })).collect();
            let read = parsed(name, &format!("project = \"{name}\"\n{steps}"));
            assert_eq!(read.faults, Vec::<String>::new());
            read
        })
        .collect();
    let (suite, faults) = graph::joined(&read);
    assert_eq!(faults, Vec::<String>::new());
    suite
}

fn shared(by: usize, wrote: usize, file: &str) -> Shared {
    Shared { by, wrote, file: file.into() }
}

fn files(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// What is found of `suite` where each step read what `read` has for it, in
/// the steps' order.
fn seen(suite: &Suite, read: &[&[&str]], reads: &[Shared], writes: &[Shared]) -> Vec<Finding> {
    let read: Vec<BTreeSet<String>> = read.iter().map(|names| files(names).into_iter().collect()).collect();
    let traced: BTreeMap<usize, &BTreeSet<String>> = read.iter().enumerate().collect();
    findings(suite, &traced, reads, writes)
}

/// The case this is for: A step reads what another project's step builds and
/// its file says no word of going after it. Naming the file is no order, and
/// going after the step at any depth is.
#[test]
fn a_step_that_reads_what_another_writes_with_no_order_between_them_is_named() {
    const LIB: &str = "/work/montauk/build/lib.a";
    let montauk: (&str, &[(&str, &str)]) = ("montauk", &[("unit", "")]);
    let named = "needs = { paths = [\"{beside}/montauk/build/lib.a\"] }";
    let of = |configure: &str| suite(&[montauk, ("muemacs", &[("configure", configure), ("build", "after = [\"configure\"]")])]);
    let met = [shared(1, 0, LIB), shared(2, 0, LIB), shared(2, 1, "/tmp/build/Makefile")];
    let read: [&[&str]; 3] = [&[], &[LIB], &[LIB, "/tmp/build/Makefile"]];

    let unsaid = |step: usize| Finding::Unsaid { step, wrote: 0, files: files(&[LIB]) };
    let bare = of("");
    assert_eq!(seen(&bare, &read, &met, &[]), [unsaid(1), unsaid(2)]);
    assert_eq!(seen(&of(named), &read, &met, &[]), [unsaid(1), unsaid(2)], "it is named, and no order is");
    assert_eq!(unsaid(1).said(&bare), format!("UNSAID: muemacs:configure reads a file that montauk:unit writes, and neither goes after the other: {LIB}"));
    assert_eq!(seen(&of("after = [\"montauk:unit\"]"), &read, &met, &[]), []);
}

/// With the other project's steps not in the run, or not its writers, a file
/// of its tree is a lean where nothing the step names lies there.
#[test]
fn a_step_that_reads_another_projects_files_names_that_project() {
    const SPEC: &str = "/work/montauk/src/a.h";
    let read: [&[&str]; 1] = [&[SPEC, "/work/montauk/src/b.h", "/work/x/own.c", "/work/x/../x/own.h", "/usr/include/stdio.h", "/work/README"]];
    let beside = Finding::Beside { step: 0, whose: "/work/montauk".into(), files: files(&[SPEC, "/work/montauk/src/b.h"]) };
    let of = |more: &str| suite(&[("x", &[("a", more)])]);
    assert_eq!(seen(&of(""), &read, &[], &[]), std::slice::from_ref(&beside));
    assert_eq!(beside.said(&of("")), format!("BESIDE: x:a reads 2 files of /work/montauk, which its file never names: {SPEC} and 1 more"));
    // Named by what it needs, by its command, by a word with a path in it,
    // by what it starts with and by a guest's file.
    for said in [
        "needs = { paths = [\"{beside}/montauk/build\"] }",
        "run = [\"make\", \"-C\", \"../montauk\"]",
        "run = [\"cmake\", \"-DLIB=/work/montauk/build\"]",
        "env = { LIB = \"../montauk/build\" }",
        "needs = { guests = [\"../montauk/tests/guest.toml\"] }",
    ] {
        assert_eq!(seen(&of(said), &read, &[], &[]), [], "{said}");
    }
    assert_eq!(seen(&of("env = { LIB = \"../montauk-old/build\" }"), &read, &[], &[]), [beside], "a name that only begins like it");
    // Going after a step of the project's is a word on it as well.
    let both = suite(&[("montauk", &[("unit", "")]), ("x", &[("a", "after = [\"montauk:unit\"]")])]);
    assert_eq!(seen(&both, &[&[], read[0]], &[], &[]), [Finding::Unused { step: 1, lean: 0 }]);
}

/// Steps that write one file with no order among them are one finding a
/// folder, however many they are, and what each of them reads of its own
/// writing there is no lean.
#[test]
fn steps_that_write_one_file_in_no_order_are_named_together() {
    let three = suite(&[("a", &[("one", ""), ("two", "after = [\"one\"]")]), ("b", &[("one", "")]), ("c", &[("one", "")])]);
    const CACHE: &str = "/home/u/.cargo/cache";
    let both = |by: usize, wrote: usize| [shared(by, wrote, CACHE), shared(wrote, by, CACHE)];
    // a:one and a:two write it in an order of their own.
    let writes: Vec<Shared> = [both(0, 1), both(0, 2), both(2, 3)].concat();
    let reads = [shared(2, 0, CACHE), shared(3, 0, CACHE)];
    let found = seen(&three, &[&[], &[], &[CACHE], &[CACHE]], &reads, &writes);
    // c:one read it and wrote it, as b:one did.
    assert_eq!(found, [Finding::Both { steps: vec![0, 2, 3], folder: "/home/u/.cargo".into(), files: files(&[CACHE]) }]);
    assert_eq!(found[0].said(&three), format!("BOTH: a:one, b:one and c:one write a file in /home/u/.cargo in no order: {CACHE}"));
}

/// A step that goes after another and read nothing it wrote is a note alone:
/// An order can have a reason no file shows.
#[test]
fn an_order_no_file_shows_is_a_note() {
    let chain = suite(&[("x", &[("build", ""), ("test", "after = [\"build\"]"), ("lint", "after = [\"build\", \"test\"]")])]);
    let found = seen(&chain, &[&[], &["/work/x/out"], &[]], &[shared(1, 0, "/work/x/out")], &[]);
    assert_eq!(found, [Finding::Unused { step: 2, lean: 0 }, Finding::Unused { step: 2, lean: 1 }]);
    assert_eq!((found[0].missing(), found[0].said(&chain)), (false, "UNUSED: x:lint goes after x:build and read nothing it wrote".into()));
    assert!(Finding::Unsaid { step: 0, wrote: 1, files: vec![] }.missing());
    // One that was not seen has no word on it.
    let read = BTreeSet::new();
    assert_eq!(prism_suite::trace::findings(&chain, &BTreeMap::from([(2, &read)]), &[], &[]), []);
}

#[test]
fn an_order_holds_at_any_depth() {
    let chain = suite(&[("x", &[("a", ""), ("b", "after = [\"a\"]"), ("c", "after = [\"b\"]"), ("d", "")])]);
    let follows: Vec<(usize, usize)> = (0..4).flat_map(|at| (0..4).map(move |lean| (at, lean))).filter(|(at, lean)| chain.follows(*at, *lean)).collect();
    assert_eq!(follows, [(1, 0), (2, 0), (2, 1)]);
}

/// A file a step leaves in a folder projects build in is named by the path
/// right under it, where neither the project's file declares it nor the
/// project's tree or PRISM's own folder holds it.
#[test]
fn a_step_that_leaves_files_its_project_does_not_declare_is_named() {
    let roots = ["/tmp", "/home/u/.cache"].map(PathBuf::from);
    let own = ["/tmp/prism", "/home/u/.cache/prism"].map(PathBuf::from);
    let read = parsed("x", "project = \"x\"\nwrites = { \"/tmp/x-*\" = \"build\", \"~/.cache/x\" = false }\n[[step]]\nname = \"build\"\nrun = [\"true\"]\nlimit = \"1m\"\n");
    let (suite, faults) = graph::joined(&[read]);
    assert_eq!(faults, Vec::<String>::new());
    let left = |names: &[&str]| undeclared(&suite, 0, &files(names).into_iter().collect(), &roots, &own);
    assert_eq!(left(&["/tmp/x-build/a.o", "/tmp/x-notes", "/home/u/.cache/x/log", "/work/x/own.o", "/tmp/prism/run.log", "/home/u/.cache/prism/vm/image", "/var/lib/x"]), []);
    let (built, alone) = (files(&["/tmp/xbuild/a.o", "/tmp/xbuild/b/c.o"]), files(&["/home/u/.cache/xlog"]));
    let found = left(&["/tmp/xbuild/a.o", "/tmp/xbuild/b/c.o", "/home/u/.cache/xlog"]);
    assert_eq!(found, [Finding::Undeclared { step: 0, at: "/home/u/.cache/xlog".into(), files: alone }, Finding::Undeclared { step: 0, at: "/tmp/xbuild".into(), files: built }]);
    assert!(found.iter().all(Finding::missing));
    assert_eq!(found[1].said(&suite), "UNDECLARED: x:build leaves 2 files at /tmp/xbuild, which its file does not declare under writes: /tmp/xbuild/a.o and 1 more");
}
