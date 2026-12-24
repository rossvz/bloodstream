//! bloodstream's built-in player: librespot behind a small C interface.
//!
//! The engine registers as a Spotify Connect device, so the rest of bloodstream controls it
//! through the Web API like any other device. It runs on its own threads and never prints:
//! while it runs, stderr goes to `engine.log`, because stray output would corrupt the interface.

use std::{
    ffi::c_int,
    fs::{self, File, OpenOptions},
    os::{fd::AsRawFd, unix::fs::DirBuilderExt},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicI32, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use librespot_connect::{ConnectConfig, Spirc};
use librespot_core::{
    Error, Session, SessionConfig, authentication::Credentials, cache::Cache,
    config::DeviceType, error::ErrorKind,
};
use librespot_oauth::OAuthClientBuilder;
use librespot_playback::{
    NUM_CHANNELS, SAMPLE_RATE,
    audio_backend::{self, Sink, SinkResult},
    config::{AudioFormat, Bitrate, PlayerConfig},
    convert::Converter,
    decoder::AudioPacket,
    mixer::{self, MixerConfig},
    player::Player,
};
use librespot_protocol::playlist4_external::SelectedListContent;
use log::{error, info, warn};
use protobuf::Message;
use sha1::{Digest, Sha1};
use tokio::{sync::watch, task::JoinSet, time::timeout};

// Keep in step with `engine_state` in engine.blood.
const OFF: c_int = 0;
const STARTING: c_int = 1;
const READY: c_int = 2;
/// Not connected; trying again.
const FAILED: c_int = 3;
const NEEDS_LOGIN: c_int = 4;
/// Another bloodstream on this computer runs the player.
const SHARED: c_int = 5;

static STATE: AtomicI32 = AtomicI32::new(OFF);
/// Counts the changes of the `rootlist` file.
static ROOTLIST: AtomicI32 = AtomicI32::new(0);
static MESSAGE: Mutex<String> = Mutex::new(String::new());
static RUNNING: Mutex<Option<Running>> = Mutex::new(None);

struct Running {
    stop: watch::Sender<bool>,
    thread: JoinHandle<()>,
    stderr: c_int,
}

fn set(state: c_int, message: &str) {
    *MESSAGE.lock().unwrap_or_else(|e| e.into_inner()) = message.to_owned();
    STATE.store(state, Ordering::Release);
}

/// # Safety
/// `ptr` must point to `len` readable bytes.
unsafe fn text(ptr: *const u8, len: usize) -> String {
    if ptr.is_null() || len == 0 {
        return String::new();
    }
    String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(ptr, len) }).into_owned()
}

/// Copies `s`, cut to fit, and returns the number of bytes written.
///
/// # Safety
/// `out` must point to `cap` writable bytes.
unsafe fn give(s: &str, out: *mut u8, cap: usize) -> c_int {
    let mut n = s.len().min(cap);
    while !s.is_char_boundary(n) {
        n -= 1;
    }
    if n > 0 {
        unsafe { std::ptr::copy_nonoverlapping(s.as_ptr(), out, n) };
    }
    n as c_int
}

