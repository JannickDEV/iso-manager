//! Downloads one file over several connections.
//!
//! The file is split into chunks that are fetched in parallel, but handed on strictly in order. The
//! checksum can therefore be computed on the fly, and the drive only sees sequential writes, which
//! USB sticks handle far better than scattered ones. Chunks that arrive early wait in memory; how far
//! the download may run ahead is limited.
//!
//! Many projects distribute downloads over mirrors of very different quality. The address is therefore
//! asked several times, and all mirrors it names are used: fast ones get most of the work, slow or
//! broken ones hardly any. Mixing them is safe, because the finished file is checked as a whole.
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Read;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::channel;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::job::{CANCELLED, Progress};
use crate::net::{Http, RangeError, Res};

const CHUNK: u64 = 4 * 1024 * 1024;
/// Failures in a row, over all connections, before giving up.
const RETRIES: usize = 24;
/// Mirrors used at the same time.
const MIRRORS: usize = 4;

struct Mirror {
    url: String,
    active: usize,
    /// Bytes per second of one connection; `None` until the first chunk is through.
    speed: Option<f64>,
    failures: usize,
}

impl Mirror {
    fn new(url: String) -> Self {
        Self { url, active: 0, speed: None, failures: 0 }
    }
}

struct State {
    next: u64,
    retry: VecDeque<u64>,
    /// Start time and number of connections working on each chunk.
    active: HashMap<u64, (Instant, usize)>,
    ready: BTreeMap<u64, Vec<u8>>,
    /// Chunks already handed on.
    delivered: u64,
    /// Reduced when the server objects to so many connections.
    allowed: usize,
    failures: usize,
    typical: Duration,
    mirrors: Vec<Mirror>,
    error: Option<String>,
}

struct Shared<'a> {
    state: Mutex<State>,
    changed: Condvar,
    http: &'a Http,
    original: &'a str,
    progress: &'a Progress,
    size: u64,
    chunks: u64,
    ahead: u64,
}

/// Returns `false` without having written anything if the server does not support this.
pub fn download(
    http: &Http,
    url: &str,
    size: u64,
    connections: usize,
    progress: &Progress,
    mut sink: impl FnMut(&[u8]) -> Res<()>,
) -> Res<bool> {
    if size < 4 * CHUNK {
        return Ok(false);
    }
    // A connection that stays silent is replaced quickly, there are others to carry on with.
    let http = &http.with_silence(8);
    let mirrors = match find_mirrors(http, url, size, progress) {
        Mirrors::Found(mirrors) => mirrors,
        Mirrors::Unsuitable => return Ok(false),
        Mirrors::OtherFile => return Err("The server sent a different file than announced".to_owned()),
    };

    let shared = Shared {
        state: Mutex::new(State {
            next: 0,
            retry: VecDeque::new(),
            active: HashMap::new(),
            ready: BTreeMap::new(),
            delivered: 0,
            allowed: connections,
            failures: 0,
            typical: Duration::from_secs(30),
            mirrors: mirrors.into_iter().map(Mirror::new).collect(),
            error: None,
        }),
        changed: Condvar::new(),
        http,
        original: url,
        progress,
        size,
        chunks: size.div_ceil(CHUNK),
        ahead: connections as u64 * 2 + 2,
    };
    let result = std::thread::scope(|scope| {
        for id in 0..connections {
            let shared = &shared;
            scope.spawn(move || shared.work(id));
        }
        scope.spawn(|| shared.scout());
        let result = shared.deliver(&mut sink);
        // Ends the workers in every case.
        let mut state = shared.lock();
        state.error.get_or_insert_default();
        shared.changed.notify_all();
        drop(state);
        result
    });
    progress.connections.store(0, Relaxed);
    result.map(|()| true)
}

enum Mirrors {
    Found(Vec<String>),
    /// No partial downloads, or nobody answered; the simple download has its own retries.
    Unsuitable,
    OtherFile,
}

/// Other official servers for the same file.
fn alternatives(url: &str) -> Option<String> {
    let file = url.strip_prefix("https://downloads.sourceforge.net/clonezilla/")?;
    Some(format!("https://free.nchc.org.tw/clonezilla-live/stable/{file}"))
}

/// Asks for one byte. That tells whether ranges work, the real size, and which mirror was chosen.
fn probe(http: &Http, url: &str, size: u64) -> Result<Option<String>, RangeError> {
    let (mirror, response) = http.range(url, 0, 0)?;
    let total = response.headers().get("content-range").and_then(|h| h.to_str().ok()?.rsplit('/').next()?.parse().ok());
    Ok((total == Some(size)).then_some(mirror))
}

