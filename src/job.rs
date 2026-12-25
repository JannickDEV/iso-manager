//! Puts one image at a time on the drive: download or copy, verify, and only then replace the old file.
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256, Sha512};

use crate::catalog::Hash;
use crate::drive::{self, PART_SUFFIX};
use crate::fetch;
use crate::net::{Http, Res, header_u64};

/// Space that always stays free, so the file system never runs completely full.
pub const RESERVE: u64 = 256 * 1024 * 1024;
const RETRIES: u32 = 6;

#[derive(Clone)]
pub enum Input {
    Download {
        url: String,
        /// Missing when the project publishes none.
        hash: Option<Hash>,
    },
    /// Fetched in a download window, because the site wants a human check first.
    Browser {
        url: String,
        file: String,
    },
    LocalFile(PathBuf),
}

#[derive(Clone)]
pub struct Job {
    pub input: Input,
    pub size: u64,
    pub target: PathBuf,
    pub replaces: Option<PathBuf>,
}

#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// The download window is open and needs the user.
    pub waiting: AtomicBool,
    pub cancel: AtomicBool,
    /// Set once all bytes are written and the drive is flushing its cache.
    pub finishing: AtomicBool,
    /// Connections currently in use.
    pub connections: AtomicUsize,
}

enum Hasher {
    Sha256(Sha256, String),
    Sha512(Sha512, String),
    None,
}

impl Hasher {
    fn new(input: &Input) -> Self {
        match input {
            Input::Download { hash: Some(Hash::Sha256(h)), .. } => Self::Sha256(Sha256::new(), h.to_lowercase()),
            Input::Download { hash: Some(Hash::Sha512(h)), .. } => Self::Sha512(Sha512::new(), h.to_lowercase()),
            _ => Self::None,
        }
    }

    fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(h, _) => h.update(bytes),
            Self::Sha512(h, _) => h.update(bytes),
            Self::None => {}
        }
    }

    fn matches(self) -> bool {
        let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        match self {
            Self::Sha256(h, want) => hex(&h.finalize()) == want,
            Self::Sha512(h, want) => hex(&h.finalize()) == want,
            Self::None => true,
        }
    }
}