/// The same on every run, so that Spotify remembers this computer's player.
fn device_id(name: &str, dir: &str) -> String {
    let digest = Sha1::digest(format!("bloodstream\0{name}\0{dir}"));
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn session_config(id: String) -> SessionConfig {
    SessionConfig { device_id: id, ..SessionConfig::default() }
}

fn open_cache(dir: &str) -> Result<Cache, Error> {
    // The folder holds the login, so only its owner may look inside.
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    Cache::new(Some(dir), Some(dir), None, None)
}

/// Audio output that cannot take the program down: librespot exits the process when its sink
/// fails. Without a usable output device the music runs on silently and the log says why.
/// Reopening on every start follows changes of the default output, such as headphones.
struct Output {
    inner: Option<Box<dyn Sink>>,
}

impl Sink for Output {
    fn start(&mut self) -> SinkResult<()> {
        let opened = catch_unwind(|| {
            let open = audio_backend::find(None).expect("an audio backend is compiled in");
            let mut sink = open(None, AudioFormat::default());
            sink.start().map(|()| sink)
        });
        self.inner = match opened {
            Ok(Ok(sink)) => Some(sink),
            Ok(Err(e)) => {
                error!("no sound: {e}");
                None
            }
            Err(_) => {
                error!("no sound: the output device could not be opened");
                None
            }
        };
        Ok(())
    }

    fn stop(&mut self) -> SinkResult<()> {
        if let Some(mut sink) = self.inner.take() {
            if let Err(e) = sink.stop() {
                warn!("closing the output: {e}");
            }
        }
        Ok(())
    }

    fn write(&mut self, packet: AudioPacket, converter: &mut Converter) -> SinkResult<()> {
        let samples = packet.samples().map_or(0, |s| s.len());
        if let Some(sink) = self.inner.as_mut() {
            match sink.write(packet, converter) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    error!("the output stopped: {e}");
                    self.inner = None;
                }
            }
        }
        // Keep real time, or the track would race to its end.
        let seconds = samples as f64 / f64::from(NUM_CHANNELS) / f64::from(SAMPLE_RATE);
        thread::sleep(Duration::from_secs_f64(seconds));
        Ok(())
    }
}

enum End {
    Stopped,
    NeedsLogin,
    Lost(String),
}

fn login_rejected(e: &Error) -> bool {
    matches!(e.kind, ErrorKind::PermissionDenied | ErrorKind::Unauthenticated)
}

/// Connects and plays until told to stop or until the connection drops.
async fn serve(dir: &str, name: &str, id: &str, stop: &mut watch::Receiver<bool>) -> End {
    let cache = match open_cache(dir) {
        Ok(cache) => cache,
        Err(e) => return End::Lost(e.to_string()),
    };
    let Some(credentials) = cache.credentials() else {
        return End::NeedsLogin;
    };
    let volume = cache.volume().unwrap_or(u16::MAX / 10 * 7);
    let session = Session::new(session_config(id.to_owned()), Some(cache));
    let mixer = match mixer::find(None).map(|open| open(MixerConfig::default())) {
        Some(Ok(mixer)) => mixer,
        _ => return End::Lost("no volume control".into()),
    };
    let player = Player::new(
        PlayerConfig { bitrate: Bitrate::Bitrate320, ..PlayerConfig::default() },
        session.clone(),
        mixer.get_soft_volume(),
        || Box::new(Output { inner: None }),
    );
    let config = ConnectConfig {
        name: name.to_owned(),
        device_type: DeviceType::Computer,
        initial_volume: volume,
        ..ConnectConfig::default()
    };
    let connecting = Spirc::new(config, session.clone(), credentials, player, mixer);
    let connected = tokio::select! {
        r = timeout(Duration::from_secs(30), connecting) => r,
        _ = stop.wait_for(|s| *s) => return End::Stopped,
    };
    let (spirc, task) = match connected {
        Ok(Ok(pair)) => pair,
        Ok(Err(e)) if login_rejected(&e) => return End::NeedsLogin,
        Ok(Err(e)) => return End::Lost(e.to_string()),
        Err(_) => return End::Lost("Spotify did not answer".into()),
    };
    set(READY, "");
    info!("ready as \"{name}\"");
    // Dropping the set on return stops the task.
    let mut background = JoinSet::new();
    background.spawn(follow_rootlist(session.clone(), PathBuf::from(dir).join("rootlist")));
    tokio::pin!(task);
    tokio::select! {
        () = &mut task => End::Lost("the connection to Spotify dropped".into()),
        _ = stop.wait_for(|s| *s) => {
            // Tell Spotify that this device is leaving, but do not hold up quitting for it.
            let _ = spirc.shutdown();
            let _ = timeout(Duration::from_millis(1500), &mut task).await;
            session.shutdown();
            End::Stopped
        }
    }
}

