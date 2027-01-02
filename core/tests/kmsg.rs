//! The kernel's log as its one reader takes it: A record's head, the lines
//! that carry a record on, what names sched_ext and what the kernel prints
//! when something is wrong with it.

use prism_core::kmsg::{self, Event, Summary};

#[test]
fn a_record_is_read_past_its_head_and_a_line_with_none_is_its_own_message() {
    assert_eq!(kmsg::record("6,1201,14200001,-;sched_ext: BPF scheduler \"x\" enabled"), Some((14_200_001, "sched_ext: BPF scheduler \"x\" enabled")));
    assert_eq!(kmsg::record("4,7,5,c,caller=T91;a;b"), Some((5, "a;b")), "a head holds what it likes past its stamp, and a message its own semicolons");
    for no_head in ["", "plain text", "6,1201;no stamp", "x,1,2,-;no level", "6,,2,-;no sequence", "6,1,2-;no comma past the stamp", "6,1,2,-no end of the head"] {
        assert_eq!(kmsg::record(no_head), None, "{no_head:?}");
    }

    // The lines that carry a record on and the empty ones are no record.
    let text = "6,1,1000000,-;first\n SUBSYSTEM=cpu\n DEVICE=+cpu:3\n\nno head; at all\n3,2,2500000,-;second\n";
    let read: Vec<(Option<u64>, &str)> = kmsg::records(text).collect();
    assert_eq!(read, [(Some(1_000_000), "first"), (None, "no head; at all"), (Some(2_500_000), "second")]);
}

#[test]
fn the_records_that_name_sched_ext_are_said_at_their_seconds() {
    let text = "6,1,2100000,-;sched_ext: BPF scheduler \"x\" enabled\n SUBSYSTEM=sched_ext\n6,2,2200000,-;usb 1-1: new device\nsched_ext: no head\n4,3,14200001,-;sched_ext: x: fb[91] failed to run for 10.112s\n";
    let want = ["[    2.100000] sched_ext: BPF scheduler \"x\" enabled", "sched_ext: no head", "[   14.200001] sched_ext: x: fb[91] failed to run for 10.112s"];
    assert_eq!(kmsg::sched_ext_lines(text), want);
    assert!(kmsg::sched_ext_lines("").is_empty());
}

#[test]
fn a_message_is_a_crash_a_disable_or_neither_and_a_run_s_are_counted() {
    assert_eq!(kmsg::classify(" sched_ext: x: fb[91] failed to run for 10.112s "), Some(Event::Crash("sched_ext: x: fb[91] failed to run for 10.112s".into())));
    let disabled = |msg: &str, fault: bool| Some(Event::Disabled { msg: msg.to_string(), fault });
    let by_user = "sched_ext: BPF scheduler \"x\" disabled (unregistered from user space)";
    let by_error = "sched_ext: BPF scheduler \"x\" disabled (runtime error)";
    assert_eq!((kmsg::classify(by_user), kmsg::classify(by_error)), (disabled(by_user, false), disabled(by_error, true)));
    assert_eq!(kmsg::classify("usb 1-1: device disabled"), None);

    let messages: Vec<String> = [by_error, "x: zero slice", "BUG: soft lockup", "usb 1-1: new device", "Call Trace:", "dispatched to non-existent DSQ"].map(String::from).to_vec();
    assert_eq!(kmsg::summary(&messages, "x"), Summary { messages: 6, relevant: 5, crashes: 2, zero_slices: 1, panics: 1 });
    assert_eq!(kmsg::summary(&[], ""), Summary::default());
}

#[test]
fn what_the_kernel_complains_of_is_counted_by_its_own_words() {
    let text = "WARNING: CPU: 3 PID: 1 at kernel/x.c\nWARNING: possible circular locking dependency detected\nBUG: unable to handle page fault\n\
                Oops: 0002 [#1] PREEMPT SMP\nOopsie and Oops_x\nrcu_preempt detected stalls on CPUs\nrcu_sched self-detected stall on CPU\nrcu_ detected stall\n\
                watchdog: BUG: soft lockup - CPU#1\nNMI watchdog: Watchdog detected hard LOCKUP on cpu 2\nKernel panic - not syncing: Fatal exception\n";
    let counted: Vec<(&str, usize)> = kmsg::SIGNATURES.iter().map(|(name, count)| (*name, count(text))).collect();
    let want = [("WARNING", 2), ("BUG", 2), ("Oops", 1), ("lockdep", 1), ("RCU stall", 2), ("soft lockup", 1), ("hard LOCKUP", 1), ("Kernel panic", 1)];
    assert_eq!(counted, want);
    assert!(text.contains(kmsg::PANIC));
}