fn find_mirrors(http: &Http, url: &str, size: u64, progress: &Progress) -> Mirrors {
    let (send, answers) = channel();
    let addresses = std::iter::repeat_n(url.to_owned(), MIRRORS).chain(alternatives(url));
    let mut open = 0;
    for address in addresses {
        let (http, send) = (http.clone(), send.clone());
        open += 1;
        // Not waited for: a mirror that needs long to answer is of no use.
        std::thread::spawn(move || send.send(probe(&http, &address, size)));
    }
    let mut found: Vec<String> = Vec::new();
    let mut other_file = false;
    let mut until = Instant::now() + Duration::from_secs(12);
    while open > 0 && Instant::now() < until && !progress.cancel.load(Relaxed) {
        let Ok(answer) = answers.recv_timeout(Duration::from_millis(100)) else { continue };
        open -= 1;
        match answer {
            Ok(Some(mirror)) => {
                if found.is_empty() {
                    until = until.min(Instant::now() + Duration::from_millis(1500));
                }
                if !found.iter().any(|f| same_server(f, &mirror)) {
                    found.push(mirror);
                }
            }
            Ok(None) => other_file = true,
            Err(_) => {}
        }
    }
    match found.is_empty() {
        false => Mirrors::Found(found),
        true if other_file => Mirrors::OtherFile,
        true => Mirrors::Unsuitable,
    }
}

/// Signed links to the same file differ in every request, so only server and port count.
fn same_server(a: &str, b: &str) -> bool {
    crate::net::host(a) == crate::net::host(b)
}