/// Undoes the encoding of folder names: `+` for a space, `%XX` for a byte. Control characters
/// are dropped, since a line break would split the entry.
fn folder_name(encoded: &str) -> String {
    let b = encoded.as_bytes();
    let hex = |i: usize| b.get(i).and_then(|c| (*c as char).to_digit(16));
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).chars().filter(|c| !c.is_control()).collect()
}

/// One entry of the user's playlist list as a line for `parse_rootlist` in folders.blood, or
/// nothing for entries that are neither playlists nor folders.
fn rootlist_line(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("spotify:")?;
    if let Some(group) = rest.strip_prefix("start-group:") {
        let (id, name) = group.split_once(':').unwrap_or((group, ""));
        return Some(format!("folder {id} {}\n", folder_name(name)));
    }
    if rest.starts_with("end-group:") {
        return Some("end\n".into());
    }
    // Old entries read `spotify:user:NAME:playlist:ID`.
    let (kind, id) = rest.rsplit_once(':')?;
    (kind == "playlist" || kind.ends_with(":playlist")).then(|| format!("playlist {id}\n"))
}

/// The user's playlists and folders in their own order, which the Web API does not give.
async fn fetch_rootlist(session: &Session) -> Result<String, Error> {
    let mut out = String::new();
    let mut from = 0;
    loop {
        let reply = session.spclient().get_rootlist(from, Some(500)).await?;
        let list = SelectedListContent::parse_from_bytes(&reply)?;
        let items = &list.contents.items;
        out.extend(items.iter().filter_map(|item| rootlist_line(item.uri())));
        from += items.len();
        if items.is_empty() || from >= usize::try_from(list.length()).unwrap_or(0) {
            return Ok(out);
        }
    }
}

/// Keeps the file at `path` in step with Spotify. It outlives the program, so the folders are
/// there at once on the next start.
async fn follow_rootlist(session: Session, path: PathBuf) {
    loop {
        match fetch_rootlist(&session).await {
            Ok(text) if fs::read_to_string(&path).is_ok_and(|old| old == text) => {}
            Ok(text) => {
                // bloodstream may be reading it.
                let new = path.with_extension("new");
                match fs::write(&new, text).and_then(|()| fs::rename(&new, &path)) {
                    Ok(()) => {
                        ROOTLIST.fetch_add(1, Ordering::Release);
                    }
                    Err(e) => warn!("saving the playlist folders: {e}"),
                }
            }
            Err(e) => warn!("reading the playlist folders: {e}"),
        }
        tokio::time::sleep(Duration::from_secs(120)).await;
    }
}

/// Holds the lock that keeps two bloodstreams from being the same Spotify device.
fn lock(dir: &str) -> Option<File> {
    let path = Path::new(dir).join("lock");
    let file = OpenOptions::new().create(true).truncate(false).write(true).open(path).ok()?;
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    locked.then_some(file)
}

/// Waits for `time`. Returns true when told to stop.
async fn pause(time: Duration, stop: &mut watch::Receiver<bool>) -> bool {
    timeout(time, stop.wait_for(|s| *s)).await.is_ok()
}

async fn run(dir: String, name: String, id: String, mut stop: watch::Receiver<bool>) {
    let _lock = loop {
        if let Some(file) = lock(&dir) {
            break file;
        }
        set(SHARED, "");
        if pause(Duration::from_secs(2), &mut stop).await {
            return;
        }
    };
    set(STARTING, "");
    let mut wait = 1;
    loop {
        let begun = Instant::now();
        match serve(&dir, &name, &id, &mut stop).await {
            End::Stopped => return,
            End::NeedsLogin => return set(NEEDS_LOGIN, "log in again to play on this computer"),
            End::Lost(why) => {
                warn!("{why}");
                set(FAILED, &why);
                // A connection that had lasted earns a quick retry.
                if begun.elapsed() > Duration::from_secs(60) {
                    wait = 1;
                }
                if pause(Duration::from_secs(wait), &mut stop).await {
                    return;
                }
                wait = (wait * 2).min(30);
            }
        }
    }
}

