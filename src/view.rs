//! Draws the main window.
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use eframe::egui::{self, Align, Button, Color32, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};

use crate::app::{App, Entry, Found, Status, Tab};
use crate::catalog::{self, Source};
use crate::drive::{self, Drive, gb};
use crate::job::{Input, Job, RESERVE};
use crate::net::Res;
use crate::platform;
use crate::search::Origin;
use crate::theme::{palette, semibold};

/// Search results drawn at once.
const SHOWN: usize = 40;

const BOX: f32 = 34.0;
const RIGHT: f32 = 240.0;
const MENU: f32 = 40.0;
const LINE: f32 = 38.0;

/// The texts of one line in a list.
struct Line<'a> {
    title: &'a str,
    /// Muted text right behind the title.
    note: &'a str,
    detail: &'a str,
    right: String,
    right_detail: String,
    color: Color32,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.receive();
        let jobs = self.selected_jobs();
        let plan = self.plan(&jobs);
        let free_after = plan.as_ref().copied().unwrap_or(0);
        let shown = (plan.is_ok() && !jobs.is_empty()).then_some(free_after);

        let p = palette(ui);
        let bar = Frame::new().fill(p.card).inner_margin(Margin::symmetric(20, 14));
        let top = Frame::new().fill(p.card).inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 0 });
        egui::Panel::top("header").frame(top).show(ui, |ui| centered(ui, |ui| self.header(ui, shown)));
        egui::Panel::bottom("footer").frame(bar).show(ui, |ui| centered(ui, |ui| self.footer(ui, jobs, &plan)));
        let page = Frame::new().fill(p.page).inner_margin(Margin::symmetric(20, 0));
        egui::CentralPanel::default().frame(page).show(ui, |ui| {
            let area = egui::ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false);
            area.show(ui, |ui| centered(ui, |ui| self.page(ui, free_after)));
        });
        let ctx = ui.ctx().clone();
        self.confirmation(&ctx);
        self.deletion(&ctx);
    }
}

