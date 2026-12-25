//! Finds the ISO images of a distribution the app has no built-in knowledge of.
//!
//! DistroWatch names the official download page. From there the most promising links are followed
//! first ("Download", "x86_64", the newest version folder ...) for a few rounds. Folder listings,
//! SourceForge projects and GitHub releases are understood too. Only images whose name or website
//! belongs to the distribution are accepted, because pages often link to other projects as well.
use std::collections::HashSet;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::catalog::{Hash, compare, first_hash, re};
use crate::net::{Http, Res, host};

const ROUNDS: usize = 4;
const PAGES_PER_ROUND: usize = 6;
const TIME: Duration = Duration::from_secs(25);
const RESULTS: usize = 12;

#[derive(Clone, Debug)]
pub struct Online {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub hash: Option<Hash>,
}

#[derive(Clone, Debug)]
pub struct Lookup {
    /// The project's own download page.
    pub page: String,
    pub files: Vec<Online>,
}

struct Link {
    url: String,
    text: String,
}

/// A candidate that has not been checked yet.
struct Image {
    name: String,
    /// The same file on different servers.
    urls: Vec<String>,
    hash: Option<Hash>,
}

/// What belongs to the distribution.
struct Project {
    /// Words of its name, e.g. "void" or "elementary".
    words: Vec<String>,
    /// Its own domains, e.g. "voidlinux.org".
    sites: Vec<String>,
}

pub fn look_up(slug: &str, name: &str) -> Res<Lookup> {
    // Slow mirrors are not worth waiting for here.
    let http = &Http::with_patience(9);
    let entry = http.text(&format!("https://distrowatch.com/table.php?distribution={slug}"))?;
    // Only these table rows are safe: news on the same page link to other projects.
    let row = |title: &str| {
        let row = re(&format!(r"(?s){title}\s*</th>.*?</tr>")).find(&entry).map(|m| m.as_str().to_owned());
        let links = row.map(|row| links("https://distrowatch.com/", &row)).unwrap_or_default();
        links.into_iter().map(|l| l.url).filter(|u| !host(u).ends_with("distrowatch.com")).collect::<Vec<_>>()
    };
    let (download, home) = (row("Download Mirrors"), row("Home Page"));
    let page = download.first().or(home.first()).cloned();
    let page = page.ok_or_else(|| "DistroWatch lists no download page for this system".to_owned())?;

    let project = Project::new(slug, name, download.iter().chain(&home));
    let start = download.into_iter().chain(home).collect();
    let images = crawl(http, &project, start);
    Ok(Lookup { page, files: check(http, images) })
}

impl Project {
    fn new<'a>(slug: &str, name: &str, pages: impl Iterator<Item = &'a String>) -> Self {
        const GENERIC: &[&str] = &["linux", "the", "live", "project", "bsd", "system", "gnu", "os"];
        let mut words: Vec<String> = Vec::new();
        for word in format!("{slug} {name}").to_lowercase().split(|c: char| !c.is_alphanumeric()) {
            // "voidlinux" and "bodhilinux" are also written without the ending.
            let short = word.trim_end_matches("linux").trim_end_matches("os");
            for w in [word, short] {
                if w.len() >= 2 && !GENERIC.contains(&w) && !words.iter().any(|k| k == w) {
                    words.push(w.to_owned());
                }
            }
        }
        const SHARED: &[&str] =
            &["sourceforge.net", "sourceforge.io", "github.com", "github.io", "gitlab.com", "archive.org"];
        let mut sites: Vec<String> = Vec::new();
        for page in pages {
            let site = domain(page);
            if !SHARED.contains(&site.as_str()) && !sites.contains(&site) {
                sites.push(site);
            }
        }
        Self { words, sites }
    }

    fn named_in(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        let tokens = || text.split(|c: char| !c.is_alphanumeric());
        // "linuxlite" is also written "linux-lite".
        let joined: String = text.chars().filter(|c| c.is_alphanumeric()).collect();
        // Short names such as "mx" have to stand alone.
        let found =
            |w: &String| if w.len() < 4 { tokens().any(|t| t == w) } else { text.contains(w) || joined.contains(w) };
        self.words.iter().any(found)
    }

    fn owns(&self, url: &str) -> bool {
        self.sites.contains(&domain(url))
    }
}

