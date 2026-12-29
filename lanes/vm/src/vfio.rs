//! The host's own devices a run gives its guest, each a PCI device QEMU
//! takes through vfio-pci: Which of them a list of QEMU's options names, and
//! what the box lacks for QEMU to take them. All of it is read, from sysfs
//! and from the nodes under /dev/vfio. PRISM binds no device, loads no
//! module and gives no node away.

use std::fs;
use std::path::Path;

use prism_core::user::User;

/// QEMU's devices that take a PCI device of the host's.
const TAKES: [&str; 2] = ["vfio-pci", "vfio-pci-nohotplug"];
/// The drivers a device may stay with while its group is a guest's: vfio-pci
/// itself, the stub that holds a device for no one and the port driver of a
/// PCIe bridge, none of which reaches memory through the IOMMU.
const STAYS: [&str; 3] = ["vfio-pci", "pci-stub", "pcieport"];
/// How a device comes to vfio-pci, as a lack's fix.
const BIND: &str = "Give it to vfio-pci as root, by its driver_override and the bus's drivers_probe in sysfs";
/// What QEMU locks beside the guest's memory with a device of the host's in
/// it: The device pins the guest's memory whole, and the machine's firmware
/// and ROMs with it. libvirt allows a guest the same.
pub const MARGIN: u64 = 1 << 30;

/// The PCI address `host` names, as sysfs writes it, in domain 0000 where it
/// gives none: None for what is no address.
fn address(host: &str) -> Option<String> {
    let (rest, function) = host.rsplit_once('.')?;
    let mut parts: Vec<&str> = rest.split(':').collect();
    let (slot, bus) = (parts.pop()?, parts.pop()?);
    let domain = parts.pop().unwrap_or("0");
    if !parts.is_empty() {
        return None;
    }
    let hex = |text: &str, digits: usize, most: u32| {
        let written = (1..=digits).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit());
        u32::from_str_radix(text, 16).ok().filter(|n| written && *n <= most)
    };
    Some(format!("{:04x}:{:02x}:{:02x}.{:x}", hex(domain, 4, 0xffff)?, hex(bus, 2, 0xff)?, hex(slot, 2, 0x1f)?, hex(function, 1, 7)?))
}

/// The host's PCI devices `words` give a guest, each by its address as sysfs
/// writes it, in the list's order: An error is the word of a device that
/// names none, or of one a word before it gave already, with why.
pub fn devices(words: &[String]) -> Result<Vec<String>, String> {
    let mut given = Vec::new();
    for pair in words.windows(2) {
        let (option, value) = (&pair[0], &pair[1]);
        let mut fields = value.split(',');
        if option != "-device" || !fields.next().is_some_and(|device| TAKES.contains(&device)) {
            continue;
        }
        let Some(address) = fields.find_map(|field| field.strip_prefix("host=")).and_then(address) else {
            return Err(format!("{value}: A device of the host's is named by host= and its PCI address, as in host=0000:06:00.0"));
        };
        if given.contains(&address) {
            return Err(format!("{value}: {address} is given twice"));
        }
        given.push(address);
    }
    Ok(given)
}

/// The driver that holds the device whose folder of sysfs is `device`: None
/// where none does.
fn driver(device: &Path) -> Option<String> {
    let held = fs::read_link(device.join("driver")).ok()?;
    held.file_name().map(|name| name.to_string_lossy().into_owned())
}

/// What the box under `root`, / on a box, lacks for QEMU as `me` to take
/// `devices`, each lack with its fix, so one pass says all of them: vfio-pci
/// loaded, each device there, in a group of the IOMMU's and bound to
/// vfio-pci, nothing else of its group left with a driver of the host's, and
/// the group's node `me`'s to open. Empty for no devices.
pub fn lacks(root: &Path, devices: &[String], me: &User) -> Vec<String> {
    let mut lacks = Vec::new();
    if devices.is_empty() {
        return lacks;
    }
    let pci = root.join("sys/bus/pci");
    if !pci.join("drivers/vfio-pci").is_dir() {
        lacks.push("vfio-pci is not loaded, and it is what hands a guest a device of the host's: sudo modprobe vfio-pci".into());
    }
    let container = root.join("dev/vfio/vfio");
    if me.opens(&container) == Some(false) {
        lacks.push(format!("{0} is not {1}'s to open, and QEMU opens it ahead of any group: sudo chmod a+rw {0}", container.display(), me.name));
    }
    let mut groups: Vec<String> = Vec::new();
    let mut off = false;
    for address in devices {
        let device = pci.join("devices").join(address);
        if !device.exists() {
            lacks.push(format!("the box has no PCI device {address}: Name it by its address as lspci -D prints it"));
            continue;
        }
        match driver(&device).as_deref() {
            Some("vfio-pci") => {}
            Some(held) => lacks.push(format!("{address} is {held}'s, and a device given to a guest is vfio-pci's: {BIND}, once nothing on the host uses it")),
            None => lacks.push(format!("{address} has no driver, and a device given to a guest is vfio-pci's: {BIND}")),
        }
        let group = fs::read_link(device.join("iommu_group")).ok().and_then(|group| group.file_name().map(|name| name.to_string_lossy().into_owned()));
        match group {
            Some(group) if !groups.contains(&group) => groups.push(group),
            Some(_) => {}
            None if !off => {
                off = true;
                lacks.push(format!(
                    "{address} is in no group of the IOMMU's, which is off: Turn AMD-Vi or VT-d on in the firmware, with intel_iommu=on on the kernel's command line for an Intel CPU"
                ));
            }
            None => {}
        }
    }
    for group in &groups {
        let members = root.join("sys/kernel/iommu_groups").join(group).join("devices");
        let mut beside: Vec<String> =
            fs::read_dir(&members).map(|entries| entries.flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        beside.sort();
        for member in beside.iter().filter(|member| !devices.contains(member)) {
            if let Some(held) = driver(&members.join(member)).filter(|held| !STAYS.contains(&held.as_str())) {
                lacks.push(format!(
                    "{member} is {held}'s, in IOMMU group {group} with what the guest is given: A group leaves the host whole, so give the guest {member} too or unbind it as root"
                ));
            }
        }
        let node = root.join("dev/vfio").join(group);
        match me.opens(&node) {
            Some(true) => {}
            Some(false) => lacks.push(format!("{0} is not {1}'s to open: sudo chown {1} {0}", node.display(), me.name)),
            None => lacks.push(format!(
                "{0} is not there, the node of IOMMU group {group}: It comes as the group's first device is bound to vfio-pci, root's alone, and then sudo chown {1} {0}",
                node.display(),
                me.name
            )),
        }
    }
    lacks
}

/// Why QEMU cannot lock the `need` bytes a guest of `memory` takes under a
/// hard limit of `hard`, with its fix: None where the limit allows it, and
/// where PRISM is `root`, which raises the limit for QEMU alone.
pub fn limit_lack(need: u64, hard: u64, root: bool, memory: &str, me: &User) -> Option<String> {
    (!root && hard < need).then(|| {
        format!(
            "the locked-memory limit is {} KiB, and QEMU locks the guest's {memory} and {} GiB beside it for a device of the host's: Start this form through sudo, where PRISM raises the limit for QEMU alone, or raise {}'s hard memlock to {} KiB in /etc/security/limits.d and log in again",
            hard / 1024,
            MARGIN >> 30,
            me.name,
            need.div_ceil(1024)
        )
    })
}