impl App {
    fn header(&mut self, ui: &mut Ui, free_after: Option<u64>) {
        let p = palette(ui);
        ui.horizontal(|ui| {
            ui.heading("ISO Manager");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(self.run.is_none(), |ui| {
                    if ui.button("Check again").clicked() {
                        self.refresh();
                    }
                    let title = self.drive.as_ref().map_or("No USB drive found".to_owned(), Drive::title);
                    let before = self.drive.clone();
                    egui::ComboBox::from_id_salt("drive").width(210.0).selected_text(title).show_ui(ui, |ui| {
                        for drive in &self.drives {
                            ui.selectable_value(&mut self.drive, Some(drive.clone()), drive.title());
                        }
                    });
                    if before != self.drive {
                        self.basket.clear();
                        self.rescan();
                    }
                });
            });
        });
        let (free, total) = self.space;
        if self.drive.is_some() && total > 0 {
            ui.add_space(4.0);
            let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 8.0), egui::Sense::hover());
            let mut used = bar;
            used.set_width(bar.width() * ((total - free) as f64 / total as f64) as f32);
            ui.painter().rect_filled(bar, 4.0, p.line);
            ui.painter().rect_filled(used, 4.0, p.accent);
            let mut text = format!("{} free of {}", gb(free), gb(total));
            if let Some(after) = free_after {
                text += &format!(", {} after the selected changes", gb(after));
            }
            ui.label(RichText::new(text).small().color(p.muted));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 22.0;
            for (tab, name) in
                [(Tab::Drive, "On the drive"), (Tab::Suggestions, "Suggestions"), (Tab::Search, "Search")]
            {
                let active = self.tab == tab;
                let text = RichText::new(name).font(semibold(14.5)).color(if active { p.text } else { p.muted });
                let response = ui.add(Button::new(text).frame(false).min_size(vec2(0.0, 32.0)));
                if active || response.hovered() {
                    let y = response.rect.bottom() + 1.0;
                    let color = if active { p.accent } else { p.line };
                    ui.painter().hline(response.rect.x_range(), y, Stroke::new(2.5, color));
                }
                if response.clicked() {
                    self.tab = tab;
                }
            }
        });
        ui.add_space(2.0);
    }

    fn page(&mut self, ui: &mut Ui, free_after: u64) {
        let p = palette(ui);
        if let Some(problem) = &self.problem {
            notice(ui, p.bad, problem);
        }
        if let Some(report) = &self.report {
            if report.done > 0 {
                let images = if report.done == 1 { "1 image was" } else { &format!("{} images were", report.done) };
                notice(ui, p.good, &format!("{images} written to the drive."));
            }
            if report.cancelled {
                notice(ui, p.muted, "Cancelled. The image in progress was left as it was.");
            }
            for failure in &report.failures {
                notice(ui, p.bad, failure);
            }
        }
        if self.drive.is_none() {
            return message(
                ui,
                "Plug in your USB drive",
                if cfg!(target_os = "linux") {
                    "Open it in your file manager so it gets mounted, then press \"Check again\"."
                } else {
                    "Then press \"Check again\"."
                },
            );
        }
        match self.tab {
            Tab::Drive => self.drive_tab(ui),
            Tab::Suggestions => self.suggestions_tab(ui, free_after),
            Tab::Search => self.search_tab(ui, free_after),
        }
        ui.add_space(16.0);
    }

    // ------------------------------------------------------------ on the drive

    fn drive_tab(&mut self, ui: &mut Ui) {
        if self.entries.is_empty() {
            return message(ui, "No images on this drive yet", "The other two tabs help you find some.");
        }
        type Section = (&'static str, fn(&Entry) -> bool);
        let sections: [Section; 5] = [
            ("Updates available", |e| matches!(e.status, Status::Auto(_) | Status::Manual(_))),
            ("Checking", |e| matches!(e.status, Status::Checking)),
            ("Could not be checked", |e| matches!(e.status, Status::Failed(_))),
            ("Up to date", |e| matches!(e.status, Status::Current | Status::Final)),
            ("No update information", |e| matches!(e.status, Status::Unknown)),
        ];
        for (title, test) in sections {
            let rows: Vec<usize> = (0..self.entries.len()).filter(|i| test(&self.entries[*i])).collect();
            if !rows.is_empty() {
                heading(ui, title, &rows.len().to_string());
                card(ui, &rows, |ui, index, width| self.drive_row(ui, *index, width));
            }
        }
    }

    fn drive_row(&mut self, ui: &mut Ui, index: usize, width: f32) {
        let p = palette(ui);
        let idle = self.run.is_none();
        let root = self.drive.as_ref().map(|d| d.root.clone()).unwrap_or_default();
        let entry = &mut self.entries[index];
        let old = entry.version.clone().unwrap_or_else(|| "?".to_owned());
        let name = entry.image.file_name();
        let title = name.rsplit_once('.').map_or(name.as_str(), |s| s.0);
        let mut detail = folder_name(&root, entry.image.path.parent().unwrap_or(&root));
        if entry.renamed
            && let Some(product) = entry.product
        {
            detail += &format!(", contains {}", product.name);
        }
        let site = match entry.product.map(|p| &p.source) {
            Some(Source::Manual(_, site, page)) => Some((*site, *page)),
            _ => None,
        };
        let (right, right_detail, color) = match &entry.status {
            Status::Checking => ("Checking ...".to_owned(), gb(entry.image.size), p.muted),
            Status::Current => (old, "Newest version".to_owned(), p.good),
            Status::Final => (old, "No newer release exists".to_owned(), p.muted),
            Status::Unknown => (gb(entry.image.size), String::new(), p.muted),
            Status::Failed(e) => (old, e.clone(), p.bad),
            Status::Auto(r) if catalog::compare(&old, &r.version).is_eq() => {
                (format!("{old}, different build"), gb(r.size), p.accent)
            }
            Status::Auto(r) => (format!("{old}  →  {}", r.version), gb(r.size), p.accent),
            Status::Manual(r) => {
                (format!("{old}  →  {}", r.version), format!("from {}", site.map_or("", |s| s.0)), p.accent)
            }
        };
        let has_box = matches!(entry.status, Status::Auto(_) | Status::Manual(_));
        // Without a known file there is nothing to tick, only the links below.
        let can_tick = !matches!(&entry.status, Status::Manual(r) if r.file.is_none());
        let line = Line { title, note: "", detail: &detail, right, right_detail, color };
        let path = entry.image.path.clone();
        let mut delete = false;
        let tick_box = has_box.then_some((&mut entry.selected, idle, can_tick));
        row(ui, width, tick_box, &line, MENU, |ui| {
            ui.menu_button("...", |ui| {
                if ui.button(platform::SHOW_FILE).clicked() {
                    platform::show_file(&path);
                }
                delete = ui.add_enabled(idle, Button::new("Delete from drive")).clicked();
            });
        });
        if delete {
            self.delete = Some(path);
        }

        // Extra ways to get files that sit behind a human check
        let links = match (&self.entries[index].status, site) {
            (Status::Manual(r), Some((site, _))) => Some((site, r.url.clone(), true)),
            (Status::Failed(_), Some((site, page))) => Some((site, page.to_owned(), false)),
            _ => None,
        };
        let mut pick = false;
        if let Some((site, url, can_pick)) = links {
            ui.horizontal(|ui| {
                ui.add_space(if has_box { BOX } else { 0.0 });
                self.web_link(ui, &format!("Open {site} in browser"), &url);
                if can_pick && idle {
                    ui.add_space(8.0);
                    pick = ui.link(RichText::new("Use a downloaded file").small()).clicked();
                }
            });
        }
        if pick {
            self.replace_with_file(index);
        }
    }

    fn web_link(&mut self, ui: &mut Ui, text: &str, url: &str) {
        if ui.link(RichText::new(text).small()).on_hover_text(url).clicked()
            && let Err(e) = open::that_detached(url)
        {
            self.problem = Some(format!("Cannot open the browser: {e}"));
        }
    }

    // ------------------------------------------------------------ suggestions

    fn suggestions_tab(&mut self, ui: &mut Ui, free_after: u64) {
        let p = palette(ui);
        let Some(count) = self.suggestions.as_ref().map(Vec::len) else {
            return busy(ui, "Comparing your images with what is available ...");
        };
        if count == 0 {
            return message(ui, "Nothing to suggest", "Nothing that suits this drive fits into the free space.");
        }
        let images = if self.entries.len() == 1 { "1 image" } else { &format!("{} images", self.entries.len()) };
        heading(ui, "Suggested for this drive", &format!("worked out from the {images} on it"));
        let (idle, root) = (self.run.is_none(), self.drive.as_ref().map(|d| d.root.clone()).unwrap_or_default());
        let folders: Vec<String> = self
            .suggestions
            .iter()
            .flatten()
            .map(|s| folder_name(&root, &self.folder_for(s.product.category)))
            .collect();
        let Some(list) = &mut self.suggestions else { return };
        let rows: Vec<usize> = (0..list.len()).collect();
        card(ui, &rows, |ui, index, width| {
            let s = &mut list[*index];
            let too_big = !s.selected && s.release.size + RESERVE > free_after;
            let size = gb(s.release.size);
            let line = Line {
                title: s.product.name,
                note: s.product.about,
                detail: &s.reason,
                right: s.release.version.clone(),
                right_detail: if too_big {
                    format!("{size}, does not fit")
                } else {
                    format!("{size}, to {}", folders[*index])
                },
                color: p.text,
            };
            row(ui, width, Some((&mut s.selected, idle && !too_big, true)), &line, 0.0, |_| {});
        });
    }

    // ------------------------------------------------------------ search

    fn search_tab(&mut self, ui: &mut Ui, free_after: u64) {
        let p = palette(ui);
        self.load_index();
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let width = ui.available_width() - 190.0;
            let field = egui::TextEdit::singleline(&mut self.query)
                .hint_text("Ubuntu, Arch, gaming, Windows 11 German ...")
                .font(egui::FontId::proportional(16.0))
                .margin(Margin::symmetric(12, 9))
                .background_color(p.card);
            let response = ui.add_sized([width, 38.0], field);
            if response.changed() {
                self.update_results();
            }
            // Typing should work right after opening the tab.
            if ui.memory(|m| m.focused().is_none()) && self.confirm.is_none() && self.delete.is_none() {
                response.request_focus();
            }
            if ui
                .add_enabled(self.run.is_none(), Button::new("Add a file from this PC").min_size(vec2(180.0, 38.0)))
                .clicked()
            {
                self.add_file();
            }
        });
        let Some(index) = &self.index else {
            return busy(ui, "Loading the lists from DistroWatch and massgrave.dev ...");
        };
        for problem in &index.problems {
            notice(ui, p.bad, problem);
        }
        let entries = index.hits.len();
        if self.query.trim().is_empty() {
            let sources = "Linux and more from the projects' own sites, Windows from massgrave.dev.";
            return message(ui, &format!("Search {entries} systems"), sources);
        }
        if self.results.is_empty() {
            return message(ui, "Nothing found", "Try fewer or shorter words.");
        }
        let all = self.results.len();
        let count = if all > SHOWN { format!("first {SHOWN} of {all}") } else { all.to_string() };
        heading(ui, "Results", &count);
        let rows: Vec<usize> = self.results.iter().take(SHOWN).copied().collect();
        card(ui, &rows, |ui, hit, width| {
            ui.push_id(hit, |ui| self.hit_row(ui, *hit, width, free_after));
        });
    }

    fn hit_row(&mut self, ui: &mut Ui, hit: usize, width: f32, free_after: u64) {
        let p = palette(ui);
        let idle = self.run.is_none();
        let Some(entry) = self.index.as_ref().and_then(|i| i.hits.get(hit)).cloned() else { return };
        let detail = match &entry.origin {
            Origin::Massgrave { .. } => format!("from massgrave.dev, {}", entry.detail),
            _ => entry.detail.clone(),
        };
        let line = Line {
            title: &entry.title,
            note: "",
            detail: &detail,
            right: String::new(),
            right_detail: String::new(),
            color: p.text,
        };
        // The basket entry that came from this row
        let added = match &entry.origin {
            Origin::Catalog(product) => self.basket.iter().position(|j| {
                catalog::identify(&drive::file_name(&j.target)).is_some_and(|found| found.name == product.name)
            }),
            Origin::Massgrave { file, .. } => self.basket.iter().position(|j| match &j.input {
                Input::Browser { file: f, .. } => f == file,
                Input::Download { url, .. } => url.ends_with(file.as_str()),
                Input::LocalFile(_) => false,
            }),
            Origin::DistroWatch { .. } => None,
        };
        let mut press = false;
        let state = self.found.get(&hit);
        row(ui, width, None, &line, 0.0, |ui| {
            let text = match (&entry.origin, added, state) {
                (_, _, Some(Found::Busy)) => {
                    ui.spinner();
                    return;
                }
                (_, Some(_), _) => "Remove",
                (Origin::DistroWatch { .. }, _, Some(Found::Files(_))) => return,
                (Origin::DistroWatch { .. }, ..) => "Find downloads",
                _ => "Add",
            };
            press = action(ui, text, &entry.title, idle, added.is_some());
        });
        if press {
            match added {
                Some(position) => _ = self.basket.remove(position),
                None => self.choose(hit),
            }
        }
        match self.found.get(&hit) {
            Some(Found::Failed(e)) => _ = ui.label(RichText::new(e).small().color(p.bad)),
            Some(Found::Files(lookup)) => {
                let lookup = lookup.clone();
                self.lookup_rows(ui, &lookup, width, free_after);
            }
            _ => {}
        }
    }

    /// Downloads found for a distribution, below its row.
    fn lookup_rows(&mut self, ui: &mut Ui, lookup: &crate::scrape::Lookup, width: f32, free_after: u64) {
        let p = palette(ui);
        const INDENT: f32 = 16.0;
        for file in &lookup.files {
            let target = self.folder_for(catalog::Category::Desktop).join(&file.name);
            let added = self.basket.iter().position(|j| j.target == target);
            let too_big = added.is_none() && file.size + RESERVE > free_after;
            let mut press = false;
            ui.horizontal(|ui| {
                ui.add_space(INDENT);
                let text = width - INDENT - 360.0;
                ui.allocate_ui_with_layout(vec2(text, 30.0), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(text);
                    ui.add(egui::Label::new(&file.name).truncate()).on_hover_text(&file.url);
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if added.is_some() { "Remove" } else { "Add" };
                    press = action(ui, label, &file.name, self.run.is_none() && !too_big, added.is_some());
                    let checked = if file.hash.is_some() { "with checksum" } else { "no checksum" };
                    let size = if too_big { format!("{}, does not fit", gb(file.size)) } else { gb(file.size) };
                    ui.label(RichText::new(format!("{size}, {checked}")).small().color(p.muted));
                });
            });
            if press {
                match added {
                    Some(position) => _ = self.basket.remove(position),
                    None => self.add_online(file),
                }
            }
        }
        ui.horizontal(|ui| {
            ui.add_space(INDENT);
            if lookup.files.is_empty() {
                ui.label(RichText::new("No direct download found.").small().color(p.muted));
            }
            self.web_link(ui, "Open the download page", &lookup.page);
            if lookup.files.is_empty() && ui.link(RichText::new("Add the downloaded file").small()).clicked() {
                self.add_file();
            }
        });
    }

    // ------------------------------------------------------------ bottom bar

    fn footer(&mut self, ui: &mut Ui, jobs: Vec<Job>, plan: &Res<u64>) {
        let p = palette(ui);
        if self.run.is_some() {
            return self.progress(ui);
        }
        ui.horizontal(|ui| {
            match plan {
                Err(e) => {
                    let width = ui.available_width() - 440.0;
                    let label = egui::Label::new(RichText::new(e).color(p.bad)).wrap().halign(Align::Min);
                    ui.add_sized([width, 34.0], label);
                }
                Ok(_) if jobs.is_empty() => _ = ui.label(RichText::new("Nothing selected").color(p.muted)),
                Ok(_) => {
                    let size = jobs.iter().map(|j| j.size).sum();
                    let unknown = if jobs.iter().any(|j| j.size == 0) { " plus Windows images" } else { "" };
                    ui.label(format!("{} selected, about {}{unknown}", jobs.len(), gb(size)));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let start = Button::new(RichText::new("Start").font(semibold(14.0)).color(p.on_accent))
                    .fill(p.accent)
                    .min_size(vec2(96.0, 34.0));
                if ui.add_enabled(plan.is_ok() && !jobs.is_empty(), start).clicked() {
                    self.confirm = Some(jobs);
                }
                let text = |n: usize| if n == 1 { "1 connection".to_owned() } else { format!("{n} connections") };
                egui::ComboBox::from_id_salt("connections").width(130.0).selected_text(text(self.connections)).show_ui(
                    ui,
                    |ui| {
                        for n in [1, 4, 8, 16] {
                            ui.selectable_value(&mut self.connections, n, text(n));
                        }
                    },
                );
                tick(ui, true, &mut self.keep_old, "Keep old versions", "Keep old versions");
            });
        });
    }

    fn progress(&mut self, ui: &mut Ui) {
        let p = palette(ui);
        let Some(run) = &mut self.run else { return };
        ui.ctx().request_repaint_after(Duration::from_millis(200));
        let (done, total) = (run.progress.done.load(Relaxed), run.progress.total.load(Relaxed));
        let now = Instant::now();
        if run.samples.last().is_none_or(|s| now - s.0 > Duration::from_millis(500)) {
            run.samples.push((now, done));
            run.samples.retain(|s| now - s.0 < Duration::from_secs(8));
        }
        let name = drive::file_name(&run.jobs[run.current].target);
        let status = if run.progress.cancel.load(Relaxed) {
            "Cancelling ...".to_owned()
        } else if run.progress.waiting.load(Relaxed) {
            "Complete the check in the download window and start the download there".to_owned()
        } else if run.progress.finishing.load(Relaxed) {
            "Verifying and writing the last data to the drive ...".to_owned()
        } else {
            // Not every browser engine announces the size.
            let mut text =
                if total > 0 { format!("{} of {}", gb(done), gb(total)) } else { format!("{} downloaded", gb(done)) };
            if let (Some(a), Some(b)) = (run.samples.first(), run.samples.last())
                && b.1 > a.1
            {
                let speed = (b.1 - a.1) as f64 / (b.0 - a.0).as_secs_f64();
                let left = (total.saturating_sub(done) as f64 / speed) as u64;
                text += &format!(", {:.1} MB/s", speed / 1e6);
                if total > 0 {
                    text += &format!(", {} left", duration(left));
                }
            }
            match run.progress.connections.load(Relaxed) {
                0 | 1 => {}
                n => text += &format!(", {n} connections"),
            }
            text
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(name).font(semibold(14.0)));
            ui.label(RichText::new(format!("{} of {}", run.current + 1, run.jobs.len())).color(p.muted));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    run.progress.cancel.store(true, Relaxed);
                }
            });
        });
        let fraction = if total > 0 { done as f32 / total as f32 } else { 0.0 };
        ui.add(egui::ProgressBar::new(fraction).desired_height(8.0).fill(p.accent));
        ui.label(RichText::new(status).small().color(p.muted));
    }

    // ------------------------------------------------------------ dialogs

    fn confirmation(&mut self, ctx: &egui::Context) {
        let Some(jobs) = &self.confirm else { return };
        let root = self.drive.as_ref().map(|d| d.root.clone()).unwrap_or_default();
        let decision = dialog(ctx, "confirm", "Start", false, |ui| {
            let p = palette(ui);
            ui.label(RichText::new("Start these changes?").font(semibold(18.0)));
            ui.add_space(4.0);
            egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                for job in jobs {
                    ui.label(RichText::new(drive::file_name(&job.target)).font(semibold(14.0)));
                    let mut detail = match &job.replaces {
                        Some(old) if !self.keep_old => format!("replaces {}", drive::file_name(old)),
                        Some(old) => format!("next to {}", drive::file_name(old)),
                        None => format!("new, to {}", folder_name(&root, job.target.parent().unwrap_or(&root))),
                    };
                    detail += match &job.input {
                        Input::Download { hash: Some(_), .. } => ", checked against the published checksum",
                        Input::Download { hash: None, .. } => ", no checksum available",
                        Input::Browser { .. } => ", opens a window for the human check, no checksum available",
                        Input::LocalFile(_) => ", copied from your PC, no checksum available",
                    };
                    ui.label(RichText::new(detail).small().color(p.muted));
                    ui.add_space(4.0);
                }
            });
            if !self.keep_old && jobs.iter().any(|j| j.replaces.is_some()) {
                ui.add_space(4.0);
                ui.label("Each old file is permanently deleted once its replacement is complete.");
            }
        });
        if let Some(go) = decision
            && let Some(jobs) = self.confirm.take()
            && go
        {
            self.start(jobs);
        }
    }

    fn deletion(&mut self, ctx: &egui::Context) {
        let Some(path) = self.delete.clone() else { return };
        let decision = dialog(ctx, "delete", "Delete", true, |ui| {
            ui.label(RichText::new("Delete this image?").font(semibold(18.0)));
            ui.add_space(4.0);
            ui.label(format!("{} will be permanently deleted from the drive.", drive::file_name(&path)));
        });
        if let Some(go) = decision {
            self.delete = None;
            if go {
                self.delete_now(&path);
            }
        }
    }
}

