mod common;

use std::fs;

use common::fixture;
use prism_vm::records::{Records, TREE, Unlaid, extract, extract_tree, host_name, records_of};

/// A file record as the guest writes it.
fn file(name: &str, body: &[u8], flag: &str) -> Vec<u8> {
    let mut out = format!("@@FILE {name} {} {flag}\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out.push(b'\n');
    out
}

fn names(rec: &Records) -> Vec<&str> {
    rec.files.iter().map(|f| f.name.as_str()).collect()
}

#[test]
fn a_whole_stream_reads_its_keys_its_files_and_its_end() {
    let mut data = b"[    0.412] serial: ttyS1 at I/O 0x2f8\n@@KV uname.release=7.4.0-rc1-vmm\n".to_vec();
    data.extend(file("veristat.csv", b"file_name,prog_name,verdict\nmain.bpf.o,enqueue,success\n", "full"));
    data.extend(b"noise the kernel wrote between two records\n@@KV phase.attach.result=ok\n");
    data.extend(file("kmsg.txt", b"6,1,0,-;Linux version\n", "tail"));
    data.extend(b"@@END\n@@KV late=1\n");
    let rec = records_of(&data);
    assert!(rec.complete && !rec.truncated, "{rec:?}");
    assert_eq!((rec.get("uname.release"), rec.get("phase.attach.result")), ("7.4.0-rc1-vmm", "ok"));
    assert_eq!((rec.get("late"), rec.get("absent"), rec.kvs), ("", "", 2), "nothing past the end is read, and a key not written reads empty");
    assert_eq!(names(&rec), ["veristat.csv", "kmsg.txt"], "in the order they arrived");
    let (csv, kmsg) = (rec.file("veristat.csv").unwrap(), rec.file("kmsg.txt").unwrap());
    assert_eq!((csv.tail, kmsg.tail), (false, true), "a tail is the end of a file past its cap");
    assert_eq!(rec.text("veristat.csv"), "file_name,prog_name,verdict\nmain.bpf.o,enqueue,success\n");
    assert_eq!((rec.text("absent"), rec.file("absent")), (String::new(), None));
}

#[test]
fn a_payload_is_taken_by_its_count_and_never_scanned() {
    let body = b"@@KV forged=1\n@@END\n\x00\xff@@FILE x 3 full\nabc\n";
    let mut data = file("events.bin", body, "full");
    data.extend(b"@@KV real=1\n@@END\n");
    let rec = records_of(&data);
    assert_eq!(rec.file("events.bin").unwrap().body, body, "bytes and all");
    assert_eq!((rec.get("forged"), rec.get("real"), rec.files.len()), ("", "1", 1), "a header inside a payload is no header");
    assert!(rec.complete && !rec.truncated);

    let empty = records_of(&[file("empty", b"", "full"), b"@@END\n".to_vec()].concat());
    assert_eq!((empty.file("empty").unwrap().body.len(), empty.complete), (0, true), "a file of no bytes is a file");
}

#[test]
fn a_stream_cut_short_keeps_what_arrived_whole_and_says_it_was_cut() {
    let whole = [b"@@KV a=1\n".to_vec(), file("f", b"0123456789", "full")].concat();
    let cases: [(&[u8], &str, bool, usize); 9] = [
        (b"@@KV b=2", "inside a key's line", true, 1),
        (b"@@FILE g 10 full\n01234", "inside a payload", true, 1),
        (b"@@FILE g 5 full\n01234", "a payload whole but for its closing newline", true, 2),
        (b"@@FILE g 99999999999999999999999999 full\nab", "a count past any stream", true, 1),
        (b"@@FI", "inside a tag", true, 1),
        (b"@@EN", "inside the end's tag", true, 1),
        (b"@", "on the first byte of a tag", true, 1),
        (b"@@Z", "on noise that opens no tag", false, 1),
        (b"", "after a whole record, with no end", false, 1),
    ];
    for (rest, what, cut, files) in cases {
        let rec = records_of(&[whole.as_slice(), rest].concat());
        assert_eq!(rec.truncated, cut, "{what}: {rec:?}");
        assert!(!rec.complete, "{what}: no end arrived");
        assert_eq!((rec.get("a"), rec.files.len()), ("1", files), "{what}: what arrived whole stands");
        assert_eq!(rec.get("b"), "", "{what}: a key cut short is not kept");
    }
    assert_eq!(records_of(b""), Records::default(), "nothing is nothing, and not cut");
    let only = records_of(b"@@END\n");
    assert!(only.complete && !only.truncated && only.kvs == 0);
}

#[test]
fn a_line_that_is_no_record_is_passed_over() {
    let mut data = Vec::new();
    for line in ["@@KV =novalue", "@@KV nosign", "@@FILE 3 full", "@@FILE name three full", "@@FILE name 3 whole", "@@FILE name -3 full"] {
        data.extend(format!("{line}\nabc\n").bytes());
    }
    data.extend(b"@@KV k=v=w\r\n@@KV k=last\r\r\n@@KV e=\n");
    data.extend(b"@@FILE a name with spaces 3 full\r\nxyz\n@@FILE again 1 full\n1\n@@FILE a name with spaces 2 tail\nzz\n@@END\n");
    let rec = records_of(&data);
    assert!(rec.complete && !rec.truncated, "{rec:?}");
    assert_eq!(rec.kv.keys().collect::<Vec<_>>(), ["e", "k"], "a key takes a name and a sign: {rec:?}");
    assert_eq!((rec.get("k"), rec.get("e"), rec.kvs), ("last", "", 3), "the last value under a key, each record counted, a carriage return no part of it");
    assert_eq!(names(&rec), ["a name with spaces", "again"], "a file takes a name, a count and full or tail, the name any words");
    let twice = rec.file("a name with spaces").unwrap();
    assert_eq!((twice.body.as_slice(), twice.tail), (&b"zz"[..], true), "the last body under a name sent twice, in its first place");
}

#[test]
fn a_sent_file_lands_under_files_by_a_name_that_cannot_leave_it() {
    for (sent, lands) in [("veristat-v.log", "veristat-v.log"), ("../../etc/passwd", "..-..-etc-passwd"), ("a/b c", "a-b-c"), ("..", "x"), (".", "x"), ("///", "x")] {
        assert_eq!(host_name(sent), lands, "{sent:?}");
    }
    let at = fixture("extract");
    let data = [file("kmsg.txt", b"one\n", "full"), file("../escape", b"two", "tail"), file("..", b"three", "full"), b"@@END\n".to_vec()].concat();
    extract(&records_of(&data), &at).unwrap();
    let mut found: Vec<(String, Vec<u8>)> =
        fs::read_dir(at.join("files")).unwrap().flatten().map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap())).collect();
    found.sort();
    assert_eq!(found, [("..-escape".to_string(), b"two".to_vec()), ("kmsg.txt".to_string(), b"one\n".to_vec()), ("x".to_string(), b"three".to_vec())]);
    assert_eq!(fs::read_dir(&at).unwrap().count(), 1, "nothing beside files");
    extract(&Records::default(), &at).unwrap();
}

