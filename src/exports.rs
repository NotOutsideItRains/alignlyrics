//! Lyrics videos made entirely on this computer. A page only asks for one. A hidden browser here
//! draws the pictures (with the same code as the preview), ffmpeg puts them together, and the
//! finished video is kept in `_videos` in the songs folder.
use crate::accounts::{self, Charge, Who, Work};
use crate::server::{blocking, fail, App, Failure};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Extension, Json, Router,
};
use anyhow::Context as _;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tower::ServiceExt;
use tower_http::services::ServeFile;

pub const FOLDER: &str = "_videos";
/// The cookie the drawing browser is given.
pub(crate) const PASS: &str = "al_render";
const MOST_WAITING: usize = 10;
/// A browser that has said nothing for this long has stopped working.
const SILENT: Duration = Duration::from_secs(180);

/// What the page chose.
#[derive(Clone, Serialize, Deserialize)]
pub struct Wanted {
    pub(crate) song: String,
    /// "story" or "card"
    pub(crate) format: String,
    pub(crate) first: usize,
    pub(crate) last: usize,
    #[serde(default)]
    pub(crate) motion: String,
    brand: bool,
    /// Card laid out to stay clear of TikTok's buttons.
    #[serde(default)]
    tiktok: bool,
    /// No sound, so TikTok's own can be added.
    #[serde(default)]
    silent: bool,
    title: String,
    /// Who draws the lyrics: "braccato", "am-lyrics" or "classic", the app's own drawing.
    #[serde(default = "classic")]
    style: String,
    /// The look: "glass" (Liquid Glass) or "m3e" (Material 3 Expressive).
    #[serde(default)]
    theme: String,
    /// The language to show a translation in under each line, or empty for none.
    #[serde(default)]
    lang: String,
    /// Words to star out, in the lyrics and the translation.
    #[serde(default)]
    mask: Vec<String>,
    /// "beep" or "own" to be heard over the starred words; silence without.
    #[serde(default)]
    sound: Option<String>,
    /// The asker's own picture over the starred words, in place of the stars.
    #[serde(default)]
    picture: bool,
}

impl Wanted {
    /// Whether words are taken out of it.
    pub(crate) fn censors(&self) -> bool {
        !self.mask.is_empty() && !self.silent
    }
}

fn classic() -> String {
    "classic".into()
}

#[derive(Clone, Serialize)]
pub struct Export {
    id: String,
    #[serde(flatten)]
    wanted: Wanted,
    /// "waiting", "drawing", "encoding" or "failed"
    stage: &'static str,
    percent: u8,
    error: Option<String>,
    #[serde(skip)]
    folder: PathBuf,
    #[serde(skip)]
    source: PathBuf,
    #[serde(skip)]
    port: u16,
    #[serde(skip)]
    heard: Option<Instant>,
    /// Who asked for it.
    #[serde(skip)]
    account: String,
    /// What lets the drawing browser in.
    #[serde(skip)]
    pass: String,
    #[serde(skip)]
    charge: Option<Arc<Charge>>,
    /// The lent PC drawing it: its owner's account and which PC.
    #[serde(skip)]
    holder: Option<(String, String)>,
    /// When the computer drawing it began.
    #[serde(skip)]
    began: Option<Instant>,
    /// The computers that failed at it.
    #[serde(skip)]
    refused: Vec<String>,
    /// Who is drawing it for the asker, as the page thanks them.
    by: Option<serde_json::Value>,
    /// Why the asker's own computers aren't, while it waits.
    why: Option<String>,
    #[serde(skip)]
    over: Option<crate::family::Overlay>,
    /// A karaoke video, which ffmpeg makes here with no browser and no lent PC.
    #[serde(skip)]
    karaoke: Option<Arc<crate::sing::Job>>,
}

#[derive(Default)]
struct Queue {
    all: Vec<Export>,
    working: bool,
}

static PORT: AtomicU16 = AtomicU16::new(0);

pub(crate) fn listening(port: u16) {
    PORT.store(port, Ordering::Relaxed);
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { all: Vec::new(), working: false });