// ---------------------------------------------------------------- building blocks

/// Keeps lines readable on wide windows.
fn centered(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    let full = ui.available_rect_before_wrap();
    let width = full.width().min(960.0);
    let left = full.center().x - width / 2.0;
    let rect = egui::Rect::from_min_size(egui::pos2(left, full.top()), vec2(width, full.height()));
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), content);
}

fn heading(ui: &mut Ui, title: &str, note: &str) {
    let p = palette(ui);
    ui.add_space(14.0);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(semibold(15.0)));
        ui.label(RichText::new(note).color(p.muted));
    });
}

/// A framed list with a line between the rows.
fn card<T>(ui: &mut Ui, rows: &[T], mut draw: impl FnMut(&mut Ui, &T, f32)) {
    let p = palette(ui);
    let frame = Frame::new().fill(p.card).stroke(Stroke::new(1.0, p.line)).corner_radius(CornerRadius::same(8));
    frame.inner_margin(Margin::symmetric(14, 4)).show(ui, |ui| {
        let width = ui.available_width();
        ui.set_width(width);
        for (n, item) in rows.iter().enumerate() {
            if n > 0 {
                let y = ui.cursor().top();
                ui.painter().hline(ui.max_rect().x_range(), y, Stroke::new(1.0, p.line));
            }
            ui.add_space(7.0);
            draw(ui, item, width);
            ui.add_space(5.0);
        }
    });
}

