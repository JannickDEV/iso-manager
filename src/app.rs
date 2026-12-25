//! State and logic of the main window. How it looks is in `view`.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Instant;

use eframe::egui;
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::catalog::{self, Category, ManualRelease, PRODUCTS, Product, Release, Source};
use crate::drive::{self, Drive, Image, gb};
use crate::job::{self, CANCELLED, Input, Job, Progress, RESERVE};
use crate::net::{Http, Res};
use crate::recommend::{self, Candidate, Present};
use crate::scrape::{self, Lookup, Online};
use crate::search::{self, Index, Origin};

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Drive,
    Suggestions,
    Search,
}

pub enum Status {
    Checking,
    Current,
    Auto(Release),
    Manual(ManualRelease),
    /// This system no longer gets new releases.
    Final,
    Unknown,
    Failed(String),
}

/// An image on the drive.
pub struct Entry {
    pub image: Image,
    pub product: Option<&'static Product>,
    /// Recognised by its content, because the file has an unusual name.
    pub renamed: bool,
    pub version: Option<String>,
    pub status: Status,
    pub selected: bool,
}

pub struct Suggested {
    pub product: &'static Product,
    pub release: Release,
    pub reason: String,
    pub selected: bool,
}

/// What is known about a search result after the user asked for it.
pub enum Found {
    Busy,
    Files(Lookup),
    Failed(String),
}

pub enum Message {
    Checked { scan: u64, index: usize, status: Status },
    Suggested { scan: u64, list: Vec<Suggested> },
    Index(Index),
    Release { hit: usize, result: Res<Release> },
    Lookup { hit: usize, result: Res<Lookup> },
    Started { index: usize, progress: Arc<Progress> },
    Finished { index: usize, result: Res<()> },
    AllDone,
}

pub struct Run {
    pub jobs: Vec<Job>,
    pub current: usize,
    pub progress: Arc<Progress>,
    /// Recent (time, bytes) pairs for the speed display.
    pub samples: Vec<(Instant, u64)>,
    failures: Vec<String>,
    done: usize,
    cancelled: bool,
}

pub struct Report {
    pub done: usize,
    pub failures: Vec<String>,
    pub cancelled: bool,
}

pub struct App {
    pub ctx: egui::Context,
    pub http: Http,
    folder: Option<PathBuf>,
    pub drives: Vec<Drive>,
    pub drive: Option<Drive>,
    pub space: (u64, u64),
    pub tab: Tab,
    pub entries: Vec<Entry>,
    /// `None` while the algorithm is still working.
    pub suggestions: Option<Vec<Suggested>>,
    scan: u64,
    pub index: Option<Index>,
    index_requested: bool,
    pub query: String,
    pub results: Vec<usize>,
    pub found: HashMap<usize, Found>,
    /// Images picked in the search.
    pub basket: Vec<Job>,
    pub keep_old: bool,
    pub connections: usize,
    pub confirm: Option<Vec<Job>>,
    pub delete: Option<PathBuf>,
    pub run: Option<Run>,
    pub report: Option<Report>,
    pub problem: Option<String>,
    send: Sender<Message>,
    receive: Receiver<Message>,
}

impl App {
    pub fn new(ctx: egui::Context, folder: Option<PathBuf>) -> Self {
        let (send, receive) = channel();
        let mut app = Self {
            ctx,
            http: Http::new(),
            // Forward slashes would end up in displayed and saved paths.
            folder: folder.map(|f| f.components().collect()),
            drives: Vec::new(),
            drive: None,
            space: (0, 0),
            tab: Tab::Drive,
            entries: Vec::new(),
            suggestions: None,
            scan: 0,
            index: None,
            index_requested: false,
            query: String::new(),
            results: Vec::new(),
            found: HashMap::new(),
            basket: Vec::new(),
            keep_old: false,
            connections: 8,
            confirm: None,
            delete: None,
            run: None,
            report: None,
            problem: None,
            send,
            receive,
        };
        app.find_drives();
        app.rescan();
        app
    }

