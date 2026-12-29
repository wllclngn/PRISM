mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use common::fixture;
use prism_core::user::User;
use prism_vm::rig::{Rig, digest, read_json, stamp, write_json, write_whole};
use prism_vm::sha256;
use serde_json::json;

#[test]
fn a_run_is_stamped_at_utc_by_the_calendar() {
    for (secs, want) in [
        (0, "19700101-000000Z"),
        (946_684_799, "19991231-235959Z"),
        (951_868_800, "20000301-000000Z"),
        (1_709_210_096, "20240229-123456Z"),
        (1_800_000_000, "20270115-080000Z"),
        (4_102_444_800, "21000101-000000Z"),
        (4_107_542_400, "21000301-000000Z"),
    ] {
        assert_eq!(stamp(UNIX_EPOCH + Duration::from_secs(secs)), want, "{secs}");
    }
    let (earlier, later) = (stamp(UNIX_EPOCH + Duration::from_secs(1_799_999_999)), stamp(UNIX_EPOCH + Duration::from_secs(1_800_000_000)));
    assert!(earlier < later, "a later run's name sorts after an earlier one's");
}

#[test]
fn a_key_is_its_named_inputs_in_any_order() {
    let key = digest(&[("sha", "abc"), ("cc", "gcc"), ("extra", "")]);
    assert_eq!(key, sha256::hex(b"cc=gcc\nextra=\nsha=abc")[..16]);
    assert_eq!(digest(&[("extra", ""), ("sha", "abc"), ("cc", "gcc")]), key);
    assert_ne!(digest(&[("sha", "abc"), ("cc", "clang"), ("extra", "")]), key);
    assert_ne!(digest(&[("sha", "abc"), ("cc", "gcc")]), key, "an input named empty is still an input");
}

#[test]
fn a_record_is_written_whole_with_its_keys_in_order_and_one_that_is_not_there_reads_empty() {
    let at = fixture("json");
    let me = User::invoking().unwrap();
    let path = at.join("made/below/identity.json");
    write_json(&path, &json!({"sha": "abc", "key": "k", "env": ["A=1"], "config": {"z": 1, "a": 2}}), &me).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\n  \"config\": {\n    \"a\": 2,\n    \"z\": 1\n  },\n  \"env\": [\n    \"A=1\"\n  ],\n  \"key\": \"k\",\n  \"sha\": \"abc\"\n}\n");
    let read = read_json(&path);
    assert_eq!((read["key"].as_str(), read["env"][0].as_str()), (Some("k"), Some("A=1")));
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "nothing is left beside it");

    for (name, text) in [("broken.json", "{\"key\": "), ("list.json", "[1, 2]"), ("empty.json", "")] {
        write_whole(&at.join(name), text.as_bytes(), &me).unwrap();
        assert!(read_json(&at.join(name)).is_empty(), "{name}");
    }
    assert!(read_json(&at.join("absent.json")).is_empty());
    assert!(write_whole(Path::new("/"), b"", &me).is_err(), "a path that names no file");
}

#[test]
fn the_rig_keeps_in_the_users_cache_and_builds_under_tmp() {
    let rig = Rig::of(Path::new("/home/tester"));
    assert_eq!(rig.cache, Path::new("/home/tester/.cache/prism/vm-matrix"));
    assert_eq!((rig.build.as_path(), rig.logs.as_path()), (Path::new("/tmp/PRISM-build/vm-matrix"), Path::new("/tmp/prism/vm-matrix")));
    assert_eq!(rig.linux(), Path::new("/tmp/PRISM-build/vm-matrix/linux"));
    for (place, name) in [(rig.kernels(), "kernels"), (rig.schedulers(), "schedulers"), (rig.images(), "images"), (rig.tools(), "tools"), (rig.repos(), "repos"), (rig.tickets(), "tickets")] {
        assert_eq!(place, rig.cache.join(name));
    }
}
