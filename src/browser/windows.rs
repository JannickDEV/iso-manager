//! Windows: downloads through WebView2.
use std::cell::RefCell;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tao::event_loop::EventLoopProxy;
use tao::window::Window;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    BytesReceivedChangedEventHandler, DownloadStartingEventHandler, StateChangedEventHandler, take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

use super::{Signal, same_file, say};

/// The library's defaults, plus downloads over several connections where the server allows it.
const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --enable-features=ParallelDownloading";

type Running = Rc<RefCell<Option<ICoreWebView2DownloadOperation>>>;

pub fn profile() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("iso-manager"))
}

/// Saves one expected file and refuses every other download.
pub struct Downloads {
    file: String,
    target: PathBuf,
    proxy: EventLoopProxy<Signal>,
    running: Running,
}

impl Downloads {
    pub fn new(file: &str, target: &Path, proxy: &EventLoopProxy<Signal>) -> Self {
        Self { file: file.to_owned(), target: target.to_owned(), proxy: proxy.clone(), running: Rc::default() }
    }

    pub fn build(&self, builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
        let view = builder.with_additional_browser_args(BROWSER_ARGS).build(window)?;
        accept_download(&view.webview(), &self.file, &self.target, &self.running, &self.proxy)?;
        Ok(view)
    }

    /// For popups: works the same, but makes no sound.
    pub fn build_hidden(&self, builder: WebViewBuilder, window: &Window) -> Result<WebView, Box<dyn Error>> {
        let view = self.build(builder, window)?;
        unsafe { view.webview().cast::<ICoreWebView2_8>()?.SetIsMuted(true)? };
        Ok(view)
    }

    pub fn cancel(&self) {
        if let Some(operation) = self.running.borrow().as_ref() {
            let _ = unsafe { operation.Cancel() };
        }
    }

    /// WebView2 removes unfinished files itself.
    pub fn clean_up(&self) {}
}

/// Saves `file` as `target` and refuses every other download.
fn accept_download(
    view: &ICoreWebView2,
    file: &str,
    target: &Path,
    running: &Running,
    proxy: &EventLoopProxy<Signal>,
) -> windows::core::Result<()> {
    let (file, target, running, proxy) = (file.to_owned(), HSTRING::from(target), running.clone(), proxy.clone());
    let handler = DownloadStartingEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        unsafe {
            let mut path = PWSTR::null();
            args.ResultFilePath(&mut path)?;
            let name = crate::drive::file_name(Path::new(&take_pwstr(path)));
            args.SetHandled(true)?;
            if running.borrow().is_some() || !same_file(&name, &file) {
                args.SetCancel(true)?;
                say(&format!("blocked {name}"));
                let _ = proxy.send_event(Signal::Blocked(name));
                return Ok(());
            }
            args.SetResultFilePath(&target)?;
            let operation = args.DownloadOperation()?;
            let mut total = 0i64;
            operation.TotalBytesToReceive(&mut total)?;
            watch(&operation, proxy.clone())?;
            *running.borrow_mut() = Some(operation);
            say(&format!("start {}", total.max(0)));
            let _ = proxy.send_event(Signal::Hide);
        }
        Ok(())
    }));
    let mut token = 0;
    unsafe { view.cast::<ICoreWebView2_4>()?.add_DownloadStarting(&handler, &mut token) }
}

fn watch(operation: &ICoreWebView2DownloadOperation, proxy: EventLoopProxy<Signal>) -> windows::core::Result<()> {
    let received = BytesReceivedChangedEventHandler::create(Box::new(|operation, _| {
        if let Some(operation) = operation {
            let mut bytes = 0i64;
            unsafe { operation.BytesReceived(&mut bytes)? };
            say(&format!("progress {bytes}"));
        }
        Ok(())
    }));
    let state = StateChangedEventHandler::create(Box::new(move |operation, _| {
        let Some(operation) = operation else { return Ok(()) };
        let mut state = COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS;
        unsafe { operation.State(&mut state)? };
        if state == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED {
            say("done");
        } else if state == COREWEBVIEW2_DOWNLOAD_STATE_INTERRUPTED {
            let mut reason = COREWEBVIEW2_DOWNLOAD_INTERRUPT_REASON_NONE;
            unsafe { operation.InterruptReason(&mut reason)? };
            say(&format!("error The download was interrupted (code {})", reason.0));
        } else {
            return Ok(());
        }
        let _ = proxy.send_event(Signal::Exit);
        Ok(())
    }));
    let mut token = 0;
    unsafe {
        operation.add_BytesReceivedChanged(&received, &mut token)?;
        operation.add_StateChanged(&state, &mut token)
    }
}
