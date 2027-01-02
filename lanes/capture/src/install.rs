//! montauk for a box without it: A clone of montauk's repo, built and
//! installed by montauk's own installer, with each supported distro's
//! command for what the build needs. An install for one run places
//! montauk's two binaries alone, so its removal takes away one set.

use std::cmp::Ordering;
use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use prism_core::tools;
use serde::Deserialize;

use crate::compare::version_cmp;

pub const MONTAUK_REPO: &str = "https://github.com/wllclngn/montauk.git";
/// The repo's CMakeLists on its default branch, which names montauk's
/// version: Read without a clone.
pub const MONTAUK_REPO_CMAKE: &str = "https://raw.githubusercontent.com/wllclngn/montauk/HEAD/CMakeLists.txt";
/// Where montauk's installer puts its binaries, and an install for one run
/// puts them.
pub const MONTAUK_BIN: &str = "/usr/local/bin";
/// What an install for one run places in MONTAUK_BIN and its removal takes
/// away, one set for both: An install without sublimation reads no run, and a
/// removal that misses it leaves the box dirtier than it found it.
pub const MONTAUK_BINARIES: [&str; 2] = [tools::MONTAUK, tools::SUBLIMATION];
/// What montauk's build needs beside git.
pub const MONTAUK_BUILD_TOOLS: [&str; 4] = ["cmake", "clang", "bpftool", "make"];

/// How each supported distro installs git.
pub const GIT_HINTS: [(&str, &str); 6] = [
    ("cachyos", "sudo pacman -S git"),
    ("arch", "sudo pacman -S git"),
    ("gentoo", "sudo emerge dev-vcs/git"),
    ("opensuse", "sudo zypper install git"),
    ("ubuntu", "sudo apt install git"),
    ("nixos", "nix-shell -p git   (or add git to configuration.nix)"),
];

/// How each supported distro installs what montauk's build needs.
pub const MONTAUK_BUILD_HINTS: [(&str, &str); 6] = [
    ("cachyos", "sudo pacman -S --needed base-devel cmake clang llvm libbpf bpf"),
    ("arch", "sudo pacman -S --needed base-devel cmake clang llvm libbpf bpf"),
    ("gentoo", "sudo emerge dev-build/cmake sys-devel/clang sys-devel/llvm dev-libs/libbpf dev-util/bpftool"),
    (
        "opensuse",
        "sudo zypper install -t pattern devel_basis; sudo zypper install cmake clang llvm libbpf-devel bpftool",
    ),
    ("ubuntu", "sudo apt install build-essential cmake clang llvm libbpf-dev linux-tools-generic"),
    ("nixos", "nix-shell -p cmake clang llvm libbpf bpftool gnumake"),
];

/// A montauk version as it is said, which `version_cmp` orders.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MontaukVersion(String);

impl MontaukVersion {
    /// `text` where it holds a digit: None for text that names no version.
    pub fn parse(text: &str) -> Option<MontaukVersion> {
        let text = text.trim();
        text.chars().any(|c| c.is_ascii_digit()).then(|| MontaukVersion(text.to_string()))
    }
}

impl fmt::Display for MontaukVersion {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Deserialize)]
struct VersionJson {
    version: String,
}

/// The version `montauk --analyze --version --json` prints.
pub fn montauk_version_of(json: &[u8]) -> Option<MontaukVersion> {
    let read: VersionJson = serde_json::from_slice(json).ok()?;
    MontaukVersion::parse(&read.version)
}

/// The version a CMakeLists of montauk's names in its project line.
pub fn montauk_repo_version(cmakelists: &str) -> Option<MontaukVersion> {
    const LINE: &str = "project(montauk VERSION ";
    let at = cmakelists.find(LINE)? + LINE.len();
    let version: String = cmakelists[at..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    MontaukVersion::parse(&version)
}

/// What a run does about montauk before it starts.
#[derive(Debug, PartialEq, Eq)]
pub enum MontaukPlan {
    /// montauk runs as it is: Installed and current, or installed with either
    /// version unknown, since a run on the installed montauk beats none.
    Keep,
    /// Installed and behind its repo: An upgrade is offered.
    Behind { installed: MontaukVersion, latest: MontaukVersion },
    /// Not installed: An install is offered.
    Missing,
}

/// The plan for a box where montauk is `installed` or not, at `version`,
/// with its repo at `latest`.
pub fn montauk_plan(installed: bool, version: Option<MontaukVersion>, latest: Option<MontaukVersion>) -> MontaukPlan {
    match (installed, version, latest) {
        (false, ..) => MontaukPlan::Missing,
        (true, Some(installed), Some(latest)) if version_cmp(&installed.0, &latest.0) == Ordering::Less => MontaukPlan::Behind { installed, latest },
        _ => MontaukPlan::Keep,
    }
}

/// The hints' distro that os-release's ID and ID_LIKE name, a family read as
/// the distro the hints give for it: suse as opensuse, debian as ubuntu.
pub fn montauk_distro(os_release: &str) -> Option<&'static str> {
    let named: String = os_release
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(key, _)| *key == "ID" || *key == "ID_LIKE")
        .map(|(_, value)| format!(" {}", value.trim().trim_matches('"').to_lowercase()))
        .collect();
    let families = [
        ("cachyos", "cachyos"),
        ("arch", "arch"),
        ("gentoo", "gentoo"),
        ("opensuse", "opensuse"),
        ("suse", "opensuse"),
        ("ubuntu", "ubuntu"),
        ("debian", "ubuntu"),
        ("nixos", "nixos"),
    ];
    families.into_iter().find(|(key, _)| named.contains(key)).map(|(_, distro)| distro)
}

/// Each distro's command from `hints`, one line each: The box's `distro`
/// first and marked, then the rest in the order `hints` gives them.
pub fn montauk_hint_lines(hints: &[(&str, &str)], distro: Option<&str>) -> Vec<String> {
    let own = hints.iter().filter(|(d, _)| Some(*d) == distro).map(|(d, hint)| format!("{d:9} {hint}  <- your system"));
    let rest = hints.iter().filter(|(d, _)| Some(*d) != distro).map(|(d, hint)| format!("{d:9} {hint}"));
    own.chain(rest).collect()
}

/// Put the binaries montauk's build left in `build` into `bin`, each mode
/// 755: Copied in beside its place and renamed over it, so a montauk still
/// running keeps its own file.
pub fn place_montauk(build: &Path, bin: &Path) -> io::Result<()> {
    for name in MONTAUK_BINARIES {
        let from = build.join(name);
        let staged = bin.join(format!(".{name}.new"));
        let _ = fs::remove_file(&staged);
        fs::copy(&from, &staged).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", from.display())))?;
        fs::set_permissions(&staged, fs::Permissions::from_mode(0o755))?;
        fs::rename(&staged, bin.join(name))?;
    }
    Ok(())
}

/// What the removal of an install for one run did.
#[derive(Debug, PartialEq, Eq)]
pub struct MontaukRemoval {
    pub removed: Vec<&'static str>,
    /// What is still in the folder, read from it again once the removal ran:
    /// A removal that says it worked and leaves a binary is worse than one
    /// that says it failed.
    pub left: Vec<&'static str>,
}

/// Remove the binaries an install for one run placed in `bin`.
pub fn remove_montauk(bin: &Path) -> MontaukRemoval {
    let removed = MONTAUK_BINARIES.into_iter().filter(|n| bin.join(n).is_file() && fs::remove_file(bin.join(n)).is_ok()).collect();
    let left = MONTAUK_BINARIES.into_iter().filter(|n| bin.join(n).is_file()).collect();
    MontaukRemoval { removed, left }
}