/// Points stderr at the log and returns a copy of the old one, or -1.
fn redirect_stderr(dir: &str) -> c_int {
    let Ok(log) = File::create(PathBuf::from(dir).join("engine.log")) else {
        return -1;
    };
    unsafe {
        let old = libc::fcntl(2, libc::F_DUPFD_CLOEXEC, 3);
        if old >= 0 {
            libc::dup2(log.as_raw_fd(), 2);
        }
        old
    }
}

/// Starts the player in the background. Follow it with `bs_engine_state`.
///
/// # Safety
/// Each pointer must point to as many readable bytes as the length after it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bs_engine_start(dir: *const u8, dir_len: usize, name: *const u8, name_len: usize) {
    let (dir, name) = unsafe { (text(dir, dir_len), text(name, name_len)) };
    let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    if running.is_some() {
        return;
    }
    if let Err(e) = open_cache(&dir) {
        return set(FAILED, &e.to_string());
    }
    let (stop, stopped) = watch::channel(false);
    set(STARTING, "");
    let stderr = redirect_stderr(&dir);
    let _ = env_logger::Builder::new()
        .filter_level(log::LevelFilter::Warn)
        .filter_module("librespot", log::LevelFilter::Info)
        .filter_module("bloodstream_engine", log::LevelFilter::Info)
        .try_init();
    let id = device_id(&name, &dir);
    let spawned = thread::Builder::new().name("engine".into()).spawn(move || {
        let work = AssertUnwindSafe(|| {
            match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(rt) => {
                    rt.block_on(run(dir, name, id, stopped));
                    rt.shutdown_timeout(Duration::from_millis(300));
                }
                Err(e) => set(FAILED, &e.to_string()),
            }
        });
        if catch_unwind(work).is_err() {
            set(FAILED, "the player crashed; see engine.log");
        }
    });
    match spawned {
        Ok(thread) => *running = Some(Running { stop, thread, stderr }),
        Err(e) => set(FAILED, &e.to_string()),
    }
}

/// Stops the music and the player. Returns within about three seconds.
#[unsafe(no_mangle)]
pub extern "C" fn bs_engine_stop() {
    let taken = RUNNING.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(running) = taken else { return };
    let _ = running.stop.send(true);
    let begun = Instant::now();
    while !running.thread.is_finished() && begun.elapsed() < Duration::from_secs(3) {
        thread::sleep(Duration::from_millis(10));
    }
    if running.stderr >= 0 {
        unsafe {
            libc::dup2(running.stderr, 2);
            libc::close(running.stderr);
        }
    }
    set(OFF, "");
}

#[unsafe(no_mangle)]
pub extern "C" fn bs_engine_state() -> c_int {
    STATE.load(Ordering::Acquire)
}

/// Goes up each time the `rootlist` file changes.
#[unsafe(no_mangle)]
pub extern "C" fn bs_engine_rootlist() -> c_int {
    ROOTLIST.load(Ordering::Acquire)
}

/// Why the player is not ready. Returns the length written.
///
/// # Safety
/// `out` must point to `cap` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bs_engine_message(out: *mut u8, cap: usize) -> c_int {
    unsafe { give(&MESSAGE.lock().unwrap_or_else(|e| e.into_inner()), out, cap) }
}

/// The Spotify device id the player will use. Returns the length written.
///
/// # Safety
/// The pointers must point to as many bytes as the length after each; `out` is written.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bs_engine_device_id(
    dir: *const u8, dir_len: usize, name: *const u8, name_len: usize, out: *mut u8, cap: usize,
) -> c_int {
    unsafe { give(&device_id(&text(name, name_len), &text(dir, dir_len)), out, cap) }
}

/// Whether a login is saved: 1 or 0.
///
/// # Safety
/// `dir` must point to `dir_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bs_engine_has_login(dir: *const u8, dir_len: usize) -> c_int {
    let dir = unsafe { text(dir, dir_len) };
    c_int::from(Path::new(&dir).join("credentials.json").exists())
}