    fn background(&self, work: impl FnOnce(&Http) -> Message + Send + 'static) {
        let (http, send, ctx) = (self.http.clone(), self.send.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = send.send(work(&http));
            ctx.request_repaint();
        });
    }

    pub fn find_drives(&mut self) {
        self.drives = drive::usb_drives();
        if let Some(folder) = &self.folder {
            let on = folder.ancestors().last().and_then(drive::volume);
            let file_system = on.map(|v| v.file_system).unwrap_or_default();
            self.drives.insert(0, Drive { root: folder.clone(), label: String::new(), file_system });
        }
        let still_there = self.drive.as_ref().is_some_and(|d| self.drives.contains(d));
        if !still_there {
            self.drive = self.drives.first().cloned();
            self.basket.clear();
        }
    }

    /// "Check again": forget cached web pages as well.
    pub fn refresh(&mut self) {
        self.http = Http::new();
        self.report = None;
        self.find_drives();
        self.rescan();
    }

    /// Reads the drive and looks up the newest release of everything on it.
    pub fn rescan(&mut self) {
        self.scan += 1;
        self.entries.clear();
        self.suggestions = None;
        self.problem = None;
        let Some(drive) = &self.drive else { return };
        self.space = drive::space(&drive.root).unwrap_or_default();
        let images = match drive::images(&drive.root) {
            Ok(images) => images,
            Err(e) => {
                self.problem = Some(format!("Cannot read {}: {e}", drive.title()));
                return;
            }
        };
        for image in images {
            let name = image.file_name();
            let by_name = catalog::identify(&name);
            let product = by_name.or_else(|| catalog::identify_label(&image.label));
            let renamed = by_name.is_none() && product.is_some();
            let source = if renamed { &image.label } else { &name };
            let version = product.and_then(|p| p.installed_version(source));
            let status = match product.map(|p| &p.source) {
                None => Status::Unknown,
                Some(Source::Final) => Status::Final,
                // Without a version there is nothing to compare.
                Some(_) if renamed && version.is_none() => Status::Unknown,
                Some(_) => Status::Checking,
            };
            self.entries.push(Entry { image, product, renamed, version, status, selected: false });
        }
        let scan = self.scan;
        for (index, entry) in self.entries.iter().enumerate() {
            if let (Status::Checking, Some(product)) = (&entry.status, entry.product) {
                let (name, size, version) = (entry.image.file_name(), entry.image.size, entry.version.clone());
                self.background(move |http| Message::Checked {
                    scan,
                    index,
                    status: check(http, product, &name, version.as_deref(), size),
                });
            }
        }
        self.suggest();
    }

    /// Starts the recommendation algorithm with everything known about the drive.
    fn suggest(&self) {
        let (scan, free) = (self.scan, self.space.0.saturating_sub(RESERVE));
        let on_drive: Vec<_> = self
            .entries
            .iter()
            .map(|e| {
                let name = e.image.file_name();
                let stem = name.rsplit_once('.').map_or(name.as_str(), |s| s.0).to_owned();
                // Everything the image tells about itself, for systems the catalog does not know.
                let folder = e.image.path.parent().map(drive::file_name).unwrap_or_default();
                let clues = format!("{stem} {} {} {folder}", e.image.label, e.image.publisher);
                (e.product, stem, clues, e.image.age_days)
            })
            .collect();
        self.background(move |http| Message::Suggested { scan, list: suggestions(http, on_drive, free) });
    }

    pub fn load_index(&mut self) {
        if !self.index_requested {
            self.index_requested = true;
            self.background(|http| Message::Index(search::build(http)));
        }
    }

    pub fn update_results(&mut self) {
        let Some(index) = &self.index else { return };
        // Windows languages already on the drive come first.
        let code = catalog::re(r"\b(?:EN|DE|FR|ES|IT|NL|PL|PT|CS|DA|SV|NB|FI|HU|RO|TR|UK|JA|KO|ZH)\b");
        let windows = self.entries.iter().filter(|e| e.product.is_some_and(|p| p.category == Category::Windows));
        let mut count: HashMap<String, usize> = HashMap::new();
        for entry in windows {
            for m in code.find_iter(&entry.image.file_name()) {
                *count.entry(m.as_str().to_owned()).or_default() += 1;
            }
        }
        let languages: Vec<String> = if count.is_empty() { vec!["EN".to_owned()] } else { count.into_keys().collect() };
        self.results = index.find(&self.query, &languages);
    }

    pub fn receive(&mut self) {
        while let Ok(message) = self.receive.try_recv() {
            match message {
                Message::Checked { scan, index, status } if scan == self.scan => {
                    let entry = &mut self.entries[index];
                    // Updates the app can do alone are ticked; everything else is the user's choice.
                    entry.selected = matches!(status, Status::Auto(_));
                    entry.status = status;
                }
                Message::Suggested { scan, list } if scan == self.scan => self.suggestions = Some(list),
                Message::Checked { .. } | Message::Suggested { .. } => {}
                Message::Index(index) => {
                    // Allow another attempt if a source was unreachable.
                    self.index_requested = index.problems.is_empty();
                    self.index = Some(index);
                    self.update_results();
                }
                Message::Release { hit, result } => match result {
                    Ok(release) => {
                        self.found.remove(&hit);
                        let category = self.index.as_ref().and_then(|i| match &i.hits.get(hit)?.origin {
                            Origin::Catalog(p) => Some(p.category),
                            _ => None,
                        });
                        let job = self.release_job(&release, category.unwrap_or(Category::Desktop));
                        self.add(job);
                    }
                    Err(e) => _ = self.found.insert(hit, Found::Failed(e)),
                },
                Message::Lookup { hit, result } => {
                    let found = match result {
                        Ok(lookup) => Found::Files(lookup),
                        Err(e) => Found::Failed(e),
                    };
                    self.found.insert(hit, found);
                }
                Message::Started { index, progress } => {
                    if let Some(run) = &mut self.run {
                        run.current = index;
                        run.progress = progress;
                        run.samples.clear();
                    }
                }
                Message::Finished { index, result } => {
                    if let Some(run) = &mut self.run {
                        match result {
                            Ok(()) => run.done += 1,
                            Err(e) if e == CANCELLED => run.cancelled = true,
                            Err(e) => run.failures.push(format!("{}: {e}", drive::file_name(&run.jobs[index].target))),
                        }
                    }
                }
                Message::AllDone => {
                    if let Some(run) = self.run.take() {
                        self.report = Some(Report { done: run.done, failures: run.failures, cancelled: run.cancelled });
                    }
                    self.basket.retain(|job| !job.target.exists());
                    self.rescan();
                }
            }
        }
    }

    // ------------------------------------------------------------ search results

    /// The user pressed the button of a search result.
    pub fn choose(&mut self, hit: usize) {
        let Some(entry) = self.index.as_ref().and_then(|i| i.hits.get(hit)).cloned() else { return };
        match entry.origin {
            Origin::Catalog(product) => {
                let Source::Auto(find) = product.source else { return };
                self.found.insert(hit, Found::Busy);
                self.background(move |http| Message::Release { hit, result: find(http, None) });
            }
            Origin::DistroWatch { slug } => {
                self.found.insert(hit, Found::Busy);
                let title = entry.title;
                self.background(move |_| Message::Lookup { hit, result: scrape::look_up(&slug, &title) });
            }
            Origin::Massgrave { url, file } => {
                let target = self.windows_target(&entry.title);
                // Microsoft's own server needs no human check.
                let direct = crate::net::host(&url).ends_with(".microsoft.com");
                let input = if direct { Input::Download { url, hash: None } } else { Input::Browser { url, file } };
                self.add(Job { input, size: 0, target, replaces: None });
            }
        }
    }

    pub fn windows_target(&self, title: &str) -> PathBuf {
        // Rewrites the month in German for German images, like the names already in use.
        let version =
            catalog::re(r"[A-Z][a-z]{2} 20\d\d").find(title).map(|m| m.as_str().to_owned()).unwrap_or_default();
        self.folder_for(Category::Windows).join(catalog::renamed(&format!("{title}.iso"), &version))
    }

    pub fn add_online(&mut self, file: &Online) {
        let target = self.folder_for(Category::Desktop).join(&file.name);
        let input = Input::Download { url: file.url.clone(), hash: file.hash.clone() };
        self.add(Job { input, size: file.size, target, replaces: None });
    }

    fn release_job(&self, release: &Release, category: Category) -> Job {
        Job {
            input: Input::Download { url: release.url.clone(), hash: Some(release.hash.clone()) },
            size: release.size,
            target: self.folder_for(category).join(release.file_name(None)),
            replaces: None,
        }
    }

    fn add(&mut self, job: Job) {
        if job.target.exists() {
            self.problem = Some(format!("{} is already on the drive", drive::file_name(&job.target)));
        } else if !self.basket.iter().any(|j| j.target == job.target) {
            self.basket.push(job);
        }
    }

    // ------------------------------------------------------------ planning

    fn update_job(&self, entry: &Entry) -> Option<Job> {
        let old_name = entry.image.file_name();
        let (input, size, name) = match &entry.status {
            Status::Auto(r) => {
                let new = r.file_name(Some(&old_name));
                // A name the user made up stays, only the ending follows the new file.
                let name = match (entry.renamed, old_name.rsplit_once('.'), new.rsplit_once('.')) {
                    (true, Some((stem, _)), Some((_, ending))) => format!("{stem}.{ending}"),
                    _ => new,
                };
                (Input::Download { url: r.url.clone(), hash: Some(r.hash.clone()) }, r.size, name)
            }
            Status::Manual(r) => (
                Input::Browser { url: r.url.clone(), file: r.file.clone()? },
                // The real size is only known once the download starts.
                entry.image.size,
                manual_name(&old_name, r),
            ),
            _ => return None,
        };
        let old = entry.image.path.clone();
        Some(Job { input, size, target: old.with_file_name(name), replaces: Some(old) })
    }

    /// New systems go where similar ones already are.
    pub fn folder_for(&self, category: Category) -> PathBuf {
        let with = |wanted: Category| {
            let mut similar = self.entries.iter().filter(|e| e.product.is_some_and(|p| p.category == wanted));
            similar.find_map(|e| e.image.path.parent().map(Path::to_owned))
        };
        let related = match category {
            Category::Nas => Some(Category::Server),
            Category::Server => Some(Category::Nas),
            _ => None,
        };
        with(category)
            .or_else(|| related.and_then(with))
            .or_else(|| self.drive.as_ref().map(|d| d.root.clone()))
            .unwrap_or_default()
    }

    pub fn selected_jobs(&self) -> Vec<Job> {
        let updates = self.entries.iter().filter(|e| e.selected).filter_map(|e| self.update_job(e));
        let suggested = self.suggestions.iter().flatten().filter(|s| s.selected);
        let suggested = suggested.map(|s| self.release_job(&s.release, s.product.category));
        let mut jobs: Vec<Job> = Vec::new();
        for job in updates.chain(suggested).chain(self.basket.iter().cloned()) {
            if !jobs.iter().any(|j| j.target == job.target) {
                jobs.push(job);
            }
        }
        // Downloads that need a click come first, so the rest can run unattended.
        jobs.sort_by_key(|j| (!matches!(j.input, Input::Browser { .. }), j.replaces.is_none()));
        jobs
    }

    /// Free space after `jobs`, or why they cannot run.
    pub fn plan(&self, jobs: &[Job]) -> Res<u64> {
        let fat = self.drive.as_ref().is_some_and(|d| d.file_system.to_uppercase().starts_with("FAT"));
        let mut free = self.space.0;
        for job in jobs {
            let name = drive::file_name(&job.target);
            if fat && job.size >= u32::MAX as u64 {
                return Err(format!("{name} is over 4 GB, which this drive's FAT32 format cannot store"));
            }
            if free < job.size + RESERVE {
                return Err(format!(
                    "Not enough space for {name}. Untick something or free up {}",
                    gb(job.size + RESERVE - free)
                ));
            }
            free -= job.size;
            if !self.keep_old {
                free += job.replaces.as_ref().map_or(0, |old| self.size_of(old));
            }
        }
        Ok(free)
    }

    fn size_of(&self, path: &Path) -> u64 {
        self.entries.iter().find(|e| e.image.path == path).map_or(0, |e| e.image.size)
    }

    pub fn start(&mut self, jobs: Vec<Job>) {
        self.report = None;
        self.run = Some(Run {
            jobs: jobs.clone(),
            current: 0,
            progress: Arc::default(),
            samples: Vec::new(),
            failures: Vec::new(),
            done: 0,
            cancelled: false,
        });
        let (http, send, ctx) = (self.http.clone(), self.send.clone(), self.ctx.clone());
        let (keep_old, connections) = (self.keep_old, self.connections);
        std::thread::spawn(move || {
            // Keep the PC awake during long downloads.
            unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
            for (index, job) in jobs.iter().enumerate() {
                let progress = Arc::new(Progress::default());
                let _ = send.send(Message::Started { index, progress: progress.clone() });
                ctx.request_repaint();
                let result = job::run(&http, job, keep_old, connections, &progress);
                let stop = progress.cancel.load(Relaxed);
                let _ = send.send(Message::Finished { index, result });
                if stop {
                    break;
                }
            }
            unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            let _ = send.send(Message::AllDone);
            ctx.request_repaint();
        });
    }

    // ------------------------------------------------------------ files from the PC

    fn ask_for_file(title: &str) -> Option<PathBuf> {
        let mut dialog = rfd::FileDialog::new().set_title(title).add_filter("Disc images", &["iso", "img"]);
        if let Some(home) = std::env::var_os("USERPROFILE") {
            dialog = dialog.set_directory(PathBuf::from(home).join("Downloads"));
        }
        dialog.pick_file()
    }

    /// Replaces an image with a file the user downloaded.
    pub fn replace_with_file(&mut self, index: usize) {
        let entry = &self.entries[index];
        let Status::Manual(release) = &entry.status else { return };
        let old_name = entry.image.file_name();
        let Some(path) = Self::ask_for_file(&format!("Choose the new version of {old_name}")) else { return };
        let picked = drive::file_name(&path);
        // A recognised file must be the same system; unknown names are the user's call.
        if let (Some(found), Some(wanted)) = (catalog::identify(&picked), entry.product)
            && found.name != wanted.name
        {
            self.problem = Some(format!("{picked} looks like {}, not {}", found.name, wanted.name));
            return;
        }
        let mut release = release.clone();
        if let Some(version) = entry.product.and_then(|p| p.installed_version(&picked)) {
            release.version = version;
        }
        let old = entry.image.path.clone();
        self.confirm_copy(path, old.with_file_name(manual_name(&old_name, &release)), Some(old));
    }

    /// Copies any image from the PC to the drive.
    pub fn add_file(&mut self) {
        let Some(path) = Self::ask_for_file("Choose an image to copy to the drive") else { return };
        let name = drive::file_name(&path);
        let category = catalog::identify(&name).map_or(Category::Desktop, |p| p.category);
        let target = self.folder_for(category).join(name);
        if target.exists() {
            self.problem = Some(format!("{} is already on the drive", drive::file_name(&target)));
        } else {
            self.confirm_copy(path, target, None);
        }
    }

    fn confirm_copy(&mut self, path: PathBuf, target: PathBuf, replaces: Option<PathBuf>) {
        let Ok(meta) = std::fs::metadata(&path) else { return };
        let job = Job { input: Input::LocalFile(path), size: meta.len(), target, replaces };
        match self.plan(std::slice::from_ref(&job)) {
            Ok(_) => self.confirm = Some(vec![job]),
            Err(e) => self.problem = Some(e),
        }
    }

    pub fn delete_now(&mut self, path: &Path) {
        match std::fs::remove_file(path) {
            Ok(()) => self.rescan(),
            Err(e) => self.problem = Some(format!("Cannot delete {}: {e}", drive::file_name(path))),
        }
    }
}

