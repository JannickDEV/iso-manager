//! Suggests images based on what is already on the drive.
//!
//! 1. Every image on the drive is turned into traits (family, desktop, purpose). Images added recently
//!    count more, because they say more about what the drive is used for today.
//! 2. Every system in the catalog that is not on the drive gets a score:
//!    * fit: how well it matches the prevailing traits,
//!    * gap: how much it adds a purpose that the drive's content calls for but nothing covers,
//!    * popularity: its live DistroWatch rank,
//!    * minus overlap with images already there, and minus the share of free space it takes.
//! 3. The best one is picked, counted as present, and the rest are scored again. That way the
//!    suggestions complement each other and fit on the drive together.
use std::collections::HashMap;

use regex::Regex;

use crate::catalog::{Product, Trait, Trait::*};
use crate::net::Http;

const FAMILIES: &[Trait] = &[Debian, Ubuntu, Arch, Fedora, RedHat, Suse, Alpine, Microsoft];
const DESKTOPS: &[Trait] = &[Gnome, Kde, Cinnamon, Xfce, Lxqt, Cosmic];

const FIT: f32 = 0.35;
const GAP: f32 = 0.55;
const POPULARITY: f32 = 0.20;
const OVERLAP: f32 = 0.30;
const SPACE: f32 = 0.15;
/// Below this, a suggestion would be noise.
const MINIMUM: f32 = 0.08;

/// If the drive holds images with one of the first traits, the second is useful to have.
const NEEDS: &[(&[Trait], Trait, f32, &str)] = &[
    (&[Microsoft], Imaging, 1.0, "Backs up a PC before you install one of your {n} Windows images"),
    (&[Desktop, Server], Imaging, 0.9, "Backs up a disk before you install one of your {n} systems"),
    (&[Microsoft], WindowsRepair, 0.9, "Repairs PCs that run one of your {n} Windows images"),
    (&[Server, Nas], Virtualization, 0.85, "Runs your {n} server and NAS systems side by side on one PC"),
    (&[Virtualization, Nas], Backup, 0.7, "Adds backups to your {n} storage and virtualization systems"),
    (&[Desktop, Server], Rescue, 0.8, "Rescues installations of your {n} systems, no such tool is on the drive"),
    (&[Desktop, Server], Partitioning, 0.8, "Prepares disks for your {n} systems"),
    (&[Desktop, Server, Nas], Wiping, 0.6, "Erases old disks before you reinstall, nothing on the drive does that"),
    (&[Virtualization], Nas, 0.4, "Adds storage to your virtualization host"),
    (&[Microsoft], Beginner, 0.5, "Easy switch from Windows, no beginner Linux is on the drive"),
    (&[Security], Privacy, 0.5, "Adds privacy to your security tools"),
];

/// An image on the drive, as the algorithm sees it.
pub struct Present {
    pub name: String,
    pub traits: Vec<Trait>,
    pub age_days: f32,
}

pub struct Candidate<'a> {
    pub product: &'static Product,
    /// `None` until the download has been looked up.
    pub size: Option<u64>,
    pub rank: Option<&'a usize>,
}

#[derive(Debug, Clone)]
pub struct Suggestion {
    pub product: &'static str,
    pub reason: String,
    pub score: f32,
}

struct Profile {
    /// Summed weight per trait.
    weight: HashMap<Trait, f32>,
    names: HashMap<Trait, Vec<String>>,
    /// Images on the drive, followed by suggestions picked so far.
    images: Vec<Vec<Trait>>,
    on_drive: usize,
}

impl Profile {
    fn new(present: &[Present]) -> Self {
        let mut profile = Self { weight: HashMap::new(), names: HashMap::new(), images: Vec::new(), on_drive: 0 };
        // Most recent first, so reasons mention what the user knows best.
        let mut present: Vec<&Present> = present.iter().collect();
        present.sort_by(|a, b| a.age_days.total_cmp(&b.age_days));
        for image in present {
            let weight = 0.5f32.powf(image.age_days.max(0.0) / 730.0).max(0.25);
            profile.add(&image.name, &image.traits, weight);
        }
        profile.on_drive = profile.images.len();
        profile
    }

