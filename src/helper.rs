//! The helper a Member runs on their own PC. It shows them the same app as the server does, by
//! passing everything on to it, except that a sync can be done here instead. What is synced here
//! stays on this PC: it is never sent to the server, and costs no credits.
//!
//! It listens on this PC only. The browser talks to it, not to the server, so no website has to be
//! let through to a program on the computer.
use crate::library::{self, ENHANCED};
mod lend;

use crate::lrc;
use crate::pipeline::{self, beside, Progress};
use crate::server::{blocking, fail, is_ours, open_browser, Failure};
use anyhow::{bail, Context, Result};
use axum::{
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const PORT: u16 = 8320;
/// How long a finished sync is what `/api/job` answers with, so the page sees how it ended.
const ENDED: Duration = Duration::from_secs(30);
const MOST: usize = 512 * 1024 * 1024;

struct Job {
    account: String,
    song: String,
    stage: &'static str,
    done: usize,
    total: usize,
    notes: Vec<String>,
    error: Option<String>,
    ended: Option<Instant>,
}

struct Helper {
    /// The server, as `http://address:port`.
    server: String,
    /// Where the models and the synced songs are kept.
    folder: PathBuf,
    job: Mutex<Option<Job>>,
    agent: ureq::Agent,
    lending: Mutex<lend::Lending>,
    /// One thread at a time brings the models over.
    fetching: Mutex<()>,
}

impl Helper {
    fn job(&self) -> MutexGuard<'_, Option<Job>> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn change(&self, with: impl FnOnce(&mut Job)) {
        if let Some(job) = self.job().as_mut() {
            with(job);
        }
    }

    /// Where one account's synced copy of a song is kept.
    fn song(&self, account: &str, file: &str) -> Option<PathBuf> {
        // The name comes from an address, so it must be one file's name and nothing more.
        let plain = Path::new(file).file_name().is_some_and(|name| name == file) && !file.contains(['/', '\\', ':']);
        let stem = Path::new(file).file_stem()?.to_str()?;
        plain.then(|| self.folder.join("songs").join(account).join(library::folder_name(stem)).join(file))
    }

    /// Asks the server for something as whoever's cookie this is.
    fn fetch(&self, path: &str, cookie: &str) -> Result<ureq::http::Response<ureq::Body>, Failure> {
        let response = self
            .agent
            .get(format!("{}{path}", self.server))
            .header(header::COOKIE, cookie)
            .call()
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("Could not reach the server: {e}")))?;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status();
        let said = response.into_body().read_to_string().unwrap_or_default();
        Err(fail(status, said))
    }

    /// Sends the server something as whoever's cookie this is, giving back what it answered.
    fn post(&self, path: &str, cookie: &str, kind: &str, body: Vec<u8>) -> Result<(StatusCode, Vec<u8>), Failure> {
        let response = self
            .agent
            .post(format!("{}{path}", self.server))
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, &self.server)
            .header(header::CONTENT_TYPE, kind)
            .send(&body[..])
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("Could not reach the server: {e}")))?;
        let status = response.status();
        let said = response.into_body().with_config().limit(1 << 20).read_to_vec().unwrap_or_default();
        match status.is_success() {
            true => Ok((status, said)),
            false => Err(fail(status, String::from_utf8_lossy(&said))),
        }
    }

    fn json(&self, path: &str, cookie: &str) -> Result<Value, Failure> {
        let mut body = self.fetch(path, cookie)?.into_body();
        body.with_config().limit(32 * 1024 * 1024).read_json().map_err(|e| fail(StatusCode::BAD_GATEWAY, e))
    }

    /// The signed-in account's id, as the server knows it.
    fn account(&self, cookie: &str) -> Result<String, Failure> {
        let session = self.json("/api/account/session", cookie)?;
        let id = session["me"]["id"].as_str().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric()));
        id.map(String::from).ok_or_else(|| fail(StatusCode::UNAUTHORIZED, "Sign in again."))
    }

    /// Writes what the server sends into `to`, whole or not at all.
    fn save(&self, path: &str, cookie: &str, to: &Path, progress: &dyn Fn(u64)) -> Result<(), Failure> {
        let failed = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save: {e}"));
        std::fs::create_dir_all(to.parent().unwrap_or(&self.folder)).map_err(failed)?;
        let mut from = self.fetch(path, cookie)?.into_body().into_reader();
        let mut part = to.as_os_str().to_owned();
        part.push(".part");
        let mut file = std::fs::File::create(&part).map_err(failed)?;
        let mut piece = vec![0; 1 << 20];
        let mut got = 0;
        loop {
            let n = from.read(&mut piece).map_err(failed)?;
            if n == 0 {
                break;
            }
            file.write_all(&piece[..n]).map_err(failed)?;
            got += n as u64;
            progress(got);
        }
        drop(file);
        std::fs::rename(part, to).map_err(failed)
    }

    /// Gets the models from the server, the first time and when the server's change.
    fn models(&self, cookie: &str) -> Result<PathBuf, Failure> {
        let _one = self.fetching.lock().unwrap_or_else(|e| e.into_inner());
        let folder = self.folder.join("models");
        let list = self.json("/api/helper/models", cookie)?;
        let wanted: Vec<(&str, u64)> = list
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| Some((m["name"].as_str()?, m["size"].as_u64()?)))
            // Only the files this program knows, so the server can't place a file anywhere else.
            .filter(|(name, _)| pipeline::MODELS.contains(name))
            .collect();
        let missing: Vec<_> = wanted.iter().filter(|(name, size)| folder.join(name).metadata().map_or(true, |m| m.len() != *size)).collect();
        let total: u64 = missing.iter().map(|(_, size)| size).sum();
        let mut before = 0;
        for (name, size) in &missing {
            crate::say!("Downloading the model {name} ({} MB) from the server", size >> 20);
            let started = Instant::now();
            self.save(&format!("/api/helper/models/{name}"), cookie, &folder.join(name), &|got| {
                self.change(|j| (j.stage, j.done, j.total) = ("downloading", ((before + got) >> 20) as usize, (total >> 20) as usize));
            })?;
            crate::say!("Downloaded {name} in {:.0} s", started.elapsed().as_secs_f64());
            before += size;
        }
        Ok(folder)
    }

    fn sync(&self, account: &str, file: &str, cookie: &str) -> Result<Vec<String>, String> {
        let said = |(_, message): Failure| message;
        let song = self.song(account, file).ok_or("That isn't a song.")?;
        let models = self.models(cookie).map_err(said)?;
        self.change(|j| (j.stage, j.done, j.total) = ("separating", 0, 0));
        let at = format!("/api/songs/{}", percent(file));
        // Kept from an earlier sync, with its vocals, unless the server's song is another now.
        let audio = self.fetch(&format!("{at}/audio"), cookie).map_err(said)?;
        let size = audio.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
        drop(audio);
        if song.metadata().map_or(true, |m| Some(m.len()) != size) {
            self.save(&format!("{at}/audio"), cookie, &song, &|_| {}).map_err(said)?;
        }
        let lyrics = beside(&song, ".lrc");
        self.save(&format!("{at}/lyrics"), cookie, &lyrics, &|_| {}).map_err(said)?;
        let notes = Mutex::new(vec![]);
        let steps = crate::log::Steps::new(format!("Sync of \"{file}\""));
        crate::say!("{}: running on {}", steps.what(), crate::gpu::name());
        let report = |progress: Progress| {
            steps.follow(&progress);
            match progress {
            Progress::Separating(done, total) => self.change(|j| (j.stage, j.done, j.total) = ("separating", done, total)),
            Progress::FindingLines(done, total) => self.change(|j| (j.stage, j.done, j.total) = ("finding", done, total)),
            Progress::Aligning(done, total) => self.change(|j| (j.stage, j.done, j.total) = ("aligning", done, total)),
            Progress::Note(note) => notes.lock().unwrap_or_else(|e| e.into_inner()).push(note),
            }
        };
        let done = pipeline::run(&song, &lyrics, &models, &beside(&song, ENHANCED), false, &report);
        steps.end(if done.is_ok() { "done" } else { "failed" });
        done.map_err(|e| format!("{e:#}"))?;
        Ok(notes.into_inner().unwrap_or_else(|e| e.into_inner()))
    }
}