type OnDrive = (Option<&'static Product>, String, String, f32);

/// Runs in the background: reads the ranking, scores, looks up the best ones and scores again with sizes.
fn suggestions(http: &Http, on_drive: Vec<OnDrive>, free: u64) -> Vec<Suggested> {
    const LOOK_UP: usize = 14;
    const SHOW: usize = 8;
    let ranking = recommend::ranking(http);
    let known: Vec<&str> = on_drive.iter().filter_map(|d| Some(d.0?.name)).collect();
    let present: Vec<Present> = on_drive
        .iter()
        .map(|(product, name, clues, age_days)| Present {
            name: product.map_or(name.as_str(), |p| p.name).to_owned(),
            traits: product.map_or_else(|| recommend::guess_traits(clues, &ranking), |p| p.traits.to_vec()),
            age_days: *age_days,
        })
        .collect();
    let candidate =
        |product: &'static Product, size| Candidate { product, size, rank: ranking.rank.get(product.distrowatch) };
    let all: Vec<Candidate> = PRODUCTS
        .iter()
        .filter(|p| matches!(p.source, Source::Auto(_)) && !known.contains(&p.name))
        .map(|p| candidate(p, None))
        .collect();
    let first = recommend::suggest(&present, &all, free, LOOK_UP);

    let releases = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for product in all.iter().map(|c| c.product).filter(|p| first.iter().any(|s| s.product == p.name)) {
            let releases = &releases;
            scope.spawn(move || {
                if let Source::Auto(find) = product.source
                    && let Ok(release) = find(http, None)
                {
                    releases.lock().unwrap().push((product, release));
                }
            });
        }
    });
    let releases = releases.into_inner().unwrap();
    let sized: Vec<Candidate> = releases.iter().map(|(p, r)| candidate(p, Some(r.size))).collect();
    let best = recommend::suggest(&present, &sized, free, SHOW);
    best.into_iter()
        .filter_map(|s| {
            let (product, release) = releases.iter().find(|r| r.0.name == s.product)?;
            Some(Suggested { product, release: release.clone(), reason: s.reason, selected: false })
        })
        .collect()
}

