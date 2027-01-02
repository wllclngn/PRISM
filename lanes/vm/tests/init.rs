//! The guest's first process where it waits on a scheduler, driven as a
//! program of the box's own: tests/init.c takes the process in whole but for
//! the call that powers a guest off, and gives its functions a stand-in for a
//! scheduler.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{MONTAUK_CONF, fixture, printed, said};

/// tests/init.c built as the box's own program, each warning an error.
fn built(dir: &Path) -> PathBuf {
    let to = dir.join("init");
    let gcc = Command::new("gcc").args(["-O2", "-Wall", "-Wextra", "-Werror", "-pthread", "-o"]).arg(&to).arg("tests/init.c").output().expect("gcc runs");
    assert!(gcc.status.success(), "gcc tests/init.c:\n{}", String::from_utf8_lossy(&gcc.stderr));
    to
}

/// attach_hold_s stops the thread that loads a scheduler and no other of its
/// program's, for its time, and then lets the load go on to its end.
#[test]
fn a_held_load_stands_still_while_every_other_thread_of_its_program_runs_on() {
    let dir = fixture("init-held");
    let init = built(&dir);
    let object = dir.join("anon_inode:bpf-map");
    let hold = |ms: &str, object: &str, dies: &str| {
        let mut run = Command::new(&init);
        run.args(["hold", ms, object, dies]);
        printed(run)
    };
    let number = |out: &str, key: &str| said(out, key).parse::<i64>().unwrap_or_else(|_| panic!("{key} is a number in:\n{out}"));

    // The time is the hold's, the first thread took no step in it and the
    // other took its turns, one a ms where the box is idle.
    let out = hold("600", object.to_str().unwrap(), "0");
    assert!(number(&out, "HELD ") >= 600 && number(&out, "STOOD ") >= 550, "{out}");
    assert!(number(&out, "TURNS ") >= 60, "{out}");
    assert_eq!((said(&out, "END "), said(&out, "WHY ")), ("0", ""), "let go, it runs to its own end: {out}");

    // A program that ends itself in the hold, as one with a watchdog of its
    // own does, is waited for no longer and leaves the end it chose.
    let out = hold("30000", object.to_str().unwrap(), "200");
    assert!((200..30_000).contains(&number(&out, "HELD ")), "{out}");
    assert_eq!(said(&out, "END "), "sig6", "{out}");

    // One that never has a BPF object was never held, and is said so.
    let out = hold("600", "-", "0");
    assert_eq!((number(&out, "HELD "), said(&out, "WHY "), said(&out, "END ")), (-1, "its program had no BPF object", "3"), "{out}");
}

/// sysrq_after_ms is waited out from the attach in one sleep, with nothing of
/// the first process's running beside the scheduler, and no longer than the
/// scheduler's program lives.
#[test]
fn a_stop_waits_for_its_time_after_the_attach_and_wakes_for_nothing_else() {
    let dir = fixture("init-after");
    let init = built(&dir);
    let after = |ms: &str, ago: &str, lives: &str| {
        let mut run = Command::new(&init);
        run.args(["after", ms, ago, lives]);
        let out = printed(run);
        let number = |key: &str| said(&out, key).parse::<i64>().unwrap_or_else(|_| panic!("{key} is a number in:\n{out}"));
        (number("SINCE "), number("SLEPT "))
    };
    let (since, slept) = after("300", "0", "60000");
    assert!((300..1000).contains(&since) && slept <= 2, "{since} ms after the attach, in {slept} sleeps");
    // What the phases ahead took is counted in it, all of it where they took
    // longer.
    let (since, slept) = after("300", "200", "60000");
    assert!((300..1000).contains(&since) && slept <= 2, "{since} ms after the attach, in {slept} sleeps");
    assert!((500..1500).contains(&after("300", "500", "60000").0));
    assert!((0..500).contains(&after("0", "0", "60000").0), "at once");
    // A program that ends by itself is waited for no longer. Its life began
    // ahead of the attach, by as much as the box was busy.
    assert!((0..30_000).contains(&after("30000", "0", "100").0));
}