/// `tick_box` is (value, enabled, visible). `extra` draws at the right edge in a column of `extra_width`,
/// or in place of the right-hand texts if those are empty.
fn row(
    ui: &mut Ui,
    width: f32,
    tick_box: Option<(&mut bool, bool, bool)>,
    line: &Line,
    extra_width: f32,
    extra: impl FnOnce(&mut Ui),
) {
    let p = palette(ui);
    let text_width = width - RIGHT - extra_width - if tick_box.is_some() { BOX } else { 0.0 };
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 1.0);
        if let Some((value, enabled, visible)) = tick_box {
            ui.allocate_ui_with_layout(vec2(BOX, LINE), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_size(vec2(BOX, LINE));
                if visible {
                    tick(ui, enabled, value, "", line.title);
                }
            });
        }
        ui.allocate_ui_with_layout(vec2(text_width, LINE), Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(vec2(text_width, LINE));
            ui.set_max_width(text_width);
            let mut title = egui::text::LayoutJob::default();
            title.append(line.title, 0.0, egui::TextFormat::simple(semibold(14.0), p.text));
            if !line.note.is_empty() {
                title.append(line.note, 10.0, egui::TextFormat::simple(egui::FontId::proportional(12.5), p.muted));
            }
            ui.add(egui::Label::new(title).truncate());
            ui.add(egui::Label::new(RichText::new(line.detail).small().color(p.muted)).truncate());
        });
        if line.right.is_empty() {
            let size = vec2(RIGHT + extra_width, LINE);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(size);
                extra(ui);
            });
            return;
        }
        ui.allocate_ui_with_layout(vec2(RIGHT, LINE), Layout::top_down(Align::Max), |ui| {
            ui.set_min_size(vec2(RIGHT, LINE));
            ui.label(RichText::new(&line.right).color(line.color));
            ui.add(egui::Label::new(RichText::new(&line.right_detail).small().color(p.muted)).truncate());
        });
        if extra_width > 0.0 {
            let size = vec2(extra_width, LINE);
            ui.allocate_ui_with_layout(size, Layout::right_to_left(Align::Center), |ui| {
                ui.set_min_size(size);
                extra(ui);
            });
        }
    });
}

