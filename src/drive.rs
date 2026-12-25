//! Finds USB drives and the disk images on them.
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::platform;
pub use crate::platform::{space, volume};

/// Suffix of unfinished downloads. Ventoy ignores files with an unknown extension.
pub const PART_SUFFIX: &str = ".isoupdate-part";

#[derive(Clone, PartialEq)]
pub struct Drive {
    pub root: PathBuf,
    pub label: String,
    pub file_system: String,
}

impl Drive {
    pub fn title(&self) -> String {
        // A plain folder is shown by its name.
        if let Some(name) = self.root.file_name() {
            return name.to_string_lossy().into_owned();
        }
        let root = self.root.display().to_string();
        let root = root.trim_end_matches('\\');
        if self.label.is_empty() { root.to_owned() } else { format!("{} ({root})", self.label) }
    }
}

/// All USB volumes; Ventoy sticks come first.
pub fn usb_drives() -> Vec<Drive> {
    let mut drives = platform::usb_drives();
    // Ventoy's own small boot partition is not for ISOs.
    drives.retain(|d| d.label != "VTOYEFI");
    drives.sort_by_key(|d| !d.title().to_lowercase().contains("ventoy"));
    drives
}

/// The units the system's own file manager uses.
pub fn gb(bytes: u64) -> String {
    const GB: f64 = if cfg!(windows) { (1u64 << 30) as f64 } else { 1e9 };
    format!("{:.1} GB", bytes as f64 / GB)
}

pub struct Image {
    pub path: PathBuf,
    pub size: u64,
    /// Volume label and publisher from inside the image; they survive renaming.
    pub label: String,
    pub publisher: String,
    pub age_days: f32,
}

impl Image {
    pub fn file_name(&self) -> String {
        file_name(&self.path)
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn images(root: &Path) -> std::io::Result<Vec<Image>> {
    let mut found = Vec::new();
    walk(root, 0, &mut found)?;
    found.sort_by_key(|i| i.path.to_string_lossy().to_lowercase());
    Ok(found)
}

fn walk(dir: &Path, depth: usize, found: &mut Vec<Image>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)?.flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let path = entry.path();
        // Trash folders, and the companion files macOS puts next to everything on USB drives
        if name.starts_with('.') {
            continue;
        }
        if meta.is_dir() {
            if depth < 6 && !name.starts_with('$') && name != "system volume information" {
                // A single unreadable folder should not hide the rest of the drive.
                let _ = walk(&path, depth + 1, found);
            }
        } else if [".iso", ".img", ".wim", ".vhd", ".vhdx"].iter().any(|e| name.ends_with(e)) {
            let (label, publisher) = header(&path).unwrap_or_default();
            let age = meta.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default();
            found.push(Image { path, size: meta.len(), label, publisher, age_days: age.as_secs_f32() / 86_400.0 });
        }
    }
    Ok(())
}

/// Reads the ISO 9660 volume descriptor.
fn header(path: &Path) -> Option<(String, String)> {
    let mut file = File::open(path).ok()?;
    let mut block = [0u8; 2048];
    file.seek(SeekFrom::Start(0x8000)).ok()?;
    file.read_exact(&mut block).ok()?;
    let text = |from: usize, to: usize| String::from_utf8_lossy(&block[from..to]).trim_matches([' ', '\0']).to_owned();
    (&block[1..6] == b"CD001").then(|| (text(40, 72), text(318, 446)))
}
