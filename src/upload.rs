//! A music video somebody uploads from their own device. It comes in pieces, as a tunnel such as
//! Cloudflare's refuses one request over 100 MB, and is made into a silent copy beside the song.
use crate::accounts::Who;
use crate::library::{is_audio, VIDEO};
use crate::pipeline::beside;
use crate::server::{fail, keep_video, App, Failure};
use crate::video::{self, Scratch};
use crate::work;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::routing::put;
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The most one request carries, under what Cloudflare lets through.
const PIECE: usize = 16 * 1024 * 1024;
/// The biggest video taken.
const BIGGEST: u64 = 1024 * 1024 * 1024;
/// How many uploads wait or run at once, so that they can't fill the disk.
const MOST_AT_ONCE: usize = 4;
/// An upload nobody has added to for this long is given up.
const STALE: Duration = Duration::from_secs(30 * 60);
const FOLDER: &str = ".uploads";

enum At {
    /// Coming in.
    Sending(Scratch),
    Working,
    Done(bool),
    Failed(String),
}

struct Upload {
    id: String,
    song: String,
    received: u64,
    total: u64,
    heard: Instant,
    at: At,
}

/// One upload to an account.
static UPLOADS: Mutex<Option<HashMap<String, Upload>>> = Mutex::new(None);

fn uploads() -> MutexGuard<'static, Option<HashMap<String, Upload>>> {
    let mut held = UPLOADS.lock().unwrap_or_else(|e| e.into_inner());
    held.get_or_insert_default().retain(|_, u| matches!(u.at, At::Working) || u.heard.elapsed() < STALE);
    held
}

#[derive(Deserialize)]
struct Piece {
    /// The page's own name for this upload.
    id: String,
    /// Where in the file this piece starts.
    at: u64,
    /// The size of the whole file.
    of: u64,
}

fn broken(error: impl std::fmt::Display) -> Failure {
    fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not keep that: {error}"))
}

fn scratch(app: &App) -> Result<Scratch, Failure> {
    let folder = app.folder.join(FOLDER);
    std::fs::create_dir_all(&folder).map_err(broken)?;
    // What an earlier run of the app left behind.
    for old in folder.read_dir().map_err(broken)?.flatten() {
        let age = old.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a > Duration::from_secs(24 * 3600)) {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(broken)?;
    let path = folder.join(format!("{:016x}", u64::from_le_bytes(name)));
    std::fs::create_dir(&path).map_err(broken)?;
    Ok(Scratch(path))
}

/// Takes the next piece. The last one starts the work, which the page then asks after.
async fn take(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    UrlPath(file): UrlPath<String>,
    Query(piece): Query<Piece>,
    body: Bytes,
) -> Result<StatusCode, Failure> {
    crate::server::blocking(move || add(app, who, file, piece, body)).await
}

fn add(app: Arc<App>, who: Who, file: String, piece: Piece, body: Bytes) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    if !is_audio(&song) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add the song's audio first."));
    }
    let by = app.accounts.payer(&who.id);
    if piece.at == 0 {
        if piece.of > BIGGEST {
            return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, "Videos can be 1 GB at most."));
        }
        if video::upload_kind(&body).is_none() {
            return Err(fail(StatusCode::UNSUPPORTED_MEDIA_TYPE, "Choose an MP4, MOV, WebM or MKV video."));
        }
        work::has_room(&app, &who)?;
    }
    let mut held = uploads();
    let all = held.get_or_insert_default();
    if piece.at == 0 {
        if all.get(&who.id).is_some_and(|u| matches!(u.at, At::Working)) {
            return Err(fail(StatusCode::CONFLICT, "Wait until your last video is ready."));
        }
        all.remove(&who.id);
        if all.values().filter(|u| matches!(u.at, At::Sending(_) | At::Working)).count() >= MOST_AT_ONCE {
            return Err(fail(StatusCode::SERVICE_UNAVAILABLE, "Too many videos are being uploaded. Try again shortly."));
        }
        let upload = Upload { id: piece.id.clone(), song: file.clone(), received: 0, total: piece.of, heard: Instant::now(), at: At::Sending(scratch(&app)?) };
        all.insert(who.id.clone(), upload);
    }
    let lost = || fail(StatusCode::CONFLICT, "The upload was interrupted. Start it again.");
    let upload = all.get_mut(&who.id).filter(|u| u.id == piece.id && u.song == file).ok_or_else(lost)?;
    let At::Sending(folder) = &upload.at else { return Err(lost()) };
    let end = upload.received + body.len() as u64;
    if piece.at != upload.received || body.is_empty() || end > upload.total {
        return Err(lost());
    }
    let from = folder.0.join("sent");
    let written = std::fs::File::options().create(true).append(true).open(&from).and_then(|mut f| f.write_all(&body));
    written.map_err(broken)?;
    upload.received = end;
    upload.heard = Instant::now();
    if end < upload.total {
        return Ok(StatusCode::NO_CONTENT);
    }
    let At::Sending(folder) = std::mem::replace(&mut upload.at, At::Working) else { return Err(lost()) };
    drop(held);
    std::thread::spawn(move || {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| keep(&app, &by, &file, &folder.0.join("sent"))));
        drop(folder);
        let at = match outcome {
            Ok(Ok(matched)) => At::Done(matched),
            Ok(Err((_, why))) => At::Failed(why),
            Err(_) => At::Failed("That crashed. See the console window.".into()),
        };
        if let Some(upload) = uploads().get_or_insert_default().get_mut(&who.id) {
            upload.at = at;
            upload.heard = Instant::now();
        }
    });
    Ok(StatusCode::ACCEPTED)
}

