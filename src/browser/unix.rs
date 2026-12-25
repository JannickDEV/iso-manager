//! Linux and macOS: downloads through the web view library's own hooks. They do not report how far a
//! download is, so the growing file is measured instead.
use std::cell::RefCell;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use wry::{WebView, WebViewBuilder};

use super::{Signal, same_file, say};

pub fn profile() -> Option<PathBuf> {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let data = data.or_else(|| Some(std::env::home_dir()?.join(".local/share")))?;
    // macOS keeps web data where it wants.
    cfg!(target_os = "linux").then(|| data.join("iso-manager"))
}

#[derive(Default)]
struct State {
    /// Address of the download that is being saved.
    accepted: Option<String>,
    finished: bool,
}

/// Saves one expected file and refuses every other download.
pub struct Downloads {
    file: String,
    target: PathBuf,
    proxy: EventLoopProxy<Signal>,
    state: Rc<RefCell<State>>,
}

/// WebKitGTK saves under this name until the download is complete.
fn unfinished(target: &Path) -> PathBuf {
    let mut name = target.as_os_str().to_owned();
    name.push(".wkdownload");
    PathBuf::from(name)
}

impl Downloads {
    pub fn new(file: &str, target: &Path, proxy: &EventLoopProxy<Signal>) -> Self {
        Self { file: file.to_owned(), target: target.to_owned(), proxy: proxy.clone(), state: Rc::default() }
    }

    pub fn build(&self, builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
        attach(self.with_handlers(builder), window)
    }

    /// For popups: works the same, but nothing plays by itself.
    pub fn build_hidden(&self, builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
        let builder = builder.with_autoplay(false);
        // On Linux the handlers belong to the shared context, so a second set would answer twice.
        attach(if cfg!(target_os = "linux") { builder } else { self.with_handlers(builder) }, window)
    }

    fn with_handlers<'a>(&self, builder: WebViewBuilder<'a>) -> WebViewBuilder<'a> {
        let (file, target, state, proxy) =
            (self.file.clone(), self.target.clone(), self.state.clone(), self.proxy.clone());
        let started = move |url: String, path: &mut PathBuf| {
            let name = crate::drive::file_name(path);
            let mut state = state.borrow_mut();
            if state.accepted.is_some() || !same_file(&name, &file) {
                say(&format!("blocked {name}"));
                let _ = proxy.send_event(Signal::Blocked(name));
                return false;
            }
            state.accepted = Some(url);
            path.clone_from(&target);
            say("start 0");
            let _ = proxy.send_event(Signal::Hide);
            report_size(target.clone());
            true
        };
        let (state, proxy) = (self.state.clone(), self.proxy.clone());
        let completed = move |url: String, _: Option<PathBuf>, success: bool| {
            let mut state = state.borrow_mut();
            // Refused downloads end up here too.
            if state.accepted.as_ref() != Some(&url) || state.finished {
                return;
            }
            state.finished = success;
            say(if success { "done" } else { "error The download was interrupted" });
            let _ = proxy.send_event(Signal::Exit);
        };
        builder.with_download_started_handler(started).with_download_completed_handler(completed)
    }

    /// Downloads end together with the window.
    pub fn cancel(&self) {}

    pub fn clean_up(&self) {
        let state = self.state.borrow();
        if state.accepted.is_some() && !state.finished {
            let _ = std::fs::remove_file(unfinished(&self.target));
            let _ = std::fs::remove_file(&self.target);
        }
    }
}

fn report_size(target: PathBuf) {
    std::thread::spawn(move || {
        let mut last = 0;
        loop {
            std::thread::sleep(Duration::from_millis(300));
            let size = |path: &Path| std::fs::metadata(path).map_or(0, |m| m.len());
            let now = size(&unfinished(&target)).max(size(&target));
            if now != last {
                say(&format!("progress {now}"));
                last = now;
            }
        }
    });
}

#[cfg(target_os = "linux")]
fn attach(builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
    use tao::platform::unix::WindowExtUnix;
    use webkit2gtk::{SettingsExt, WebViewExt};
    use wry::{WebViewBuilderExtUnix, WebViewExtUnix};
    let view = builder.build_gtk(window.default_vbox().ok_or("the window has no content area")?)?;
    // Some hosts start the download from a popup after a countdown, which WebKitGTK would block.
    if let Some(settings) = view.webview().settings() {
        settings.set_javascript_can_open_windows_automatically(true);
    }
    Ok(view)
}

#[cfg(target_os = "macos")]
fn attach(builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
    Ok(builder.build(window)?)
}
