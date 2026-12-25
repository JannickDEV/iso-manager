//! Shared by Linux and macOS.
use std::process::{Child, Command, Stdio};

/// Keeps the computer awake for as long as it exists.
pub struct KeepAwake(Option<Child>);

impl KeepAwake {
    pub fn new() -> Self {
        // `cat` ends as soon as its input closes, so nothing stays behind even if this program crashes.
        let command: &[&str] = if cfg!(target_os = "macos") {
            &["caffeinate", "-i", "cat"]
        } else {
            &["systemd-inhibit", "--what=idle:sleep", "--who=ISO Manager", "--why=Writing images", "cat"]
        };
        let mut process = Command::new(command[0]);
        process.args(&command[1..]).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
        Self(process.spawn().ok())
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        if let Some(child) = &mut self.0 {
            drop(child.stdin.take());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