/// Makes the song's video from the file sent. False when its sound doesn't match the song.
fn keep(app: &App, by: &str, file: &str, from: &Path) -> Result<bool, Failure> {
    let _one = app.watching.lock().unwrap_or_else(|e| e.into_inner());
    let song = app.song(file)?;
    let progress = || app.progress.lock().unwrap_or_else(|e| e.into_inner());
    let report = |step| *progress() = Some((file.to_string(), step));
    // Made where the upload is, and only moved beside the song once it is known to fit.
    let made = from.with_file_name("video.mp4");
    let title = song.file_stem().unwrap_or_default().to_string_lossy();
    let result = video::keep_upload(from, &title, &song, &made, &report);
    *progress() = None;
    let (mut video, matched) = result.map_err(|e| fail(StatusCode::UNPROCESSABLE_ENTITY, format!("{e:#}")))?;
    work::room_for_video(app, by, &song, made.metadata().map_err(broken)?.len())?;
    video.by = Some(by.to_string());
    std::fs::rename(&made, beside(&song, VIDEO)).map_err(broken)?;
    keep_video(&song, Some(&video))?;
    Ok(matched)
}

#[derive(Serialize)]
struct Status {
    state: &'static str,
    /// Why it failed.
    why: Option<String>,
    /// Whether its sound matched the song.
    matched: bool,
}

async fn status(Extension(who): Extension<Who>, UrlPath(file): UrlPath<String>, Query(of): Query<HashMap<String, String>>) -> Result<Json<Status>, Failure> {
    let held = uploads();
    let upload = held.as_ref().and_then(|all| all.get(&who.id)).filter(|u| u.song == file && of.get("id") == Some(&u.id));
    let upload = upload.ok_or_else(|| fail(StatusCode::NOT_FOUND, "The upload was lost. Start it again."))?;
    let (state, why, matched) = match &upload.at {
        At::Sending(_) => ("sending", None, false),
        At::Working => ("working", None, false),
        At::Done(matched) => ("done", None, *matched),
        At::Failed(why) => ("failed", Some(why.clone()), false),
    };
    Ok(Json(Status { state, why, matched }))
}

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new().route("/api/songs/{song}/video/upload", put(take).get(status).layer(DefaultBodyLimit::max(PIECE)))
}