impl Shared<'_> {
    /// Looks for more mirrors for as long as the download is slow.
    fn scout(&self) {
        let mut checked = (Instant::now(), 0);
        loop {
            let state = self.lock();
            if state.error.is_some() || state.delivered >= self.chunks || self.progress.cancel.load(Relaxed) {
                return;
            }
            let enough = state.mirrors.iter().filter(|m| m.failures == 0).count() >= MIRRORS;
            drop(self.wait(state));
            if checked.0.elapsed() < Duration::from_secs(8) {
                continue;
            }
            let done = self.progress.done.load(Relaxed);
            let speed = done.saturating_sub(checked.1) as f64 / checked.0.elapsed().as_secs_f64();
            if speed < 3e6
                && !enough
                && let Ok(Some(url)) = probe(self.http, self.original, self.size)
            {
                let mut state = self.lock();
                match state.mirrors.iter_mut().find(|m| same_server(&m.url, &url)) {
                    // A fresh link may help if the old one has expired.
                    Some(known) if known.failures > 0 => (known.url, known.failures) = (url, 0),
                    Some(_) => {}
                    None => state.mirrors.push(Mirror::new(url)),
                }
            }
            checked = (Instant::now(), done);
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Runs on the calling thread: hands finished chunks on in order.
    fn deliver(&self, sink: &mut impl FnMut(&[u8]) -> Res<()>) -> Res<()> {
        for index in 0..self.chunks {
            let mut state = self.lock();
            let bytes = loop {
                if self.progress.cancel.load(Relaxed) {
                    return Err(CANCELLED.to_owned());
                }
                if let Some(error) = &state.error {
                    return Err(error.clone());
                }
                if let Some(bytes) = state.ready.remove(&index) {
                    break bytes;
                }
                state = self.wait(state);
            };
            state.delivered = index + 1;
            self.changed.notify_all();
            drop(state);
            sink(&bytes)?;
        }
        Ok(())
    }

    fn wait<'g>(&self, state: MutexGuard<'g, State>) -> MutexGuard<'g, State> {
        match self.changed.wait_timeout(state, Duration::from_millis(200)) {
            Ok((state, _)) => state,
            Err(e) => e.into_inner().0,
        }
    }

    fn work(&self, id: usize) {
        while let Some((index, mirror, url)) = self.claim(id) {
            let started = Instant::now();
            self.progress.connections.fetch_add(1, Relaxed);
            let mut received = 0;
            let result = self.fetch(index, &url, &mut received);
            self.progress.connections.fetch_sub(1, Relaxed);

            let mut state = self.lock();
            let used = &mut state.mirrors[mirror];
            used.active -= 1;
            let speed = received as f64 / started.elapsed().as_secs_f64().max(0.001);
            if result.is_ok() {
                used.speed = Some(used.speed.map_or(speed, |old| (old + speed) / 2.0));
                used.failures = 0;
            } else {
                used.speed = Some(used.speed.unwrap_or(speed).min(speed) / 4.0);
                used.failures += 1;
            }
            let last = match state.active.get_mut(&index) {
                Some(entry) if entry.1 > 1 => {
                    entry.1 -= 1;
                    false
                }
                _ => {
                    state.active.remove(&index);
                    true
                }
            };
            let needed = index >= state.delivered && !state.ready.contains_key(&index);
            match result {
                Ok(bytes) if needed => {
                    state.ready.insert(index, bytes);
                    state.failures = 0;
                    state.typical = (state.typical + started.elapsed()) / 2;
                }
                // Another connection was faster.
                Ok(_) => _ = self.progress.done.fetch_sub(received, Relaxed),
                Err(problem) => {
                    self.progress.done.fetch_sub(received, Relaxed);
                    if needed && last {
                        state.retry.push_back(index);
                    }
                    if needed {
                        self.handle_failure(state, problem);
                        continue;
                    }
                }
            }
            self.changed.notify_all();
        }
    }

    fn handle_failure(&self, mut state: MutexGuard<State>, problem: RangeError) {
        state.failures += 1;
        let text = match problem {
            RangeError::Refused(code) => {
                // Usually "too many connections"; with other mirrors at hand this one is simply used less.
                if state.mirrors.len() == 1 {
                    state.allowed = (state.allowed / 2).max(1);
                }
                format!("the server answered with HTTP {code}")
            }
            RangeError::Unsupported => "the server stopped supporting partial downloads".to_owned(),
            RangeError::Failed(text) => text,
        };
        if state.failures > RETRIES {
            state.error.get_or_insert(format!("Download failed: {text}"));
        }
        let failures = state.failures as u32;
        self.changed.notify_all();
        drop(state);

        let pause = Duration::from_millis(250) * failures.min(20);
        let until = Instant::now() + pause;
        while Instant::now() < until && !self.progress.cancel.load(Relaxed) && self.lock().error.is_none() {
            std::thread::sleep(Duration::from_millis(50));
        }
        // Ask the project's own address again; it may name a healthier mirror or a fresh link.
        if failures.is_multiple_of(4)
            && let Ok(Some(url)) = probe(self.http, self.original, self.size)
        {
            let mut state = self.lock();
            match state.mirrors.iter_mut().find(|m| same_server(&m.url, &url)) {
                Some(known) => (known.url, known.failures) = (url, 0),
                None => state.mirrors.push(Mirror::new(url)),
            }
        }
    }

    /// The next chunk to fetch, or `None` when this connection is no longer needed.
    fn claim(&self, id: usize) -> Option<(u64, usize, String)> {
        let mut state = self.lock();
        loop {
            let finished = state.delivered + state.ready.len() as u64 >= self.chunks;
            if state.error.is_some() || finished || id >= state.allowed || self.progress.cancel.load(Relaxed) {
                return None;
            }
            let limit = state.delivered + self.ahead;
            let index = if let Some(index) = state.retry.pop_front() {
                Some(index)
            } else if state.next < self.chunks.min(limit) {
                state.next += 1;
                Some(state.next - 1)
            } else {
                // Nothing new to do: help out with the chunk everyone is waiting for if it is slow.
                let slow = state.typical * 3 + Duration::from_secs(1);
                let front = state.delivered;
                state.active.get(&front).filter(|a| a.1 == 1 && a.0.elapsed() > slow).map(|_| front)
            };
            if let Some(index) = index {
                state.active.entry(index).or_insert((Instant::now(), 0)).1 += 1;
                let mirror = pick_mirror(&state.mirrors);
                state.mirrors[mirror].active += 1;
                return Some((index, mirror, state.mirrors[mirror].url.clone()));
            }
            state = self.wait(state);
        }
    }

    fn fetch(&self, index: u64, url: &str, received: &mut u64) -> Result<Vec<u8>, RangeError> {
        let from = index * CHUNK;
        let to = (from + CHUNK).min(self.size) - 1;
        let length = (to - from + 1) as usize;
        let (_, response) = self.http.range(url, from, to)?;
        let mut body = response.into_body().into_reader();
        let mut bytes = Vec::with_capacity(length);
        let mut buffer = vec![0; 64 * 1024];
        let started = Instant::now();
        loop {
            // Better to start over elsewhere than to wait minutes for one chunk.
            let time = started.elapsed().as_secs_f64();
            if time > 12.0 && (bytes.len() as f64) < time * 40_000.0 && self.lock().mirrors.len() > 1 {
                return Err(RangeError::Failed("the mirror is too slow".to_owned()));
            }
            if self.progress.cancel.load(Relaxed) {
                return Err(RangeError::Failed(CANCELLED.to_owned()));
            }
            let n = body.read(&mut buffer).map_err(|e| RangeError::Failed(e.to_string()))?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..n]);
            *received += n as u64;
            self.progress.done.fetch_add(n as u64, Relaxed);
            if bytes.len() > length {
                break;
            }
        }
        if bytes.len() == length {
            Ok(bytes)
        } else {
            Err(RangeError::Failed("the connection was closed early".to_owned()))
        }
    }
}