/// A button in a list. `about` tells screen readers which row it belongs to.
fn action(ui: &mut Ui, text: &str, about: &str, enabled: bool, active: bool) -> bool {
    let p = palette(ui);
    let mut button = Button::new(text).min_size(vec2(84.0, 30.0));
    if active {
        button = button.stroke(Stroke::new(1.2, p.accent));
    }
    let response = ui.add_enabled(enabled, button);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{text} {about}")));
    response.clicked()
}

/// A checkbox with a clear outline that fills with the accent colour. `name` is what screen readers announce.
fn tick(ui: &mut Ui, enabled: bool, value: &mut bool, label: &str, name: &str) {
    let p = palette(ui);
    ui.scope(|ui| {
        let text = RichText::new(label).color(p.text);
        let widgets = &mut ui.visuals_mut().widgets;
        for state in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            state.corner_radius = CornerRadius::same(4);
            state.bg_stroke = Stroke::new(1.2, if *value { p.accent } else { p.muted });
            if *value {
                state.bg_fill = p.accent;
                state.weak_bg_fill = p.accent;
                state.fg_stroke = Stroke::new(1.8, p.on_accent);
            }
        }
        let response = ui.add_enabled(enabled, egui::Checkbox::new(value, text));
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *value, name));
    });
}

/// Returns the user's decision once there is one.
fn dialog(ctx: &egui::Context, id: &str, yes: &str, danger: bool, content: impl FnOnce(&mut Ui)) -> Option<bool> {
    let mut decision = None;
    let frame = Frame::popup(&ctx.global_style()).inner_margin(Margin::same(22));
    let modal = egui::Modal::new(egui::Id::unique(id)).frame(frame).show(ctx, |ui| {
        let p = palette(ui);
        ui.set_width(560.0);
        content(ui);
        ui.add_space(8.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let fill = if danger { p.bad } else { p.accent };
            if ui.add(Button::new(RichText::new(yes).font(semibold(14.0)).color(p.on_accent)).fill(fill)).clicked() {
                decision = Some(true);
            }
            if ui.button("Back").clicked() {
                decision = Some(false);
            }
        });
    });
    if modal.should_close() { decision.or(Some(false)) } else { decision }
}

fn message(ui: &mut Ui, title: &str, detail: &str) {
    let p = palette(ui);
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        ui.label(RichText::new(title).font(semibold(18.0)));
        ui.label(RichText::new(detail).color(p.muted));
    });
}

fn busy(ui: &mut Ui, text: &str) {
    let p = palette(ui);
    ui.add_space(60.0);
    ui.vertical_centered(|ui| {
        ui.spinner();
        ui.label(RichText::new(text).color(p.muted));
    });
}

fn notice(ui: &mut Ui, color: Color32, text: &str) {
    let p = palette(ui);
    ui.add_space(10.0);
    let frame = Frame::new().fill(p.card).stroke(Stroke::new(1.0, color)).corner_radius(CornerRadius::same(8));
    frame.inner_margin(Margin::symmetric(14, 9)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(text).color(color));
    });
}

fn folder_name(root: &Path, folder: &Path) -> String {
    let name = folder.strip_prefix(root).unwrap_or(folder).display().to_string();
    if name.is_empty() { "the top folder".to_owned() } else { name }
}

fn duration(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds.div_ceil(60)),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}
