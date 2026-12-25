//! Which systems the app knows, how to recognise them, and where their newest release lives.
use std::cmp::Ordering;

use regex::Regex;
use serde_json::Value;

use crate::net::{Http, Res};

#[derive(Clone, Debug, PartialEq)]
pub enum Hash {
    Sha256(String),
    Sha512(String),
}

/// A release the app can download and verify by itself.
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub hash: Hash,
    /// Readable name without extension, e.g. "Ubuntu 26.04.1 Desktop".
    pub title: String,
}

impl Release {
    pub fn official_name(&self) -> &str {
        self.url.rsplit('/').next().unwrap_or(&self.url)
    }

    /// Keeps the naming style of the file being replaced.
    pub fn file_name(&self, old: Option<&str>) -> String {
        let official_style = old.is_some_and(|o| !o.contains(' '));
        if official_style {
            return self.official_name().to_owned();
        }
        let ext = self.official_name().rsplit('.').next().unwrap_or("iso");
        format!("{}.{ext}", self.title)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Category {
    Desktop,
    Server,
    Nas,
    Recovery,
    Windows,
}

/// A release that has to be downloaded in the browser.
#[derive(Clone, Debug)]
pub struct ManualRelease {
    pub version: String,
    /// Original file name, if known.
    pub file: Option<String>,
    /// Page that offers exactly this file.
    pub url: String,
}

type AutoFn = fn(&Http, Option<&str>) -> Res<Release>;
type ManualFn = fn(&Http, Option<&str>) -> Res<ManualRelease>;

pub enum Source {
    /// Direct download with a published checksum.
    Auto(AutoFn),
    /// Newest version can be looked up, but the file has to be fetched in a browser.
    /// The second field names the website, the third is its general page.
    Manual(ManualFn, &'static str, &'static str),
    /// No newer release will ever appear.
    Final,
}

/// What an image is or can do. Suggestions are derived from these.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Trait {
    // Family
    Debian,
    Ubuntu,
    Arch,
    Fedora,
    RedHat,
    Suse,
    Alpine,
    Microsoft,
    // Desktop environment
    Gnome,
    Kde,
    Cinnamon,
    Xfce,
    Lxqt,
    Cosmic,
    // Purpose
    Desktop,
    Beginner,
    Gaming,
    Light,
    Media,
    Server,
    Nas,
    Virtualization,
    Backup,
    Partitioning,
    Imaging,
    Rescue,
    WindowsRepair,
    Wiping,
    Security,
    Privacy,
}

pub struct Product {
    pub name: &'static str,
    pub category: Category,
    /// All of these words must be in the file name ...
    words: &'static [&'static str],
    /// ... and none of these.
    not: &'static [&'static str],
    version: &'static str,
    pub source: Source,
    pub traits: &'static [Trait],
    /// One line for the suggestion list.
    pub about: &'static str,
    /// Name on DistroWatch, for the popularity ranking.
    pub distrowatch: &'static str,
    /// Rebuilt daily, so a different size does not mean an outdated file.
    pub rolling: bool,
}

const BASE: Product = Product {
    name: "",
    category: Category::Desktop,
    words: &[],
    not: &[],
    version: DOTTED,
    source: Source::Final,
    traits: &[],
    about: "",
    distrowatch: "",
    rolling: false,
};

const DOTTED: &str = r"\d+(?:\.\d+)+";
const PLAIN: &str = r"\d+(?:\.\d+)*";
const YEAR_MONTH: &str = r"20\d\d\.\d\d";
const WINDOWS: &str = r"(?i)\d\dH\d";
const LTSC: &str = r"20\d\d";

const STRELEC: &str = "https://sergeistrelec.name/";
pub const MASSGRAVE_11: &str = "https://massgrave.dev/windows_11_links";
pub const MASSGRAVE_10: &str = "https://massgrave.dev/windows_10_links";
pub const MASSGRAVE_LTSC: &str = "https://massgrave.dev/windows_ltsc_links";

use Source::{Auto, Final, Manual};
use Trait::*;