    fn add(&mut self, name: &str, traits: &[Trait], weight: f32) {
        for t in traits {
            *self.weight.entry(*t).or_default() += weight;
            // A rescue disc says little about which family of systems someone likes.
            let is_tool = traits.iter().any(|t| [Partitioning, Imaging, Rescue, WindowsRepair, Wiping].contains(t));
            if weight > 0.0 && !is_tool {
                self.names.entry(*t).or_default().push(name.to_owned());
            }
        }
        self.images.push(traits.to_vec());
    }

    fn weight(&self, t: Trait) -> f32 {
        self.weight.get(&t).copied().unwrap_or(0.0)
    }

    /// 1 for the most common trait of a group, 0 for one that never occurs.
    fn share(&self, product: &Product, group: &[Trait]) -> Option<(Trait, f32)> {
        let top = group.iter().map(|t| self.weight(*t)).fold(0.0, f32::max);
        let own = product.traits.iter().filter(|t| group.contains(t));
        let best = own.map(|t| (*t, self.weight(*t))).max_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((best.0, if top > 0.0 { best.1 / top } else { 0.0 }))
    }

    /// How many images on the drive have one of the traits.
    fn count(&self, any: &[Trait]) -> usize {
        self.images[..self.on_drive].iter().filter(|i| i.iter().any(|t| any.contains(t))).count()
    }

    fn covers(&self, t: Trait) -> bool {
        self.images.iter().any(|i| i.contains(&t))
    }

    /// Largest overlap with a single image, from 0 (nothing shared) to 1 (same kind of system).
    fn overlap(&self, product: &Product) -> f32 {
        let own = product.traits;
        let shared = |image: &Vec<Trait>| {
            let both = own.iter().filter(|t| image.contains(t)).count() as f32;
            both / (own.len() + image.len()) as f32 * 2.0
        };
        self.images.iter().map(shared).fold(0.0, f32::max)
    }
}

/// Picks up to `limit` suggestions, best first.
pub fn suggest(present: &[Present], candidates: &[Candidate], free: u64, limit: usize) -> Vec<Suggestion> {
    let mut profile = Profile::new(present);
    let mut left: Vec<&Candidate> = candidates.iter().filter(|c| !c.product.about.is_empty()).collect();
    let mut free = free;
    let mut picked = Vec::new();
    while picked.len() < limit {
        left.retain(|c| c.size.is_none_or(|size| size <= free));
        let best = left
            .iter()
            .enumerate()
            .map(|(i, c)| (i, score(&profile, c, free)))
            .max_by(|a, b| a.1.score.total_cmp(&b.1.score));
        let Some((index, suggestion)) = best.filter(|(_, s)| s.score >= MINIMUM) else { break };
        let chosen = left.remove(index);
        free -= chosen.size.unwrap_or(0);
        // Counts as present for overlap and gaps, but says nothing about the user's taste.
        profile.add(chosen.product.name, chosen.product.traits, 0.0);
        picked.push(suggestion);
    }
    picked
}

fn score(profile: &Profile, candidate: &Candidate, free: u64) -> Suggestion {
    let product = candidate.product;
    let family = profile.share(product, FAMILIES);
    let desktop = profile.share(product, DESKTOPS);
    let fit = 0.6 * family.map_or(0.3, |f| f.1) + 0.4 * desktop.map_or(0.3, |d| d.1);

    let gap = NEEDS
        .iter()
        .filter(|(_, adds, ..)| product.traits.contains(adds))
        .map(|(from, adds, strength, text)| {
            let count = profile.count(from);
            // One image is a hint, four or more are a clear pattern.
            let demand = (count as f32 / 4.0).min(1.0);
            let open = if profile.covers(*adds) { 0.0 } else { 1.0 };
            (strength * demand * open, text.replace("{n}", &count.to_string()))
        })
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .unwrap_or_default();

    let popularity = candidate.rank.map_or(0.0, |rank| 1.0 - (*rank as f32).ln() / 300f32.ln()).max(0.0);
    let space = candidate.size.map_or(0.0, |size| size as f32 / free.max(1) as f32);
    let score = FIT * fit + GAP * gap.0 + POPULARITY * popularity - OVERLAP * profile.overlap(product) - SPACE * space;

    let reason = if gap.0 >= 0.25 { gap.1 } else { fit_reason(profile, product, family, desktop, candidate.rank) };
    Suggestion { product: product.name, reason, score }
}

