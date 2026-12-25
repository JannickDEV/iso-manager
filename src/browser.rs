//! Download window for sites that require a human check before a download starts.
//!
//! The window runs as a second process of this program, because the main window already owns the
//! event loop. It reports to the parent on stdout, one line per event:
//! `start <bytes>`, `progress <bytes>`, `blocked <name>`, `done` or `error <text>`.
//! The parent cancels by closing the child's stdin.
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::time::Duration;

use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::WindowBuilder;
use wry::{NewWindowResponse, WebContext, WebViewBuilder};

use crate::drive::gb;
use crate::job::{CANCELLED, Progress, RESERVE};
use crate::net::Res;

#[cfg(windows)]
#[path = "browser/windows.rs"]
mod system;
#[cfg(unix)]
#[path = "browser/unix.rs"]
mod system;

pub const ARG: &str = "--download-window";

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

// ---------------------------------------------------------------- parent side

/// Opens the window for `url` and waits until `file` has been saved as `target`.
pub fn fetch(url: &str, file: &str, target: &Path, progress: &Progress) -> Res<()> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = Command::new(exe)
        .args([ARG, url, file])
        .arg(target)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Cannot open the download window: {e}"))?;
    progress.waiting.store(true, Relaxed);
    let result = follow(child, target, progress);
    progress.waiting.store(false, Relaxed);
    result
}

fn follow(mut child: Child, target: &Path, progress: &Progress) -> Res<()> {
    let output = BufReader::new(child.stdout.take().ok_or("No connection to the download window")?);
    let (send, events) = channel();
    std::thread::spawn(move || {
        for line in output.lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });

    let result = loop {
        if progress.cancel.load(Relaxed) {
            break Err(CANCELLED.to_owned());
        }
        let line = match events.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                break Err("The download window was closed before the download finished".to_owned());
            }
        };
        let (event, value) = line.split_once(' ').unwrap_or((&line, ""));
        match event {
            "start" => {
                let total = value.parse().unwrap_or(0);
                progress.total.store(total, Relaxed);
                progress.waiting.store(false, Relaxed);
                if let Some((free, _)) = target.parent().and_then(crate::drive::space)
                    && free < total + RESERVE
                {
                    break Err(format!("Not enough space: needs {}, {} free", gb(total + RESERVE), gb(free)));
                }
            }
            "progress" => progress.done.store(value.parse().unwrap_or(0), Relaxed),
            "done" => break Ok(()),
            "error" => break Err(value.to_owned()),
            _ => {}
        }
    };
    // Closing stdin asks the window to cancel and clean up; insist if it does not react.
    drop(child.stdin.take());
    for _ in 0..50 {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return result;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    result
}

// ---------------------------------------------------------------- window side

enum Signal {
    Hide,
    Blocked(String),
    Open(String),
    OpenHidden(String),
    Cancel,
    Exit,
}

/// Runs the window if the program was started as one.
pub fn run_if_requested() -> bool {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_none_or(|a| a != ARG) {
        return false;
    }
    let text = |a: Option<std::ffi::OsString>| a.map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let (url, file) = (text(args.next()), text(args.next()));
    // On Windows, WebView2 rejects forward slashes; collecting the components yields plain backslashes.
    let target: PathBuf = Path::new(&args.next().unwrap_or_default()).components().collect();
    if let Err(e) = window(&url, &file, &target) {
        say(&format!("error Cannot show the download window: {e}"));
    }
    true
}

fn window(url: &str, file: &str, target: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut events = EventLoopBuilder::<Signal>::with_user_event().build();
    let proxy = events.create_proxy();
    let title = format!("massgrave.dev download: {file}");
    let window = WindowBuilder::new()
        .with_title(&title)
        .with_inner_size(LogicalSize::new(900.0, 760.0))
        .with_focused(true)
        .build(&events)?;

    // Remembering the profile means the human check may be needed less often.
    let mut context = WebContext::new(system::profile());
    let downloads = system::Downloads::new(file, target, &proxy);
    let popup = proxy.clone();
    let site = host(url).to_owned();
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        // Links within the site stay in this window. Other popups are mostly advertising, but some
        // hosts also start the real download that way, so they load out of sight.
        .with_new_window_req_handler(move |link, _| {
            let same_site = host(&link) == site || host(&link).ends_with(&format!(".{site}"));
            let _ = popup.send_event(if same_site { Signal::Open(link) } else { Signal::OpenHidden(link) });
            NewWindowResponse::Deny
        });
    let view = downloads.build(view, &window)?;
    let hidden_window = WindowBuilder::new().with_visible(false).build(&events)?;
    let hidden_view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url("about:blank")
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny);
    let hidden_view = downloads.build_hidden(hidden_view, &hidden_window)?;

    // The parent closes our stdin to cancel; the same happens if it crashes.
    let cancel = proxy.clone();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
        let _ = cancel.send_event(Signal::Cancel);
    });

    events.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Signal::Hide) => window.set_visible(false),
            Event::UserEvent(Signal::Blocked(name)) => {
                window.set_title(&format!("Blocked unexpected download: {name}"));
            }
            Event::UserEvent(Signal::Open(link)) => {
                let _ = view.load_url(&link);
            }
            Event::UserEvent(Signal::OpenHidden(link)) => {
                let _ = hidden_view.load_url(&link);
            }
            Event::UserEvent(Signal::Cancel) | Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                downloads.cancel();
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Signal::Exit) => *flow = ControlFlow::Exit,
            _ => {}
        }
    });
    drop((view, hidden_view));
    downloads.clean_up();
    Ok(())
}

fn host(url: &str) -> &str {
    url.split('/').nth(2).unwrap_or_default()
}

/// Ignores the "(1)" a browser adds and characters a host may have replaced.
fn same_file(offered: &str, wanted: &str) -> bool {
    let plain = |name: &str| {
        let stem = name.to_lowercase().strip_suffix(".iso").map(str::to_owned)?;
        let stem = stem.split(" (").next().unwrap_or_default().to_owned();
        Some(stem.chars().filter(|c| c.is_alphanumeric()).collect::<String>())
    };
    plain(offered).is_some() && plain(offered) == plain(wanted)
}

#[cfg(test)]
mod tests {
    use super::same_file;

    #[test]
    fn accepts_only_the_requested_image() {
        let wanted = "de-de_windows_11_x64_dvd_9a9c5aa2.iso";
        assert!(same_file(wanted, wanted));
        assert!(same_file("de-de_windows_11_x64_dvd_9a9c5aa2 (1).iso", wanted));
        for other in
            ["setup.exe", "de-de_windows_11_x64_dvd_9a9c5aa2.iso.exe", "en-us_windows_11_x64_dvd_1.iso", ".iso"]
        {
            assert!(!same_file(other, wanted), "{other}");
        }
    }
}