/// Runs in the background: is there something newer than this file?
fn check(http: &Http, product: &Product, file: &str, installed: Option<&str>, size: u64) -> Status {
    let is_newer = |version: &str| installed.is_none_or(|old| catalog::compare(old, version).is_lt());
    match &product.source {
        Source::Auto(find) => match find(http, Some(file)) {
            Ok(r) if is_newer(&r.version) => Status::Auto(r),
            // Projects sometimes refresh an image without a new version number. This also finds damaged copies.
            Ok(r)
                if !product.rolling
                    && size != r.size
                    && installed.is_some_and(|v| catalog::compare(v, &r.version).is_eq()) =>
            {
                Status::Auto(r)
            }
            Ok(_) => Status::Current,
            Err(e) => Status::Failed(e),
        },
        Source::Manual(find, ..) => match find(http, Some(file)) {
            Ok(r) if is_newer(&r.version) => Status::Manual(r),
            Ok(_) => Status::Current,
            Err(e) => Status::Failed(e),
        },
        Source::Final => Status::Final,
    }
}

/// Files with Microsoft's own names get the new original name, readable names keep their style.
fn manual_name(old: &str, release: &ManualRelease) -> String {
    match &release.file {
        Some(file) if !old.contains(' ') => file.clone(),
        _ => catalog::renamed(old, &release.version),
    }
}