fn fit_reason(
    profile: &Profile,
    product: &Product,
    family: Option<(Trait, f32)>,
    desktop: Option<(Trait, f32)>,
    rank: Option<&usize>,
) -> String {
    let like = |t: Trait| {
        let names = profile.names.get(&t).map(Vec::as_slice).unwrap_or_default();
        match names {
            [] => String::new(),
            [one] => one.clone(),
            [one, two, ..] => format!("{one} and {two}"),
        }
    };
    let ranked = rank.map(|r| format!("number {r} on DistroWatch")).unwrap_or_default();
    let purposes = [
        (Privacy, "privacy system"),
        (Security, "security toolbox"),
        (Gaming, "gaming system"),
        (Media, "media studio"),
        (Nas, "NAS system"),
        (Virtualization, "virtualization host"),
        (Light, "system for old or small PCs"),
    ];
    let first = purposes.iter().find(|(t, _)| product.traits.contains(t) && !profile.covers(*t));
    if let Some((_, what)) = first {
        return format!("First {what} on the drive");
    }
    match (family, desktop) {
        (Some((f, share)), _) if share > 0.0 && !like(f).is_empty() => {
            let new_desktop = desktop.filter(|(d, _)| profile.count(&[*d]) <= 1 && profile.weight(*d) == 0.0);
            match new_desktop {
                Some((d, _)) => format!("{f:?} family like {}, but with the {} desktop", like(f), desktop_name(d)),
                None => format!("{f:?} family like {}", like(f)),
            }
        }
        (Some((f, _)), Some((d, share))) if share > 0.0 && !like(d).is_empty() => {
            format!("{} desktop like {}, first {f:?} system on the drive", desktop_name(d), like(d))
        }
        (Some((f, _)), _) if !ranked.is_empty() => format!("First {f:?} system on the drive, {ranked}"),
        _ if !ranked.is_empty() => format!("Popular choice, {ranked}"),
        _ => product.about.to_owned(),
    }
}

fn desktop_name(t: Trait) -> &'static str {
    match t {
        Gnome => "GNOME",
        Kde => "KDE",
        Cinnamon => "Cinnamon",
        Xfce => "Xfce",
        Lxqt => "LXQt",
        _ => "COSMIC",
    }
}

// ---------------------------------------------------------------- live data

/// DistroWatch's ranking: rank, and the systems each distribution is based on.
#[derive(Default)]
pub struct Ranking {
    pub rank: HashMap<String, usize>,
    pub names: HashMap<String, String>,
    pub based_on: HashMap<String, String>,
}

pub fn ranking(http: &Http) -> Ranking {
    // Suggestions work without it, so a failure only drops this one signal.
    http.text("https://distrowatch.com/dwres.php?resource=popularity").map(|p| parse_ranking(&p)).unwrap_or_default()
}

fn parse_ranking(page: &str) -> Ranking {
    let row = Regex::new(
        r#"phr1">(\d+)</th>\s*<td class="phr2"><a title="(?:Based on: )?([^"]*)" href="([a-z0-9-]+)"(?:>([^<]*))?"#,
    )
    .expect("valid pattern");
    let mut ranking = Ranking::default();
    for c in row.captures_iter(page) {
        // The page repeats the table for several time spans; the first one is the most recent.
        if !ranking.rank.contains_key(&c[3]) {
            ranking.rank.insert(c[3].to_owned(), c[1].parse().unwrap_or(999));
            ranking.names.insert(c[3].to_owned(), c.get(4).map_or(&c[3], |n| n.as_str()).to_owned());
            ranking.based_on.insert(c[3].to_owned(), c[2].to_lowercase());
        }
    }
    ranking
}

