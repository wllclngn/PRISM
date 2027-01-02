#[path = "../../../core/tests/common/mod.rs"]
mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use common::{as_a_user, fixture};
use prism_capture::install::{
    GIT_HINTS, MONTAUK_BINARIES, MONTAUK_BUILD_HINTS, MontaukPlan, MontaukRemoval, MontaukVersion, montauk_distro,
    montauk_hint_lines, montauk_plan, montauk_repo_version, montauk_version_of, place_montauk, remove_montauk,
};
use prism_core::paths;

/// A build folder holding `names`, each file its own name, and an empty bin.
fn build_and_bin(name: &str, names: &[&str]) -> (PathBuf, PathBuf) {
    let dir = fixture(name);
    let (build, bin) = (dir.join("build"), dir.join("bin"));
    fs::create_dir_all(&build).unwrap();
    fs::create_dir_all(&bin).unwrap();
    for n in names {
        fs::write(build.join(n), n).unwrap();
    }
    (build, bin)
}

fn v(text: &str) -> Option<MontaukVersion> {
    MontaukVersion::parse(text)
}

/// The clone is removed whole ahead of each install, so it is a folder of
/// PRISM's own, under PRISM's own in /tmp, and never the one montauk keeps
/// its recordings in.
#[test]
fn the_clone_is_a_folder_of_prisms_own_and_never_montauks() {
    let clone = paths::montauk_clone();
    assert_eq!(clone.parent(), Some(Path::new("/tmp/prism")));
    assert!(!Path::new("/tmp/montauk").starts_with(&clone) && !clone.starts_with("/tmp/montauk"), "{}", clone.display());
}

#[test]
fn an_install_for_the_run_places_one_set_and_its_removal_takes_the_same_set() {
    let (build, bin) = build_and_bin("set", &MONTAUK_BINARIES);
    place_montauk(&build, &bin).unwrap();
    for name in MONTAUK_BINARIES {
        let placed = bin.join(name);
        assert_eq!(fs::metadata(&placed).unwrap().permissions().mode() & 0o777, 0o755, "{name}");
        assert_eq!(fs::read_to_string(&placed).unwrap(), name);
    }
    assert_eq!(fs::read_dir(&bin).unwrap().count(), MONTAUK_BINARIES.len(), "nothing staged is left beside them");
    assert_eq!(MONTAUK_BINARIES, ["montauk", "sublimation"], "a run reads with both");
    let removal = remove_montauk(&bin);
    assert_eq!(removal, MontaukRemoval { removed: MONTAUK_BINARIES.to_vec(), left: Vec::new() });
    assert_eq!(fs::read_dir(&bin).unwrap().count(), 0, "the removal leaves the folder as the install found it");
}

#[test]
fn an_install_whose_build_lacks_a_binary_fails_naming_it() {
    let (build, bin) = build_and_bin("lacking", &["montauk"]);
    let e = place_montauk(&build, &bin).unwrap_err();
    assert!(e.to_string().contains(&build.join("sublimation").display().to_string()), "{e}");
}

#[test]
fn a_removal_reads_the_folder_again_for_what_it_left() {
    let (_, bin) = build_and_bin("one-gone", &[]);
    fs::write(bin.join("sublimation"), "").unwrap();
    assert_eq!(remove_montauk(&bin), MontaukRemoval { removed: vec!["sublimation"], left: Vec::new() }, "one already gone");
    // Root unlinks in a folder whatever its mode.
    as_a_user();
    let (_, kept) = build_and_bin("kept", &[]);
    for name in MONTAUK_BINARIES {
        fs::write(kept.join(name), "").unwrap();
    }
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o555)).unwrap();
    let removal = remove_montauk(&kept);
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(removal, MontaukRemoval { removed: Vec::new(), left: MONTAUK_BINARIES.to_vec() });
}