/// The first match wins, so specific entries come before general ones.
pub static PRODUCTS: &[Product] = &[
    Product {
        name: "Ubuntu Desktop",
        category: Category::Desktop,
        words: &["ubuntu", "desktop"],
        not: &["server"],
        source: Auto(|h, _| ubuntu(h, "desktop", "Desktop")),
        traits: &[Ubuntu, Gnome, Desktop, Beginner],
        about: "The most widely supported Linux desktop",
        distrowatch: "ubuntu",
        ..BASE
    },
    Product {
        name: "Ubuntu Server",
        category: Category::Server,
        words: &["ubuntu", "server"],
        source: Auto(|h, _| ubuntu(h, "live-server", "Server")),
        traits: &[Ubuntu, Server],
        about: "Long-term supported server with a guided installer",
        distrowatch: "ubuntu",
        ..BASE
    },
    Product {
        name: "Kubuntu",
        category: Category::Desktop,
        words: &["kubuntu"],
        source: Auto(kubuntu),
        traits: &[Ubuntu, Kde, Desktop],
        about: "Ubuntu with the KDE Plasma desktop",
        distrowatch: "kubuntu",
        ..BASE
    },
    Product {
        name: "Xubuntu",
        category: Category::Desktop,
        words: &["xubuntu"],
        not: &["minimal"],
        source: Auto(|h, _| cdimage(h, "xubuntu", "Xubuntu {}")),
        traits: &[Ubuntu, Xfce, Desktop, Light],
        about: "Ubuntu for older PCs with the light Xfce desktop",
        distrowatch: "xubuntu",
        ..BASE
    },
    Product {
        name: "Lubuntu",
        category: Category::Desktop,
        words: &["lubuntu"],
        source: Auto(|h, _| cdimage(h, "lubuntu", "Lubuntu {}")),
        traits: &[Ubuntu, Lxqt, Desktop, Light],
        about: "Ubuntu for very old PCs with the small LXQt desktop",
        distrowatch: "lubuntu",
        ..BASE
    },
    Product {
        name: "Ubuntu Studio",
        category: Category::Desktop,
        words: &["ubuntustudio"],
        source: Auto(|h, _| cdimage(h, "ubuntustudio", "UbuntuStudio {}")),
        traits: &[Ubuntu, Kde, Desktop, Media],
        about: "Ubuntu with tools for audio, video and graphics work",
        distrowatch: "ubuntustudio",
        ..BASE
    },
    Product {
        name: "Zorin OS Core",
        category: Category::Desktop,
        words: &["zorin", "core"],
        not: &["beta"],
        version: PLAIN,
        source: Auto(zorin),
        traits: &[Ubuntu, Gnome, Desktop, Beginner],
        about: "Polished desktop that makes leaving Windows easy",
        distrowatch: "zorin",
        ..BASE
    },
    Product {
        name: "AnduinOS",
        category: Category::Desktop,
        words: &["anduinos"],
        source: Auto(anduin),
        traits: &[Ubuntu, Gnome, Desktop, Beginner],
        about: "Ubuntu base with a Windows 11 look",
        distrowatch: "anduinos",
        ..BASE
    },
    Product {
        name: "Pop!_OS",
        category: Category::Desktop,
        words: &["pop", "os"],
        not: &["nvidia"],
        source: Auto(pop_os),
        traits: &[Ubuntu, Cosmic, Desktop, Gaming],
        about: "Ubuntu base with the fast, tiling-friendly COSMIC desktop",
        distrowatch: "popos",
        ..BASE
    },
    Product {
        name: "Linux Mint Cinnamon",
        category: Category::Desktop,
        words: &["mint", "cinnamon"],
        not: &["lmde"],
        version: PLAIN,
        source: Auto(mint),
        traits: &[Ubuntu, Cinnamon, Desktop, Beginner],
        about: "Beginner-friendly desktop that feels familiar to Windows users",
        distrowatch: "mint",
        ..BASE
    },
    Product {
        name: "CachyOS Desktop",
        category: Category::Desktop,
        words: &["cachyos"],
        not: &["handheld"],
        version: r"\d{6}",
        source: Auto(cachy),
        traits: &[Arch, Kde, Desktop, Gaming],
        about: "Arch tuned for speed and gaming",
        distrowatch: "cachyos",
        ..BASE
    },
    Product {
        name: "EndeavourOS",
        category: Category::Desktop,
        words: &["endeavouros"],
        version: YEAR_MONTH,
        source: Auto(endeavour),
        traits: &[Arch, Kde, Desktop],
        about: "Arch with a friendly installer and few extras",
        distrowatch: "endeavour",
        ..BASE
    },
    Product {
        name: "Manjaro KDE",
        category: Category::Desktop,
        words: &["manjaro", "kde"],
        source: Auto(manjaro),
        traits: &[Arch, Kde, Desktop, Beginner],
        about: "Arch base with tested, slower updates",
        distrowatch: "manjaro",
        ..BASE
    },
    Product {
        name: "Arch Linux",
        category: Category::Desktop,
        words: &["archlinux"],
        version: YEAR_MONTH,
        source: Auto(arch),
        traits: &[Arch, Light],
        about: "Minimal installer to build your own system",
        distrowatch: "arch",
        ..BASE
    },
    Product {
        name: "Fedora Workstation",
        category: Category::Desktop,
        words: &["fedora", "workstation"],
        version: PLAIN,
        source: Auto(|h, _| fedora(h, "Workstation", "Workstation")),
        traits: &[Fedora, Gnome, Desktop],
        about: "Clean GNOME desktop with recent kernels, good for new hardware",
        distrowatch: "fedora",
        ..BASE
    },
    Product {
        name: "Fedora KDE",
        category: Category::Desktop,
        words: &["fedora", "kde"],
        version: PLAIN,
        source: Auto(|h, _| fedora(h, "KDE", "KDE")),
        traits: &[Fedora, Kde, Desktop],
        about: "KDE Plasma desktop with recent kernels, good for new hardware",
        distrowatch: "fedora",
        ..BASE
    },
    Product {
        name: "openSUSE Tumbleweed",
        category: Category::Desktop,
        words: &["opensuse", "tumbleweed", "dvd"],
        version: r"20\d\d\.?\d\d",
        source: Auto(tumbleweed),
        traits: &[Suse, Kde, Gnome, Desktop],
        about: "Always current, with automated tests and easy rollback",
        distrowatch: "opensuse",
        rolling: true,
        ..BASE
    },
    Product {
        name: "Kali Linux",
        category: Category::Desktop,
        words: &["kali", "installer"],
        not: &["netinst", "everything", "purple"],
        source: Auto(kali),
        traits: &[Debian, Xfce, Security],
        about: "Toolbox for penetration tests and security training",
        distrowatch: "kali",
        ..BASE
    },
    Product {
        name: "Parrot Security",
        category: Category::Desktop,
        words: &["parrot", "security"],
        not: &["tuned"],
        source: Auto(parrot),
        traits: &[Debian, Kde, Security, Privacy],
        about: "Security tools on a system light enough for daily use",
        distrowatch: "parrot",
        ..BASE
    },
    Product {
        name: "Tails",
        category: Category::Desktop,
        words: &["tails"],
        source: Auto(tails),
        traits: &[Debian, Gnome, Privacy],
        about: "Routes everything through Tor and leaves no traces",
        distrowatch: "tails",
        ..BASE
    },
    Product {
        name: "Armbian GNOME",
        category: Category::Desktop,
        words: &["armbian", "gnome"],
        source: Auto(|h, old| armbian(h, old, "gnome", "GNOME")),
        traits: &[Ubuntu, Gnome, Desktop],
        distrowatch: "armbian",
        ..BASE
    },
    Product {
        name: "Armbian Minimal",
        category: Category::Server,
        words: &["armbian", "minimal"],
        not: &["cloud"],
        source: Auto(|h, old| armbian(h, old, "minimal", "Minimal")),
        traits: &[Debian, Server, Light],
        distrowatch: "armbian",
        ..BASE
    },
    Product {
        name: "MX Linux Xfce",
        category: Category::Desktop,
        words: &["mx", "xfce"],
        not: &["ahs", "386"],
        source: Auto(mx),
        traits: &[Debian, Xfce, Desktop, Light, Beginner],
        about: "Fast, stable desktop with handy tools of its own, also for older PCs",
        distrowatch: "mx",
        ..BASE
    },
    Product {
        name: "Debian netinst",
        category: Category::Server,
        words: &["debian", "netinst"],
        not: &["edu", "mac"],
        source: Auto(debian),
        traits: &[Debian, Server, Light],
        about: "Tiny installer for a rock-solid server or desktop, needs a network connection",
        distrowatch: "debian",
        ..BASE
    },
    Product {
        name: "AlmaLinux Minimal",
        category: Category::Server,
        words: &["almalinux", "minimal"],
        source: Auto(alma),
        traits: &[RedHat, Server],
        about: "Free, compatible alternative to Red Hat Enterprise Linux",
        distrowatch: "alma",
        ..BASE
    },
    Product {
        name: "Alpine Linux",
        category: Category::Server,
        words: &["alpine", "standard"],
        source: Auto(alpine),
        traits: &[Alpine, Server, Light],
        about: "Tiny, secure system for containers and appliances",
        distrowatch: "alpine",
        ..BASE
    },
    Product {
        name: "Proxmox Backup Server",
        category: Category::Server,
        words: &["proxmox", "backup"],
        source: Auto(|h, _| proxmox(h, "proxmox-backup-server", "Proxmox Backup Server")),
        traits: &[Debian, Server, Backup],
        about: "Deduplicated backups for virtual machines, containers and PCs",
        distrowatch: "proxmox",
        ..BASE
    },
    Product {
        name: "Proxmox VE",
        category: Category::Server,
        words: &["proxmox", "ve"],
        source: Auto(|h, _| proxmox(h, "proxmox-ve", "Proxmox VE")),
        traits: &[Debian, Server, Virtualization],
        about: "Turns a PC into a host for virtual machines and containers",
        distrowatch: "proxmox",
        ..BASE
    },
    Product {
        name: "TrueNAS",
        category: Category::Nas,
        words: &["truenas"],
        not: &["core"],
        source: Auto(truenas),
        traits: &[Debian, Nas, Server],
        about: "Storage server with ZFS, snapshots and apps",
        distrowatch: "truenas",
        ..BASE
    },
    Product {
        name: "ZimaOS",
        category: Category::Nas,
        words: &["zimaos"],
        source: Auto(zimaos),
        traits: &[Nas, Server],
        about: "Simple home cloud with an app store",
        distrowatch: "zimaos",
        ..BASE
    },
    Product {
        name: "OpenMediaVault",
        category: Category::Nas,
        words: &["openmediavault"],
        source: Auto(openmediavault),
        traits: &[Debian, Nas, Server],
        about: "Light NAS system that runs on almost anything",
        distrowatch: "openmediavault",
        ..BASE
    },
    Product {
        name: "GParted Live",
        category: Category::Recovery,
        words: &["gparted"],
        source: Auto(gparted),
        traits: &[Debian, Partitioning],
        about: "Resizes, moves and repairs partitions",
        distrowatch: "gparted",
        ..BASE
    },
    Product {
        name: "SystemRescue",
        category: Category::Recovery,
        words: &["systemrescue"],
        source: Auto(system_rescue),
        traits: &[Arch, Xfce, Rescue, Partitioning],
        about: "Toolkit for broken systems: disks, file systems, networking, memory test",
        distrowatch: "systemrescue",
        ..BASE
    },
    Product {
        name: "Rescuezilla",
        category: Category::Recovery,
        words: &["rescuezilla"],
        source: Auto(rescuezilla),
        traits: &[Ubuntu, Imaging],
        about: "Point-and-click disk imaging and cloning, compatible with Clonezilla",
        distrowatch: "rescuezilla",
        ..BASE
    },
    Product {
        name: "Clonezilla",
        category: Category::Recovery,
        words: &["clonezilla"],
        source: Auto(clonezilla),
        traits: &[Debian, Imaging],
        about: "Fast disk imaging and cloning in text mode, also over the network",
        distrowatch: "clonezilla",
        ..BASE
    },
    Product {
        name: "ShredOS",
        category: Category::Recovery,
        words: &["shredos"],
        not: &["lite", "i686"],
        version: r"0\.\d+\.\d+",
        source: Auto(shredos),
        traits: &[Wiping],
        about: "Securely erases disks before you sell or recycle them",
        ..BASE
    },
    Product {
        name: "Hiren's BootCD PE",
        category: Category::Recovery,
        words: &["hbcd"],
        source: Auto(hirens),
        traits: &[Microsoft, WindowsRepair, Rescue],
        about: "Windows rescue system with password, recovery and driver tools",
        ..BASE
    },
    Product {
        name: "Sergei Strelec WinPE",
        category: Category::Recovery,
        words: &["strelec"],
        version: YEAR_MONTH,
        source: Manual(strelec, "sergeistrelec.name", STRELEC),
        traits: &[Microsoft, WindowsRepair, Rescue, Partitioning],
        ..BASE
    },
    Product {
        name: "Windows 11 IoT LTSC",
        category: Category::Windows,
        words: &["windows", "11", "iot", "ltsc"],
        version: LTSC,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_LTSC, r"11_iot_enterprise_ltsc_(20\d\d)", old),
            "massgrave.dev",
            MASSGRAVE_LTSC,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 11 LTSC",
        category: Category::Windows,
        words: &["windows", "11", "ltsc"],
        version: LTSC,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_LTSC, r"11_enterprise_ltsc_(20\d\d)", old),
            "massgrave.dev",
            MASSGRAVE_LTSC,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 10 IoT LTSC",
        category: Category::Windows,
        words: &["windows", "10", "iot", "ltsc"],
        version: LTSC,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_LTSC, r"10_iot_enterprise_ltsc_(20\d\d)", old),
            "massgrave.dev",
            MASSGRAVE_LTSC,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 10 LTSC",
        category: Category::Windows,
        words: &["windows", "10", "ltsc"],
        version: LTSC,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_LTSC, r"10_enterprise_ltsc_(20\d\d)", old),
            "massgrave.dev",
            MASSGRAVE_LTSC,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 11 IoT",
        category: Category::Windows,
        words: &["windows", "11", "iot"],
        version: WINDOWS,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_11, r"11_iot_enterprise_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old),
            "massgrave.dev",
            MASSGRAVE_11,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 10 IoT",
        category: Category::Windows,
        words: &["windows", "10", "iot"],
        version: WINDOWS,
        source: Manual(
            |h, old| massgrave(h, MASSGRAVE_10, r"10_iot_enterprise_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old),
            "massgrave.dev",
            MASSGRAVE_10,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 11 Business",
        category: Category::Windows,
        words: &["windows", "11", "business"],
        not: &["server", "x86"],
        version: WINDOWS,
        source: Manual(
            |h, old| {
                massgrave(h, MASSGRAVE_11, r"11_business_editions_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old)
            },
            "massgrave.dev",
            MASSGRAVE_11,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 10 Business",
        category: Category::Windows,
        words: &["windows", "10", "business"],
        not: &["server", "x86"],
        version: WINDOWS,
        source: Manual(
            |h, old| {
                massgrave(h, MASSGRAVE_10, r"10_business_editions_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old)
            },
            "massgrave.dev",
            MASSGRAVE_10,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 11",
        category: Category::Windows,
        words: &["windows", "11"],
        not: &["server", "x86"],
        version: WINDOWS,
        source: Manual(
            |h, old| {
                massgrave(h, MASSGRAVE_11, r"11_consumer_editions_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old)
            },
            "massgrave.dev",
            MASSGRAVE_11,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 10",
        category: Category::Windows,
        words: &["windows", "10"],
        not: &["server", "x86"],
        version: WINDOWS,
        source: Manual(
            |h, old| {
                massgrave(h, MASSGRAVE_10, r"10_consumer_editions_version_(\d\dh\d(?:_updated_[a-z]+_20\d\d)?)", old)
            },
            "massgrave.dev",
            MASSGRAVE_10,
        ),
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows 7",
        category: Category::Windows,
        words: &["windows", "7"],
        version: r"(?i)SP\d",
        source: Final,
        traits: &[Microsoft, Desktop],
        ..BASE
    },
    Product {
        name: "Windows XP",
        category: Category::Windows,
        words: &["windows", "xp"],
        version: r"(?i)SP\d",
        source: Final,
        traits: &[Microsoft, Desktop],
        ..BASE
    },
];

impl Product {
    fn matches(&self, file: &str) -> bool {
        let lower = file.to_lowercase();
        let has = |word: &str| lower.split(|c: char| !c.is_alphanumeric()).any(|t| t == word);
        // "linuxmint" and "archlinux" style names are glued together, so allow the first word inside a token.
        let has_first = |word: &str| has(word) || (word.len() >= 4 && word != "ubuntu" && lower.contains(word));
        let arm = ["arm64", "aarch64"].iter().any(|w| has(w));
        !arm && has_first(self.words[0]) && self.words[1..].iter().all(|w| has(w)) && !self.not.iter().any(|w| has(w))
    }

    /// Version as written in a file name on the drive.
    pub fn installed_version(&self, file: &str) -> Option<String> {
        let version = re(self.version).find(file)?.as_str().to_uppercase();
        if self.version != WINDOWS {
            return Some(version);
        }
        Some(match month_year(file) {
            Some((month, year)) => format!("{version} ({} {year})", MONTHS[month - 1]),
            None => version,
        })
    }
}

pub fn identify(file: &str) -> Option<&'static Product> {
    PRODUCTS.iter().find(|p| p.matches(file))
}

/// Recognises a renamed file by the volume label inside the image.
pub fn identify_label(label: &str) -> Option<&'static Product> {
    let label = label.to_lowercase().replace('_', " ");
    let known = [
        ("ubuntu-server", "Ubuntu Server"),
        ("ubuntu 2", "Ubuntu Desktop"),
        ("fedora-ws", "Fedora Workstation"),
        ("fedora-kde", "Fedora KDE"),
        ("cos 2", "CachyOS Desktop"),
        ("eos 2", "EndeavourOS"),
        ("arch 2", "Arch Linux"),
        ("rescue1", "SystemRescue"),
        ("pop os", "Pop!_OS"),
        ("pve", "Proxmox VE"),
        ("pbs", "Proxmox Backup Server"),
        ("usb strelec", "Sergei Strelec WinPE"),
        ("debian 1", "Debian netinst"),
    ];
    match known.iter().find(|(start, _)| label.starts_with(start)) {
        Some((_, name)) => PRODUCTS.iter().find(|p| p.name == *name),
        None => identify(&label),
    }
}

// ---------------------------------------------------------------- versions

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const MONTHS_DE: [&str; 12] = ["Jan", "Feb", "Mär", "Apr", "Mai", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Dez"];
const MONTH_IN_NAME: &str =
    r"(?i)(jan|feb|mar|mär|mrz|apr|may|mai|jun|jul|aug|sep|oct|okt|nov|dec|dez)[a-zä]*[ _.-]+(20\d\d)";

fn month_year(s: &str) -> Option<(usize, u32)> {
    let c = re(MONTH_IN_NAME).captures(s)?;
    let name = c[1].to_lowercase();
    let month = match name.as_str() {
        "mrz" => 3,
        _ => 1 + (0..12).find(|i| MONTHS[*i].to_lowercase() == name || MONTHS_DE[*i].to_lowercase() == name)?,
    };
    Some((month, c[2].parse().ok()?))
}

/// Numbers that order two versions. Month names count as year, month.
fn key(version: &str) -> Vec<u64> {
    let head = re(MONTH_IN_NAME).replace(version, "").into_owned();
    let mut key: Vec<u64> = re(r"\d+").find_iter(&head).filter_map(|m| m.as_str().parse().ok()).collect();
    if let Some((month, year)) = month_year(version) {
        key.extend([year as u64, month as u64]);
    }
    key
}

pub fn compare(a: &str, b: &str) -> Ordering {
    key(a).cmp(&key(b))
}

/// New file name for an ISO the user downloaded by hand: the old name with the new version in it.
pub fn renamed(old: &str, version: &str) -> String {
    let mut name = old.to_owned();
    for pattern in [WINDOWS, YEAR_MONTH] {
        if let Some(new) = re(pattern).find(version) {
            name = re(pattern).replace(&name, new.as_str()).into_owned();
        }
    }
    if let (Some((month, year)), Some(old_date)) = (month_year(version), re(MONTH_IN_NAME).find(&name)) {
        let german = re(r"\bDE\b").is_match(&name);
        let month = if german { MONTHS_DE[month - 1] } else { MONTHS[month - 1] };
        name.replace_range(old_date.range(), &format!("{month} {year}"));
    }
    name
}

// ---------------------------------------------------------------- helpers

pub fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

fn newest<T>(found: impl IntoIterator<Item = (String, T)>, what: &str) -> Res<(String, T)> {
    found
        .into_iter()
        .max_by(|a, b| compare(&a.0, &b.0))
        .ok_or_else(|| format!("No {what} release found, the download page may have changed"))
}

/// Sub-directories of a web listing that match `pattern` (group 1), newest first.
fn dirs(http: &Http, url: &str, pattern: &str) -> Res<Vec<String>> {
    let page = http.text(url)?;
    let mut found: Vec<String> =
        re(&format!(r#"href="({pattern})/""#)).captures_iter(&page).map(|c| c[1].to_owned()).collect();
    found.sort_by(|a, b| compare(b, a));
    found.dedup();
    if found.is_empty() { Err(format!("Nothing found at {url}")) } else { Ok(found) }
}

/// Newest entry of a "<sha256>  <file>" list. Group 1 of `pattern` is the version.
fn from_sums(sums: &str, pattern: &str, what: &str) -> Res<(String, (String, String))> {
    let line = re(&format!(r"(?m)^([0-9a-f]{{64}})\s+\*?({pattern})\s*$"));
    newest(line.captures_iter(sums).map(|c| (c[3].to_owned(), (c[2].to_owned(), c[1].to_owned()))), what)
}

pub fn first_hash(text: &str, digits: usize) -> Res<String> {
    re(&format!(r"(?i)\b[0-9a-f]{{{digits}}}\b"))
        .find(text)
        .map(|m| m.as_str().to_lowercase())
        .ok_or_else(|| "The published checksum could not be read".to_owned())
}

fn release(http: &Http, title: String, version: String, url: String, sha256: String) -> Res<Release> {
    let size = http.size(&url)?;
    Ok(Release { version, url, size, hash: Hash::Sha256(sha256), title })
}

fn json(http: &Http, url: &str) -> Res<Value> {
    serde_json::from_str(&http.text(url)?).map_err(|e| format!("Unexpected answer from {url}: {e}"))
}

// ---------------------------------------------------------------- Linux sources

fn ubuntu(http: &Http, edition: &str, label: &str) -> Res<Release> {
    ubuntu_family(http, "https://releases.ubuntu.com/", "", "ubuntu", edition, &format!("Ubuntu {{}} {label}"))
}

fn kubuntu(http: &Http, _: Option<&str>) -> Res<Release> {
    ubuntu_family(
        http,
        "https://cdimage.ubuntu.com/kubuntu/releases/",
        "release/",
        "kubuntu",
        "desktop",
        "Kubuntu {} Desktop",
    )
}

fn cdimage(http: &Http, name: &str, title: &str) -> Res<Release> {
    let base = format!("https://cdimage.ubuntu.com/{name}/releases/");
    ubuntu_family(http, &base, "release/", name, "desktop", title)
}

/// Stays on LTS releases (even year, April).
fn ubuntu_family(http: &Http, base: &str, sub: &str, name: &str, edition: &str, title: &str) -> Res<Release> {
    let mut last = Err("No LTS release found".to_owned());
    for series in dirs(http, base, r"\d[02468]\.04")? {
        let dir = format!("{base}{series}/{sub}");
        // A series that is still in beta has no matching file yet; fall back to the previous one.
        let found = http
            .text(&format!("{dir}SHA256SUMS"))
            .and_then(|s| from_sums(&s, &format!(r"{name}-(\d+(?:\.\d+)+)-{edition}-amd64\.iso"), name));
        match found {
            Ok((v, (file, sha))) => return release(http, title.replace("{}", &v), v, format!("{dir}{file}"), sha),
            Err(e) => last = Err(e),
        }
    }
    last
}

fn zorin(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://mirrors.edge.kernel.org/zorinos-isos/";
    let dir = format!("{base}{}/", dirs(http, base, r"\d+")?[0]);
    let sums = http.text(&format!("{dir}SHA256SUMS.txt"))?;
    // "-r2" marks a refreshed image of the same version, so it only breaks ties.
    let line = re(r"(?m)^([0-9a-f]{64})\s+\*?(Zorin-OS-(\d+(?:\.\d+)*)-Core-64-bit(?:-r(\d+))?\.iso)\s*$");
    let images = line.captures_iter(&sums).map(|c| {
        let refresh = c.get(4).map_or("0", |r| r.as_str());
        ((c[3].to_owned(), refresh.to_owned()), (c[2].to_owned(), c[1].to_owned()))
    });
    let ((version, _), (file, sha)) = images
        .max_by(|(a, _), (b, _)| compare(&a.0, &b.0).then(compare(&a.1, &b.1)))
        .ok_or("No Zorin OS release found, the download page may have changed")?;
    release(http, format!("Zorin OS {version} Core"), version, format!("{dir}{file}"), sha)
}

fn anduin(http: &Http, _: Option<&str>) -> Res<Release> {
    let page = http.text("https://www.anduinos.com/")?;
    let version = re(r"(?s)>LTS</span>.*?Latest version\s+(\d+(?:\.\d+)+)")
        .captures(&page)
        .map(|c| c[1].to_owned())
        .ok_or("No AnduinOS LTS version found on the website")?;
    let base = format!("https://cf.anduinos.com/AnduinOS-{version}-amd64");
    let sha = first_hash(&http.text(&format!("{base}.sha256"))?, 64)?;
    release(http, format!("AnduinOS {version}"), version, format!("{base}.iso"), sha)
}

fn cachy(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://mirror.cachyos.org/ISO/desktop/";
    let mut last = Err("No CachyOS release found".to_owned());
    for date in dirs(http, base, r"\d{6}")?.into_iter().take(4) {
        let url = format!("{base}{date}/cachyos-desktop-linux-{date}.iso");
        match http.text(&format!("{url}.sha256")).and_then(|t| first_hash(&t, 64)) {
            Ok(sha) => return release(http, format!("CachyOS Desktop ({date})"), date, url, sha),
            Err(e) => last = Err(e),
        }
    }
    last
}

fn endeavour(http: &Http, _: Option<&str>) -> Res<Release> {
    let mut last = Err("No EndeavourOS mirror answered".to_owned());
    for base in ["https://mirror.moson.org/endeavouros/iso/", "https://mirror.alpix.eu/endeavouros/iso/"] {
        last = endeavour_from(http, base);
        if last.is_ok() {
            break;
        }
    }
    last
}

fn endeavour_from(http: &Http, base: &str) -> Res<Release> {
    let page = http.text(base)?;
    let link = re(r#"href="(EndeavourOS_([A-Za-z]+(?:[-_][A-Za-z]+)?)-(20\d\d\.\d\d\.\d\d)\.iso)""#);
    let (date, (file, codename)) = newest(
        link.captures_iter(&page).map(|c| (c[3].to_owned(), (c[1].to_owned(), c[2].replace(['-', '_'], " ")))),
        "EndeavourOS",
    )?;
    let url = format!("{base}{file}");
    let sums = http.text(&format!("{url}.sha512sum")).or_else(|_| http.text(&format!("{url}.sha512")))?;
    let version = date[..7].to_owned();
    Ok(Release {
        title: format!("EndeavourOS {codename} ({version})"),
        version,
        size: http.size(&url)?,
        url,
        hash: Hash::Sha512(first_hash(&sums, 128)?),
    })
}

fn armbian(http: &Http, old: Option<&str>, variant: &str, label: &str) -> Res<Release> {
    let list = json(http, "https://github.armbian.com/armbian-images.json")?;
    let images = list["assets"].as_array().or(list.as_array()).ok_or("Unexpected Armbian image list")?;
    let text = |image: &Value, field: &str| image[field].as_str().unwrap_or_default().to_owned();
    let old = old.unwrap_or_default().to_lowercase();
    let wanted: Vec<&Value> = images
        .iter()
        .filter(|i| {
            text(i, "board_slug") == "uefi-x86"
                && text(i, "variant") == variant
                && text(i, "branch") == "current"
                && text(i, "download_repository") == "archive"
                && text(i, "file_extension") == "iso"
        })
        .collect();
    // Stay on the same base (e.g. Trixie) for as long as it is offered.
    let same_base = wanted.iter().any(|i| old.contains(&text(i, "distro")));
    let candidates = wanted.into_iter().filter(|i| !same_base || old.contains(&text(i, "distro")));
    let (version, image) = newest(candidates.map(|i| (text(i, "armbian_version"), i)), "Armbian")?;
    let mut distro = text(image, "distro");
    if let Some(first) = distro.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    let sha = first_hash(&http.text(&text(image, "file_url_sha"))?, 64)?;
    release(http, format!("Armbian {version} {distro} ({label}, UEFI-x86)"), version, text(image, "file_url"), sha)
}

fn truenas(http: &Http, _: Option<&str>) -> Res<Release> {
    let page = http.text("https://www.truenas.com/download-truenas-scale/")?;
    // Betas carry a suffix after the version and therefore do not match.
    let link = re(r#"https://[^"' ]+/TrueNAS-(?:SCALE-)?(\d+(?:\.\d+)+)\.iso"#);
    let (version, url) = newest(link.captures_iter(&page).map(|c| (c[1].to_owned(), c[0].to_owned())), "TrueNAS")?;
    let sha = first_hash(&http.text(&format!("{url}.sha256"))?, 64)?;
    let title = if url.contains("SCALE-") { format!("TrueNAS SCALE {version}") } else { format!("TrueNAS {version}") };
    release(http, title, version, url, sha)
}

/// Newest GitHub release with the checksum GitHub computed for the uploaded file.
fn github(http: &Http, repo: &str, pick: impl Fn(&str) -> bool) -> Res<(String, String, u64, String)> {
    let latest = json(http, &format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    let version = latest["tag_name"].as_str().unwrap_or_default().trim_start_matches('v').to_owned();
    let asset = latest["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|a| a["name"].as_str().is_some_and(&pick))
        .max_by_key(|a| a["name"].as_str().unwrap_or_default().to_owned())
        .ok_or_else(|| format!("The newest {repo} release has no matching image"))?;
    let sha = first_hash(asset["digest"].as_str().unwrap_or_default(), 64)?;
    let url = asset["browser_download_url"].as_str().unwrap_or_default().to_owned();
    Ok((version, url, asset["size"].as_u64().unwrap_or_default(), sha))
}

fn zimaos(http: &Http, old: Option<&str>) -> Res<Release> {
    let ext = if old.is_some_and(|o| o.to_lowercase().ends_with(".img")) { "_installer.img" } else { "_installer.iso" };
    let (version, url, size, sha) = github(http, "IceWhaleTech/ZimaOS", |n| n.contains("x86_64") && n.ends_with(ext))?;
    Ok(Release { title: format!("ZimaOS {version} Installer"), version, url, size, hash: Hash::Sha256(sha) })
}

fn rescuezilla(http: &Http, _: Option<&str>) -> Res<Release> {
    // One image per Ubuntu base; the alphabetically last code name is the newest.
    let (version, url, size, sha) =
        github(http, "rescuezilla/rescuezilla", |n| n.contains("64bit") && n.ends_with(".iso"))?;
    Ok(Release { title: format!("Rescuezilla {version}"), version, url, size, hash: Hash::Sha256(sha) })
}

fn gparted(http: &Http, _: Option<&str>) -> Res<Release> {
    live_project(http, "https://gparted.org/gparted-live/stable/CHECKSUMS.TXT", "gparted", "GParted Live")
}

fn clonezilla(http: &Http, _: Option<&str>) -> Res<Release> {
    live_project(
        http,
        "https://clonezilla.org/downloads/stable/checksums-contents.php",
        "clonezilla",
        "Clonezilla Live",
    )
}

/// GParted and Clonezilla come from the same team and publish the same kind of list.
fn live_project(http: &Http, list: &str, name: &str, title: &str) -> Res<Release> {
    let all = re("<[^>]*>").replace_all(&http.text(list)?, "\n").into_owned();
    // The list also has BLAKE3 sums, which look exactly like SHA-256.
    let sums = all
        .split("### ")
        .find(|section| section.starts_with("SHA256SUMS"))
        .ok_or_else(|| format!("{title}'s checksum list has no SHA-256 section"))?;
    let (tag, (file, sha)) = from_sums(sums, &format!(r"{name}-live-(\d+(?:\.\d+)+-\d+)-amd64\.iso"), title)?;
    let version = tag.split('-').next().unwrap_or_default().to_owned();
    release(
        http,
        format!("{title} {version}"),
        version,
        format!("https://downloads.sourceforge.net/{name}/{file}"),
        sha,
    )
}

fn arch(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://geo.mirror.pkgbuild.com/iso/latest/";
    let sums = http.text(&format!("{base}sha256sums.txt"))?;
    let (date, (file, sha)) = from_sums(&sums, r"archlinux-(\d{4}\.\d\d\.\d\d)-x86_64\.iso", "Arch Linux")?;
    let version = date[..7].to_owned();
    release(http, format!("ArchLinux ({version})"), version, format!("{base}{file}"), sha)
}

fn kali(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://cdimage.kali.org/current/";
    let sums = http.text(&format!("{base}SHA256SUMS"))?;
    let (v, (file, sha)) = from_sums(&sums, r"kali-linux-(\d+(?:\.\d+)+)-installer-amd64\.iso", "Kali")?;
    release(http, format!("Kali Linux {v} Installer"), v, format!("{base}{file}"), sha)
}

fn system_rescue(http: &Http, _: Option<&str>) -> Res<Release> {
    let page = http.text("https://www.system-rescue.org/Download/")?;
    let link = re(r#"https://[^"' ]+/systemrescue-(\d+(?:\.\d+)+)-amd64\.iso"#);
    let (v, url) = newest(link.captures_iter(&page).map(|c| (c[1].to_owned(), c[0].to_owned())), "SystemRescue")?;
    let sha = first_hash(
        &http.text(&format!("https://www.system-rescue.org/releases/{v}/systemrescue-{v}-amd64.iso.sha256"))?,
        64,
    )?;
    release(http, format!("SystemRescue {v}"), v, url, sha)
}

fn mint(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://mirrors.edge.kernel.org/linuxmint/stable/";
    let dir = format!("{base}{}/", dirs(http, base, r"\d+(?:\.\d+)?")?[0]);
    let sums = http.text(&format!("{dir}sha256sum.txt"))?;
    let (v, (file, sha)) = from_sums(&sums, r"linuxmint-(\d+(?:\.\d+)?)-cinnamon-64bit\.iso", "Linux Mint")?;
    release(http, format!("Linux Mint {v} Cinnamon"), v, format!("{dir}{file}"), sha)
}

fn fedora(http: &Http, variant: &str, label: &str) -> Res<Release> {
    let list = json(http, "https://fedoraproject.org/releases.json")?;
    let found = list.as_array().into_iter().flatten().filter(|r| {
        let is = |field: &str, value: &str| r[field].as_str() == Some(value);
        is("arch", "x86_64")
            && is("subvariant", variant)
            && r["link"].as_str().is_some_and(|l| l.ends_with(".iso"))
            // "45 Beta" is not a release yet.
            && r["version"].as_str().is_some_and(|v| v.chars().all(|c| c.is_ascii_digit()))
    });
    let (v, r) = newest(found.map(|r| (r["version"].as_str().unwrap_or_default().to_owned(), r)), "Fedora")?;
    let sha = first_hash(r["sha256"].as_str().unwrap_or_default(), 64)?;
    let url = r["link"].as_str().unwrap_or_default().to_owned();
    release(http, format!("Fedora {v} {label}"), v, url, sha)
}

fn debian(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://cdimage.debian.org/debian-cd/current/amd64/iso-cd/";
    let sums = http.text(&format!("{base}SHA256SUMS"))?;
    let (v, (file, sha)) = from_sums(&sums, r"debian-(\d+(?:\.\d+)+)-amd64-netinst\.iso", "Debian")?;
    release(http, format!("Debian {v} netinst"), v, format!("{base}{file}"), sha)
}

fn proxmox(http: &Http, file: &str, title: &str) -> Res<Release> {
    let base = "https://enterprise.proxmox.com/iso/";
    let sums = http.text(&format!("{base}SHA256SUMS"))?;
    let (tag, (file, sha)) = from_sums(&sums, &format!(r"{file}_(\d+\.\d+-\d+)\.iso"), title)?;
    let version = tag.split('-').next().unwrap_or_default().to_owned();
    release(http, format!("{title} {version}"), version, format!("{base}{file}"), sha)
}

fn pop_os(http: &Http, _: Option<&str>) -> Res<Release> {
    // The API only answers for an exact version; ask for the coming LTS releases first.
    let mut last = Err("No Pop!_OS release found".to_owned());
    for version in ["30.04", "28.04", "26.04", "24.04"] {
        let build = match json(http, &format!("https://api.pop-os.org/builds/{version}/generic")) {
            Ok(build) if build["url"].is_string() => build,
            Ok(_) => continue,
            Err(e) => {
                last = Err(e);
                continue;
            }
        };
        let url = build["url"].as_str().unwrap_or_default().to_owned();
        let sha = first_hash(build["sha_sum"].as_str().unwrap_or_default(), 64)?;
        return release(http, format!("Pop!_OS {version}"), version.to_owned(), url, sha);
    }
    last
}

fn manjaro(http: &Http, _: Option<&str>) -> Res<Release> {
    let page = http.text("https://manjaro.org/products/download/x86")?;
    let link = re(r"https://download\.manjaro\.org/kde/(\d+(?:\.\d+)+)/manjaro-kde-[\w.-]+?\.iso");
    let (v, url) = newest(link.captures_iter(&page).map(|c| (c[1].to_owned(), c[0].to_owned())), "Manjaro")?;
    let sha = first_hash(&http.text(&format!("{url}.sha256"))?, 64)?;
    release(http, format!("Manjaro {v} KDE"), v, url, sha)
}

fn tumbleweed(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://download.opensuse.org/tumbleweed/iso/";
    let sums = http.text(&format!("{base}openSUSE-Tumbleweed-DVD-x86_64-Current.iso.sha256"))?;
    let (date, (file, sha)) =
        from_sums(&sums, r"openSUSE-Tumbleweed-DVD-x86_64-Snapshot(\d{8})-Media\.iso", "openSUSE")?;
    // There is a new snapshot almost every day; one update per month is enough for an installer.
    let version = format!("{}.{}", &date[..4], &date[4..6]);
    release(http, format!("openSUSE Tumbleweed DVD ({version})"), version, format!("{base}{file}"), sha)
}

fn parrot(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://deb.parrot.sh/parrot/iso/";
    let dir = format!("{base}{}/", dirs(http, base, r"\d+(?:\.\d+)+")?[0]);
    let sums = http.text(&format!("{dir}signed-hashes.txt"))?;
    let (v, (file, sha)) = from_sums(&sums, r"Parrot-security-(\d+(?:\.\d+)+)_amd64\.iso", "Parrot")?;
    release(http, format!("Parrot Security {v}"), v, format!("{dir}{file}"), sha)
}

fn alma(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://repo.almalinux.org/almalinux/";
    let dir = format!("{base}{}/isos/x86_64/", dirs(http, base, r"\d+")?[0]);
    let sums = http.text(&format!("{dir}CHECKSUM"))?;
    let line = re(r"SHA256 \((AlmaLinux-(\d+\.\d+)-x86_64-minimal\.iso)\) = ([0-9a-f]{64})");
    let found = line.captures_iter(&sums).map(|c| (c[2].to_owned(), (c[1].to_owned(), c[3].to_owned())));
    let (v, (file, sha)) = newest(found, "AlmaLinux")?;
    release(http, format!("AlmaLinux {v} Minimal"), v, format!("{dir}{file}"), sha)
}

fn alpine(http: &Http, _: Option<&str>) -> Res<Release> {
    let base = "https://dl-cdn.alpinelinux.org/alpine/latest-stable/releases/x86_64/";
    let list = http.text(&format!("{base}latest-releases.yaml"))?;
    let entry = re(r"(?s)file: (alpine-standard-(\d+(?:\.\d+)+)-x86_64\.iso)\s.*?sha256: ([0-9a-f]{64})");
    let c = entry.captures(&list).ok_or("No Alpine release found, the download page may have changed")?;
    release(http, format!("Alpine {} Standard", &c[2]), c[2].to_owned(), format!("{base}{}", &c[1]), c[3].to_owned())
}

fn openmediavault(http: &Http, _: Option<&str>) -> Res<Release> {
    let feed = http.text("https://sourceforge.net/projects/openmediavault/rss?path=/iso")?;
    let file = re(r"/iso/(\d+(?:\.\d+)+)/openmediavault_[\d.]+-amd64\.iso\b");
    let (v, path) = newest(file.captures_iter(&feed).map(|c| (c[1].to_owned(), c[0].to_owned())), "OpenMediaVault")?;
    let url = format!("https://downloads.sourceforge.net/project/openmediavault{path}");
    let sha = first_hash(&http.text(&format!("{url}.sha256"))?, 64)?;
    release(http, format!("OpenMediaVault {v}"), v, url, sha)
}

fn mx(http: &Http, _: Option<&str>) -> Res<Release> {
    // SourceForge, the other official source, often serves these files at a crawl.
    let base = "https://mirrors.dotsrc.org/mx-isos/MX/Final/Xfce/";
    let page = http.text(base)?;
    let file = re(r#"href="(MX-(\d+(?:\.\d+)*)_Xfce_x64\.iso)""#);
    let (v, file) = newest(file.captures_iter(&page).map(|c| (c[2].to_owned(), c[1].to_owned())), "MX Linux")?;
    let sha = first_hash(&http.text(&format!("{base}{file}.sha256"))?, 64)?;
    release(http, format!("MX Linux {v} Xfce"), v, format!("{base}{file}"), sha)
}

fn shredos(http: &Http, _: Option<&str>) -> Res<Release> {
    let full = re(r"_x86-64_v[\d.]+_\d{8}\.iso$");
    let (_, url, size, sha) = github(http, "PartialVolume/shredos.x86_64", |n| full.is_match(n))?;
    let version =
        re(r"_v(\d+(?:\.\d+)+)_").captures(&url).map(|c| c[1].to_owned()).ok_or("Unexpected ShredOS file name")?;
    Ok(Release { title: format!("ShredOS {version}"), version, url, size, hash: Hash::Sha256(sha) })
}

fn hirens(http: &Http, _: Option<&str>) -> Res<Release> {
    let page = http.text("https://www.hirensbootcd.org/download/")?;
    let link = re(r#"href="(/files/HBCD_PE_x64_v(\d+(?:\.\d+)+)\.iso)""#);
    let c = link.captures(&page).ok_or("No Hiren's BootCD release found, the download page may have changed")?;
    let sha = first_hash(&page, 64)?;
    release(http, format!("HBCD PE {}", &c[2]), c[2].to_owned(), format!("https://www.hirensbootcd.org{}", &c[1]), sha)
}

fn tails(http: &Http, _: Option<&str>) -> Res<Release> {
    let info = json(http, "https://tails.net/install/v2/Tails/amd64/stable/latest.json")?;
    let install = &info["installations"][0];
    let version = install["version"].as_str().ok_or("Unexpected answer from tails.net")?.to_owned();
    let file = install["installation-paths"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["type"] == "iso")
        .map(|p| &p["target-files"][0])
        .ok_or("Tails lists no ISO")?;
    let sha = first_hash(file["sha256"].as_str().unwrap_or_default(), 64)?;
    let url = file["url"].as_str().unwrap_or_default().to_owned();
    release(http, format!("Tails {version}"), version, url, sha)
}

// ---------------------------------------------------------------- browser downloads

fn strelec(http: &Http, _: Option<&str>) -> Res<ManualRelease> {
    let page = http.text(STRELEC)?;
    let found = re(r"Sergei Strelec \(x64\) (20\d\d\.\d\d)\.\d\d English");
    let (version, ()) = newest(found.captures_iter(&page).map(|c| (c[1].to_owned(), ())), "WinPE")?;
    Ok(ManualRelease { version, file: None, url: STRELEC.to_owned() })
}

/// massgrave.dev lists Microsoft's original file names, which contain version and build month,
/// each linked to its file host. The hosts require a human check, so the browser has to take over.
fn massgrave(http: &Http, page: &str, edition: &str, old: Option<&str>) -> Res<ManualRelease> {
    let german = old.is_some_and(|o| re(r"\bDE\b|(?i)de-de|german").is_match(o));
    let text = http.text(page)?;
    let find = |language: &str| {
        let link =
            re(&format!(r#"<a [^>]*href="?(https://[^" >]+)"?[^>]*>\s*({language}_windows_{edition}_x64[\w-]*\.iso)"#));
        newest(
            link.captures_iter(&text).map(|c| (windows_version(&c[3]), (c[1].to_owned(), c[2].to_owned()))),
            "Windows",
        )
    };
    let (version, (url, file)) = if german { find("de-de").or_else(|_| find("en-us"))? } else { find("en-us")? };
    Ok(ManualRelease { version, file: Some(file), url })
}

/// "26h2_updated_dec_2026" -> "26H2 (Dec 2026)"
fn windows_version(raw: &str) -> String {
    let version = raw.split('_').next().unwrap_or(raw).to_uppercase();
    match month_year(raw) {
        Some((month, year)) => format!("{version} ({} {year})", MONTHS[month - 1]),
        None => version,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(file: &str) -> (&'static str, String) {
        let p = identify(file).unwrap_or_else(|| panic!("{file} not recognised"));
        (p.name, p.installed_version(file).unwrap_or_default())
    }

    #[test]
    fn recognises_readable_names() {
        for (file, name, version) in [
            ("GParted Live 1.8.1.iso", "GParted Live", "1.8.1"),
            ("WinPE Sergei Strelec (2026.04, EN).iso", "Sergei Strelec WinPE", "2026.04"),
            ("AnduinOS 1.4.2 (DE).iso", "AnduinOS", "1.4.2"),
            ("Armbian 26.2.1 Noble (GNOME, UEFI-x86).img", "Armbian GNOME", "26.2.1"),
            ("Armbian 26.2.1 Trixie (Minimal, UEFI-x86).img", "Armbian Minimal", "26.2.1"),
            ("CachyOS Desktop (260308).iso", "CachyOS Desktop", "260308"),
            ("EndeavourOS Titan (2026.03).iso", "EndeavourOS", "2026.03"),
            ("Kubuntu 26.04 Desktop.iso", "Kubuntu", "26.04"),
            ("Ubuntu 26.04 Desktop.iso", "Ubuntu Desktop", "26.04"),
            ("Ubuntu 26.04 Server.iso", "Ubuntu Server", "26.04"),
            ("Zorin OS 18.1 Core.iso", "Zorin OS Core", "18.1"),
            ("TrueNAS SCALE 25.10.3.iso", "TrueNAS", "25.10.3"),
            ("ZimaOS 1.6.1 Installer.img", "ZimaOS", "1.6.1"),
            ("Windows 10 22H2 (Okt 2025, DE).iso", "Windows 10", "22H2 (Oct 2025)"),
            ("Windows 10 IoT 22H2 (EN).iso", "Windows 10 IoT", "22H2"),
            ("Windows 10 IoT LTSC 2021 (EN).iso", "Windows 10 IoT LTSC", "2021"),
            ("Windows 11 25H2 (Apr 2026, DE).iso", "Windows 11", "25H2 (Apr 2026)"),
            ("Windows 11 IoT 25H2 (EN).iso", "Windows 11 IoT", "25H2"),
            ("Windows 11 LTSC 2024 (DE).iso", "Windows 11 LTSC", "2024"),
            ("Windows 7 Ultimate SP1 (x64, DE).iso", "Windows 7", "SP1"),
            ("Windows XP Pro SP3 (x86, DE).iso", "Windows XP", "SP3"),
        ] {
            assert_eq!(found(file), (name, version.to_owned()), "{file}");
        }
    }

    #[test]
    fn recognises_official_names() {
        for (file, name, version) in [
            ("ubuntu-26.04.1-desktop-amd64.iso", "Ubuntu Desktop", "26.04.1"),
            ("ubuntu-26.04.1-live-server-amd64.iso", "Ubuntu Server", "26.04.1"),
            ("linuxmint-27-cinnamon-64bit.iso", "Linux Mint Cinnamon", "27"),
            ("zimaos-x86_64-1.8.1_installer.img", "ZimaOS", "1.8.1"),
            ("Fedora-Workstation-Live-45-1.4.x86_64.iso", "Fedora Workstation", "45"),
            ("proxmox-ve_9.3-1.iso", "Proxmox VE", "9.3"),
            ("Armbian_26.11.10_Uefi-x86_trixie_current_6.18.70_minimal.iso", "Armbian Minimal", "26.11.10"),
            (
                "de-de_windows_11_consumer_editions_version_25h2_updated_apr_2026_x64_dvd_1.iso",
                "Windows 11",
                "25H2 (Apr 2026)",
            ),
        ] {
            assert_eq!(found(file), (name, version.to_owned()), "{file}");
        }
    }

    #[test]
    fn leaves_other_images_alone() {
        for file in [
            "edubuntu-26.04-desktop-amd64.iso",
            "debian-13.8.0-arm64-netinst.iso",
            "Zorin OS 18 Lite.iso",
            "Windows Server 2025.iso",
            "photos.iso",
            "kali-linux-2026.4-installer-netinst-amd64.iso",
        ] {
            assert!(identify(file).is_none(), "{file} matched {}", identify(file).unwrap().name);
        }
    }

    #[test]
    fn recognises_renamed_files_by_label() {
        for (label, name, version) in [
            ("Ubuntu-Server 26.04 amd64", "Ubuntu Server", Some("26.04")),
            ("Ubuntu 26.04 amd64", "Ubuntu Desktop", Some("26.04")),
            ("Zorin OS 18.1 Core 64bit", "Zorin OS Core", Some("18.1")),
            ("EOS_202603", "EndeavourOS", None),
            ("GParted-live", "GParted Live", None),
        ] {
            let p = identify_label(label).unwrap_or_else(|| panic!("{label} not recognised"));
            assert_eq!((p.name, p.installed_version(label).as_deref()), (name, version), "{label}");
        }
        assert!(identify_label("ISOIMAGE").is_none());
        assert!(identify_label("CCCOMA_X64FRE_DE-DE_DV9").is_none());
    }

    #[test]
    fn orders_versions() {
        for (old, new) in [
            ("26.04", "26.04.1"),
            ("25.10.3", "25.10.10"),
            ("25.10.3", "27.0.1"),
            ("1.6.1", "1.8.1"),
            ("25H2 (Apr 2026)", "26H2 (Dec 2026)"),
            ("25H2 (Dec 2025)", "25H2 (Jan 2026)"),
            ("9.9-1", "9.10-1"),
        ] {
            assert_eq!(compare(old, new), Ordering::Less, "{old} < {new}");
        }
        assert_eq!(compare("22H2 (Oct 2025)", "22H2 (Oct 2025)"), Ordering::Equal);
    }

    #[test]
    fn renames_manual_downloads() {
        assert_eq!(
            renamed("Windows 11 25H2 (Apr 2026, DE).iso", "26H2 (Dec 2026)"),
            "Windows 11 26H2 (Dez 2026, DE).iso"
        );
        assert_eq!(renamed("Windows 11 IoT 25H2 (EN).iso", "26H2"), "Windows 11 IoT 26H2 (EN).iso");
        assert_eq!(
            renamed("WinPE Sergei Strelec (2026.04, EN).iso", "2026.11"),
            "WinPE Sergei Strelec (2026.11, EN).iso"
        );
    }

    /// Every new file name must be recognised again, otherwise the next scan would lose the file.
    #[test]
    #[ignore = "needs internet"]
    fn live_sources() {
        let http = Http::new();
        let mut failed = Vec::new();
        for p in PRODUCTS {
            match &p.source {
                Auto(f) => match f(&http, None) {
                    Ok(r) => {
                        println!(
                            "{:<22}{:<10}{:>6.2} GB  {}  <- {}",
                            p.name,
                            r.version,
                            r.size as f64 / 1e9,
                            r.file_name(None),
                            r.url
                        );
                        for name in [r.file_name(None), r.official_name().to_owned()] {
                            let back = identify(&name);
                            let same = back.is_some_and(|b| b.name == p.name);
                            let version = back.and_then(|b| b.installed_version(&name)).unwrap_or_default();
                            if !same || compare(&version, &r.version) == Ordering::Less || r.size < 50_000_000 {
                                failed.push(format!("{}: {name} read back as {version}", p.name));
                            }
                        }
                    }
                    Err(e) => failed.push(format!("{}: {e}", p.name)),
                },
                Manual(f, ..) => match f(&http, Some("x (DE).iso")) {
                    Ok(r) => {
                        println!("{:<22}{:<18}{:?} <- {}", p.name, r.version, r.file, &r.url[..40.min(r.url.len())])
                    }
                    Err(e) => failed.push(format!("{}: {e}", p.name)),
                },
                Final => {}
            }
        }
        assert!(failed.is_empty(), "{failed:#?}");
    }
}