/// Traits of an image the catalog does not know, from its name, label, publisher and folder.
pub fn guess_traits(text: &str, ranking: &Ranking) -> Vec<Trait> {
    let text = text.to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| w.len() >= 3).collect();
    let mut traits = Vec::new();
    let mut add = |t: Trait| {
        if !traits.contains(&t) {
            traits.push(t);
        }
    };
    let family = |name: &str| match name {
        "debian" => Some(Debian),
        "ubuntu" => Some(Ubuntu),
        "arch" | "archlinux" => Some(Arch),
        "fedora" => Some(Fedora),
        "rhel" | "redhat" | "centos" | "rocky" | "alma" => Some(RedHat),
        "opensuse" | "suse" => Some(Suse),
        "alpine" => Some(Alpine),
        "microsoft" | "windows" | "winpe" => Some(Microsoft),
        _ => None,
    };
    for word in &words {
        if let Some(t) = family(word) {
            add(t);
        } else if let Some(base) = ranking.based_on.get(*word) {
            // Unknown to the catalog, but DistroWatch knows its ancestors; the last is the closest.
            if let Some(t) = base.split(|c: char| !c.is_alphanumeric()).filter_map(family).next_back() {
                add(t);
                add(Desktop);
            }
        }
        match *word {
            "gnome" => add(Gnome),
            "kde" | "plasma" => add(Kde),
            "xfce" => add(Xfce),
            "cinnamon" => add(Cinnamon),
            "lxqt" => add(Lxqt),
            "cosmic" => add(Cosmic),
            "desktop" | "workstation" => add(Desktop),
            "server" => add(Server),
            "nas" | "storage" => add(Nas),
            "gaming" | "deck" => add(Gaming),
            "backup" => add(Backup),
            "clone" | "ghost" | "acronis" | "macrium" => add(Imaging),
            "rescue" | "recovery" | "repair" => add(Rescue),
            _ => {}
        }
    }
    traits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{PRODUCTS, Source, identify};

    fn present(names: &[&str]) -> Vec<Present> {
        names
            .iter()
            .map(|n| Present { name: (*n).to_owned(), traits: identify(n).unwrap().traits.to_vec(), age_days: 100.0 })
            .collect()
    }

    fn run(names: &[&str], free_gb: u64, size_gb: u64) -> Vec<Suggestion> {
        let ranking = parse_ranking(
            r#"<th class="phr1">1</th> <td class="phr2"><a title="Based on: Arch" href="cachyos">
               <th class="phr1">2</th> <td class="phr2"><a title="Based on: Debian (Stable), Ubuntu (LTS)" href="mint">
               <th class="phr1">4</th> <td class="phr2"><a title="Based on: Independent" href="debian">
               <th class="phr1">6</th> <td class="phr2"><a title="Based on: Independent" href="fedora">"#,
        );
        let on_drive: Vec<_> = names.iter().map(|n| identify(n).unwrap().name).collect();
        let candidates: Vec<_> = PRODUCTS
            .iter()
            .filter(|p| matches!(p.source, Source::Auto(_)) && !on_drive.contains(&p.name))
            .map(|p| Candidate { product: p, size: Some(size_gb << 30), rank: ranking.rank.get(p.distrowatch) })
            .collect();
        let found = suggest(&present(names), &candidates, free_gb << 30, 7);
        println!("\n{names:?}");
        for s in &found {
            println!("  {:.2}  {:<24}{}", s.score, s.product, s.reason);
        }
        found
    }

    fn names(found: &[Suggestion]) -> Vec<&str> {
        found.iter().map(|s| s.product).collect()
    }

    #[test]
    fn different_drives_get_different_suggestions() {
        let windows = run(
            &["Windows 11 25H2.iso", "Windows 10 22H2.iso", "Windows 7 SP1.iso", "Windows 11 LTSC 2024.iso"],
            60,
            2,
        );
        let homelab = run(
            &["TrueNAS SCALE 25.10.3.iso", "ZimaOS 1.6.1.img", "Ubuntu 26.04 Server.iso", "Debian 13 netinst.iso"],
            60,
            2,
        );
        let arch = run(
            &[
                "CachyOS Desktop (260308).iso",
                "EndeavourOS (2026.03).iso",
                "Rescuezilla 2.6.iso",
                "SystemRescue 13.iso",
            ],
            60,
            2,
        );
        assert!(names(&windows)[..3].contains(&"Hiren's BootCD PE"));
        assert!(names(&homelab)[..3].contains(&"Proxmox VE"));
        assert!(!names(&windows).contains(&"Proxmox VE"));
        assert!(names(&arch).iter().any(|n| ["Arch Linux", "Manjaro KDE"].contains(n)));
        assert!(!names(&arch).contains(&"Clonezilla"), "imaging is already covered");
    }

    #[test]
    fn mixed_ventoy_stick() {
        let found = run(
            &[
                "GParted Live 1.8.1.iso",
                "WinPE Sergei Strelec (2026.04, EN).iso",
                "AnduinOS 1.4.2 (DE).iso",
                "Armbian 26.2.1 Noble (GNOME, UEFI-x86).img",
                "CachyOS Desktop (260308).iso",
                "EndeavourOS Titan (2026.03).iso",
                "Kubuntu 26.04 Desktop.iso",
                "Ubuntu 26.04 Desktop.iso",
                "Zorin OS 18.1 Core.iso",
                "TrueNAS SCALE 25.10.3.iso",
                "ZimaOS 1.6.1 Installer.img",
                "Armbian 26.2.1 Trixie (Minimal, UEFI-x86).img",
                "Ubuntu 26.04 Server.iso",
                "Windows 10 22H2 (Okt 2025, DE).iso",
                "Windows 11 25H2 (Apr 2026, DE).iso",
            ],
            30,
            2,
        );
        let names = names(&found);
        assert!(names.contains(&"Proxmox VE") && (names.contains(&"Rescuezilla") || names.contains(&"Clonezilla")));
        assert!(!names.contains(&"Hiren's BootCD PE"), "Strelec already covers Windows repair");
    }

    #[test]
    fn covers_a_gap_only_once() {
        let found = run(
            &["Windows 11 25H2.iso", "Ubuntu 26.04 Desktop.iso", "Kubuntu 26.04.iso", "Zorin OS 18 Core.iso"],
            60,
            2,
        );
        let imaging = names(&found).iter().filter(|n| ["Clonezilla", "Rescuezilla"].contains(n)).count();
        assert_eq!(imaging, 1);
    }

    #[test]
    fn suggestions_fit_together() {
        let stick = ["Windows 11 25H2.iso", "Ubuntu 26.04 Server.iso", "TrueNAS 27.0.iso", "Kubuntu 26.04.iso"];
        assert_eq!(run(&stick, 7, 3).len(), 2);
        assert!(run(&stick, 2, 3).is_empty());
    }

    #[test]
    fn reads_unknown_images() {
        let ranking =
            parse_ranking(r#"<th class="phr1">18</th> <td class="phr2"><a title="Based on: Fedora" href="nobara">"#);
        assert_eq!(guess_traits("Nobara-44-KDE.iso", &ranking), [Fedora, Desktop, Kde]);
        assert_eq!(guess_traits("stuff.iso CENA_X64 MICROSOFT CORPORATION", &ranking), [Microsoft]);
        assert!(guess_traits("photos.iso", &ranking).is_empty());
    }
}