#[test]
fn the_version_gate_upgrades_only_a_montauk_it_reads_as_behind() {
    assert_eq!(montauk_plan(false, None, None), MontaukPlan::Missing);
    assert_eq!(montauk_plan(false, v("9.1.0"), v("9.2.0")), MontaukPlan::Missing);
    assert_eq!(montauk_plan(true, v("9.1.0"), None), MontaukPlan::Keep, "an unreachable repo keeps the installed montauk");
    assert_eq!(montauk_plan(true, None, v("9.2.0")), MontaukPlan::Keep, "so does a montauk that does not answer");
    assert_eq!(montauk_plan(true, v("9.1.0"), v("9.1.0")), MontaukPlan::Keep);
    assert_eq!(montauk_plan(true, v("9.2.0"), v("9.1.9")), MontaukPlan::Keep);
    assert_eq!(montauk_plan(true, v("9.1.0"), v("9.1")), MontaukPlan::Keep, "the longer sorts last, as along a comparison's axis");
    let early = montauk_plan(true, v("9.2.0-rc1"), v("9.2.0"));
    assert_eq!(early, MontaukPlan::Behind { installed: v("9.2.0-rc1").unwrap(), latest: v("9.2.0").unwrap() }, "a pre-release is behind its release");
    let behind = montauk_plan(true, v("9.9.0"), v("9.10.0"));
    assert_eq!(behind, MontaukPlan::Behind { installed: v("9.9.0").unwrap(), latest: v("9.10.0").unwrap() }, "parts compare as numbers");
}

#[test]
fn versions_read_from_montauks_json_and_its_repos_cmakelists() {
    let read = montauk_version_of(br#"{"version":"9.1.0","commit":"06c23b5420e2-dirty"}"#);
    assert_eq!(read.map(|v| v.to_string()).as_deref(), Some("9.1.0"));
    assert!(montauk_version_of(b"9.1.0\n").is_none(), "text is not montauk's JSON");
    assert!(montauk_version_of(br#"{"commit":"06c23b5420e2"}"#).is_none());
    let cmake = "cmake_minimum_required(VERSION 3.25)\n\nproject(montauk VERSION 9.2.0 LANGUAGES C CXX)\n";
    assert_eq!(montauk_repo_version(cmake).map(|v| v.to_string()).as_deref(), Some("9.2.0"));
    assert!(montauk_repo_version("project(other VERSION 1.0)").is_none());
    assert!(MontaukVersion::parse("unknown").is_none());
}

#[test]
fn the_hints_lead_with_the_boxs_own_distro() {
    let releases = [
        ("NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n", Some("cachyos")),
        ("ID=endeavouros\nID_LIKE=arch\n", Some("arch")),
        ("ID=linuxmint\nID_LIKE=\"ubuntu debian\"\n", Some("ubuntu")),
        ("ID=debian\n", Some("ubuntu")),
        ("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n", Some("opensuse")),
        ("ID=sles\nID_LIKE=suse\n", Some("opensuse")),
        ("ID=gentoo\n", Some("gentoo")),
        ("ID=nixos\n", Some("nixos")),
        ("ID=fedora\n", None),
    ];
    for (text, distro) in releases {
        assert_eq!(montauk_distro(text), distro, "{text:?}");
    }
    let distros = |hints: &[(&str, &str)]| hints.iter().map(|(d, _)| d.to_string()).collect::<Vec<_>>();
    assert_eq!(distros(&GIT_HINTS), distros(&MONTAUK_BUILD_HINTS), "both name every supported distro, in one order");
    let lines = montauk_hint_lines(&GIT_HINTS, Some("gentoo"));
    assert_eq!(lines.len(), GIT_HINTS.len());
    assert_eq!(lines[0], "gentoo    sudo emerge dev-vcs/git  <- your system");
    assert_eq!(lines[1], "cachyos   sudo pacman -S git");
    assert!(lines[1..].iter().all(|l| !l.contains("your system")));
    let unmarked = montauk_hint_lines(&MONTAUK_BUILD_HINTS, None);
    let order: Vec<&str> = unmarked.iter().filter_map(|l| l.split_whitespace().next()).collect();
    assert_eq!(order, ["cachyos", "arch", "gentoo", "opensuse", "ubuntu", "nixos"]);
    assert!(unmarked.iter().all(|l| !l.contains("your system")));
}