#[test]
fn a_pass_is_laid_at_its_files_own_paths_and_no_name_steps_outside_it() {
    let at = fixture("tree");
    assert_eq!(TREE, "bench/");
    let data = [
        file("bench/pass.json", b"{}", "full"),
        file("bench/ipc/1/pipe wake.txt", b"1\n2\n\x00\xff", "full"),
        file("bench/ipc/1/empty", b"", "full"),
        file("kmsg.txt", b"no part of the pass", "full"),
        file("benchmark/notes", b"nor is this", "full"),
        // The end alone of a file past its cap reads as a whole one that
        // says less, so it is written nowhere.
        file("bench/ipc/2/long.txt", b"its end", "tail"),
        // A name is the guest's word.
        file("bench/../escape", b"x", "full"),
        file("bench/a/./b", b"x", "full"),
        file("bench//abs", b"x", "full"),
        file("bench/a/", b"x", "full"),
        file("bench/a\0b", b"x", "full"),
        file("bench/", b"x", "full"),
        b"@@END\n".to_vec(),
    ]
    .concat();
    let rec = records_of(&data);
    assert!(rec.complete && rec.files.len() == 12, "{rec:?}");
    let pass = at.join("passes/a cell");
    let (laid, unlaid) = extract_tree(&rec, &pass).unwrap();
    assert_eq!(laid, 3);
    let outside = ["bench/../escape", "bench/a/./b", "bench//abs", "bench/a/", "bench/a\0b", "bench/"].map(String::from).to_vec();
    assert_eq!(unlaid, Unlaid { tails: vec!["ipc/2/long.txt".to_string()], outside });
    let read = |path: &str| fs::read(pass.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
    assert_eq!((read("pass.json"), read("ipc/1/pipe wake.txt"), read("ipc/1/empty")), (b"{}".to_vec(), b"1\n2\n\x00\xff".to_vec(), Vec::new()), "byte for byte, a file of no bytes among them");
    let mut found = Vec::new();
    let mut folders = vec![at.clone()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap().flatten() {
            match entry.file_type().unwrap().is_dir() {
                true => folders.push(entry.path()),
                false => found.push(entry.path().strip_prefix(&at).unwrap().to_string_lossy().into_owned()),
            }
        }
    }
    found.sort();
    assert_eq!(found, ["passes/a cell/ipc/1/empty", "passes/a cell/ipc/1/pipe wake.txt", "passes/a cell/pass.json"], "and nothing else is written, under the pass or beside it");

    // The run's own files are every other one, and none of the pass.
    extract(&rec, &at).unwrap();
    let mut files: Vec<String> = fs::read_dir(at.join("files")).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
    files.sort();
    assert_eq!(files, ["benchmark-notes", "kmsg.txt"]);

    // A stream with no file of a pass lays nothing and makes no folder.
    let none = at.join("none");
    assert_eq!(extract_tree(&records_of(&[file("kmsg.txt", b"x", "full"), b"@@END\n".to_vec()].concat()), &none).unwrap(), (0, Unlaid::default()));
    assert!(!none.exists());
}