fn queue() -> MutexGuard<'static, Queue> {
    QUEUE.lock().unwrap_or_else(|e| e.into_inner())
}

fn change(id: &str, with: impl FnOnce(&mut Export)) -> bool {
    queue().all.iter_mut().find(|e| e.id == id).map(with).is_some()
}

/// The account whose video this pass draws.
pub(crate) fn account_of(pass: &str) -> Option<String> {
    let queue = queue();
    let export = queue.all.iter().find(|e| e.pass == pass && e.stage != "failed");
    export.filter(|_| !pass.is_empty()).map(|e| e.account.clone())
}

fn stop(id: &str, why: impl ToString) {
    change(id, |e| {
        if let Some(charge) = e.charge.take() {
            charge.refund();
        }
        e.stage = "failed";
        e.error = Some(why.to_string());
        crate::say!("Video of \"{}\" failed: {}", e.wanted.song, why.to_string());
    });
}

/// A finished video, as kept beside it.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Video {
    pub id: String,
    pub title: String,
    pub format: String,
    /// Seconds since 1970.
    pub made: u64,
    #[serde(default)]
    pub size: u64,
    /// The account that made it. Videos from before there were accounts are the owner's.
    #[serde(default = "owners")]
    pub by: String,
    /// The song's file, for its cover. Empty for videos made before this was kept.
    #[serde(default)]
    pub song: String,
    /// Whether everyone signed in can see it. Only its maker changes this.
    #[serde(default)]
    pub shared: bool,
    /// The accounts that like it.
    #[serde(default)]
    pub likes: Vec<String>,
    /// The secret in its public link, while it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public: Option<String>,
}

pub(crate) fn file_of(folder: &Path, id: &str, ending: &str) -> PathBuf {
    folder.join(FOLDER).join(format!("{id}.{ending}"))
}

/// The finished video with this id.
pub(crate) fn one_of(folder: &Path, id: &str) -> Option<Video> {
    info(&folder.join(FOLDER), checked(id).ok()?)
}

fn owners() -> String {
    accounts::OWNER.into()
}

impl Video {
    /// The maker sees their own, everyone sees shared ones, and the owner has them all on disk anyway.
    pub(crate) fn open_to(&self, who: &Who) -> bool {
        self.shared || self.by == who.id || who.owner()
    }
}

/// One change to a video's details at a time.
static EDITING: Mutex<()> = Mutex::new(());

pub(crate) fn edit(folder: &Path, id: &str, with: impl FnOnce(&mut Video) -> Result<(), Failure>) -> Result<Video, Failure> {
    let _one = EDITING.lock().unwrap_or_else(|e| e.into_inner());
    let folder = folder.join(FOLDER);
    let mut video = info(&folder, checked(id)?).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such video."))?;
    with(&mut video)?;
    let text = serde_json::to_string(&video).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let (file, part) = (folder.join(format!("{id}.json")), folder.join(format!("{id}.json.part")));
    std::fs::write(&part, text).and_then(|()| std::fs::rename(&part, &file)).map_err(failed)?;
    Ok(video)
}

/// Every finished video, newest first.
pub(crate) fn all(folder: &Path) -> Vec<Video> {
    let folder = folder.join(FOLDER);
    let mut all: Vec<Video> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| info(&folder, entry.file_name().to_str()?.strip_suffix(".json")?))
        .collect();
    all.sort_by(|a, b| b.made.cmp(&a.made).then_with(|| b.id.cmp(&a.id)));
    all
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Ids are only ever the hex made here, so none can point outside the folder.
fn checked(id: &str) -> Result<&str, Failure> {
    let ours = !id.is_empty() && id.len() <= 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
    ours.then_some(id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such video."))
}

fn failed(e: std::io::Error) -> Failure {
    fail(StatusCode::INTERNAL_SERVER_ERROR, e)
}

/// The browser that draws: Edge, which Windows has, or Chrome.
pub(crate) fn browser() -> Option<PathBuf> {
    if let Some(chosen) = std::env::var_os("ALIGNLYRICS_BROWSER") {
        return Some(chosen.into());
    }
    let installed = ["ProgramFiles(x86)", "ProgramFiles", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).flat_map(|root| {
        ["Microsoft\\Edge\\Application\\msedge.exe", "Google\\Chrome\\Application\\chrome.exe"]
            .map(|end| Path::new(&root).join(end))
    });
    let on_path = std::env::var_os("PATH").into_iter().flat_map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).flat_map(
        |folder| ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser", "microsoft-edge", "microsoft-edge-stable", "msedge.exe", "chrome.exe"].map(|name| folder.join(name)),
    );
    installed.chain(on_path).find(|p| p.is_file())
}

