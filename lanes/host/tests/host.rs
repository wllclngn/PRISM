#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::path::{Path, PathBuf};

use common::{as_helper, fixture, role};
use prism_core::{guard, journal};
use prism_host::{Cpus, Governors, Shape, core_counts, cpu_model, parse_list};

/// A run that takes a width of three CPUs in the tree under the case's
/// directory and exits by the guard: With the width still its own, or with
/// the width dropped and cpu4 taken by hand after it.
#[test]
fn helper() {
    journal::stand_watch();
    let Some(role) = role() else { return };
    let dir = PathBuf::from(std::env::var_os("PRISM_TEST_DIR").expect("the helper's directory"));
    let _guard = guard::install();
    let width = Cpus::at(dir.join("cpu")).width(3).unwrap();
    match role.as_str() {
        "holds" => {}
        "drops" => {
            drop(width);
            fs::write(dir.join("cpu/cpu4/online"), "0\n").unwrap();
        }
        other => panic!("unknown role {other}"),
    }
    guard::exit(0);
}

/// A CPU tree as the kernel lays it out: cpu0 has no online file, the rest
/// start online.
fn fake_cpus(dir: &Path, count: u32) -> Cpus {
    let last = count - 1;
    fs::write(dir.join("possible"), format!("0-{last}\n")).unwrap();
    fs::write(dir.join("online"), format!("0-{last}\n")).unwrap();
    fs::create_dir_all(dir.join("cpu0")).unwrap();
    for cpu in 1..count {
        fs::create_dir_all(dir.join(format!("cpu{cpu}"))).unwrap();
        fs::write(dir.join(format!("cpu{cpu}/online")), "1\n").unwrap();
    }
    Cpus::at(dir)
}

fn online_files(dir: &Path, count: u32) -> Vec<String> {
    (1..count).map(|cpu| fs::read_to_string(dir.join(format!("cpu{cpu}/online"))).unwrap().trim().to_string()).collect()
}

#[test]
fn kernel_lists_parse_in_order() {
    assert_eq!(parse_list("0-3,8,10-11\n"), vec![0, 1, 2, 3, 8, 10, 11]);
    assert_eq!(parse_list(" 5 "), vec![5]);
    assert_eq!(parse_list(""), Vec::<u32>::new());
    assert_eq!(parse_list("0-1,x,3-y,4"), vec![0, 1, 4]);
}

#[test]
fn a_cpu_s_model_is_the_first_its_kernel_names() {
    let x86 = "processor\t: 0\nvendor_id\t: AuthenticAMD\nmodel\t\t: 33\nmodel name\t: AMD Ryzen 5 5600X 6-Core Processor\nstepping\t: 2\n\nprocessor\t: 1\nmodel name\t: Another One\n";
    assert_eq!(cpu_model(x86).as_deref(), Some("AMD Ryzen 5 5600X 6-Core Processor"));
    // A kernel that names each CPU by its parts names no model.
    let parts = "processor\t: 0\nBogoMIPS\t: 48.00\nCPU implementer\t: 0x41\nCPU part\t: 0xd0b\n";
    assert_eq!(cpu_model(parts), None);
    assert_eq!(cpu_model("model name\t:\n"), None);
    assert_eq!(cpu_model(""), None);
}

#[test]
fn a_sweep_runs_at_each_power_of_two_and_the_whole_box() {
    assert_eq!(core_counts(12), vec![2, 4, 8, 12]);
    assert_eq!(core_counts(16), vec![2, 4, 8, 16]);
    assert_eq!(core_counts(1), vec![1]);
    assert_eq!(core_counts(128), vec![2, 4, 8, 16, 32, 64, 128]);
}

#[test]
fn a_cpu_without_an_online_file_reads_from_the_kernel_list() {
    let dir = fixture("cpus-read");
    let cpus = fake_cpus(&dir, 4);
    assert_eq!(cpus.possible().unwrap(), vec![0, 1, 2, 3]);
    assert!(cpus.is_online(0));
    fs::write(dir.join("cpu2/online"), "0\n").unwrap();
    assert!(!cpus.is_online(2));
    fs::write(dir.join("online"), "1-3\n").unwrap();
    assert!(!cpus.is_online(0), "the list is read when there is no file");
}

#[test]
fn a_width_takes_the_cpus_past_it_and_puts_back_only_those() {
    let dir = fixture("cpus-width");
    let cpus = fake_cpus(&dir, 6);
    fs::write(dir.join("cpu3/online"), "0\n").unwrap();
    let width = cpus.width(2).unwrap();
    assert_eq!(online_files(&dir, 6), vec!["1", "0", "0", "0", "0"]);
    width.restore();
    assert_eq!(online_files(&dir, 6), vec!["1", "1", "0", "1", "1"], "cpu3 stays as it was found");
}

