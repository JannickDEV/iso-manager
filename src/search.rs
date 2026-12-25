//! Finds systems that are not on the drive: the built-in catalog, every distribution DistroWatch
//! ranks, and every Windows image massgrave.dev lists.
use std::sync::Mutex;

use crate::catalog::{PRODUCTS, Product, Source, re};
use crate::net::Http;
use crate::recommend;

const WINDOWS_PAGES: &[&str] = &[
    "windows_11_links",
    "windows_10_links",
    "windows_ltsc_links",
    "windows-server-links",
    "windows_8.1_links",
    "windows_8_links",
    "windows_7_links",
    "windows_vista__links",
    "windows_xp_links",
    "windows_arm_links",
];

#[derive(Clone)]
pub enum Origin {
    /// Direct download with a published checksum.
    Catalog(&'static Product),
    /// Known by name; the download is looked for on the project's own page.
    DistroWatch {
        slug: String,
    },
    Massgrave {
        file: String,
        url: String,
    },
}

#[derive(Clone)]
pub struct Hit {
    pub title: String,
    pub detail: String,
    pub origin: Origin,
    text: String,
    /// Lower comes first among equally good matches.
    order: usize,
}

#[derive(Default)]
pub struct Index {
    pub hits: Vec<Hit>,
    /// Sources that did not answer.
    pub problems: Vec<String>,
}

pub fn build(http: &Http) -> Index {
    let index = Mutex::new(Index::default());
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let ranking = recommend::ranking(http);
            let mut index = index.lock().unwrap();
            if ranking.rank.is_empty() {
                index.problems.push("DistroWatch did not answer, so only built-in systems are listed".to_owned());
            }
            index.hits.extend(catalog_hits(&ranking));
            index.hits.extend(distro_hits(&ranking));
        });
        for (number, page) in WINDOWS_PAGES.iter().enumerate() {
            let index = &index;
            scope.spawn(move || {
                let result = http.text(&format!("https://massgrave.dev/{page}"));
                let mut index = index.lock().unwrap();
                match result {
                    Ok(text) => index.hits.extend(windows_hits(&text, number)),
                    Err(e) => index.problems.push(e),
                }
            });
        }
    });
    let mut index = index.into_inner().unwrap();
    index.problems.sort();
    index.problems.dedup();
    index
}

fn catalog_hits(ranking: &recommend::Ranking) -> Vec<Hit> {
    let auto = PRODUCTS.iter().filter(|p| matches!(p.source, Source::Auto(_)));
    auto.map(|p| {
        let traits = p.traits.iter().map(|t| format!("{t:?}")).collect::<Vec<_>>().join(" ");
        Hit {
            title: p.name.to_owned(),
            detail: p.about.to_owned(),
            origin: Origin::Catalog(p),
            text: format!("{} {} {traits} linux", p.name, p.about).to_lowercase(),
            order: ranking.rank.get(p.distrowatch).copied().unwrap_or(150),
        }
    })
    .collect()
}

fn distro_hits(ranking: &recommend::Ranking) -> Vec<Hit> {
    let built_in = |slug: &str| PRODUCTS.iter().any(|p| p.distrowatch == slug);
    let others = ranking.rank.iter().filter(|(slug, _)| !built_in(slug));
    others
        .map(|(slug, rank)| {
            let name = ranking.names.get(slug).cloned().unwrap_or_else(|| slug.clone());
            let base = ranking.based_on.get(slug).map(String::as_str).unwrap_or_default();
            let detail = match base {
                "" | "independent" => format!("Independent, number {rank} on DistroWatch"),
                base => format!("Based on {}, number {rank} on DistroWatch", capitals(base)),
            };
            Hit {
                text: format!("{name} {slug} {base} linux").to_lowercase(),
                title: name,
                detail,
                origin: Origin::DistroWatch { slug: slug.clone() },
                order: 200 + rank,
            }
        })
        .collect()
}

fn capitals(text: &str) -> String {
    let mut start = true;
    text.chars()
        .map(|c| {
            let c = if start { c.to_ascii_uppercase() } else { c };
            start = !c.is_alphanumeric();
            c
        })
        .collect()
}

