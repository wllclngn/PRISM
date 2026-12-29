//! The host's devices a run gives its guest: Read off a list of QEMU's
//! options, and held to what QEMU asks of a box against a stand-in of its
//! sysfs and its /dev, a folder of the test's own.

mod common;

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;

use common::fixture;
use prism_core::user::User;
use prism_vm::vfio;

fn list(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

/// A box's tree: What vfio-pci and the IOMMU show of it in sysfs, and the
/// nodes under /dev/vfio as files of the test's own.
struct Tree(PathBuf);

impl Tree {
    fn new(name: &str) -> Tree {
        let root = fixture(&format!("vm-vfio-{name}"));
        for folder in ["sys/bus/pci/devices", "sys/bus/pci/drivers", "sys/kernel/iommu_groups", "dev/vfio"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        Tree(root)
    }

    /// The user the tree's files are, who opens a node of mode 600.
    fn owner(&self) -> User {
        User::by_uid(fs::metadata(&self.0).unwrap().uid()).unwrap().expect("the test's user has a passwd entry")
    }

    /// A driver the box has loaded.
    fn driver(&self, name: &str) -> &Tree {
        fs::create_dir_all(self.0.join("sys/bus/pci/drivers").join(name)).unwrap();
        self
    }

    /// A PCI device at `address`: In IOMMU group `group` where one is named,
    /// and held by `driver` where one is.
    fn device(&self, address: &str, group: Option<&str>, driver: Option<&str>) -> &Tree {
        let device = self.0.join("sys/bus/pci/devices").join(address);
        fs::create_dir_all(&device).unwrap();
        if let Some(group) = group {
            let of = self.0.join("sys/kernel/iommu_groups").join(group);
            fs::create_dir_all(of.join("devices")).unwrap();
            symlink(&device, of.join("devices").join(address)).unwrap();
            symlink(&of, device.join("iommu_group")).unwrap();
        }
        if let Some(driver) = driver {
            self.driver(driver);
            symlink(self.0.join("sys/bus/pci/drivers").join(driver), device.join("driver")).unwrap();
        }
        self
    }

    /// The node `name` under /dev/vfio, with `mode`, in place of any there.
    fn node(&self, name: &str, mode: u32) -> &Tree {
        let node = self.0.join("dev/vfio").join(name);
        let _ = fs::remove_file(&node);
        fs::write(&node, "").unwrap();
        fs::set_permissions(&node, fs::Permissions::from_mode(mode)).unwrap();
        self
    }

    fn lacks(&self, devices: &[&str]) -> Vec<String> {
        vfio::lacks(&self.0, &list(devices), &self.owner())
    }

    fn dev(&self, name: &str) -> String {
        self.0.join("dev/vfio").join(name).display().to_string()
    }
}

const CARD: [&str; 4] = ["0000:06:00.0", "0000:06:00.1", "0000:06:00.2", "0000:06:00.3"];
const BIND: &str = "Give it to vfio-pci as root, by its driver_override and the bus's drivers_probe in sysfs";

#[test]
fn a_lists_devices_of_the_hosts_are_read_by_their_addresses_as_sysfs_writes_them() {
    let words = list(&[
        "-machine", "q35",
        "-device", "vfio-pci,host=6:0.0,multifunction=on",
        "-device", "qemu-xhci",
        "-device", "vfio-pci-nohotplug,x-vga=on,host=0001:0A:1f.7",
        "-device", "usb-host,vendorid=0x045e,productid=0x0b12",
        "-name", "vfio-pci,host=06:00.1",
        "-device",
    ]);
    assert_eq!(vfio::devices(&words).unwrap(), ["0000:06:00.0", "0001:0a:1f.7"], "a domain where one is given, and no word that is not a -device's");
    assert_eq!(vfio::devices(&[]).unwrap(), Vec::<String>::new());
    assert_eq!(vfio::devices(&list(&["-device", "vfio-pci-igd-lpc-bridge"])).unwrap(), Vec::<String>::new(), "a device QEMU makes for one of the host's");

    for host in ["", "06:00", "06:00.8", "06:20.0", "100:00.0", "g6:00.0", "00000:06:00.0", "0000:06:00:0", "+6:00.0", "06:00.0x", ":06:00.0"] {
        let word = format!("vfio-pci,host={host}");
        let said = vfio::devices(&list(&["-device", &word])).expect_err(host);
        assert_eq!(said, format!("{word}: A device of the host's is named by host= and its PCI address, as in host=0000:06:00.0"));
    }
    let unnamed = vfio::devices(&list(&["-device", "vfio-pci"])).unwrap_err();
    assert!(unnamed.starts_with("vfio-pci: A device of the host's is named by host="), "{unnamed}");
    let twice = vfio::devices(&list(&["-device", "vfio-pci,host=06:00.0", "-device", "vfio-pci,host=0000:6:0.0,id=again"])).unwrap_err();
    assert_eq!(twice, "vfio-pci,host=0000:6:0.0,id=again: 0000:06:00.0 is given twice");
}

#[test]
fn a_box_whose_devices_are_vfio_pcis_with_their_groups_node_open_lacks_nothing() {
    let tree = Tree::new("ready");
    for address in CARD {
        tree.device(address, Some("16"), Some("vfio-pci"));
    }
    tree.node("16", 0o600).node("vfio", 0o666);
    assert_eq!(tree.lacks(&CARD), Vec::<String>::new());
    assert_eq!(tree.lacks(&[]), Vec::<String>::new(), "and a run that gives nothing is held to nothing");

    // What the list leaves in the group lacks nothing where no driver of the
    // host's holds it: A function with none, a bridge's port and a stub.
    let partly = Tree::new("partly");
    partly.device(CARD[0], Some("16"), Some("vfio-pci")).device(CARD[1], Some("16"), None).node("16", 0o600);
    partly.device("0000:05:00.0", Some("16"), Some("pcieport")).device("0000:06:00.2", Some("16"), Some("pci-stub"));
    partly.device("0000:07:00.0", Some("17"), Some("nvme"));
    assert_eq!(partly.lacks(&CARD[..1]), Vec::<String>::new(), "another group's devices are the host's to keep");
}

#[test]
fn a_box_as_it_stands_names_each_lack_with_its_fix_in_one_pass() {
    // This box on a day its card drives the display: vfio-pci not loaded,
    // three functions with the host's drivers and one with none.
    let tree = Tree::new("stands");
    tree.device(CARD[0], Some("16"), Some("nvidia")).device(CARD[1], Some("16"), Some("snd_hda_intel"));
    tree.device(CARD[2], Some("16"), Some("xhci_hcd")).device(CARD[3], Some("16"), None).node("vfio", 0o666);
    let (me, node) = (tree.owner().name, tree.dev("16"));
    let held = |address: &str, driver: &str| format!("{address} is {driver}'s, and a device given to a guest is vfio-pci's: {BIND}, once nothing on the host uses it");
    assert_eq!(
        tree.lacks(&CARD),
        [
            "vfio-pci is not loaded, and it is what hands a guest a device of the host's: sudo modprobe vfio-pci".to_string(),
            held(CARD[0], "nvidia"),
            held(CARD[1], "snd_hda_intel"),
            held(CARD[2], "xhci_hcd"),
            format!("{} has no driver, and a device given to a guest is vfio-pci's: {BIND}", CARD[3]),
            format!("{node} is not there, the node of IOMMU group 16: It comes as the group's first device is bound to vfio-pci, root's alone, and then sudo chown {me} {node}"),
        ]
    );
}

#[test]
fn a_device_the_list_leaves_with_a_driver_of_the_hosts_holds_its_whole_group_back() {
    let tree = Tree::new("group");
    tree.device(CARD[0], Some("16"), Some("vfio-pci")).device(CARD[1], Some("16"), Some("snd_hda_intel")).node("16", 0o600);
    assert_eq!(
        tree.lacks(&CARD[..1]),
        ["0000:06:00.1 is snd_hda_intel's, in IOMMU group 16 with what the guest is given: A group leaves the host whole, so give the guest 0000:06:00.1 too or unbind it as root"]
    );
    // Given to the guest as well, it is held to what any given device is.
    let both = tree.lacks(&CARD[..2]);
    assert_eq!(both.len(), 1, "{both:#?}");
    assert!(both[0].starts_with("0000:06:00.1 is snd_hda_intel's, and a device given to a guest is vfio-pci's"), "{both:#?}");
}

#[test]
fn a_device_the_box_has_not_one_in_no_group_and_a_node_that_is_not_the_users_are_each_said() {
    let tree = Tree::new("absent");
    tree.driver("vfio-pci").device("0000:01:00.0", None, Some("vfio-pci")).device("0000:01:00.1", None, Some("vfio-pci"));
    assert_eq!(
        tree.lacks(&["ffff:ff:1f.7", "0000:01:00.0", "0000:01:00.1"]),
        [
            "the box has no PCI device ffff:ff:1f.7: Name it by its address as lspci -D prints it",
            "0000:01:00.0 is in no group of the IOMMU's, which is off: Turn AMD-Vi or VT-d on in the firmware, with intel_iommu=on on the kernel's command line for an Intel CPU",
        ],
        "an IOMMU that is off is said once"
    );

    let shut = Tree::new("shut");
    shut.device(CARD[0], Some("16"), Some("vfio-pci")).node("16", 0o000).node("vfio", 0o000);
    let me = shut.owner();
    assert_ne!(me.uid, 0, "the suite runs as a user: Root opens every node");
    let (container, node) = (shut.dev("vfio"), shut.dev("16"));
    assert_eq!(
        shut.lacks(&CARD[..1]),
        [
            format!("{container} is not {0}'s to open, and QEMU opens it ahead of any group: sudo chmod a+rw {container}", me.name),
            format!("{node} is not {0}'s to open: sudo chown {0} {node}", me.name),
        ]
    );
    // A node of another's that the user's group opens is the user's to open,
    // and its owner's no more.
    shut.node("16", 0o060).node("vfio", 0o666);
    let member = User { uid: 4_000_000_000, ..me };
    assert_eq!(vfio::lacks(&shut.0, &list(&CARD[..1]), &member), Vec::<String>::new());
    assert_eq!(shut.lacks(&CARD[..1]), [format!("{node} is not {0}'s to open: sudo chown {0} {node}", member.name)]);
}

#[test]
fn the_locked_memory_limit_is_a_lack_where_it_is_under_what_qemu_locks_and_prism_is_not_root() {
    let me = User { name: "tester".into(), uid: 1000, gid: 1000, home: PathBuf::from("/home/tester") };
    let need = (8u64 << 30) + vfio::MARGIN;
    assert_eq!(
        vfio::limit_lack(need, 8 << 20, false, "8G", &me).unwrap(),
        "the locked-memory limit is 8192 KiB, and QEMU locks the guest's 8G and 1 GiB beside it for a device of the host's: Start this form through sudo, where PRISM raises the limit for QEMU alone, or raise tester's hard memlock to 9437184 KiB in /etc/security/limits.d and log in again"
    );
    assert_eq!(vfio::limit_lack(need, 8 << 20, true, "8G", &me), None, "root raises it for QEMU");
    assert_eq!(vfio::limit_lack(need, need, false, "8G", &me), None, "a hard limit that takes it");
    assert_eq!(vfio::limit_lack(need, u64::MAX, false, "8G", &me), None, "no limit");
    assert!(vfio::limit_lack(need, need - 1, false, "8G", &me).is_some());
}