#[test]
fn a_dropped_width_puts_its_cpus_back_and_leaves_the_guard() {
    let dir = fixture("cpus-drop");
    let cpus = fake_cpus(&dir, 5);
    {
        let _width = cpus.width(3).unwrap();
        assert_eq!(online_files(&dir, 5), vec!["1", "1", "0", "0"]);
    }
    assert_eq!(online_files(&dir, 5), vec!["1", "1", "1", "1"]);

    // The guard has a width for as long as the run does: A run that exits
    // with one leaves every CPU online, and one that dropped its own leaves
    // a CPU taken since as it stands.
    let top = fixture("cpus-exit");
    let tree = top.join("cpu");
    fs::create_dir_all(&tree).unwrap();
    fake_cpus(&tree, 5);
    let run = |role: &str| as_helper(role).env("PRISM_TEST_DIR", &top).env("XDG_RUNTIME_DIR", &top).output().unwrap();
    assert!(run("holds").status.success());
    assert_eq!(online_files(&tree, 5), vec!["1", "1", "1", "1"]);
    assert!(run("drops").status.success());
    assert_eq!(online_files(&tree, 5), vec!["1", "1", "1", "0"]);
}

#[test]
fn a_width_that_fails_part_way_puts_back_what_it_took() {
    let dir = fixture("cpus-fail");
    let cpus = fake_cpus(&dir, 6);
    fs::remove_file(dir.join("cpu4/online")).unwrap();
    fs::create_dir(dir.join("cpu4/online")).unwrap();
    let err = cpus.width(2).err().expect("cpu4 cannot be written");
    assert!(err.to_string().starts_with("cpu4 did not go offline"), "{err}");
    assert_eq!(fs::read_to_string(dir.join("cpu2/online")).unwrap().trim(), "1");
    assert_eq!(fs::read_to_string(dir.join("cpu3/online")).unwrap().trim(), "1");
    assert_eq!(fs::read_to_string(dir.join("cpu5/online")).unwrap().trim(), "1", "nothing past it is touched");
}

/// A box of two sockets of four CPUs. Half of it as a plain width is one
/// socket's CPUs, and as a width across the two it is two CPUs of each,
/// whichever way the kernel numbers them.
#[test]
fn a_width_across_sockets_keeps_cpus_of_each_and_puts_every_cpu_back() {
    let socketed = |name: &str, socket_of: fn(u32) -> u32| {
        let dir = fixture(name);
        let cpus = fake_cpus(&dir, 8);
        for cpu in 0..8u32 {
            let at = dir.join(format!("cpu{cpu}/topology"));
            fs::create_dir_all(&at).unwrap();
            fs::write(at.join("physical_package_id"), format!("{}\n", socket_of(cpu))).unwrap();
        }
        (dir, cpus)
    };
    let (dir, cpus) = socketed("cpus-across", |cpu| cpu / 4);
    assert_eq!(cpus.sockets().unwrap(), vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]]);
    let packed = cpus.width(4).unwrap();
    assert_eq!(online_files(&dir, 8), vec!["1", "1", "1", "0", "0", "0", "0"], "the first four are one socket's");
    packed.restore();
    assert_eq!(cpus.across(2, 2).unwrap(), vec![0, 1, 4, 5]);
    let width = cpus.width_across(2, 2).unwrap();
    assert_eq!(online_files(&dir, 8), vec!["1", "0", "0", "1", "1", "0", "0"], "two of each socket");
    width.restore();
    assert_eq!(online_files(&dir, 8), vec!["1"; 7], "every CPU is back online");

    // What the box lacks is said, with nothing taken.
    for (sockets, each, lacks) in [(3, 1, "this box shows 2 sockets"), (2, 5, "socket 0 has 4 CPUs online")] {
        let err = cpus.width_across(sockets, each).err().expect("more than the box has");
        assert_eq!(err.to_string(), lacks);
    }
    assert_eq!(online_files(&dir, 8), vec!["1"; 7]);

    // A kernel that numbers the sockets' CPUs in turn: One socket's CPUs
    // are every other one, and a plain width holds both sockets.
    let (dir, cpus) = socketed("cpus-across-turns", |cpu| cpu % 2);
    assert_eq!(cpus.sockets().unwrap(), vec![vec![0, 2, 4, 6], vec![1, 3, 5, 7]]);
    let width = cpus.width_across(1, 2).unwrap();
    assert_eq!(online_files(&dir, 8), vec!["0", "1", "0", "0", "0", "0", "0"], "CPUs 0 and 2, the first socket's");
    drop(width);
    assert_eq!(online_files(&dir, 8), vec!["1"; 7]);

    // A kernel that shows no socket shows one.
    let bare = fixture("cpus-across-bare");
    assert_eq!(fake_cpus(&bare, 4).sockets().unwrap(), vec![vec![0, 1, 2, 3]]);
    assert_eq!(fake_cpus(&bare, 4).across(2, 1).unwrap_err().to_string(), "this box shows 1 socket");
}