fn live(export: &Export) -> bool {
    export.wanted.style != "classic"
}

fn address(export: &Export) -> String {
    format!("http://127.0.0.1:{}/?render={}&pass={}", export.port, export.id, export.pass)
}

/// Films a video drawn by one of the player's renderers, then puts it together.
fn film(export: &Export, profile: &Path, child: &mut Child) -> anyhow::Result<()> {
    let size = if export.wanted.format == "card" { (1080, 1632) } else { (1080, 1920) };
    let body = crate::stage::film(profile, &address(export), size, |percent| {
        change(&export.id, |e| e.percent = percent)
            && queue().all.iter().any(|e| e.id == export.id && e.stage == "drawing")
    })?;
    let _ = child.kill();
    let Some(body) = body else { return Ok(()) };
    change(&export.id, |e| e.stage = "encoding");
    crate::say!("Video of \"{}\": encoding", export.wanted.song);
    keep(export, &crate::clip::render(&export.source, &body, export.over.as_ref())?)
}

fn open(export: &Export, profile: &Path) -> Result<Child, String> {
    let program = browser().ok_or("Making videos needs Chrome, Chromium or Edge on this computer.")?;
    let mut data = std::ffi::OsString::from("--user-data-dir=");
    data.push(profile);
    // Its own empty profile, so it never touches the browser you use. No GPU, to leave that free.
    let mut command = Command::new(program);
    if live(export) {
        // Filmed by driving the browser from here, over a port only this computer can reach.
        command.arg("--remote-debugging-port=0").arg(&data).arg("about:blank");
        // On Linux a picture taken with the clock stopped can otherwise wait for ever.
        command.args(cfg!(target_os = "linux").then_some("--run-all-compositor-stages-before-draw"));
    } else {
        command.arg(&data).arg(address(export));
    }
    command
        .args(["--headless=new", "--disable-gpu", "--mute-audio", "--no-first-run", "--no-default-browser-check"])
        .args(["--disable-extensions", "--disable-sync", "--disable-background-networking"])
        .args(["--disable-background-timer-throttling", "--disable-renderer-backgrounding"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Could not start the browser that draws the video: {e}"))
}

fn sing(app: &App, export: &Export, job: &crate::sing::Job) {
    let chosen = crate::details::Fixes::load(app).song(&export.source).and_then(|f| f.cover.clone());
    let cover = chosen.and_then(|c| crate::details::cover_file(app, &c));
    let made = crate::sing::render(&export.source, job, cover, |percent| change(&export.id, |e| e.percent = percent));
    let filed = made.and_then(|mp4| match mp4 {
        Some(mp4) => keep(export, &mp4),
        // Cancelled.
        None => Ok(()),
    });
    match filed {
        Ok(()) => {
            let took = export.began.map_or(Duration::ZERO, |at| at.elapsed());
            app.accounts.shared_work(accounts::OWNER, &export.account, took);
        }
        Err(e) => stop(&export.id, format!("{e:#}")),
    }
}

/// Makes the waiting videos one after another, then ends. One that a lent PC is free to take is left to it.
fn work(app: Arc<App>) {
    loop {
        let export = {
            // Asked before the queue is locked: the work queue is always locked first.
            let lent = app.work.video_pcs();
            let mut queue = queue();
            let ours = |e: &&mut Export| e.stage == "waiting" && (e.over.is_some() || e.wanted.picture || e.karaoke.is_some() || lent.iter().all(|pc| e.refused.contains(pc)));
            let Some(next) = queue.all.iter_mut().find(ours) else {
                queue.working = false;
                return;
            };
            next.stage = "drawing";
            next.heard = Some(Instant::now());
            next.began = next.heard;
            next.clone()
        };
        crate::say!("Video of \"{}\" ({}, {}): drawing", export.wanted.song, export.wanted.format, export.wanted.style);
        let profile = std::env::temp_dir().join(format!("alignlyrics-browser-{}", export.id));
        if let Some(job) = &export.karaoke {
            sing(&app, &export, job);
            continue;
        }
        match open(&export, &profile) {
            Err(why) => stop(&export.id, why),
            Ok(mut child) if live(&export) => {
                if let Err(e) = film(&export, &profile, &mut child) {
                    // A cancelled one is already gone, so this says nothing about it.
                    stop(&export.id, format!("{e:#}"));
                }
                let _ = child.kill();
                let _ = child.wait();
            }
            Ok(mut child) => {
                loop {
                    std::thread::sleep(Duration::from_millis(500));
                    let state = queue().all.iter().find(|e| e.id == export.id).map(|e| (e.stage, e.heard));
                    match state {
                        Some(("drawing", heard)) => {
                            // Edge can hand over to a second copy of itself and leave, so give that one time to speak.
                            let gone = !matches!(child.try_wait(), Ok(None));
                            if gone && heard.is_some_and(|h| h.elapsed() > Duration::from_secs(20)) {
                                stop(&export.id, "The browser drawing the video closed.");
                            } else if heard.is_some_and(|h| h.elapsed() > SILENT) {
                                stop(&export.id, "Drawing the video stopped responding.");
                            }
                        }
                        // The browser has handed over its pictures; ffmpeg is at work.
                        Some(("encoding", _)) => {
                            let _ = child.kill();
                        }
                        // Finished, failed or cancelled.
                        _ => break,
                    }
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }
        // The browser's helpers can hold its files for a moment after it goes.
        for _ in 0..10 {
            if std::fs::remove_dir_all(&profile).is_ok() || !profile.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
    }
}

async fn ask(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    headers: HeaderMap,
    Json(wanted): Json<Wanted>,
) -> Result<StatusCode, Failure> {
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    // The port this server listens on; the header, which anyone writes, only where it isn't known.
    let said = host.rsplit_once(':').and_then(|(_, port)| port.parse().ok()).unwrap_or(8317);
    let port = Some(PORT.load(Ordering::Relaxed)).filter(|p| *p != 0).unwrap_or(said);
    let charge = app.accounts.charge(&who, Work::Video)?;
    enqueue(&app, who, wanted, port, charge)?;
    Ok(StatusCode::ACCEPTED)
}

/// Puts a video in the queue, giving its id. `port` is where the drawing browser finds the app.
pub(crate) fn enqueue(app: &Arc<App>, who: Who, mut wanted: Wanted, port: u16, charge: Option<Arc<Charge>>) -> Result<String, Failure> {
    let source = app.song(&wanted.song)?;
    if !["story", "card"].contains(&wanted.format.as_str())
        || !["classic", "braccato", "am-lyrics"].contains(&wanted.style.as_str())
        || wanted.first > wanted.last
    {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a video that can be made."));
    }
    // All of it is kept for as long as the video is listed.
    let short = [&wanted.song, &wanted.motion, &wanted.theme, &wanted.lang].iter().all(|s| s.len() <= 1024)
        && wanted.sound.as_ref().is_none_or(|s| s.len() <= 16)
        && wanted.mask.len() <= 2000
        && wanted.mask.iter().all(|w| w.len() <= 200);
    if !short {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a video that can be made."));
    }
    wanted.title = wanted.title.chars().filter(|c| !c.is_control()).take(120).collect();
    queued(app, who, wanted, source, port, charge, None)
}

/// Asks for a karaoke video. What is sent is a short JSON header, then the recording if there is one.
async fn sung(State(app): State<Arc<App>>, Extension(who): Extension<Who>, body: Bytes) -> Result<StatusCode, Failure> {
    blocking(move || {
        let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
        let (head, sound) = crate::sing::read(&body).map_err(bad)?;
        let source = app.song(&head.song)?;
        if crate::family::karaoke_track(&source).is_none() {
            return Err(fail(StatusCode::CONFLICT, "Turn Karaoke on for this song first."));
        }
        let wanted = Wanted {
            song: head.song.clone(), format: head.shape.clone(), first: 0, last: 0, motion: String::new(), brand: true,
            tiktok: false, silent: false, title: head.title.clone(), style: classic(), theme: String::new(),
            lang: String::new(), mask: Vec::new(), sound: None, picture: false,
        };
        let job = Arc::new(crate::sing::Job::new(head, sound).map_err(bad)?);
        let charge = app.accounts.charge(&who, Work::Video)?;
        queued(&app, who, wanted, source, 0, charge, Some(job))?;
        Ok(StatusCode::ACCEPTED)
    })
    .await
}

fn queued(app: &Arc<App>, who: Who, wanted: Wanted, source: PathBuf, port: u16, charge: Option<Arc<Charge>>, karaoke: Option<Arc<crate::sing::Job>>) -> Result<String, Failure> {
    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let id = format!("{:x}{:016x}", now(), u64::from_le_bytes(name));
    {
        let mut queue = queue();
        if queue.all.iter().filter(|e| e.stage != "failed").count() >= MOST_WAITING {
            return Err(fail(StatusCode::TOO_MANY_REQUESTS, "Ten videos are already waiting. Let some finish first."));
        }
        // Only the last few failures are kept to be read.
        let mut failed = queue.all.iter().filter(|e| e.stage == "failed" && e.account == who.id).count();
        queue.all.retain(|e| {
            let old = e.stage == "failed" && e.account == who.id && failed > 5;
            failed -= usize::from(old);
            !old
        });
        let folder = app.folder.join(FOLDER);
        let (account, pass) = (who.id, accounts::random(24)?);
        let (holder, refused, by) = (None, Vec::new(), None);
        let over = crate::family::Overlay::chosen(app, &account, wanted.sound.as_deref());
        queue.all.push(Export { over, id: id.clone(), wanted, stage: "waiting", percent: 0, error: None, folder, source, port, heard: None, account, pass, charge, holder, began: None, refused, by, why: None, karaoke });
    }
    start(app);
    Ok(id)
}

/// Sets this computer to the waiting videos, when it isn't on them already.
fn start(app: &Arc<App>) {
    let mut queue = queue();
    if !queue.working && queue.all.iter().any(|e| e.stage == "waiting") {
        queue.working = true;
        let app = app.clone();
        std::thread::spawn(move || work(app));
    }
}

/// Takes back videos from lent PCs that went quiet, and sees to any nobody is on.
pub(crate) fn dispatch(app: &Arc<App>) {
    for e in &mut queue().all {
        if e.holder.is_some() && e.stage != "failed" && e.heard.is_some_and(|h| h.elapsed() > Duration::from_secs(30)) {
            crate::say!("Video of \"{}\": the PC drawing it went quiet, waiting again", e.wanted.song);
            back_to_waiting(e);
        }
    }
    start(app);
}

/// How a video stands: its stage, how far, and why it failed.
pub(crate) fn state(id: &str) -> Option<(&'static str, u8, Option<String>)> {
    queue().all.iter().find(|e| e.id == id).map(|e| (e.stage, e.percent, e.error.clone()))
}

pub(crate) fn forget(id: &str) {
    queue().all.retain(|e| e.id != id);
}

/// Deletes the videos these accounts made, with their public links, and takes their likes off
/// everyone else's. Gives the ids of the videos that went.
pub(crate) fn erase(folder: &Path, gone: &[String]) -> Vec<String> {
    queue().all.retain(|e| !gone.contains(&e.account));
    let _one = EDITING.lock().unwrap_or_else(|e| e.into_inner());
    let folder = folder.join(FOLDER);
    let mut went = Vec::new();
    let entries = folder.read_dir().into_iter().flatten().flatten();
    for path in entries.map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")) {
        let read = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Video>(&t).ok());
        let Some(mut video) = read else { continue };
        if gone.contains(&video.by) {
            // The details last: without them the video would pass for no one's and be missed.
            let mut left = false;
            for ending in ["mp4", "jpg"] {
                let file = path.with_extension(ending);
                if let Err(e) = std::fs::remove_file(&file) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        crate::say!("Could not delete {}: {e}", file.display());
                        left = true;
                    }
                }
            }
            if left {
                // Still there, so at least nothing opens it.
                (video.public, video.shared) = (None, false);
                let _ = serde_json::to_string(&video).map(|text| std::fs::write(&path, text));
            } else {
                let _ = std::fs::remove_file(&path);
            }
            went.push(video.id);
        } else if video.likes.iter().any(|by| gone.contains(by)) {
            video.likes.retain(|by| !gone.contains(by));
            let _ = serde_json::to_string(&video).map(|text| std::fs::write(&path, text));
        }
    }
    went
}

/* ---------- On a lent PC ---------- */

fn back_to_waiting(e: &mut Export) {
    (e.stage, e.percent, e.holder, e.by) = ("waiting", 0, None, None);
}

fn held_by(e: &Export, account: &str) -> bool {
    e.stage != "failed" && e.holder.as_ref().is_some_and(|h| h.0 == account)
}

/// How many videos this PC is drawing.
pub(crate) fn holding(account: &str, pc: &str) -> usize {
    queue().all.iter().filter(|e| held_by(e, account) && e.holder.as_ref().is_some_and(|h| h.1 == pc)).count()
}

/// Gives a lent PC the oldest waiting video it hasn't failed at.
pub(crate) fn take(account: &str, pc: &str, by: serde_json::Value) -> Option<serde_json::Value> {
    let mut queue = queue();
    let e = queue.all.iter_mut().find(|e| e.stage == "waiting" && e.over.is_none() && e.karaoke.is_none() && !e.wanted.picture && !e.refused.iter().any(|r| r == pc))?;
    (e.stage, e.holder, e.heard) = ("drawing", Some((account.into(), pc.into())), Some(Instant::now()));
    e.began = e.heard;
    // Nothing to thank yourself for.
    e.by = (e.account != account).then_some(by);
    Some(serde_json::json!({ "id": e.id, "file": e.wanted.song, "kind": "video" }))
}

/// Drops whatever this PC no longer says it is on, or everything of an account that stopped lending.
pub(crate) fn drop_held(account: &str, pc: Option<&str>, still: &[String]) {
    for e in &mut queue().all {
        let this = held_by(e, account) && e.holder.as_ref().is_some_and(|h| pc.is_none_or(|pc| h.1 == pc));
        if this && !still.contains(&e.id) {
            back_to_waiting(e);
        }
    }
}

/// A video a lent PC has in hand.
pub(crate) struct Held {
    /// Who asked for it.
    pub asker: String,
    /// How long it has been at it.
    pub took: Duration,
    pub song: PathBuf,
    pub wanted: Wanted,
}

pub(crate) fn held(id: &str, account: &str) -> Option<Held> {
    let mut queue = queue();
    let e = queue.all.iter_mut().find(|e| e.id == id && held_by(e, account))?;
    e.heard = Some(Instant::now());
    Some(Held { asker: e.account.clone(), took: e.began.map_or(Duration::ZERO, |at| at.elapsed()), song: e.source.clone(), wanted: e.wanted.clone() })
}

pub(crate) fn far(id: &str, account: &str, encoding: bool, percent: u8) -> bool {
    let mut queue = queue();
    let Some(e) = queue.all.iter_mut().find(|e| e.id == id && held_by(e, account)) else { return false };
    (e.stage, e.percent, e.heard) = (if encoding { "encoding" } else { "drawing" }, percent.min(100), Some(Instant::now()));
    true
}

/// A lent PC couldn't do it: another, or this computer, does.
pub(crate) fn give_back(id: &str, account: &str, why: &str) {
    let mut queue = queue();
    let Some(e) = queue.all.iter_mut().find(|e| e.id == id && held_by(e, account)) else { return };
    crate::say!("Video of \"{}\": a lent PC couldn't make it: {why}", e.wanted.song);
    e.refused.extend(e.holder.as_ref().map(|h| h.1.clone()));
    back_to_waiting(e);
}

/// Files the video a lent PC sent, after it has been checked.
pub(crate) fn hand_in(id: &str, account: &str, mp4: &[u8]) -> anyhow::Result<()> {
    let export = queue().all.iter().find(|e| e.id == id && held_by(e, account)).cloned();
    keep(&export.context("That job isn't yours any more.")?, mp4)
}

async fn waiting(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Json<Vec<Export>> {
    let mut all: Vec<Export> = queue().all.iter().filter(|e| e.account == who.id || who.owner()).cloned().collect();
    // Outside the lock: the work queue is always locked first.
    for e in all.iter_mut().filter(|e| e.stage == "waiting" && e.over.is_none() && e.karaoke.is_none() && !e.wanted.picture && e.account == who.id) {
        e.why = app.work.why(&app, &who.id, &e.refused, true);
    }
    Json(all)
}

async fn one(UrlPath(id): UrlPath<String>) -> Result<Json<Export>, Failure> {
    let found = queue().all.iter().find(|e| e.id == id).cloned();
    found.map(Json).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That video was cancelled."))
}

/// Cancels a video, or clears one that failed. Only the one who asked for it, or the owner.
async fn cancel(Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    let mut queue = queue();
    if queue.all.iter().any(|e| e.id == id && e.account != who.id && !who.owner()) {
        return Err(fail(StatusCode::FORBIDDEN, "Someone else asked for that video."));
    }
    if let Some(charge) = queue.all.iter_mut().find(|e| e.id == id).and_then(|e| e.charge.take()) {
        charge.refund();
    }
    queue.all.retain(|e| e.id != id);
    Ok(StatusCode::NO_CONTENT)
}

/// The video this computer's browser is drawing, for the one who asked for it. The pass the
/// browser brings acts as them.
fn drawing<'a>(queue: &'a mut Queue, id: &str, who: &Who) -> Result<&'a mut Export, Failure> {
    let ours = |e: &&mut Export| e.id == id && e.stage == "drawing" && e.holder.is_none() && (e.account == who.id || who.owner());
    queue.all.iter_mut().find(ours).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That video was cancelled."))
}

