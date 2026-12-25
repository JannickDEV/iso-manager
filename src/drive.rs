//! Finds USB drives and the disk images on them.
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::*;

const DRIVE_REMOVABLE: u32 = 2;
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

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

/// All USB volumes; Ventoy sticks come first.
pub fn usb_drives() -> Vec<Drive> {
    // Empty card readers would otherwise pop up an "insert a disk" dialog.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let mask = unsafe { GetLogicalDrives() };
    let mut drives: Vec<Drive> = (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .filter_map(|letter| usb_volume(letter as char))
        .collect();
    drives.sort_by_key(|d| !d.label.eq_ignore_ascii_case("ventoy"));
    drives
}

fn usb_volume(letter: char) -> Option<Drive> {
    let root = format!("{letter}:\\");
    let removable = unsafe { GetDriveTypeW(wide(&root).as_ptr()) } == DRIVE_REMOVABLE;
    // USB SSDs and many Ventoy sticks report themselves as fixed disks, so ask for the bus too.
    if !removable && !on_usb_bus(letter) {
        return None;
    }
    let drive = volume(Path::new(&root))?;
    // Ventoy's own small boot partition is not for ISOs.
    (drive.label != "VTOYEFI").then_some(drive)
}

pub fn volume(root: &Path) -> Option<Drive> {
    let (mut label, mut fs) = ([0u16; 64], [0u16; 32]);
    let ok = unsafe {
        GetVolumeInformationW(
            wide(&root.to_string_lossy()).as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            null_mut(),
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    (ok != 0).then(|| Drive { root: root.to_owned(), label: from_wide(&label), file_system: from_wide(&fs) })
}

fn on_usb_bus(letter: char) -> bool {
    let path = wide(&format!("\\\\.\\{letter}:"));
    unsafe {
        // Access 0 only queries metadata and needs no administrator rights.
        let handle =
            CreateFileW(path.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut());
        if handle == INVALID_HANDLE_VALUE {
            return false;
        }
        let query = STORAGE_PROPERTY_QUERY {
            PropertyId: StorageDeviceProperty,
            QueryType: PropertyStandardQuery,
            AdditionalParameters: [0],
        };
        // The descriptor is followed by variable-length strings; u64 keeps it aligned.
        let mut buffer = [0u64; 128];
        let mut written = 0;
        let ok = DeviceIoControl(
            handle,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &query as *const _ as *const c_void,
            size_of_val(&query) as u32,
            buffer.as_mut_ptr() as *mut c_void,
            size_of_val(&buffer) as u32,
            &mut written,
            null_mut(),
        );
        CloseHandle(handle);
        ok != 0
            && written as usize >= size_of::<STORAGE_DEVICE_DESCRIPTOR>()
            && (*(buffer.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR)).BusType == BusTypeUsb
    }
}

/// (free, total) bytes of the volume that holds `path`.
pub fn space(path: &Path) -> Option<(u64, u64)> {
    let (mut free, mut total) = (0u64, 0u64);
    let ok = unsafe { GetDiskFreeSpaceExW(wide(&path.to_string_lossy()).as_ptr(), &mut free, &mut total, null_mut()) };
    (ok != 0).then_some((free, total))
}

/// Same units as Windows Explorer.
pub fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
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