fn log_in(dir: &str, manual: bool) -> Result<(), String> {
    let cache = open_cache(dir).map_err(|e| e.to_string())?;
    let config = session_config(device_id("login", dir));
    // Without a port, the client asks for the redirected address instead of listening for it.
    let redirect = if manual { "http://127.0.0.1/login" } else { "http://127.0.0.1:8898/login" };
    let mut client = OAuthClientBuilder::new(&config.client_id, redirect, vec!["streaming"])
        .with_custom_message("bloodstream can now play on this computer. You can close this tab.");
    if !manual {
        client = client.open_in_browser();
    }
    let token = client
        .build()
        .and_then(|c| c.get_access_token())
        .map_err(|e| e.to_string())?;
    let rt = tokio::runtime::Runtime::new().map_err(|e| e.to_string())?;
    rt.block_on(async {
        let session = Session::new(config, Some(cache));
        let connect = session.connect(Credentials::with_access_token(token.access_token), true);
        let result = timeout(Duration::from_secs(30), connect).await;
        session.shutdown();
        match result {
            Ok(r) => r.map_err(|e| e.to_string()),
            Err(_) => Err("Spotify did not answer".into()),
        }
    })
}

/// Logs the player in through the browser and saves the login. Blocks. Returns 1 on success;
/// otherwise `bs_engine_message` says why.
///
/// # Safety
/// `dir` must point to `dir_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bs_engine_login(dir: *const u8, dir_len: usize, manual: c_int) -> c_int {
    let dir = unsafe { text(dir, dir_len) };
    match catch_unwind(|| log_in(&dir, manual != 0)) {
        Ok(Ok(())) => 1,
        Ok(Err(why)) => {
            set(OFF, &why);
            0
        }
        Err(_) => {
            set(OFF, "the login crashed");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_id_is_stable_and_differs_by_computer() {
        assert_eq!(device_id("arch", "/a"), device_id("arch", "/a"));
        assert_ne!(device_id("arch", "/a"), device_id("mac", "/a"));
        assert_eq!(device_id("arch", "/a").len(), 40);
    }

    #[test]
    fn rootlist_entries_become_lines() {
        let line = |uri| rootlist_line(uri).unwrap_or_default();
        assert_eq!(line("spotify:playlist:abc"), "playlist abc\n");
        assert_eq!(line("spotify:user:ross:playlist:abc"), "playlist abc\n");
        assert_eq!(line("spotify:start-group:12ab:Road+trip+%26+caf%C3%A9"), "folder 12ab Road trip & café\n");
        assert_eq!(line("spotify:start-group:12ab:100%+a%0Ab"), "folder 12ab 100% ab\n");
        assert_eq!(line("spotify:start-group:12ab"), "folder 12ab \n");
        assert_eq!(line("spotify:end-group:12ab"), "end\n");
        assert_eq!(line("spotify:collection"), "");
        assert_eq!(line("spotify:user:ross:collection"), "");
    }

    #[test]
    fn a_missing_sound_device_is_survived() {
        let mut out = Output { inner: None };
        let begun = Instant::now();
        out.start().unwrap();
        let mut converter = Converter::new(None);
        // A tenth of a second of silence.
        out.write(AudioPacket::Samples(vec![0.0; 8820]), &mut converter).unwrap();
        out.stop().unwrap();
        assert!(begun.elapsed() >= Duration::from_millis(90));
    }

    #[test]
    fn starting_without_a_login_asks_for_one_and_stops() {
        let dir = std::env::temp_dir().join(format!("bs-engine-{}", std::process::id()));
        let d = dir.to_str().unwrap();
        unsafe { bs_engine_start(d.as_ptr(), d.len(), "x".as_ptr(), 1) };
        let begun = Instant::now();
        while bs_engine_state() != NEEDS_LOGIN && begun.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(bs_engine_state(), NEEDS_LOGIN);
        bs_engine_stop();
        assert_eq!(bs_engine_state(), OFF);
        fs::remove_dir_all(dir).unwrap();
    }
}