async fn progress(Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, percent: String) -> Result<StatusCode, Failure> {
    let mut queue = queue();
    let e = drawing(&mut queue, &id, &who)?;
    e.percent = percent.trim().parse::<u8>().unwrap_or(0).min(100);
    e.heard = Some(Instant::now());
    Ok(StatusCode::NO_CONTENT)
}

async fn gave_up(Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, why: String) -> Result<StatusCode, Failure> {
    drawing(&mut queue(), &id, &who)?;
    stop(&id, why.chars().take(500).collect::<String>());
    Ok(StatusCode::NO_CONTENT)
}

/// The pictures the hidden browser drew. Puts the video together and files it.
async fn frames(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, body: Bytes) -> Result<StatusCode, Failure> {
    // Taken and marked under one lock, so only one set of pictures is ever accepted.
    let export = {
        let mut queue = queue();
        let e = drawing(&mut queue, &id, &who)?;
        e.stage = "encoding";
        e.clone()
    };
    let song = app.song(&export.wanted.song).inspect_err(|_| stop(&id, "The song has gone."))?;
    // Carries on by itself, whoever is still listening.
    tokio::task::spawn_blocking(move || match crate::clip::render(&song, &body, export.over.as_ref()).and_then(|mp4| keep(&export, &mp4)) {
        Ok(()) => {
            let took = export.began.map_or(Duration::ZERO, |at| at.elapsed());
            app.accounts.shared_work(accounts::OWNER, &export.account, took);
        }
        Err(e) => stop(&export.id, format!("{e:#}")),
    });
    Ok(StatusCode::ACCEPTED)
}