pub fn run(http: &Http, job: &Job, keep_old: bool, connections: usize, progress: &Progress) -> Res<()> {
    let folder = job.target.parent().ok_or("Invalid target path")?;
    progress.total.store(job.size, Relaxed);
    fs::create_dir_all(folder).map_err(|e| format!("Cannot create {}: {e}", folder.display()))?;
    remove_leftovers(folder);

    if job.target.exists() && job.replaces.as_deref() != Some(&job.target) {
        return Err(format!("{} is already on the drive", drive::file_name(&job.target)));
    }
    if keep_old && job.replaces.as_deref() == Some(&job.target) {
        return Err("The old and new file have the same name, so the old one cannot be kept".to_owned());
    }
    if let Some((free, _)) = drive::space(folder)
        && free < job.size + RESERVE
    {
        return Err(format!("Not enough space: needs {}, {} free", drive::gb(job.size + RESERVE), drive::gb(free)));
    }

    let mut part = job.target.clone().into_os_string();
    part.push(PART_SUFFIX);
    let part = PathBuf::from(part);
    let result = transfer(http, job, &part, connections, progress).and_then(|()| swap_in(job, &part, keep_old));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn transfer(http: &Http, job: &Job, part: &Path, connections: usize, progress: &Progress) -> Res<()> {
    if let Input::Browser { url, file } = &job.input {
        crate::browser::fetch(url, file, part, progress)?;
        progress.finishing.store(true, Relaxed);
        let saved = File::options().write(true).open(part).map_err(|e| format!("The download is missing: {e}"))?;
        saved.sync_all().map_err(|e| format!("Writing to the drive failed: {e}"))?;
        return check_image(part);
    }
    let mut hasher = Hasher::new(&job.input);
    let mut file = File::create(part).map_err(|e| format!("Cannot write to the drive: {e}"))?;
    match &job.input {
        Input::Download { url, .. } => {
            let sink = |bytes: &[u8]| {
                hasher.update(bytes);
                file.write_all(bytes).map_err(|e| format!("Writing to the drive failed: {e}"))
            };
            let done = connections > 1 && fetch::download(http, url, job.size, connections, progress, sink)?;
            if !done {
                download(http, url, job.size, &mut file, &mut hasher, progress)?;
            }
        }
        Input::Browser { .. } => unreachable!("handled above"),
        Input::LocalFile(path) => {
            let mut source = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
            match pump(&mut source, &mut file, &mut hasher, progress, u64::MAX) {
                Ok(()) => {}
                Err(Stop::Read(e)) => return Err(format!("Reading {} failed: {e}", path.display())),
                Err(Stop::Fatal(e)) => return Err(e),
            }
        }
    }
    let written = progress.done.load(Relaxed);
    if written != job.size {
        return Err(format!("Expected {} bytes but got {written}", job.size));
    }
    progress.finishing.store(true, Relaxed);
    file.sync_all().map_err(|e| format!("Writing to the drive failed: {e}"))?;
    if !hasher.matches() {
        return Err("The checksum does not match, so the download was discarded".to_owned());
    }
    let is_iso = part.to_string_lossy().contains(".iso.");
    let verified = matches!(job.input, Input::Download { hash: Some(_), .. });
    if is_iso && !verified { check_image(part) } else { Ok(()) }
}

/// Without a published checksum, at least make sure this is a disc image and not an error page.
fn check_image(path: &Path) -> Res<()> {
    let mut marker = [0u8; 5];
    let read = File::open(path).and_then(|mut f| {
        f.seek(SeekFrom::Start(0x8001))?;
        f.read_exact(&mut marker)
    });
    // ISO 9660 or UDF volume descriptor
    match read {
        Ok(()) if [b"CD001", b"BEA01"].contains(&&marker) => Ok(()),
        _ => Err("The file is not a valid ISO image, so it was discarded".to_owned()),
    }
}

/// Downloads with automatic resume after dropped connections.
fn download(http: &Http, url: &str, size: u64, file: &mut File, hasher: &mut Hasher, progress: &Progress) -> Res<()> {
    let mut failures = 0;
    loop {
        let offset = progress.done.load(Relaxed);
        if offset >= size {
            return Ok(());
        }
        let problem = match http.open(url, offset) {
            Ok(response) => {
                if offset > 0 && response.status().as_u16() != 206 {
                    return Err("The connection dropped and this server cannot resume downloads".to_owned());
                }
                if let Some(length) = header_u64(&response, "content-length")
                    && length != size - offset
                {
                    return Err("The server sent a different file than announced".to_owned());
                }
                match pump(&mut response.into_body().into_reader(), file, hasher, progress, size - offset) {
                    Ok(()) if progress.done.load(Relaxed) >= size => return Ok(()),
                    Ok(()) => "the connection was closed early".to_owned(),
                    Err(Stop::Read(e)) => e.to_string(),
                    Err(Stop::Fatal(e)) => return Err(e),
                }
            }
            Err(e) => e,
        };
        // Any progress means the connection works in principle, so start counting anew.
        failures = if progress.done.load(Relaxed) > offset { 1 } else { failures + 1 };
        if failures > RETRIES {
            return Err(format!("Download failed: {problem}"));
        }
        for _ in 0..failures * 10 {
            if progress.cancel.load(Relaxed) {
                return Err(CANCELLED.to_owned());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

pub const CANCELLED: &str = "Cancelled";

enum Stop {
    /// The source failed; a download can resume.
    Read(std::io::Error),
    Fatal(String),
}

fn pump(
    source: &mut impl Read,
    file: &mut File,
    hasher: &mut Hasher,
    progress: &Progress,
    limit: u64,
) -> Result<(), Stop> {
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut copied = 0u64;
    let mut window = (Instant::now(), 0u64);
    loop {
        // Download servers often pick another mirror on the next attempt, so leave a crawling one.
        if window.0.elapsed() > Duration::from_secs(20) {
            if limit != u64::MAX && copied - window.1 < 20 * 50_000 {
                return Err(Stop::Read(std::io::Error::new(ErrorKind::TimedOut, "the server is too slow")));
            }
            window = (Instant::now(), copied);
        }
        if progress.cancel.load(Relaxed) {
            return Err(Stop::Fatal(CANCELLED.to_owned()));
        }
        let n = match source.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(Stop::Read(e)),
        };
        copied += n as u64;
        if copied > limit {
            return Err(Stop::Fatal("The server sent more data than announced".to_owned()));
        }
        file.write_all(&buffer[..n]).map_err(|e| Stop::Fatal(format!("Writing to the drive failed: {e}")))?;
        hasher.update(&buffer[..n]);
        progress.done.fetch_add(n as u64, Relaxed);
    }
}

/// The new image is complete and verified at this point; only now is the old one touched.
fn swap_in(job: &Job, part: &Path, keep_old: bool) -> Res<()> {
    fs::rename(part, &job.target).map_err(|e| format!("Cannot rename the finished file: {e}"))?;
    match &job.replaces {
        Some(old) if !keep_old && *old != job.target => fs::remove_file(old)
            .map_err(|e| format!("The new version is in place, but the old file could not be deleted: {e}")),
        _ => Ok(()),
    }
}

/// Removes unfinished files a crash or unplugged drive left behind.
fn remove_leftovers(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().contains(PART_SUFFIX) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("iso-updater-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn data() -> Vec<u8> {
        (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect()
    }

    fn sha(bytes: &[u8]) -> Hash {
        Hash::Sha256(Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Serves `body`, but cuts the first connection off after `cut` bytes.
    fn server(body: Vec<u8>, cut: usize) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.iso", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (i, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let mut start = 0;
                for line in BufReader::new(stream.try_clone().unwrap()).lines() {
                    let line = line.unwrap().to_lowercase();
                    if let Some(range) = line.strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let status = if start > 0 { "206 Partial Content" } else { "200 OK" };
                let rest = &body[start..];
                let _ =
                    write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                let end = if i == 0 { cut.min(rest.len()) } else { rest.len() };
                let _ = stream.write_all(&rest[..end]);
            }
        });
        url
    }

    fn job(dir: &Path, url: String, hash: Hash, size: usize) -> Job {
        let old = dir.join("Old 1.0.iso");
        fs::write(&old, b"old").unwrap();
        Job {
            input: Input::Download { url, hash: Some(hash) },
            size: size as u64,
            target: dir.join("New 2.0.iso"),
            replaces: Some(old),
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir).unwrap().map(|e| drive::file_name(&e.unwrap().path())).collect();
        names.sort();
        names
    }

    #[test]
    fn resumes_verifies_and_replaces() {
        let (dir, body) = (folder("resume"), data());
        let job = job(&dir, server(body.clone(), 1_200_000), sha(&body), body.len());
        run(&Http::new(), &job, false, 4, &Progress::default()).unwrap();
        assert_eq!(names(&dir), ["New 2.0.iso"]);
        assert!(fs::read(&job.target).unwrap() == body);
    }

    #[test]
    fn keeps_old_version_on_request() {
        let (dir, body) = (folder("keep"), data());
        let job = job(&dir, server(body.clone(), usize::MAX), sha(&body), body.len());
        run(&Http::new(), &job, true, 4, &Progress::default()).unwrap();
        assert_eq!(names(&dir), ["New 2.0.iso", "Old 1.0.iso"]);
    }

    #[test]
    fn bad_checksum_leaves_old_file_untouched() {
        let (dir, body) = (folder("bad"), data());
        let job = job(&dir, server(body.clone(), usize::MAX), sha(b"something else"), body.len());
        let error = run(&Http::new(), &job, false, 4, &Progress::default()).unwrap_err();
        assert!(error.contains("checksum"), "{error}");
        assert_eq!(names(&dir), ["Old 1.0.iso"]);
    }

    #[test]
    fn cancel_leaves_old_file_untouched() {
        let (dir, body) = (folder("cancel"), data());
        let job = job(&dir, server(body.clone(), usize::MAX), sha(&body), body.len());
        let progress = Progress::default();
        progress.cancel.store(true, Relaxed);
        assert_eq!(run(&Http::new(), &job, false, 4, &progress).unwrap_err(), CANCELLED);
        assert_eq!(names(&dir), ["Old 1.0.iso"]);
    }

    #[test]
    fn copies_a_local_file_over_the_same_name() {
        let (dir, mut body) = (folder("local"), data());
        body[0x8001..0x8006].copy_from_slice(b"CD001");
        let (source, target) = (dir.join("download.bin"), dir.join("Same.iso"));
        fs::write(&source, &body).unwrap();
        fs::write(&target, b"old").unwrap();
        let job = Job {
            input: Input::LocalFile(source),
            size: body.len() as u64,
            target: target.clone(),
            replaces: Some(target.clone()),
        };
        assert!(run(&Http::new(), &job, true, 4, &Progress::default()).unwrap_err().contains("same name"));
        assert_eq!(fs::read(&target).unwrap(), b"old");
        run(&Http::new(), &job, false, 4, &Progress::default()).unwrap();
        assert!(fs::read(&target).unwrap() == body);
    }

    #[test]
    fn rejects_a_local_file_that_is_no_image() {
        let dir = folder("noimage");
        let source = dir.join("page.iso");
        fs::write(&source, data()).unwrap();
        let mut job = job(&dir, String::new(), sha(b""), data().len());
        job.input = Input::LocalFile(source);
        assert!(run(&Http::new(), &job, false, 4, &Progress::default()).unwrap_err().contains("not a valid ISO"));
        assert_eq!(names(&dir), ["Old 1.0.iso", "page.iso"]);
    }
}
