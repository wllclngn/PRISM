use std::path::{Path, PathBuf};

use prism_core::paths::TMP;
use prism_core::user::User;
use prism_records::{Layout, file_safe};

fn someone() -> User {
    User { name: "someone".into(), uid: 1234, gid: 1234, home: PathBuf::from("/home/someone") }
}

#[test]
fn reports_go_to_the_users_cache_and_recordings_to_tmp() {
    let layout = Layout::for_user(&someone());
    assert_eq!(layout.cache, Path::new("/home/someone/.cache/prism"));
    assert_eq!(layout.tmp, Path::new(TMP));
    assert_eq!(TMP, "/tmp/prism");
}

#[test]
fn an_arm_is_filed_by_the_scheduler_the_kernel_named_then_its_mode() {
    assert_eq!(Layout::subject(Some("scx_one"), Some("Bench")), Path::new("scx_one/bench"));
    assert_eq!(Layout::subject(Some("scx_one"), None), Path::new("scx_one"));
    assert_eq!(Layout::subject(None, None), Path::new("eevdf"));
    assert_eq!(Layout::subject(Some(""), Some("")), Path::new("eevdf"));
    assert_eq!(Layout::subject(Some("../escape"), Some("a/b")), Path::new(".._escape/a_b"));
    assert_eq!(
        Layout::arm_dir(Path::new("/r"), Some("scx_one"), Some("light"), "20261217-120000"),
        Path::new("/r/scx_one/light/20261217-120000")
    );
}

#[test]
fn names_become_one_safe_path_component() {
    assert_eq!(file_safe("scx_one-1.0"), "scx_one-1.0");
    assert_eq!(file_safe("a/b c\"d"), "a_b_c_d");
    for unsafe_name in ["", ".", ".."] {
        assert_eq!(file_safe(unsafe_name), "_", "{unsafe_name:?}");
    }
}