/// "https://dl.mirror.example.org/x" -> "example.org"
fn domain(url: &str) -> String {
    let host = host(url).split(':').next().unwrap_or_default().to_lowercase();
    let parts: Vec<&str> = host.split('.').collect();
    // co.uk, com.br and the like
    let two_level = parts.len() > 2 && parts[parts.len() - 1].len() == 2 && parts[parts.len() - 2].len() <= 3;
    parts[parts.len().saturating_sub(if two_level { 3 } else { 2 })..].join(".")
}

/// Best-first search. Returns candidate images, most likely ones first.
fn crawl(http: &Http, project: &Project, start: Vec<String>) -> Vec<Image> {
    let started = Instant::now();
    let mut seen: HashSet<String> = HashSet::new();
    let mut queue: Vec<(i32, String)> = start.into_iter().map(|u| (100, u)).collect();
    let mut images: Vec<(i32, String, String, Option<Hash>)> = Vec::new();

    for _ in 0..ROUNDS {
        queue.sort_by_key(|q| -q.0);
        let mut batch = Vec::new();
        while batch.len() < PAGES_PER_ROUND && !queue.is_empty() {
            let (_, url) = queue.remove(0);
            let url = special_address(&url).unwrap_or(url);
            if seen.insert(url.trim_end_matches('/').to_owned()) {
                batch.push(url);
            }
        }
        if batch.is_empty() || started.elapsed() > TIME {
            break;
        }
        let pages = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            for url in batch {
                let pages = &pages;
                scope.spawn(move || {
                    if let Ok(page) = http.page(&url) {
                        pages.lock().unwrap().push((url, page));
                    }
                });
            }
        });
        for (asked, (address, text)) in pages.into_inner().unwrap() {
            if asked.starts_with("https://api.github.com/") {
                images.extend(github_images(project, &text));
                continue;
            }
            let links = links(&address, &text);
            let from_project = project.owns(&address) || project.named_in(&asked);
            for link in &links {
                if let Some(name) = image_name(&link.url)
                    && let Some(score) = image_score(project, &name, &link.url, from_project)
                {
                    images.push((score, name, link.url.clone(), None));
                }
            }
            let newest = newest_folder(&address, &links);
            for link in links {
                let bonus = if Some(&link.url) == newest.as_ref() { 30 } else { 0 };
                if let Some(score) = link_score(project, &address, &link) {
                    queue.push((score + bonus, link.url));
                }
            }
        }
        // Stable images are the goal; keep looking if only betas or odd builds turned up.
        if images.iter().any(|i| i.0 >= 0) {
            break;
        }
    }

    images.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| compare(&b.1, &a.1)));
    let mut found: Vec<Image> = Vec::new();
    for (_, name, url, hash) in images {
        if let Some(known) = found.iter_mut().find(|f| f.name.eq_ignore_ascii_case(&name)) {
            if known.urls.len() < 3 && !known.urls.contains(&url) {
                known.urls.push(url);
            }
        } else if found.len() < RESULTS {
            found.push(Image { name, urls: vec![url], hash });
        }
    }
    found
}

/// SourceForge and GitHub have better addresses than their web pages.
fn special_address(url: &str) -> Option<String> {
    let sourceforge = re(
        r"^https?://(?:www\.)?sourceforge\.net/(?:projects|p)/([\w-]+)(?:/files(/[^?#]*)?)?|^https?://([\w-]+)\.sourceforge\.(?:io|net)/?$",
    );
    if let Some(c) = sourceforge.captures(url) {
        let project = c.get(1).or(c.get(3))?.as_str();
        if ["downloads", "master", "prdownloads"].contains(&project) || url.contains("/rss?") {
            return None;
        }
        let folder = c.get(2).map_or("/", |f| f.as_str().trim_end_matches("/download").trim_end_matches('/'));
        // A link to a file: list its folder instead.
        let is_file = re(r"\.[a-z][a-z0-9]{1,9}$").is_match(folder);
        let folder = if is_file { folder.rsplit_once('/').map_or("/", |f| f.0) } else { folder };
        let folder = if folder.is_empty() { "/" } else { folder };
        return Some(format!("https://sourceforge.net/projects/{project}/rss?path={folder}"));
    }
    let github = re(r"^https?://github\.com/([\w.-]+)/([\w.-]+)/releases").captures(url)?;
    Some(format!("https://api.github.com/repos/{}/{}/releases/latest", &github[1], &github[2]))
}