fn windows_hits(page: &str, number: usize) -> Vec<Hit> {
    let link = re(r#"<a [^>]*href="?(https://[^" >]+)"?[^>]*>\s*([\w.-]+\.iso)\b"#);
    let mut hits: Vec<Hit> = Vec::new();
    for (position, c) in link.captures_iter(page).enumerate() {
        let (url, file) = (c[1].to_owned(), c[2].to_owned());
        let Some(windows) = Windows::parse(&file) else { continue };
        if hits.iter().any(|h| matches!(&h.origin, Origin::Massgrave { file: f, .. } if *f == file)) {
            continue;
        }
        hits.push(Hit {
            title: windows.title(),
            text: format!("{} {} {} {file} microsoft", windows.title(), windows.language(), windows.arch)
                .to_lowercase(),
            detail: file.clone(),
            origin: Origin::Massgrave { file, url },
            order: 1000 + number * 1000 + position,
        });
    }
    hits
}

/// Microsoft's original file names, taken apart.
struct Windows {
    code: String,
    name: String,
    date: Option<String>,
    arch: String,
}

const LANGUAGES: &[(&str, &str)] = &[
    ("ar", "Arabic"),
    ("bg", "Bulgarian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("de", "German Deutsch"),
    ("el", "Greek"),
    ("en-gb", "English British"),
    ("en", "English"),
    ("es-mx", "Spanish Mexico"),
    ("es", "Spanish"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("fr-ca", "French Canada"),
    ("fr", "French"),
    ("he", "Hebrew"),
    ("hr", "Croatian"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("lt", "Lithuanian"),
    ("lv", "Latvian"),
    ("nb", "Norwegian"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("pt-br", "Portuguese Brazil"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("sr", "Serbian"),
    ("sv", "Swedish"),
    ("th", "Thai"),
    ("tr", "Turkish"),
    ("uk", "Ukrainian"),
    ("zh-tw", "Chinese Traditional"),
    ("zh", "Chinese Simplified"),
];

impl Windows {
    fn parse(file: &str) -> Option<Self> {
        let shape = re(r"(?i)^([a-z]{2}(?:-[a-z]{2,4}){0,2})_(win.+?)_(x64|x86|arm64)(?:_|\.)");
        let c = shape.captures(file)?;
        let mut body = c[2].to_lowercase();
        let updated = re(r"_updated_([a-z]{3})[a-z]*_(20\d\d)");
        let date = updated.captures(&body).map(|d| format!("{} {}", capitals(&d[1]), &d[2]));
        body = updated.replace(&body, "").into_owned();
        for (from, to) in [
            ("_consumer_editions", ""),
            ("_business_editions", "_business"),
            ("_version_", "_"),
            ("_with_service_pack_", "_sp"),
            ("_with_sp", "_sp"),
            ("win_xp", "windows_xp"),
        ] {
            body = body.replace(from, to);
        }
        let short_release = re(r"^\d\dh\d$|^sp\d$|^r2$");
        let words = body.split('_').filter(|w| !w.is_empty()).map(|w| match w {
            "iot" => "IoT".to_owned(),
            "xp" | "ltsc" | "ltsb" | "vl" | "n" | "kn" => w.to_uppercase(),
            w if short_release.is_match(w) => w.to_uppercase(),
            w => capitals(w),
        });
        Some(Self {
            code: c[1].to_lowercase(),
            name: words.collect::<Vec<_>>().join(" "),
            date,
            arch: c[3].to_lowercase(),
        })
    }

    fn language(&self) -> &'static str {
        let exact = LANGUAGES.iter().find(|l| self.code == l.0);
        exact.or_else(|| LANGUAGES.iter().find(|l| self.code.starts_with(l.0))).map_or("", |l| l.1)
    }

    /// Same style as a hand-kept collection: "Windows 11 26H2 (Dec 2026, DE)".
    fn title(&self) -> String {
        let special = ["en-gb", "es-mx", "fr-ca", "pt-br", "zh-tw"].contains(&self.code.as_str());
        let code = if special { &self.code } else { self.code.split('-').next().unwrap_or_default() };
        let mut extras: Vec<String> = self.date.iter().cloned().collect();
        extras.push(code.to_uppercase());
        match self.arch.as_str() {
            "x86" => extras.push("x86".to_owned()),
            "arm64" => extras.push("ARM64".to_owned()),
            _ => {}
        }
        format!("{} ({})", self.name, extras.join(", "))
    }
}

impl Index {
    /// Positions of matching hits, best first. Every word of the query has to match.
    /// `languages` are codes such as "DE" that should come first among Windows images.
    pub fn find(&self, query: &str, languages: &[String]) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(u8, usize, usize, usize)> = Vec::new();
        for (position, hit) in self.hits.iter().enumerate() {
            let tokens = || hit.text.split(|c: char| !c.is_alphanumeric());
            let good = words.iter().all(|w| {
                // Short words and numbers must match from the start of a word: "7" is not "2017".
                if w.len() <= 3 { tokens().any(|t| t.starts_with(w)) } else { hit.text.contains(w) }
            });
            if !good {
                continue;
            }
            let title = hit.title.to_lowercase();
            let closeness = match title.as_str() {
                t if t == query => 0,
                t if t.starts_with(&query) => 1,
                t if words.iter().all(|w| t.contains(w)) => 2,
                _ => 3,
            };
            let foreign = matches!(hit.origin, Origin::Massgrave { .. })
                && !languages
                    .iter()
                    .any(|l| hit.title.contains(&format!("{l})")) || hit.title.contains(&format!("{l},")));
            // Within the Windows lists, language matters more than how the title starts.
            let closeness = if foreign { closeness.max(1) + 3 } else { closeness };
            found.push((closeness, usize::from(foreign), hit.order, position));
        }
        found.sort_unstable();
        found.into_iter().map(|f| f.3).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_microsoft_file_names() {
        for (file, title) in [
            (
                "de-de_windows_11_consumer_editions_version_26h2_updated_dec_2026_x64_dvd_9a9c5aa2.iso",
                "Windows 11 26H2 (Dec 2026, DE)",
            ),
            (
                "fr-fr_windows_10_business_editions_version_22h2_updated_oct_2025_x86_dvd_5b94ff69.iso",
                "Windows 10 Business 22H2 (Oct 2025, FR, x86)",
            ),
            (
                "en-us_windows_11_iot_enterprise_ltsc_2024_x64_dvd_f6b14814.iso",
                "Windows 11 IoT Enterprise LTSC 2024 (EN)",
            ),
            (
                "pt-br_windows_server_2022_updated_dec_2026_x64_dvd_951abccf.iso",
                "Windows Server 2022 (Dec 2026, PT-BR)",
            ),
            ("en_windows_7_ultimate_with_sp1_x64_dvd_u_677332.iso", "Windows 7 Ultimate SP1 (EN)"),
            (
                "en_windows_xp_professional_with_service_pack_3_x86_cd_vl_x14-73974.iso",
                "Windows XP Professional SP3 (EN, x86)",
            ),
        ] {
            assert_eq!(Windows::parse(file).unwrap().title(), title);
        }
        assert!(Windows::parse("SW_DVD9_Win_Pro_11_25H2.iso").is_none());
    }

    #[test]
    #[ignore = "needs internet"]
    fn live_search() {
        let http = Http::new();
        let index = build(&http);
        assert!(index.problems.is_empty(), "{:?}", index.problems);
        println!("{} entries", index.hits.len());
        let german = ["DE".to_owned()];
        for query in [
            "windows 11",
            "windows 11 english",
            "server 2025",
            "windows 7",
            "mint",
            "gaming",
            "nobara",
            "solus",
            "firewall",
            "arch",
        ] {
            println!("{query}:");
            for i in index.find(query, &german).into_iter().take(4) {
                println!("    {:<52}{}", index.hits[i].title, index.hits[i].detail);
            }
        }
        let top = |q: &str| index.hits[index.find(q, &german)[0]].title.clone();
        assert!(top("windows 11").starts_with("Windows 11 26H2") && top("windows 11").contains("DE)"));
        assert!(top("server 2025").contains("DE)"));
        assert_eq!(top("mint"), "Linux Mint Cinnamon");
        assert_eq!(top("solus"), "Solus");
    }
}
