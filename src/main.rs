#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod browser;
mod catalog;
mod drive;
mod fetch;
mod job;
mod net;
mod platform;
mod recommend;
mod scrape;
mod search;
mod theme;
mod view;

use eframe::egui;

fn main() -> eframe::Result {
    if browser::run_if_requested() {
        return Ok(());
    }
    // Optional: a folder to manage instead of a USB drive.
    let folder = std::env::args_os().nth(1).map(std::path::PathBuf::from).filter(|p| p.is_dir());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([900.0, 760.0])
            .with_min_inner_size([680.0, 480.0])
            .with_app_id("iso-manager")
            .with_icon(theme::icon()),
        ..Default::default()
    };
    eframe::run_native(
        "ISO Manager",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            // Lets test scripts choose the look and the search text.
            #[cfg(debug_assertions)]
            if std::env::var("ISO_MANAGER_THEME").is_ok_and(|t| t == "light") {
                cc.egui_ctx.set_theme(egui::Theme::Light);
            }
            #[allow(unused_mut)]
            let mut app = app::App::new(cc.egui_ctx.clone(), folder);
            #[cfg(debug_assertions)]
            if let Ok(query) = std::env::var("ISO_MANAGER_QUERY") {
                app.tab = app::Tab::Search;
                app.query = query;
            }
            Ok(Box::new(app))
        }),
    )
}
