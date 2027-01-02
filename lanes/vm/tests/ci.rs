//! A ticket held to its CI's kernels: The workflow's matrices as they are
//! read, what has drifted from them, and what a ticket has to say to be held.

mod common;

use std::fs;
use std::path::Path;

use common::{all_said, as_helper, fixture, printed, role, stand_in};
use prism_core::user::User;
use prism_vm::ci::{Ci, drift, lacks, matrix};
use prism_vm::{Overrides, Ticket, overlaid, ticket_of, to_toml};

/// A workflow in the form sched-ext/scx's has: Two jobs whose matrices list
/// kernels, beside one whose matrix lists something else.
const WORKFLOW: &str = r#"name: CI
on:
  push:
    branches:
      - main
env:
  # url: https://example.org/not-a-kernel.git
  KERNEL_TAG: for-next
jobs:
  lint:
    runs-on: ubuntu-24.04
    steps:
      - run: true

  verify:
    strategy:
      fail-fast: false
      matrix:
        kernel:
          - name: stable__rolling
            url: https://example.org/stable/linux.git
            tag: linux-rolling-stable
          - name: stable__6_13
            url: https://example.org/stable/linux.git
            tag: "linux-6.13.y"
            # flow requires Linux 6.16 or newer.
            disable: scx_flow scx_other

          - name: stable__6_18
            url: https://example.org/stable/linux.git # the long-term one
            tag: linux-6.18.y
    runs-on: ubuntu-24.04
    steps:
      - name: 'Verify: ${{ matrix.kernel.name }}'
        with:
          url: https://example.org/no-kernel.git
          tag: none

  verify-dev:
    strategy:
      matrix:
        kernel:
        - name: next
          url: https://example.org/next.git
          tag: for-next
  test:
    strategy:
      matrix:
        scheds: [scx_flow, scx_other]
"#;

const STABLE: &str = "https://example.org/stable/linux.git";
const NEXT: &str = "https://example.org/next.git";

fn pairs(of: &[(&str, &str)]) -> Vec<(String, String)> {
    of.iter().map(|(url, tag)| (url.to_string(), tag.to_string())).collect()
}

fn ci(jobs: &[&str], kernels: &[(&str, &str)]) -> Ci {
    Ci { workflow: "/w/ci.yml".into(), jobs: jobs.iter().map(|j| j.to_string()).collect(), kernels: pairs(kernels) }
}

#[test]
fn a_job_s_kernels_are_the_url_and_tag_of_each_entry_of_its_matrix_and_nothing_else_of_the_workflow() {
    let stable = [(STABLE, "linux-rolling-stable"), (STABLE, "linux-6.13.y"), (STABLE, "linux-6.18.y")];
    assert_eq!(matrix(WORKFLOW, "verify").unwrap(), pairs(&stable));
    assert_eq!(matrix(WORKFLOW, "verify-dev").unwrap(), pairs(&[(NEXT, "for-next")]), "a list at its key's own level");
}

#[test]
fn a_list_that_is_not_there_or_is_written_another_way_is_an_error_and_never_fewer_kernels() {
    let one = "          - name: stable__rolling\n            url: https://example.org/stable/linux.git\n            tag: linux-rolling-stable\n";
    let with = |entry: &str| WORKFLOW.replace(one, entry);
    for (workflow, job, says) in [
        (WORKFLOW.to_string(), "veristat", "the workflow has no job veristat"),
        (WORKFLOW.to_string(), "lint", "job lint has no matrix of kernels under strategy"),
        (WORKFLOW.to_string(), "test", "job test has no matrix of kernels under strategy"),
        ("name: CI\non: push\n".to_string(), "verify", "the workflow names no jobs"),
        (String::new(), "verify", "the workflow names no jobs"),
        (with("          - { name: x, url: u, tag: t }\n"), "verify", "job verify: a kernel is written in a form that is not read: - { name: x, url: u, tag: t }"),
        (with("          - name: x\n            url: https://example.org/x.git\n"), "verify", "job verify: a kernel of its matrix has no url and tag"),
        (with("          - name: x\n            url: https://example.org/x.git\n            tag:\n"), "verify", "job verify: a kernel of its matrix has no url and tag"),
        (with("          name: x\n"), "verify", "job verify: its kernels are no list"),
    ] {
        assert_eq!(matrix(&workflow, job).unwrap_err(), says);
    }
}