fn github_images(project: &Project, text: &str) -> Vec<(i32, String, String, Option<Hash>)> {
    let release: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    let assets = release["assets"].as_array().cloned().unwrap_or_default();
    let found = assets.iter().filter_map(|asset| {
        let url = asset["browser_download_url"].as_str()?;
        let name = image_name(url)?;
        let hash = first_hash(asset["digest"].as_str().unwrap_or_default(), 64).ok().map(Hash::Sha256);
        Some((image_score(project, &name, url, true)?, name, url.to_owned(), hash))
    });
    found.collect()
}

fn links(address: &str, text: &str) -> Vec<Link> {
    let mut found = Vec::new();
    let anchor = re(r#"(?is)<a\s[^>]*?href\s*=\s*["']?([^"' >]+)["']?[^>]*>(.{0,300}?)</a"#);
    let tags = re(r"(?s)<[^>]*>");
    for c in anchor.captures_iter(text) {
        found
            .push(Link { url: clean(&join(address, &c[1])), text: tags.replace_all(&c[2], " ").trim().to_lowercase() });
    }
    // Buttons that work through scripts, data blocks and feeds still contain the address as text.
    let plain = re(r#"https?:(?:\\?/){2}[^\s"'<>\\]+(?:\\/[^\s"'<>\\]+)*"#);
    for m in plain.find_iter(text) {
        let url = clean(&m.as_str().replace("\\/", "/"));
        if image_name(&url).is_some() || special_address(&url).is_some() {
            found.push(Link { url, text: String::new() });
        }
    }
    // Next to "x.iso.sha256" there is an "x.iso", even if the page only offers it through a script.
    let companion = re(r"(?i)^(.+\.iso)\.(?:sha\d+(?:sums?)?|md5(?:sum)?|sig|asc|torrent)$");
    let derived: Vec<Link> = found
        .iter()
        .filter_map(|l| Some(Link { url: companion.captures(&l.url)?[1].to_owned(), text: String::new() }))
        .collect();
    found.extend(derived);
    found
}

fn clean(url: &str) -> String {
    let url = url.replace("&amp;", "&").replace("&#x2F;", "/");
    let url = url.split('#').next().unwrap_or_default();
    // Without a checksum, https is the only protection against a manipulated file.
    url.replacen("http://", "https://", 1)
}

fn image_name(url: &str) -> Option<String> {
    let image = re(r"(?i)([^/?#=&]+\.(?:iso|img))(?:/download)?(?:\?[^#]*)?$");
    (url.starts_with("https://")).then_some(())?;
    Some(image.captures(url)?[1].replace("%20", " ").replace("%2B", "+"))
}

/// `None` rejects the image; below zero means "only if there is nothing better".
fn image_score(project: &Project, name: &str, url: &str, from_project: bool) -> Option<i32> {
    let lower = name.to_lowercase();
    if re(r"arm64|aarch64|armhf|armv\d|riscv|ppc|powerpc|s390|i[3-6]86|loong|rpi|raspberry|pinephone|[-_.]32[-_.]?bit|mips|sparc|alpha64")
        .is_match(&lower)
    {
        return None;
    }
    let named = project.named_in(name);
    if !(named || project.owns(url) || from_project && project.named_in(url)) {
        return None;
    }
    let mut score = if named { 10 } else { 5 };
    if re(r"x86[-_]?64|amd64|x64|64[-_]?bit").is_match(&lower) {
        score += 5;
    }
    if re(r"(^|[^a-z])(alpha|beta|rc\d*|test|testing|daily|nightly|unstable|dev|snapshot|preview)([^a-z]|$)")
        .is_match(&lower)
    {
        score -= 20;
    }
    if re(r"/(old|archives?|obsolete|eol|previous|legacy)[^/]*/").is_match(&url.to_lowercase()) {
        score -= 20;
    }
    if re(r"src|source|debug|netboot|firmware|efi\.img|boot\.img").is_match(&lower) {
        score -= 20;
    }
    Some(score)
}

/// How promising a link is, or `None` if it should not be followed at all.
fn link_score(project: &Project, address: &str, link: &Link) -> Option<i32> {
    let url = link.url.to_lowercase();
    if !url.starts_with("https://") {
        return None;
    }
    let path = url.splitn(4, '/').nth(3).unwrap_or_default();
    let file = path.split('?').next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    const NOT_PAGES: &str = r"\.(iso|img|xz|gz|bz2|zst|zip|7z|torrent|sig|asc|md5|sha\d+|sha\d+sum|md5sum|png|jpe?g|svg|gif|webp|css|js|pdf|deb|rpm|exe|dmg|txt|json|ico|mp4|qcow2|ova|vdi|tar|tgz)$";
    if re(NOT_PAGES).is_match(file) {
        return None;
    }
    let special = special_address(&link.url).is_some();
    // Stay with the project: its own sites, the server we are on, or places that carry its name.
    if !(project.owns(&url) || domain(&url) == domain(address) || project.named_in(&url)) {
        return None;
    }
    let all = format!("{} {path}", link.text);
    if re(r"donat|forum|login|sign-?up|privacy|contact|blog|/news|wiki|faq|screenshot|twitter|facebook|reddit|youtube|discord|shop|store|bugs?\b|changelog|mailing|sponsor|/tag/|/author/|translate|\.\./?$|arm64|aarch64|riscv|i[36]86|ppc64")
        .is_match(&all)
    {
        return None;
    }
    let mut score = if special { 25 } else { 0 };
    for (pattern, points) in [
        (r"\bisos?\b|iso-?images?|/iso", 25),
        (r"download|get[-_ ]|/get\b", 20),
        (r"x86[-_]?64|amd64|64[- ]?bit", 15),
        (r"mirror", 8),
        (r"latest|current|stable", 12),
        (r"release", 8),
        (r"desktop|workstation|edition|live|install", 6),
        (r"beta|alpha|testing|unstable|nightly|daily|archive|/old|legacy", -20),
    ] {
        if re(pattern).is_match(&all) {
            score += points;
        }
    }
    // Folders below the current one in a listing
    let base = address.split('?').next().unwrap_or(address).to_lowercase();
    if url.starts_with(&base) && url.len() > base.len() && url.ends_with('/') {
        score += 10;
    }
    (score > 0).then_some(score)
}

/// The folder with the highest version number directly below `address`.
fn newest_folder(address: &str, links: &[Link]) -> Option<String> {
    let version = re(r"^v?\d[\w.-]*/$");
    let below = links.iter().filter_map(|l| {
        let rest = l.url.strip_prefix(address.split('?').next()?)?;
        version.is_match(rest).then_some((rest, &l.url))
    });
    below.max_by(|a, b| compare(a.0, b.0)).map(|n| n.1.clone())
}

pub fn join(address: &str, link: &str) -> String {
    let scheme_end = address.find("://").map_or(0, |i| i + 3);
    let origin_end = address[scheme_end..].find('/').map_or(address.len(), |i| scheme_end + i);
    let (origin, path) = address.split_at(origin_end);
    let path = path.split(['?', '#']).next().unwrap_or_default();
    let full = if re(r"^[a-zA-Z][\w+.-]*:").is_match(link) {
        return link.to_owned();
    } else if let Some(rest) = link.strip_prefix("//") {
        return format!("https://{rest}");
    } else if link.starts_with('?') {
        format!("{path}{link}")
    } else if link.starts_with('/') {
        link.to_owned()
    } else {
        format!("{}/{link}", path.rsplit_once('/').map_or("", |p| p.0))
    };
    let (full, query) = full.split_once('?').map_or((full.as_str(), None), |(p, q)| (p, Some(q)));
    let mut parts: Vec<&str> = Vec::new();
    for part in full.split('/').skip(1) {
        match part {
            "." => {}
            ".." => _ = parts.pop(),
            part => parts.push(part),
        }
    }
    let query = query.map(|q| format!("?{q}")).unwrap_or_default();
    format!("{origin}/{}{query}", parts.join("/"))
}

/// Keeps images that really exist, with their size and checksum.
fn check(http: &Http, images: Vec<Image>) -> Vec<Online> {
    let found = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for (position, Image { name, urls, hash }) in images.into_iter().enumerate() {
            let found = &found;
            scope.spawn(move || {
                // Real images are large; this drops error pages and dead links.
                let alive = urls.into_iter().find_map(|url| {
                    let size = http.size(&url).ok().filter(|s| *s > 20_000_000)?;
                    Some((url, size))
                });
                let Some((url, size)) = alive else { return };
                let hash = hash.or_else(|| find_hash(http, &url, &name));
                found.lock().unwrap().push((position, Online { name, url, size, hash }));
            });
        }
    });
    let mut found = found.into_inner().unwrap();
    found.sort_by_key(|f| f.0);
    found.into_iter().map(|f| f.1).collect()
}

