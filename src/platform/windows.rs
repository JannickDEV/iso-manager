//! Windows: drives, fonts and power management.
use std::ffi::c_void;
use std::path::Path;
use std::ptr::{null, null_mut};

use eframe::egui::FontData;
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState};

use crate::drive::Drive;

const DRIVE_REMOVABLE: u32 = 2;
pub const SHOW_FILE: &str = "Show in Explorer";

pub fn show_file(path: &Path) {
    let _ = std::process::Command::new("explorer").arg("/select,").arg(path).spawn();
}

/// Keeps the PC awake for as long as it exists. Belongs to the thread that created it.
pub struct KeepAwake;

impl KeepAwake {
    pub fn new() -> Self {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        Self
    }
}

impl Drop for KeepAwake {
    fn drop(&mut self) {
        unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
    }
}

/// The system's own interface font.
pub fn font(semibold: bool) -> Option<FontData> {
    let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_owned());
    let file = if semibold { "seguisb.ttf" } else { "segoeui.ttf" };
    std::fs::read(format!(r"{windows}\Fonts\{file}")).ok().map(FontData::from_owned)
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(s: &[u16]) -> String {
    let end = s.iter().position(|c| *c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..end])
}

pub fn usb_drives() -> Vec<Drive> {
    // Empty card readers would otherwise pop up an "insert a disk" dialog.
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .filter_map(|letter| usb_volume(letter as char))
        .collect()
}

fn usb_volume(letter: char) -> Option<Drive> {
    let root = format!("{letter}:\\");
    let removable = unsafe { GetDriveTypeW(wide(&root).as_ptr()) } == DRIVE_REMOVABLE;
    // USB SSDs and many Ventoy sticks report themselves as fixed disks, so ask for the bus too.
    if !removable && !on_usb_bus(letter) {
        return None;
    }
    volume(Path::new(&root))
}

/// The volume that holds `path`.
pub fn volume(path: &Path) -> Option<Drive> {
    let root = path.ancestors().last()?;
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
