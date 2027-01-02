//! A preset as veristat takes it: The constants of a bpftool dump in both
//! forms it writes, the lengths no veristat can set, and the files a ticket
//! names.

mod common;

use std::fs;
use std::path::Path;

use common::fixture;
use prism_vm::presets::{Preset, globals, presets_under, recorded, resizable};
use prism_core::sha256;
use serde_json::{Value, json};

#[test]
fn each_constant_of_a_dump_is_a_line_of_its_own_whichever_form_bpftool_wrote_it_in() {
    let rodata = r#"[{"nr_cpu_ids": 32}, {"__SCX_DSQ_LOCAL_ON": 13835058055282163712}, {"offset": -3}, {"smt": true}, {"numa": false}, {"name": "ab"},
        {"map": [1, [2, 3]]}, {"dom": {"cpus": 4, "llc": [7]}}, {"main.____fmt": "no constant of the program's"}]"#;
    let want = [
        "nr_cpu_ids = 32",
        "__SCX_DSQ_LOCAL_ON = 13835058055282163712",
        "offset = -3",
        "smt = 1",
        "numa = 0",
        "name[0] = 97",
        "name[1] = 98",
        "name[2] = 0",
        "map[0] = 1",
        "map[1][0] = 2",
        "map[1][1] = 3",
        "dom.cpus = 4",
        "dom.llc[0] = 7",
    ];
    assert_eq!(globals(&format!(r#"[{{"value": {{".rodata": {rodata}}}}}]"#)).unwrap(), want, "bpftool map dump");
    let plain = r#""key": ["0x00"], "value": ["0x20", "0x00"]"#;
    assert_eq!(globals(&format!(r#"[{{{plain}, "formatted": {{"key": 0, "value": {{".rodata": {rodata}}}}}}}]"#)).unwrap(), want, "bpftool map dump -j, whose own value is bytes");
    let two = r#"[{"value": {".data": [{"a": 1}], ".rodata": [{"b": 2}]}}]"#;
    assert_eq!(globals(two).unwrap(), ["a = 1", "b = 2"], "every section of the map's");
}

#[test]
fn what_is_no_dump_with_values_is_refused_and_sets_nothing() {
    for (dump, says) in [
        ("{", "it is not JSON: "),
        ("{}", "it is no dump of a map, a list of one"),
        ("[]", "it is no dump of a map, a list of one"),
        (r#"[{"key": ["0x00"], "value": ["0x20"]}]"#, "it names no value of the map's"),
        (r#"[{"value": {".rodata": [{"a": null}]}}]"#, "a has no value"),
    ] {
        let e = globals(dump).unwrap_err();
        assert!(e.starts_with(says), "{dump}: {e}");
    }
}

/// An ELF of 64 bits with `sections`, each a name and its size, as an object
/// file has them: The head, the names and the table that points at both.
fn elf(sections: &[(&str, u64)]) -> Vec<u8> {
    let mut names = vec![0u8];
    let mut entries: Vec<(u32, u64, u64)> = vec![(0, 0, 0)];
    for (name, size) in sections {
        entries.push((names.len() as u32, 0, *size));
        names.extend(name.bytes().chain([0]));
    }
    entries.push((names.len() as u32, 64, 0));
    names.extend(b".shstrtab\0");
    entries.last_mut().unwrap().2 = names.len() as u64;
    let table = 64 + names.len();
    let mut out = b"\x7fELF\x02\x01\x01".to_vec();
    out.resize(64, 0);
    out[0x28..0x30].copy_from_slice(&(table as u64).to_le_bytes());
    out[0x3a..0x3c].copy_from_slice(&64u16.to_le_bytes());
    out[0x3c..0x3e].copy_from_slice(&(entries.len() as u16).to_le_bytes());
    out[0x3e..0x40].copy_from_slice(&(entries.len() as u16 - 1).to_le_bytes());
    out.extend(&names);
    for (name, offset, size) in entries {
        let mut entry = [0u8; 64];
        entry[..4].copy_from_slice(&name.to_le_bytes());
        entry[0x18..0x20].copy_from_slice(&offset.to_le_bytes());
        entry[0x20..0x28].copy_from_slice(&size.to_le_bytes());
        out.extend(entry);
    }
    out
}

#[test]
fn a_map_the_loader_sizes_is_a_section_of_a_byte_and_its_length_is_left_as_the_program_has_it() {
    let object = elf(&[(".text", 0), (".data.cpu_ctxs", 1), (".bss.dom_ctxs", 0), (".data.table", 4096), (".rodata", 1), (".data", 1)]);
    let names: Vec<String> = resizable(&object).into_iter().collect();
    assert_eq!(names, ["cpu_ctxs_len", "dom_ctxs_len"], "one already sized is no such map, and neither is a program's plain data");
    for broken in [&b"no object"[..], &object[..70], &object[..object.len() - 65]] {
        assert!(resizable(broken).is_empty(), "a file cut short names none");
    }

    let dir = fixture("presets-sized");
    let dump = r#"[{"value": {".rodata": [{"nr_cpu_ids": 8}, {"cpu_ctxs_len": 4096}, {"dom_ctxs_len": [1, 2]}, {"table_len": 9}]}}]"#;
    fs::write(dir.join("deck.json"), dump).unwrap();
    let found = presets_under(&dir, &["deck.json".into()], &[b"", &object]).unwrap();
    assert_eq!((found[0].set.as_slice(), found[0].left_out.as_slice()), (&["nr_cpu_ids = 8".to_string(), "table_len = 9".into()][..], &["cpu_ctxs_len".to_string(), "dom_ctxs_len".into()][..]));
}

#[test]
fn a_folder_s_presets_are_its_json_files_in_the_order_of_their_names_and_a_record_gives_them_back() {
    let dir = fixture("presets");
    let dump = |n: u32| format!(r#"[{{"value": {{".rodata": [{{"nr_cpu_ids": {n}}}, {{"smt": true}}]}}}}]"#);
    fs::create_dir_all(dir.join("veristat")).unwrap();
    for (file, n) in [("veristat/two sockets.json", 64), ("veristat/9950x.json", 32), ("alone.json", 8)] {
        fs::write(dir.join(file), dump(n)).unwrap();
    }
    fs::write(dir.join("veristat/README.md"), "how they were made\n").unwrap();
    let named = |words: &[&str]| presets_under(&dir, &words.iter().map(|w| w.to_string()).collect::<Vec<_>>(), &[]);
    let found = named(&["veristat", "alone.json"]).unwrap();
    assert_eq!(found.iter().map(|p| (p.name.as_str(), p.file.as_str(), p.set[0].as_str())).collect::<Vec<_>>(), [
        ("9950x", "veristat/9950x.json", "nr_cpu_ids = 32"),
        ("two-sockets", "veristat/two sockets.json", "nr_cpu_ids = 64"),
        ("alone", "alone.json", "nr_cpu_ids = 8"),
    ]);
    assert_eq!(found[2].sha256, sha256::hex(dump(8).as_bytes()));

    let identity = json!({"label": "s", "presets": found.iter().map(Preset::record).collect::<Value>()});
    let texts = recorded(identity.as_object().unwrap());
    assert_eq!(texts[0], ("9950x".to_string(), "nr_cpu_ids = 32\nsmt = 1\n".to_string()), "a constant a line, as veristat's -G @FILE reads them");
    assert_eq!(texts.len(), 3);
    assert!(recorded(json!({"label": "s"}).as_object().unwrap()).is_empty(), "a build that named none has none");

    fs::create_dir_all(dir.join("empty")).unwrap();
    fs::write(dir.join("bare.json"), r#"[{"value": {".rodata": []}}]"#).unwrap();
    fs::create_dir_all(dir.join("twice")).unwrap();
    fs::write(dir.join("twice/alone.json"), dump(2)).unwrap();
    let at = |path: &str| Path::new(&dir).join(path).display().to_string();
    for (words, says) in [
        (&["gone"][..], format!("preset {}: No such file or directory", at("gone"))),
        (&["empty"][..], format!("preset {}: the folder holds no .json", at("empty"))),
        (&["bare.json"][..], format!("preset {}: it sets no constant", at("bare.json"))),
        (&["alone.json", "twice"][..], format!("preset {}: another preset is named alone", at("twice/alone.json"))),
    ] {
        assert_eq!(named(words).unwrap_err(), says);
    }
}