/// Shares the connections out in proportion to speed. Untested mirrors get a chance first.
fn pick_mirror(mirrors: &[Mirror]) -> usize {
    let tested: Vec<f64> = mirrors.iter().filter_map(|m| m.speed).collect();
    let average = if tested.is_empty() { 1e6 } else { tested.iter().sum::<f64>() / tested.len() as f64 };
    let value =
        |m: &Mirror| m.speed.unwrap_or(average * 1.5) / (m.active + 1) as f64 / (m.failures * m.failures + 1) as f64;
    (0..mirrors.len()).max_by(|a, b| value(&mirrors[*a]).total_cmp(&value(&mirrors[*b]))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    #[derive(Default)]
    struct Behaviour {
        /// Refuse requests beyond this many at once.
        max_parallel: Option<usize>,
        /// Break every n-th response half way.
        cut_every: Option<usize>,
        /// The first request for the first chunk hangs this long.
        stall: Option<Duration>,
        no_ranges: bool,
        /// Milliseconds per 64 KB
        slow: u64,
    }

    #[derive(Default)]
    struct Stats {
        open: AtomicUsize,
        peak: AtomicUsize,
        requests: AtomicUsize,
        stalled: AtomicUsize,
    }

    fn serve(mut stream: TcpStream, body: &[u8], how: &Behaviour, stats: &Stats) -> std::io::Result<()> {
        let mut lines = BufReader::new(stream.try_clone()?).lines();
        loop {
            let mut range = None;
            loop {
                let Some(line) = lines.next() else { return Ok(()) };
                let line = line?.to_lowercase();
                if let Some(r) = line.strip_prefix("range: bytes=") {
                    let (a, b) = r.split_once('-').unwrap();
                    range = Some((a.parse::<usize>().unwrap(), b.parse::<usize>().unwrap()));
                }
                if line.is_empty() {
                    break;
                }
            }
            if how.no_ranges || range.is_none() {
                write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len())?;
                stream.write_all(body)?;
                continue;
            }
            let (from, to) = range.unwrap();
            let part = &body[from..=to];
            let open = stats.open.fetch_add(1, Relaxed) + 1;
            stats.peak.fetch_max(open, Relaxed);
            let number = stats.requests.fetch_add(1, Relaxed);
            let result = if part.len() > 1 && how.max_parallel.is_some_and(|max| open > max) {
                write!(stream, "HTTP/1.1 503 Busy\r\nContent-Length: 0\r\n\r\n").map(|()| true)
            } else {
                if let Some(time) = how.stall
                    && from == 0
                    && part.len() > 1
                    && stats.stalled.fetch_add(1, Relaxed) == 0
                {
                    std::thread::sleep(time);
                }
                std::thread::sleep(Duration::from_millis(15));
                let cut = part.len() > 1 && how.cut_every.is_some_and(|n| number % n == n - 1);
                write!(
                    stream,
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\n\r\n",
                    part.len(),
                    body.len()
                )?;
                let part = if cut { &part[..part.len() / 2] } else { part };
                let mut sent = Ok(());
                for piece in part.chunks(65536) {
                    std::thread::sleep(Duration::from_millis(how.slow));
                    sent = stream.write_all(piece);
                    if sent.is_err() {
                        break;
                    }
                }
                sent.map(|()| !cut)
            };
            stats.open.fetch_sub(1, Relaxed);
            if !result? {
                return Ok(());
            }
        }
    }

    fn body() -> Arc<Vec<u8>> {
        Arc::new((0..60_000_123u32).map(|i| (i.wrapping_mul(31) >> 7) as u8).collect())
    }

    fn start(body: &Arc<Vec<u8>>, how: Behaviour) -> (String, Arc<Stats>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.iso", listener.local_addr().unwrap());
        let (stats, how, data) = (Arc::new(Stats::default()), Arc::new(how), body.clone());
        let seen = stats.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (data, how, seen) = (data.clone(), how.clone(), seen.clone());
                std::thread::spawn(move || serve(stream.unwrap(), &data, &how, &seen));
            }
        });
        (url, stats)
    }

    fn fetch(url: &str, body: &[u8], connections: usize) -> (Res<bool>, bool, Progress) {
        let progress = Progress::default();
        let mut got = Vec::new();
        let result = download(&Http::new(), url, body.len() as u64, connections, &progress, |b| {
            got.extend_from_slice(b);
            Ok(())
        });
        (result, got == body, progress)
    }

    fn run(how: Behaviour, connections: usize) -> (Res<bool>, bool, Arc<Stats>, Progress) {
        let body = body();
        let (url, stats) = start(&body, how);
        let (result, same, progress) = fetch(&url, &body, connections);
        (result, same, stats, progress)
    }

    #[test]
    fn prefers_fast_mirrors() {
        let body = body();
        let (fast, fast_stats) = start(&body, Behaviour::default());
        let (slow, slow_stats) = start(&body, Behaviour { slow: 40, ..Default::default() });
        // Redirects to the two mirrors in turn, like a download server.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x.iso", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let _ = lines.map_while(Result::ok).take_while(|l| !l.is_empty()).count();
                let to = if n % 2 == 0 { &slow } else { &fast };
                let _ = write!(
                    stream,
                    "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        let (result, same, _) = fetch(&url, &body, 8);
        assert_eq!(result, Ok(true));
        assert!(same);
        let (fast, slow) = (fast_stats.requests.load(Relaxed), slow_stats.requests.load(Relaxed));
        println!("fast {fast}, slow {slow}");
        assert!(slow > 0 && fast > slow);
    }

    #[test]
    fn uses_several_connections() {
        let (result, same, stats, progress) = run(Behaviour::default(), 8);
        assert_eq!(result, Ok(true));
        assert!(same);
        assert!(stats.peak.load(Relaxed) >= 4, "only {} at once", stats.peak.load(Relaxed));
        assert_eq!(progress.done.load(Relaxed), 60_000_123);
    }

    #[test]
    fn survives_broken_connections() {
        let (result, same, _, progress) = run(Behaviour { cut_every: Some(3), ..Default::default() }, 8);
        assert_eq!(result, Ok(true));
        assert!(same);
        assert_eq!(progress.done.load(Relaxed), 60_000_123);
    }

    #[test]
    fn backs_off_when_the_server_limits_connections() {
        let (result, same, _, _) = run(Behaviour { max_parallel: Some(2), ..Default::default() }, 8);
        assert_eq!(result, Ok(true));
        assert!(same);
    }

    #[test]
    fn cancels_quickly() {
        let body = body();
        let (url, _) = start(&body, Behaviour { slow: 200, ..Default::default() });
        let progress = Progress::default();
        let result = std::thread::scope(|scope| {
            let run = scope.spawn(|| download(&Http::new(), &url, body.len() as u64, 8, &progress, |_| Ok(())));
            std::thread::sleep(Duration::from_millis(1500));
            progress.cancel.store(true, Relaxed);
            let asked = Instant::now();
            let result = run.join().unwrap();
            assert!(asked.elapsed() < Duration::from_secs(2), "took {:?}", asked.elapsed());
            result
        });
        assert_eq!(result, Err(CANCELLED.to_owned()));
    }

    #[test]
    fn works_around_a_stalled_connection() {
        let start = Instant::now();
        let (result, same, _, progress) =
            run(Behaviour { stall: Some(Duration::from_secs(300)), ..Default::default() }, 4);
        assert_eq!(result, Ok(true));
        assert!(same);
        assert_eq!(progress.done.load(Relaxed), 60_000_123);
        println!("took {:?}", start.elapsed());
    }

    #[test]
    fn leaves_servers_without_ranges_to_the_simple_download() {
        let (result, _, _, progress) = run(Behaviour { no_ranges: true, ..Default::default() }, 8);
        assert_eq!(result, Ok(false));
        assert_eq!(progress.done.load(Relaxed), 0);
    }

    /// Compares one connection with eight. Downloads for a few seconds and keeps nothing.
    #[test]
    #[ignore = "needs internet"]
    fn live_speed() {
        let http = Http::new();
        for name in ["Clonezilla", "OpenMediaVault", "Debian netinst"] {
            let product = crate::catalog::PRODUCTS.iter().find(|p| p.name == name).unwrap();
            let crate::catalog::Source::Auto(find) = product.source else { unreachable!() };
            let release = find(&http, None).unwrap();
            for connections in [1, 8] {
                let progress = Progress::default();
                let done = std::thread::scope(|scope| {
                    scope.spawn(|| _ = download(&http, &release.url, release.size, connections, &progress, |_| Ok(())));
                    std::thread::sleep(Duration::from_secs(7));
                    let done = progress.done.load(Relaxed);
                    progress.cancel.store(true, Relaxed);
                    done
                });
                println!("{name:<16}{connections} connections: {:>5.1} MB/s", done as f64 / 7e6);
            }
        }
    }
}