fn keep(export: &Export, mp4: &[u8]) -> anyhow::Result<()> {
    // Cancelled while it was being put together.
    if !queue().all.iter().any(|e| e.id == export.id) {
        return Ok(());
    }
    std::fs::create_dir_all(&export.folder)?;
    let path = export.folder.join(format!("{}.mp4", export.id));
    let part = path.with_extension("part");
    std::fs::write(&part, mp4)?;
    // Looked at again, and filed under the same lock: a cancel meanwhile has had its refund.
    let mut queue = queue();
    if !queue.all.iter().any(|e| e.id == export.id && e.stage != "failed") {
        let _ = std::fs::remove_file(&part);
        return Ok(());
    }
    std::fs::rename(&part, &path)?;
    crate::say!("Video of \"{}\": done ({} KB)", export.wanted.song, mp4.len() >> 10);
    let Wanted { title, format, song, .. } = export.wanted.clone();
    let (by, size) = (export.account.clone(), mp4.len() as u64);
    let video = Video { id: export.id.clone(), title, format, made: now(), size, by, song, shared: false, likes: Vec::new(), public: None };
    std::fs::write(path.with_extension("json"), serde_json::to_string(&video)?)?;
    if let Some(charge) = &export.charge {
        charge.keep();
    }
    queue.all.retain(|e| e.id != export.id);
    Ok(())
}