/// Tries the usual places for a checksum next to the file.
fn find_hash(http: &Http, url: &str, name: &str) -> Option<Hash> {
    let started = Instant::now();
    let url = url.split(['?', '#']).next()?.trim_end_matches("/download");
    let folder = &url[..=url.rfind('/')?];
    for (suffix, digits) in
        [(".sha256", 64), (".sha256sum", 64), (".sha512", 128), (".sha512sum", 128), (".sha256.txt", 64)]
    {
        if started.elapsed() < Duration::from_secs(7)
            && let Ok((_, text)) = http.page(&format!("{url}{suffix}"))
            && let Some(hash) = hash_for(&text, name, digits, true)
        {
            return Some(hash);
        }
    }
    let lists = [
        ("SHA256SUMS", 64),
        ("sha256sum.txt", 64),
        ("SHA256SUMS.txt", 64),
        ("sha256sums.txt", 64),
        ("CHECKSUM", 64),
        ("SHA512SUMS", 128),
    ];
    lists.into_iter().take_while(|_| started.elapsed() < Duration::from_secs(7)).find_map(|(list, digits)| {
        let text = http.text(&format!("{folder}{list}")).ok()?;
        hash_for(&text, name, digits, false)
    })
}

/// The hash in the line that names the file, or the only one if the list is about a single file.
fn hash_for(text: &str, name: &str, digits: usize, single: bool) -> Option<Hash> {
    // An error page that happens to contain a long number is not a checksum list.
    if text.contains("<html") || text.contains("<!") {
        return None;
    }
    let hashes: Vec<(&str, String)> = text.lines().filter_map(|l| Some((l, first_hash(l, digits).ok()?))).collect();
    let named = |line: &str| line.split([' ', '\t', '*', '(', ')', '/']).any(|word| word == name);
    let hash = match hashes.iter().find(|(line, _)| named(line)) {
        Some((_, hash)) => hash.clone(),
        None if single && hashes.len() == 1 => hashes[0].1.clone(),
        None => return None,
    };
    Some(if digits == 64 { Hash::Sha256(hash) } else { Hash::Sha512(hash) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        Project::new("demo", "Demo Linux", ["https://www.demo.org/".to_owned()].iter())
    }

    #[test]
    fn joins_addresses() {
        for (link, full) in [
            ("a.iso", "https://x.org/get/a.iso"),
            ("./a/", "https://x.org/get/a/"),
            ("../a", "https://x.org/a"),
            ("/a", "https://x.org/a"),
            ("//y.org/a", "https://y.org/a"),
            ("?C=N", "https://x.org/get/index.html?C=N"),
            ("https://y.org", "https://y.org"),
            ("magnet:?x", "magnet:?x"),
        ] {
            assert_eq!(join("https://x.org/get/index.html?q=/1", link), full, "{link}");
        }
        assert_eq!(join("https://x.org", "a"), "https://x.org/a");
    }

    #[test]
    fn accepts_only_images_of_the_project() {
        let score = |name: &str, url: &str| image_score(&project(), name, url, true);
        assert!(
            score("demo-2-amd64.iso", "https://mirror.net/demo-2-amd64.iso")
                > score("demo-2.iso", "https://mirror.net/demo-2.iso")
        );
        assert!(score("live.iso", "https://dl.demo.org/live.iso").is_some());
        assert!(score("other-1.iso", "https://other.org/other-1.iso").is_none());
        assert!(score("demo-2-arm64.iso", "https://dl.demo.org/demo-2-arm64.iso").is_none());
        assert!(score("demo-3-beta1-amd64.iso", "https://dl.demo.org/demo-3-beta1-amd64.iso").unwrap() < 0);
    }

    #[test]
    fn short_names_must_stand_alone() {
        let mx = Project::new("mx", "MX Linux", ["https://mxlinux.org/".to_owned()].iter());
        assert!(mx.named_in("MX-25_x64.iso"));
        assert!(!mx.named_in("gmxtool.iso"));
        assert!(mx.owns("https://dl.mxlinux.org/a"));
        assert!(!mx.owns("https://notmxlinux.org/a"));
    }

    #[test]
    fn follows_the_newest_folder() {
        let page = r#"<a href="../">up</a><a href="9.8/">9.8/</a><a href="9.10/">9.10/</a><a href="tools/">t</a>"#;
        let links = links("https://mirror.net/demo/", page);
        assert_eq!(newest_folder("https://mirror.net/demo/", &links).as_deref(), Some("https://mirror.net/demo/9.10/"));
    }

    #[test]
    fn knows_sourceforge_and_github() {
        let to = |u: &str| special_address(u).unwrap_or_default();
        assert_eq!(
            to("https://sourceforge.net/projects/demo/files/Final/"),
            "https://sourceforge.net/projects/demo/rss?path=/Final"
        );
        let torrent = "https://sourceforge.net/projects/demo/files/8.2/demo-8.2.iso.torrent/download";
        assert_eq!(to(torrent), "https://sourceforge.net/projects/demo/rss?path=/8.2");
        assert_eq!(to("https://sourceforge.net/projects/demo/"), "https://sourceforge.net/projects/demo/rss?path=/");
        assert_eq!(to("https://github.com/a/b/releases/tag/1"), "https://api.github.com/repos/a/b/releases/latest");
        assert_eq!(to("https://github.com/a/b"), "");
    }

    #[test]
    fn reads_checksum_lists() {
        let (a, b) = ("a".repeat(64), "b".repeat(64));
        let list = format!("{a}  one.iso\n{b} *two.iso\n");
        assert_eq!(hash_for(&list, "two.iso", 64, true), Some(Hash::Sha256(b.clone())));
        assert_eq!(hash_for(&list, "three.iso", 64, true), None);
        assert_eq!(hash_for(&a, "one.iso", 64, true), Some(Hash::Sha256(a.clone())));
        assert_eq!(hash_for(&a, "one.iso", 64, false), None);
        assert_eq!(hash_for(&format!("SHA256 (two.iso) = {b}"), "two.iso", 64, false), Some(Hash::Sha256(b)));
        assert_eq!(hash_for(&format!("<html>{a}"), "one.iso", 64, true), None);
    }

    /// How well the search works on the real web. Prints a table instead of failing on single sites.
    #[test]
    #[ignore = "needs internet"]
    fn live_lookup() {
        let all = "nobara mx bazzite garuda elementary nixos void gentoo solus deepin antix puppy qubes mageia \
                   pclinuxos slackware rocky bodhi linuxlite peppermint q4os sparky freebsd ghostbsd slax porteus \
                   tuxedo artix archcraft bluestar kaos ultramarine vanilla blendos feren emmabuntus";
        let slugs: Vec<&str> = all.split_whitespace().collect();
        let results = Mutex::new(Vec::new());
        let queue = Mutex::new(slugs.into_iter());
        std::thread::scope(|scope| {
            for _ in 0..10 {
                scope.spawn(|| {
                    loop {
                        let Some(slug) = queue.lock().unwrap().next() else { break };
                        let start = Instant::now();
                        let found = look_up(slug, slug);
                        results.lock().unwrap().push((slug, found, start.elapsed()));
                    }
                });
            }
        });
        let results = results.into_inner().unwrap();
        for (slug, found, time) in &results {
            match found {
                Ok(l) if !l.files.is_empty() => {
                    let f = &l.files[0];
                    let sum = if f.hash.is_some() { "sum" } else { "---" };
                    println!(
                        "+ {slug:<12}{:>2} {sum} {:>4.1} GB {:<52}{} {:.0?}",
                        l.files.len(),
                        f.size as f64 / 1e9,
                        f.name,
                        host(&f.url),
                        time
                    );
                }
                Ok(l) => println!("- {slug:<12}{} {:.0?}", l.page, time),
                Err(e) => println!("! {slug:<12}{e}"),
            }
        }
        let good = results.iter().filter(|r| r.1.as_ref().is_ok_and(|l| !l.files.is_empty())).count();
        println!("{good} of {}", results.len());
        assert!(good * 2 > results.len());
    }
}