/// A file name as one part of a URL.
fn percent(name: &str) -> String {
    name.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// What the browser sends that the server should see.
const ASKED: [HeaderName; 6] =
    [header::COOKIE, header::CONTENT_TYPE, header::ACCEPT, header::ACCEPT_ENCODING, header::RANGE, header::IF_NONE_MATCH];
/// And what the server answers that the browser should.
const ANSWERED: [&str; 12] = [
    "content-type", "content-length", "content-range", "accept-ranges", "content-encoding", "content-disposition",
    "cache-control", "etag", "vary", "set-cookie", "location", "x-sign-in",
];

/// Passes one request on to the server, and streams its answer back.
async fn forward(helper: Arc<Helper>, request: Request) -> Result<Response, Failure> {
    let (parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, MOST).await.map_err(|e| fail(StatusCode::PAYLOAD_TOO_LARGE, e))?;
    let (answered, mut wait) = tokio::sync::mpsc::channel::<Result<(StatusCode, HeaderMap), String>>(1);
    let (send, receive) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let path = parts.uri.path_and_query().map_or("/", |p| p.as_str());
        let mut ask = ureq::http::Request::builder().method(parts.method.clone()).uri(format!("{}{path}", helper.server));
        for name in ASKED {
            for value in parts.headers.get_all(&name) {
                ask = ask.header(name.clone(), value.clone());
            }
        }
        // The guard has already made sure the page asking is this helper's own.
        if parts.headers.contains_key(header::ORIGIN) {
            ask = ask.header(header::ORIGIN, helper.server.clone());
        }
        let done = match ask.body(body.to_vec()) {
            Ok(ask) if body.is_empty() && matches!(parts.method, Method::GET | Method::HEAD | Method::DELETE) => {
                let (parts, _) = ask.into_parts();
                helper.agent.run(ureq::http::Request::from_parts(parts, ()))
            }
            Ok(ask) => helper.agent.run(ask),
            Err(e) => Err(e.into()),
        };
        let response = match done {
            Ok(response) => response,
            Err(e) => {
                crate::say!("Could not reach the server for {}: {e}", crate::log::readable(parts.uri.path()));
                let _ = answered.blocking_send(Err(e.to_string()));
                return;
            }
        };
        let mut headers = HeaderMap::new();
        for name in ANSWERED {
            for value in response.headers().get_all(name) {
                // The page is this computer's own, over plain http, so the cookie can't ask for https.
                let value = match value.to_str() {
                    Ok(v) if name == "set-cookie" => HeaderValue::from_str(&v.replace("; Secure", "")).unwrap_or_else(|_| value.clone()),
                    _ => value.clone(),
                };
                headers.append(HeaderName::from_static(name), value);
            }
        }
        if answered.blocking_send(Ok((response.status(), headers))).is_err() {
            return;
        }
        let mut from = response.into_body().into_reader();
        let mut piece = vec![0; 1 << 16];
        loop {
            let next = from.read(&mut piece).map(|n| Bytes::copy_from_slice(&piece[..n]));
            let last = next.as_ref().map_or(true, |p| p.is_empty());
            // Nobody left to read it, or all of it sent.
            if (!last || next.is_err()) && send.blocking_send(next).is_err() || last {
                break;
            }
        }
    });
    let unreachable = |e: String| fail(StatusCode::BAD_GATEWAY, format!("Could not reach the server. Is it running? ({e})"));
    let (status, headers) = wait.recv().await.ok_or_else(|| unreachable("no answer".into()))?.map_err(unreachable)?;
    let stream = futures_util::stream::unfold(receive, |mut receive| async move { receive.recv().await.map(|piece| (piece, receive)) });
    Ok((status, headers, Body::from_stream(stream)).into_response())
}