fn info(folder: &Path, id: &str) -> Option<Video> {
    let video = serde_json::from_str(&std::fs::read_to_string(folder.join(format!("{id}.json"))).ok()?).ok()?;
    folder.join(format!("{id}.mp4")).is_file().then_some(video)
}

/// The videos page: your own and what others shared. The owner sees every one.
async fn videos(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<crate::feed::Shown>>, Failure> {
    blocking(move || {
        let seen = all(&app.folder).into_iter().filter(|v| v.open_to(&who)).collect();
        Ok(Json(crate::feed::shown(&app, &who, seen)))
    })
    .await
}

#[derive(Deserialize)]
struct How {
    download: Option<String>,
}

async fn watch(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(id): UrlPath<String>,
    Query(how): Query<How>,
    request: Request,
) -> Result<Response, Failure> {
    let folder = app.folder.join(FOLDER);
    let video = info(&folder, checked(&id)?).filter(|v| v.open_to(&who)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such video."))?;
    let mut response = match ServeFile::new(folder.join(format!("{id}.mp4"))).oneshot(request).await {
        Ok(response) => response.into_response(),
        Err(never) => match never {},
    };
    if how.download.is_some() {
        let name: String = format!("{} ({}).mp4", video.title, video.format)
            .bytes()
            .map(|b| if b.is_ascii_alphanumeric() || b"-._".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
            .collect();
        if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename*=UTF-8''{name}")) {
            response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
        }
    }
    Ok(response)
}

async fn remove(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let path = app.folder.join(FOLDER).join(format!("{}.mp4", checked(&id)?));
    // The video first: if a player on the computer holds it open, nothing is half deleted.
    std::fs::remove_file(&path).map_err(failed)?;
    std::fs::remove_file(path.with_extension("json")).map_err(failed)?;
    let _ = std::fs::remove_file(path.with_extension("jpg"));
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/exports", get(waiting).post(ask))
        .route("/api/exports/{id}", get(one).delete(cancel))
        .route("/api/exports/{id}/progress", post(progress))
        .route("/api/exports/{id}/failed", post(gave_up))
        .route("/api/exports/{id}/frames", post(frames).layer(DefaultBodyLimit::max(512 * 1024 * 1024)))
        .route("/api/karaoke-videos", post(sung).layer(DefaultBodyLimit::max(crate::sing::BIGGEST + 2 * 1024 * 1024)))
        .route("/api/videos", get(videos))
        .route("/api/videos/{id}", delete(remove).get(watch))
}