#[test]
fn a_ticket_of_the_same_kernels_has_not_drifted_and_one_that_has_names_each() {
    let both = ["verify", "verify-dev"];
    let same = [(NEXT, "for-next"), (STABLE, "linux-6.18.y"), ("https://example.org/stable/linux", "linux-6.13.y"), (STABLE, "linux-rolling-stable")];
    assert_eq!(drift(&ci(&both, &same), WORKFLOW).unwrap(), None, "in any order, and an address with its .git or without");
    let at = "the ticket's kernels are not the ones verify and verify-dev of /w/ci.yml run on now: ";
    assert_eq!(drift(&ci(&both, &same[..3]), WORKFLOW).unwrap(), Some(format!("{at}it lacks linux-rolling-stable of {STABLE}")));
    let more = [&same[..], &[(STABLE, "linux-6.12.y")]].concat();
    assert_eq!(drift(&ci(&both, &more), WORKFLOW).unwrap(), Some(format!("{at}it names linux-6.12.y of {STABLE}, which they do not run on")));
    let moved = [&same[..3], &[(NEXT, "linux-rolling-stable")]].concat();
    assert_eq!(
        drift(&ci(&both, &moved), WORKFLOW).unwrap(),
        Some(format!("{at}it lacks linux-rolling-stable of {STABLE}, and names linux-rolling-stable of {NEXT}, which they do not run on")),
        "a tag is a kernel's only with its address"
    );
    assert!(drift(&ci(&["verify"], &same), WORKFLOW).unwrap().is_some_and(|said| said.contains("it names for-next")), "a job not named is no part of it");
    assert_eq!(drift(&ci(&["verify", "gone"], &same), WORKFLOW).unwrap_err(), "the workflow has no job gone");
}

#[test]
fn the_workflow_is_read_as_it_stands_and_one_that_does_not_come_leaves_it_unknown() {
    let dir = fixture("ci");
    let me = User::invoking().unwrap();
    let file = dir.join("ci.yml");
    let held = |kernels: &[(&str, &str)]| Ci { workflow: file.display().to_string(), ..ci(&["verify-dev"], kernels) };
    assert_eq!(
        lacks(&held(&[(NEXT, "for-next")]), &me),
        [format!("whether the ticket's kernels are still the ones of {} is not known: No such file or directory", file.display())]
    );
    fs::write(&file, WORKFLOW).unwrap();
    assert!(lacks(&held(&[(NEXT, "for-next")]), &me).is_empty());
    let said = lacks(&held(&[]), &me);
    assert_eq!(said.len(), 1);
    assert!(said[0].ends_with(&format!("run on now: it lacks for-next of {NEXT}")), "{said:?}");
    fs::write(&file, "jobs:\n").unwrap();
    assert_eq!(lacks(&held(&[]), &me), [format!("whether the ticket's kernels are still the ones of {} is not known: the workflow names no jobs", file.display())]);
}

/// A process of the case's own, whose PATH finds the case's curl first.
#[test]
fn helper() {
    if role().as_deref() != Some("lacks") {
        return;
    }
    let held = Ci { workflow: "https://example.org/ci.yml".into(), ..ci(&["verify-dev"], &[(NEXT, "for-next")]) };
    lacks(&held, &User::invoking().unwrap()).iter().for_each(|lack| println!("LACK {lack}"));
}

/// A workflow at an address is fetched as it is now, and one that does not
/// come, or is no text, leaves it unknown whether the ticket has drifted.
#[test]
fn a_workflow_at_an_address_is_fetched_as_it_is_now() {
    let dir = fixture("ci-fetched");
    stand_in(&dir, "curl", "#!/bin/sh\nfor url; do :; done\n[ \"$url\" = https://example.org/ci.yml ] && exec cat '@STATE@/workflow'\nexit 3\n");
    let said = |workflow: &[u8]| {
        fs::write(dir.join("state/workflow"), workflow).unwrap();
        all_said(&printed(as_helper("lacks", &dir)), "LACK ").into_iter().map(String::from).collect::<Vec<_>>()
    };
    let unknown = "whether the ticket's kernels are still the ones of https://example.org/ci.yml is not known: ";
    assert_eq!(said(WORKFLOW.as_bytes()), Vec::<String>::new());
    assert_eq!(said(b"\xff\xfe"), [format!("{unknown}it is not text")]);
    stand_in(&dir, "curl", "#!/bin/sh\nexit 22\n");
    assert_eq!(said(b""), [format!("{unknown}curl exited 22")]);
}

