//! Everything that works differently on Windows, Linux and macOS.
#[cfg(windows)]
#[path = "platform/windows.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "platform/macos.rs"]
mod system;
#[cfg(target_os = "linux")]
#[path = "platform/linux.rs"]
mod system;

#[cfg(unix)]
#[path = "platform/unix.rs"]
mod unix;

pub use system::{SHOW_FILE, font, show_file, space, usb_drives, volume};

#[cfg(windows)]
pub use system::KeepAwake;
#[cfg(unix)]
pub use unix::KeepAwake;