/// This box's own lay as its kernel shows it: Twelve CPUs, six cores of two
/// threads, two L3s of six CPUs under the L2 a core has to itself, and one
/// node.
#[test]
fn a_machine_s_shape_is_its_threads_a_core_its_last_caches_and_its_nodes() {
    let top = fixture("cpus-shape");
    let dir = top.join("cpu");
    fs::create_dir_all(&dir).unwrap();
    let cpus = fake_cpus(&dir, 12);
    for cpu in 0..12u32 {
        let core = cpu % 6;
        let at = dir.join(format!("cpu{cpu}"));
        fs::create_dir_all(at.join("topology")).unwrap();
        fs::write(at.join("topology/thread_siblings_list"), format!("{core},{}\n", core + 6)).unwrap();
        let l3 = if core < 3 { "0-2,6-8" } else { "3-5,9-11" };
        for (index, level, list) in [("index2", "2", format!("{core},{}", core + 6)), ("index3", "3", l3.to_string())] {
            fs::create_dir_all(at.join("cache").join(index)).unwrap();
            fs::write(at.join("cache").join(index).join("level"), format!("{level}\n")).unwrap();
            fs::write(at.join("cache").join(index).join("shared_cpu_list"), format!("{list}\n")).unwrap();
        }
    }
    let whole = Shape { cpus: 12, threads: 2, level: 3, caches: vec!["0-2,6-8".into(), "3-5,9-11".into()], nodes: 1 };
    assert_eq!(cpus.shape().unwrap(), whole);

    // A CPU that is offline is no part of it, and two nodes are counted
    // where the kernel shows them, whatever else lies beside them.
    fs::write(dir.join("online"), "0-2,6-8\n").unwrap();
    for node in ["node0", "node1", "possible", "nodes"] {
        fs::create_dir_all(top.join("node").join(node)).unwrap();
    }
    assert_eq!(cpus.shape().unwrap(), Shape { cpus: 6, caches: vec!["0-2,6-8".into()], nodes: 2, ..whole.clone() });

    // A kernel that shows no sibling and no cache reads as one thread a
    // core and no cache, and one that shows no online list reads as none.
    let bare = fixture("cpus-bare");
    assert_eq!(fake_cpus(&bare, 2).shape().unwrap(), Shape { cpus: 2, threads: 1, level: 0, caches: Vec::new(), nodes: 1 });
    assert!(Cpus::at(bare.join("none")).shape().is_err());
}

/// cpufreq under one CPU for each of `govs`, each with its own governor.
fn fake_governors(dir: &Path, govs: &[&str]) -> Governors {
    for (cpu, gov) in govs.iter().enumerate() {
        let freq = dir.join(format!("cpu{cpu}/cpufreq"));
        fs::create_dir_all(&freq).unwrap();
        fs::write(freq.join("scaling_governor"), format!("{gov}\n")).unwrap();
        fs::write(freq.join("scaling_available_governors"), "performance powersave schedutil\n").unwrap();
    }
    fs::create_dir_all(dir.join("cpufreq")).unwrap();
    fs::create_dir_all(dir.join("cpuidle")).unwrap();
    Governors::at(dir)
}

/// Each CPU's governor, as its file in the tree `g` was made over reads.
fn governors_now(dir: &Path) -> Vec<String> {
    (0..).map_while(|cpu| fs::read_to_string(dir.join(format!("cpu{cpu}/cpufreq/scaling_governor"))).ok()).map(|gov| gov.trim().to_string()).collect()
}

#[test]
fn a_governor_change_puts_back_each_cpus_own() {
    let dir = fixture("gov-set");
    let g = fake_governors(&dir, &["schedutil", "schedutil", "powersave", "schedutil"]);
    assert_eq!(g.available(), vec!["performance", "powersave", "schedutil"]);
    let change = g.set_all("performance").unwrap().expect("offered");
    assert_eq!(governors_now(&dir), vec!["performance"; 4]);
    drop(change);
    assert_eq!(governors_now(&dir), vec!["schedutil", "schedutil", "powersave", "schedutil"]);
}

#[test]
fn a_governor_not_offered_or_no_cpufreq_changes_nothing() {
    let dir = fixture("gov-none");
    let g = fake_governors(&dir, &["schedutil", "schedutil"]);
    assert!(g.set_all("ondemand").unwrap().is_none());
    assert_eq!(governors_now(&dir), vec!["schedutil", "schedutil"]);
    let bare = Governors::at(fixture("gov-bare"));
    assert!(bare.set_all("performance").unwrap().is_none());
}

#[test]
fn a_governor_change_that_fails_part_way_puts_back_what_it_set() {
    let dir = fixture("gov-fail");
    let g = fake_governors(&dir, &["schedutil", "powersave", "schedutil"]);
    let broken = dir.join("cpu2/cpufreq/scaling_governor");
    fs::remove_file(&broken).unwrap();
    fs::create_dir(&broken).unwrap();
    let err = g.set_all("performance").err().expect("cpu2 cannot be read");
    assert!(err.to_string().starts_with("cpu2 did not take governor performance"), "{err}");
    assert_eq!(governors_now(&dir), vec!["schedutil", "powersave"]);
}