async fn pass(State(helper): State<Arc<Helper>>, request: Request) -> Result<Response, Failure> {
    forward(helper, request).await
}

fn cookie(headers: &HeaderMap) -> String {
    headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

/// The synced copy of a song here, for the account asking, when there is one.
async fn synced(helper: &Arc<Helper>, headers: &HeaderMap, file: &str) -> Option<PathBuf> {
    let (helper, cookie, file) = (helper.clone(), cookie(headers), file.to_string());
    let found = blocking(move || Ok(helper.song(&helper.account(&cookie)?, &file))).await.ok().flatten();
    found.filter(|song| beside(song, ENHANCED).is_file())
}

#[derive(Deserialize)]
struct Where {
    #[serde(rename = "where")]
    at: Option<String>,
}

async fn align(
    State(helper): State<Arc<Helper>>,
    UrlPath(file): UrlPath<String>,
    Query(wanted): Query<Where>,
    request: Request,
) -> Result<Response, Failure> {
    let cookie = cookie(request.headers());
    let asked = helper.clone();
    let signed = cookie.clone();
    let account = blocking(move || asked.account(&signed)).await?;
    if wanted.at.as_deref() != Some("local") {
        let ours = helper.song(&account, &file);
        let response = forward(helper.clone(), request).await?;
        // The server's new sync takes the place of the one made here.
        if let (true, Some(song)) = (response.status().is_success(), ours) {
            let _ = std::fs::remove_file(beside(&song, ENHANCED));
        }
        return Ok(response);
    }
    {
        let mut job = helper.job();
        if job.as_ref().is_some_and(|j| j.ended.is_none()) {
            return Err(fail(StatusCode::CONFLICT, "This PC is still syncing another song."));
        }
        let (account, song) = (account.clone(), file.clone());
        *job = Some(Job { account, song, stage: "separating", done: 0, total: 0, notes: vec![], error: None, ended: None });
    }
    std::thread::spawn(move || {
        let run = || helper.sync(&account, &file, &cookie);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
        helper.change(|job| {
            match result {
                Ok(Ok(notes)) => (job.stage, job.notes) = ("done", notes),
                Ok(Err(e)) => {
                    crate::say!("Sync of \"{file}\" failed: {e}");
                    (job.stage, job.error) = ("failed", Some(e));
                }
                Err(_) => (job.stage, job.error) = ("failed", Some("The sync crashed. See the helper's window.".into())),
            }
            job.ended = Some(Instant::now());
        });
    });
    Ok(StatusCode::ACCEPTED.into_response())
}

#[derive(Deserialize)]
struct Asked {
    song: Option<String>,
}

async fn job(State(helper): State<Arc<Helper>>, Query(asked_for): Query<Asked>, request: Request) -> Result<Response, Failure> {
    let here = helper
        .job()
        .as_ref()
        .filter(|j| j.ended.is_none_or(|at| at.elapsed() < ENDED) && asked_for.song.as_ref().is_none_or(|song| *song == j.song))
        .map(|j| (j.account.clone(), json!({ "song": j.song, "stage": j.stage, "karaoke": false, "done": j.done, "total": j.total, "notes": j.notes, "error": j.error })));
    if let Some((account, job)) = here {
        let (asked, signed) = (helper.clone(), cookie(request.headers()));
        if blocking(move || asked.account(&signed)).await? == account {
            return Ok(Json(job).into_response());
        }
    }
    forward(helper, request).await
}

/// The server's library, with what was synced here marked as timed.
async fn songs(State(helper): State<Arc<Helper>>, headers: HeaderMap) -> Result<Response, Failure> {
    blocking(move || {
        let cookie = cookie(&headers);
        let account = helper.account(&cookie)?;
        let mut songs = helper.json("/api/songs", &cookie)?;
        for entry in songs.as_array_mut().into_iter().flatten() {
            let here = entry["file"].as_str().and_then(|file| helper.song(&account, file));
            if here.is_some_and(|song| beside(&song, ENHANCED).is_file()) {
                entry["aligned"] = true.into();
                entry["local"] = true.into();
                entry["synced_by"] = Value::Null;
                entry["synced_mine"] = true.into();
            }
        }
        Ok(Json(songs).into_response())
    })
    .await
}

/// The word timings of a song, from here when it was synced here.
async fn timed(State(helper): State<Arc<Helper>>, UrlPath((file, what)): UrlPath<(String, String)>, request: Request) -> Result<Response, Failure> {
    let Some(song) = synced(&helper, request.headers(), &file).await else { return forward(helper, request).await };
    let failed = |e: String| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    let enhanced = std::fs::read_to_string(beside(&song, ENHANCED)).map_err(|e| failed(e.to_string()))?;
    Ok(match what.as_str() {
        "timing" => {
            let lines: Vec<Vec<Value>> = lrc::parse_enhanced(&enhanced)
                .into_iter()
                .map(|line| line.into_iter().map(|w| json!({ "text": w.text, "begin": w.begin, "end": w.end })).collect())
                .collect();
            Json(lines).into_response()
        }
        "generated" => {
            let ttml = library::export(&song, "ttml", None).map_err(|e| failed(format!("{e:#}")))?;
            let ttml = ttml.ok_or_else(|| failed("This song has no lyrics in that form.".into()))?;
            ([(header::CONTENT_TYPE, "application/ttml+xml; charset=utf-8")], ttml).into_response()
        }
        _ => ([(header::CONTENT_TYPE, "text/plain; charset=utf-8")], enhanced).into_response(),
    })
}

async fn timing(state: State<Arc<Helper>>, UrlPath(file): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    timed(state, UrlPath((file, "timing".into())), request).await
}

async fn generated(state: State<Arc<Helper>>, UrlPath(file): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    timed(state, UrlPath((file, "generated".into())), request).await
}

async fn enhanced(state: State<Arc<Helper>>, UrlPath(file): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    timed(state, UrlPath((file, "enhanced".into())), request).await
}

/// A file name's audio extension, when it has one that is worth making smaller.
fn convertible(name: &str) -> bool {
    let extension = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    ["mp3", "m4a", "aac", "flac", "wav", "ogg", "mka", "webm", "wma", "aiff"].contains(&extension.as_str())
}

/// A copy of the audio as Opus, made here. The file it came from is left as it is.
fn as_opus(folder: &Path, audio: &[u8]) -> Result<Vec<u8>, Failure> {
    let failed = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not convert it: {e}"));
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let name: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let (from, to) = (folder.join(format!("{name}.in")), folder.join(format!("{name}.opus")));
    std::fs::write(&from, audio).map_err(failed)?;
    let ran = std::process::Command::new("ffmpeg")
        // Only plain audio and video files: a playlist could point ffmpeg at other files here.
        .args(["-v", "error", "-nostdin", "-y", "-format_whitelist", "mp3,wav,ogg,flac,mov,mp4,m4a,matroska,webm,aac,asf,aiff", "-i"])
        .arg(&from)
        .args(["-map", "0:a:0", "-map_metadata", "0", "-c:a", "libopus", "-b:a", "160k"])
        .arg(&to)
        .output();
    let out = std::fs::read(&to);
    let _ = (std::fs::remove_file(&from), std::fs::remove_file(&to));
    if !ran.map_err(failed)?.status.success() {
        return Err(fail(StatusCode::BAD_REQUEST, "ffmpeg couldn't read that as audio."));
    }
    out.map_err(failed)
}

/// Songs a member adds are kept on the server as Opus, so other audio is converted here first.
async fn upload(State(helper): State<Arc<Helper>>, UrlPath(name): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    if !convertible(&name) {
        return forward(helper, request).await;
    }
    let (asked, signed) = (helper.clone(), cookie(request.headers()));
    let owner = blocking(move || Ok(asked.json("/api/account/session", &signed)?["me"]["owner"] == true)).await?;
    if owner {
        return forward(helper, request).await;
    }
    let (mut parts, body) = request.into_parts();
    let body = axum::body::to_bytes(body, MOST).await.map_err(|e| fail(StatusCode::PAYLOAD_TOO_LARGE, e))?;
    let folder = helper.folder.clone();
    let opus = blocking(move || as_opus(&folder, &body)).await?;
    let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("song");
    parts.uri = format!("/api/files/{}", percent(&format!("{stem}.opus"))).parse().map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
    forward(helper, Request::from_parts(parts, Body::from(opus))).await
}

/// Sends a sync made here to the server, to be kept there for everyone.
async fn save(State(helper): State<Arc<Helper>>, UrlPath(file): UrlPath<String>, headers: HeaderMap) -> Result<StatusCode, Failure> {
    blocking(move || {
        let cookie = cookie(&headers);
        let account = helper.account(&cookie)?;
        let song = helper.song(&account, &file).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That isn't a song."))?;
        let timing = std::fs::read_to_string(beside(&song, ENHANCED))
            .map_err(|_| fail(StatusCode::NOT_FOUND, "This PC has no sync of that song."))?;
        helper.post(&format!("/api/songs/{}/save-timing", percent(&file)), &cookie, "text/plain; charset=utf-8", timing.into_bytes())?;
        // The server's copy is now the one to show.
        let _ = std::fs::remove_file(beside(&song, ENHANCED));
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

/// Only the page this helper itself served may use it: it speaks to the server as that page's
/// account, so another website must not get to speak through it.
async fn guard(request: Request, next: Next) -> Response {
    let headers = request.headers().clone();
    let text = |name| headers.get(name).and_then(|v: &HeaderValue| v.to_str().ok());
    let host = text(header::HOST).unwrap_or_default();
    let same_origin = match text(header::ORIGIN) {
        Some(origin) => origin.strip_prefix("http://") == Some(host),
        None => request.method() == Method::GET || request.method() == Method::HEAD,
    };
    if !is_ours(host, false) || !same_origin {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

fn router(helper: Arc<Helper>) -> Router {
    Router::new()
        .route("/api/helper", get(|| async { Json(json!({ "helper": true })) }))
        .route("/api/job", get(job).delete(pass))
        .route("/api/songs", get(songs))
        .route("/api/songs/{song}/align", post(align))
        .route("/api/songs/{song}/timing", get(timing))
        .route("/api/songs/{song}/generated", get(generated))
        .route("/api/songs/{song}/enhanced", get(enhanced))
        .route("/api/files/{name}", put(upload))
        .route("/api/helper/save/{song}", post(save))
        .merge(lend::routes())
        .fallback(pass)
        .layer(DefaultBodyLimit::max(MOST))
        .layer(middleware::from_fn(guard))
        .with_state(helper)
}

/// `192.168.0.10:8317`, with or without `http://` and a slash, as `http://192.168.0.10:8317`.
fn address(typed: &str) -> Result<String> {
    let typed = typed.trim().trim_end_matches('/');
    let (scheme, rest) = typed.split_once("://").unwrap_or(("http", typed));
    if !matches!(scheme, "http" | "https") || rest.is_empty() || rest.contains(['/', '@', ' ', '?', '#']) {
        bail!("That isn't the server's address. It looks like http://192.168.0.10:8317.");
    }
    Ok(format!("{scheme}://{rest}"))
}

pub fn run(server: Option<String>, port: u16, open: bool) -> Result<()> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let folder = var("LOCALAPPDATA")
        .or_else(|| var("XDG_DATA_HOME"))
        .or_else(|| var("HOME").map(|home| home.join(".local").join("share")))
        .unwrap_or_else(std::env::temp_dir)
        .join("alignlyrics-helper");
    std::fs::create_dir_all(&folder).with_context(|| format!("Could not make {}", folder.display()))?;
    crate::log::keep_in(&folder.join("helper.log"));
    crate::say!("Starting the AlignLyrics helper {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    crate::say!("Its files and log are in {}", folder.display());
    let kept = folder.join("server.txt");
    let server = match server.or_else(|| std::fs::read_to_string(&kept).ok()) {
        Some(server) => address(&server)?,
        None => {
            crate::say!("The address of AlignLyrics, as you open it in the browser (like http://192.168.0.10:8317):");
            let mut typed = String::new();
            std::io::stdin().read_line(&mut typed)?;
            address(&typed)?
        }
    };
    std::fs::write(&kept, &server)?;
    if std::process::Command::new("ffmpeg").arg("-version").output().is_err() {
        let install = if cfg!(windows) { "winget install ffmpeg" } else { "sudo apt install ffmpeg" };
        crate::say!("Syncing needs ffmpeg. Install it with:  {install}  then start the helper again.");
    }
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .proxy(None)
        // For a server reached over https.
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .timeout_connect(Some(Duration::from_secs(10)))
        .build()
        .into();
    let lending = Mutex::new(lend::Lending::read(&folder));
    let helper = Arc::new(Helper { server, folder, job: Mutex::new(None), agent, lending, fetching: Mutex::new(()) });
    lend::start(helper.clone());
    tokio::runtime::Runtime::new()?.block_on(async {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .with_context(|| format!("Could not use port {port}. Is the helper already running?"))?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        crate::say!(
            "AlignLyrics helper is running at {url}, for the server at {}\nClose this window to stop it.\nTo use another server, delete {}",
            helper.server,
            kept.display()
        );
        if open {
            open_browser(&url);
        }
        Ok(axum::serve(listener, router(helper)).await?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_an_address_and_keeps_names_in_the_folder() {
        assert_eq!(address(" 192.168.0.10:8317/ \n").unwrap(), "http://192.168.0.10:8317");
        assert_eq!(address("https://music.example.com/").unwrap(), "https://music.example.com");
        assert!(address("ftp://a").is_err());
        assert!(address("http://a/b").is_err() && address("user@host").is_err() && address("").is_err());
        let helper = Helper { server: String::new(), folder: "x".into(), job: Mutex::new(None), agent: ureq::agent(), lending: Default::default(), fetching: Default::default() };
        assert!(helper.song("me", "A - B.opus").is_some());
        for bad in ["..", "../a.mp3", "a\\b.mp3", "C:a.mp3", ""] {
            assert!(helper.song("me", bad).is_none(), "{bad}");
        }
    }
}