/// A ticket of two kernels held to its CI, `head` beside its id and `refs`
/// each kernel's ref line.
fn ticket(head: &str, refs: [&str; 2]) -> Result<Ticket, String> {
    let sha = "0123456789abcdef0123456789abcdef01234567";
    let kernel = |label: &str, line: &str| format!("[[kernel]]\nlabel = \"{label}\"\nkind = \"git\"\nurl = \"{STABLE}\"\nsha = \"{sha}\"\n{line}\n");
    let text = format!("[ticket]\nid = \"t\"\n{head}\n{}{}[[scheduler]]\nlabel = \"s\"\nkind = \"none\"\n", kernel("one", refs[0]), kernel("two", refs[1]));
    ticket_of(text.as_bytes(), Path::new("/w/ticket.toml"), Path::new("/home/tester"))
}

#[test]
fn a_ticket_names_its_ci_with_a_ref_for_each_kernel_and_a_narrowed_one_is_still_held_whole() {
    let refs = ["ref = \"linux-6.13.y\"", "ref = \"linux-6.18.y\""];
    let t = ticket("ci = { workflow = \"~/ci.yml\", jobs = [\"verify\"] }", refs).unwrap();
    let want = Ci { workflow: "/home/tester/ci.yml".into(), ..ci(&["verify"], &[(STABLE, "linux-6.13.y"), (STABLE, "linux-6.18.y")]) };
    assert_eq!(t.ci.as_ref(), Some(&want));
    let shown = to_toml(&t);
    assert!(shown.contains("\nci = { workflow = \"/home/tester/ci.yml\", jobs = [\"verify\"] }\n"), "{shown}");
    let again = ticket_of(shown.as_bytes(), Path::new("/w/ticket.toml"), Path::new("/home/tester")).unwrap();
    assert_eq!(again, t, "the effective ticket is the ticket");

    let narrowed = overlaid(t.clone(), &Overrides { only_kernels: vec!["two".into()], ..Overrides::default() }).unwrap();
    assert_eq!((narrowed.kernels.len(), narrowed.ci.as_ref()), (1, Some(&want)), "one kernel run by itself is no drift");
    assert_eq!(ticket("", refs).unwrap().ci, None, "a ticket that names none is held to none");

    let url = "ci = { workflow = \"https://example.org/ci.yml\", jobs = \"verify\" }";
    assert_eq!(ticket(url, refs).unwrap().ci.unwrap().jobs, ["verify"], "one job as one word");
    for (head, refs, says) in [
        ("ci = \"ci.yml\"", refs, "[ticket] ci = \"ci.yml\": write it as a table"),
        ("ci = { workflow = \"ci.yml\", jobs = [\"verify\"] }", refs, "ticket.ci.workflow 'ci.yml': an https:// URL, or a path from / or ~"),
        ("ci = { workflow = \"http://example.org/ci.yml\", jobs = [\"verify\"] }", refs, "ticket.ci.workflow 'http:/example.org/ci.yml': an https:// URL"),
        ("ci = { workflow = \"/ci.yml\" }", refs, "ticket.ci.jobs names the jobs whose matrices hold the kernels"),
        ("ci = { workflow = \"/ci.yml\", jobs = [\"\"] }", refs, "ticket.ci.jobs names the jobs"),
        ("ci = { workflow = \"/ci.yml\", jobs = [\"verify\", \"\"] }", refs, "ticket.ci.jobs names the jobs"),
        ("ci = { workflow = \"/ci.yml\", jobs = [\"verify\"], branch = \"main\" }", refs, "[ticket.ci] holds a key no ticket has, branch: Its keys are workflow, jobs"),
        (url, [refs[0], ""], "kernel two: a ticket held to its CI names each kernel's ref, the tag the CI's matrix gives it"),
    ] {
        let e = ticket(head, refs).expect_err(head);
        assert!(e.starts_with(says), "{head}: {e}");
    }
}