/// montauk starts by the command line the image gives the first process, and
/// is waited for by what the image says it prints once attached: The words
/// are the ones this process wrote out itself before the image held them.
#[test]
fn montauk_starts_by_the_words_the_image_gives_the_first_process() {
    let dir = fixture("init-words");
    let init = built(&dir);
    let conf = dir.join("montauk.conf");
    let words = |conf: &Path, streams: &str| {
        let mut run = Command::new(&init);
        run.arg("words").arg(conf).args(["pand-,sched", "/dev/vport0p2", streams]);
        printed(run)
    };
    let argv = |words: &[&str]| format!("WORDS {}\n{}\nATTACHED eBPF trace attached\n", words.len(), words.join("\n"));
    let recorded = ["/bin/montauk", "--headless", "--trace", "pand-,sched", "--sched-detail", "--trace-ring-bytes", "64M", "--log", "/tmp/montauk-prom", "--log-interval-ms", "1000"];

    // A capture with a port to leave by streams to it, and one with none is
    // the recording alone.
    fs::write(&conf, MONTAUK_CONF).unwrap();
    assert_eq!(words(&conf, "1"), argv(&[&recorded[..], &["--stream-out", "/dev/vport0p2"]].concat()));
    assert_eq!(words(&conf, "0"), argv(&recorded));

    // A word holds whatever follows its key, a line that is no key's is
    // passed over, and a file that says nothing of an attach names none.
    fs::write(&conf, "word=/bin/montauk\nword=--where=pid=7\nnothing\nother=1\nstreamed={capture}\n").unwrap();
    assert_eq!(words(&conf, "1"), "WORDS 3\n/bin/montauk\n--where=pid=7\n/dev/vport0p2\nATTACHED \n");

    // More words than a command line holds start nothing, and neither does
    // an image without the file.
    fs::write(&conf, "word=x\n".repeat(64)).unwrap();
    assert_eq!(words(&conf, "0"), "WORDS 0\nATTACHED \n");
    assert_eq!(words(&dir.join("absent.conf"), "0"), "WORDS 0\nATTACHED \n");
}

/// stall and sysrq hold by the kernel's own word for why it put a scheduler
/// out, the last such line of its log.
#[test]
fn the_kernels_reason_is_read_off_the_last_line_that_puts_a_scheduler_out() {
    let dir = fixture("init-reason");
    let init = built(&dir);
    let log = dir.join("kmsg.txt");
    let reason = |text: &str| {
        fs::write(&log, text).unwrap();
        let mut run = Command::new(&init);
        run.arg("reason").arg(&log);
        said(&printed(run), "REASON ").to_string()
    };
    let enabled = "[    2.100000] sched_ext: BPF scheduler \"pandemonium\" enabled\n";
    let ended = |why: &str| format!("[   14.200000] sched_ext: BPF scheduler \"pandemonium\" disabled ({why})\n");
    let stalled = format!("{}[   14.200001] sched_ext: pandemonium: vmm-init[91] failed to run for 10.112s\n", ended("runnable task stall"));
    assert_eq!(reason(&format!("{enabled}{stalled}")), "runnable task stall");
    assert_eq!(reason(&format!("{enabled}{}", ended("disabled by sysrq-S"))), "disabled by sysrq-S");
    // The last of several, a restart's own ending ahead of it.
    assert_eq!(reason(&format!("{enabled}{}{enabled}{stalled}", ended("unregistered from user space"))), "runnable task stall");
    // A scheduler that still runs has none, and a sub-scheduler's ending is
    // not the scheduler's.
    assert_eq!(reason(enabled), "");
    assert_eq!(reason(&format!("{enabled}[    9.000000] sched_ext: BPF sub-scheduler \"inner\" disabled (runnable task stall)\n")), "");
    // A line that ends the log without a break, and one cut ahead of its end.
    assert_eq!(reason(ended("runnable task stall").trim_end()), "runnable task stall");
    assert_eq!(reason("sched_ext: BPF scheduler \"pandemonium\" disabled (runnable ta\n"), "");
}
