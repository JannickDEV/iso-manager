//! Linux: mounted USB drives and fonts.
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui::FontData;
use eframe::egui::epaint::text::VariationCoords;

use crate::drive::Drive;

pub const SHOW_FILE: &str = "Show in file manager";

pub fn show_file(path: &Path) {
    if let Some(folder) = path.parent() {
        let _ = open::that_detached(folder);
    }
}

struct Mount {
    device: PathBuf,
    point: PathBuf,
    file_system: String,
}

fn mounts() -> Vec<Mount> {
    parse_mounts(&fs::read_to_string("/proc/self/mounts").unwrap_or_default())
}

fn parse_mounts(table: &str) -> Vec<Mount> {
    let mount = |line: &str| {
        let mut fields = line.split(' ');
        let (device, point) = (unescape(fields.next()?), unescape(fields.next()?));
        let file_system = match fields.next()? {
            "vfat" | "msdos" => "FAT32",
            other => other,
        };
        Some(Mount { device, point, file_system: file_system.to_owned() })
    };
    table.lines().filter_map(mount).collect()
}

/// Spaces and other special characters are written as octal numbers, such as `\040`.
fn unescape(text: &str) -> PathBuf {
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let code = (bytes[i] == b'\\').then(|| text.get(i + 1..i + 4)).flatten();
        if let Some(byte) = code.and_then(|c| u8::from_str_radix(c, 8).ok()) {
            plain.push(byte);
            i += 4;
        } else {
            plain.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(plain))
}

pub fn usb_drives() -> Vec<Drive> {
    let mut drives: Vec<(PathBuf, Drive)> = Vec::new();
    for mount in mounts() {
        // An image written directly to a stick cannot take further files.
        if !mount.device.starts_with("/dev") || ["iso9660", "udf", "squashfs"].contains(&mount.file_system.as_str()) {
            continue;
        }
        let Ok(device) = fs::canonicalize(&mount.device) else { continue };
        let known = drives.iter().any(|(d, _)| *d == device);
        if !known && device.file_name().is_some_and(|name| is_usb(Path::new(name))) {
            let label = label(&device);
            drives.push((device, Drive { root: mount.point, label, file_system: mount.file_system }));
        }
    }
    drives.into_iter().map(|(_, drive)| drive).collect()
}

/// `name` is a block device such as `sdb1`.
fn is_usb(name: &Path) -> bool {
    let Ok(device) = fs::canonicalize(Path::new("/sys/class/block").join(name)) else { return false };
    // Built-in card readers are not on the USB bus, but their media are removable.
    let removable = |dir: &Path| fs::read_to_string(dir.join("removable")).is_ok_and(|s| s.trim() == "1");
    let on_bus = device.to_string_lossy().contains("/usb");
    let mut below = fs::read_dir(device.join("slaves")).into_iter().flatten().flatten();
    // An encrypted volume sits on top of the real one.
    on_bus
        || removable(&device)
        || device.parent().is_some_and(removable)
        || below.any(|d| is_usb(d.file_name().as_ref()))
}

fn label(device: &Path) -> String {
    let links = fs::read_dir("/dev/disk/by-label").into_iter().flatten().flatten();
    let mut labels = links.filter(|l| fs::canonicalize(l.path()).is_ok_and(|d| d == device));
    labels.next().map(|l| l.file_name().to_string_lossy().replace("\\x20", " ")).unwrap_or_default()
}

/// The volume that holds `path`.
pub fn volume(path: &Path) -> Option<Drive> {
    let path = fs::canonicalize(path).ok()?;
    let holders = mounts().into_iter().filter(|m| path.starts_with(&m.point));
    let mount = holders.max_by_key(|m| m.point.components().count())?;
    Some(Drive { root: mount.point, label: String::new(), file_system: mount.file_system })
}

/// (free, total) bytes of the volume that holds `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut info: libc::statvfs64 = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs64(path.as_ptr(), &mut info) } == 0;
    ok.then(|| (info.f_bavail * info.f_frsize, info.f_blocks * info.f_frsize))
}

/// The desktop's standard font, as far as fontconfig knows it.
pub fn font(semibold: bool) -> Option<FontData> {
    let weight = if semibold { "semibold" } else { "regular" };
    let output = Command::new("fc-match")
        .args(["--format", "%{index}\n%{file}", &format!("sans-serif:{weight}")])
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    let (index, file) = text.split_once('\n')?;
    let ending = Path::new(file).extension()?.to_string_lossy().to_lowercase();
    if !["ttf", "otf", "ttc"].contains(&ending.as_str()) {
        return None;
    }
    let mut font = FontData::from_owned(fs::read(file).ok()?);
    // The upper half numbers the styles of a variable font; the weight below covers that.
    font.index = index.parse::<u32>().unwrap_or(0) & 0xFFFF;
    font.tweak.coords = VariationCoords::new([(b"wght", if semibold { 600.0 } else { 400.0 })]);
    Some(font)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_mount_table() {
        let table = "/dev/sda2 / ext4 rw,relatime 0 0\n\
                     /dev/sdb1 /media/me/My\\040Stick exfat rw 0 0\n\
                     /dev/sdc1 /media/me/OLD vfat rw 0 0\nbroken\n";
        let mounts = parse_mounts(table);
        let points: Vec<_> = mounts.iter().map(|m| (m.point.to_str().unwrap(), m.file_system.as_str())).collect();
        assert_eq!(points, [("/", "ext4"), ("/media/me/My Stick", "exfat"), ("/media/me/OLD", "FAT32")]);
    }

    #[test]
    fn knows_the_volume_of_a_folder() {
        assert!(volume(Path::new("/proc")).is_some_and(|v| v.file_system == "proc" && v.root == Path::new("/proc")));
        assert!(space(Path::new("/")).is_some_and(|(free, total)| free <= total && total > 0));
        // Looks at the real drives; there is no telling which, but it must not fail.
        usb_drives();
    }
}
