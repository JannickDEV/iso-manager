//! macOS: mounted USB drives and fonts.
use std::ffi::{CStr, CString, c_char};
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::FontData;
use eframe::egui::epaint::text::VariationCoords;

use crate::catalog::re;
use crate::drive::Drive;

pub const SHOW_FILE: &str = "Show in Finder";

pub fn show_file(path: &Path) {
    let _ = Command::new("open").arg("-R").arg(path).spawn();
}

pub fn usb_drives() -> Vec<Drive> {
    let volumes = fs::read_dir("/Volumes").into_iter().flatten().flatten();
    // The system volume is only linked there.
    let mounted = volumes.filter(|v| v.file_type().is_ok_and(|t| t.is_dir()));
    mounted.filter_map(|v| usb_volume(&v.path())).collect()
}

fn usb_volume(root: &Path) -> Option<Drive> {
    let output = Command::new("diskutil").args(["info", "-plist"]).arg(root).output().ok()?;
    let info = String::from_utf8_lossy(&output.stdout);
    let label = usb_label(&info)?;
    let file_system = volume(root)?.file_system;
    Some(Drive { root: root.to_owned(), label, file_system })
}

/// The name of the volume if it is on a USB drive or memory card.
fn usb_label(info: &str) -> Option<String> {
    let value = |key: &str| {
        let found = re(&format!(r"<key>{key}</key>\s*<string>([^<]*)</string>")).captures(info)?;
        Some(found[1].replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&"))
    };
    let bus = value("BusProtocol")?;
    ["USB", "Secure Digital"].contains(&bus.as_str()).then(|| value("VolumeName").unwrap_or_default())
}

fn status(path: &Path) -> Option<libc::statfs> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(path.as_ptr(), &mut info) } == 0).then_some(info)
}

/// The volume that holds `path`.
pub fn volume(path: &Path) -> Option<Drive> {
    let info = status(path)?;
    let text = |field: &[c_char]| unsafe { CStr::from_ptr(field.as_ptr()) }.to_string_lossy().into_owned();
    let file_system = match text(&info.f_fstypename).as_str() {
        "msdos" => "FAT32".to_owned(),
        other => other.to_owned(),
    };
    Some(Drive { root: PathBuf::from(text(&info.f_mntonname)), label: String::new(), file_system })
}

/// (free, total) bytes of the volume that holds `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    let info = status(path)?;
    let block = u64::from(info.f_bsize);
    Some((info.f_bavail * block, info.f_blocks * block))
}

/// The system's own interface font, one file for all weights.
pub fn font(semibold: bool) -> Option<FontData> {
    let mut font = FontData::from_owned(fs::read("/System/Library/Fonts/SFNS.ttf").ok()?);
    font.tweak.coords = VariationCoords::new([(b"wght", if semibold { 600.0 } else { 400.0 })]);
    Some(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_usb_volumes() {
        let info = |bus: &str| {
            format!(
                "<key>BusProtocol</key>\n\t<string>{bus}</string>\n<key>Internal</key>\n<false/>\n\
                 <key>VolumeName</key>\n\t<string>Tools &amp; ISOs</string>"
            )
        };
        assert_eq!(usb_label(&info("USB")).as_deref(), Some("Tools & ISOs"));
        assert_eq!(usb_label(&info("Disk Image")), None);
        assert_eq!(usb_label("<plist/>"), None);
    }

    #[test]
    fn knows_the_volume_of_a_folder() {
        assert!(volume(Path::new("/")).is_some_and(|v| v.root == Path::new("/") && !v.file_system.is_empty()));
        assert!(space(Path::new("/")).is_some_and(|(free, total)| free <= total && total > 0));
        // Looks at the real drives; there is no telling which, but it must not fail.
        usb_drives();
    }
}
