//! The web app: a page and a small API over one folder of songs, for this computer only.
use crate::accounts::{self, Accounts, Who};
use crate::deepl::DeepL;
use crate::details::Fixes;
use crate::exports;
use crate::library::{
    self, has_extension, is_audio, Source, Tags, COVER, ENHANCED, INSTRUMENTAL, OWN, PICTURE, REMOVED, VIDEO, VIDEO_INFO, VOCALS,
};
use crate::lrc;
use crate::motion::{Allowed, Kind};
use crate::pipeline::{self, beside, lyrics_of, Progress};
use crate::work::Kind as AiKind;
use crate::sources::{self, Found, Sources};
use crate::translate::{Settings, Translator};
use crate::video::{self, Step, Video};
use crate::youtube;
use anyhow::{Context, Result};
use sha1::{Digest, Sha1};
use axum::{
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{delete, get, post, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use tower::ServiceExt;
use tower_http::services::ServeFile;

const MAX_UPLOAD: usize = 512 * 1024 * 1024;
/// What any other request may send. Routes that take more say so.
const MOST_BODY: usize = 2 * 1024 * 1024;

pub(crate) struct App {
    /// The songs folder.
    pub(crate) folder: PathBuf,
    /// Where songs were kept before they had folders; any found there are moved in.
    loose: Option<PathBuf>,
    models: PathBuf,
    job: Mutex<Job>,
    /// The owner's services. `person` gives an account's own.
    pub(crate) sources: Sources,
    translator: Translator,
    pub(crate) accounts: Arc<Accounts>,
    /// AI work waiting, and the PCs lent for it.
    pub(crate) work: crate::work::Queue,
    /// Separating every song's vocals again.
    redo: Mutex<Redo>,
    /// The port other devices use, when the lyrics are shared.
    shared: Option<u16>,
    /// One download at a time, so two never write the same file.
    importing: Mutex<()>,
    /// One video search at a time.
    pub(crate) watching: Mutex<()>,
    /// The song that search is for, and how far it is.
    pub(crate) progress: Mutex<Option<(String, Step)>>,
}

/// The services as one account reaches them: with its own keys and settings.
pub(crate) struct Person {
    pub sources: Sources,
    translator: Translator,
}

/// The alignment that is running, or how the last one ended.
#[derive(Clone, Default, Serialize)]
struct Job {
    song: String,
    /// "", "separating", "finding", "aligning", "done" or "failed"
    stage: &'static str,
    /// Making a karaoke track, not timing words.
    karaoke: bool,
    done: usize,
    total: usize,
    notes: Vec<String>,
    error: Option<String>,
}

/// The run that separates every song's vocals again, or how the last one ended.
#[derive(Clone, Default, Serialize)]
struct Redo {
    running: bool,
    stopping: bool,
    /// The song being separated.
    file: String,
    /// Songs finished, of `total`.
    done: usize,
    total: usize,
    /// Pieces of the current song.
    piece: usize,
    pieces: usize,
    /// What could not be separated, and why.
    failed: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct Song {
    /// Where the file is.
    #[serde(skip)]
    pub(crate) path: PathBuf,
    /// What the page calls the song by: the audio file, or the TTML when there is no audio.
    pub(crate) file: String,
    /// The file name without its extension, which its other files share.
    pub(crate) name: String,
    audio: bool,
    /// Untimed or line-timed lyrics to time words from.
    pub(crate) lyrics: bool,
    /// Word timings made here.
    pub(crate) aligned: bool,
    /// The user's own TTML.
    pub(crate) ttml: bool,
    vocals: bool,
    /// The song without its vocals is saved.
    karaoke: bool,
    pub(crate) explicit: bool,
    pub(crate) ai: bool,
    /// Who said the song is AI-made, when it wasn't the person here.
    ai_from: Option<crate::aimade::From>,
    /// Whether the marks have been looked for.
    tagged: bool,
    cover: Option<String>,
    /// Where in its music video the song starts, when it has one.
    video: Option<f64>,
    /// How far the user has moved the video from there.
    video_nudge: f64,
    /// Whether a video has been looked for.
    video_checked: bool,
    /// Seconds since 1970, for newest first.
    added: u64,
    /// The name of whoever had the word timings made.
    synced_by: Option<String>,
    /// Whether whoever is asking had the word timings made.
    synced_mine: bool,
    /// The name of whoever added the TTML, and whether that is whoever is asking.
    ttml_by: Option<String>,
    ttml_mine: bool,
    #[serde(skip)]
    synced_id: Option<String>,
    #[serde(skip)]
    ttml_id: Option<String>,
    /// Details someone has corrected, shown instead of what the file name says.
    pub(crate) fixed: Option<crate::details::Details>,
    /// The id it was imported as.
    source: Option<String>,
}

#[derive(Serialize)]
struct Word {
    text: String,
    begin: f64,
    end: f64,
}

pub(crate) type Failure = (StatusCode, String);

pub(crate) fn fail(status: StatusCode, message: impl ToString) -> Failure {
    // Cloudflare puts its own page in place of a 502 or 504, and the message would be lost.
    let lost = status == StatusCode::BAD_GATEWAY || status == StatusCode::GATEWAY_TIMEOUT;
    let status = if lost { StatusCode::FAILED_DEPENDENCY } else { status };
    (status, message.to_string())
}

impl App {
    fn job(&self) -> MutexGuard<'_, Job> {
        self.job.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn person(&self, who: &Who) -> Person {
        let home = self.accounts.home(&who.id);
        let owner = who.owner();
        let own = |file: &Path| if owner { file.to_path_buf() } else { home.join(file.file_name().unwrap_or_default()) };
        let sources = Sources {
            undertow: self.sources.undertow.clone(),
            lrclib: self.sources.lrclib.clone(),
            key_file: own(&self.sources.key_file),
            env: owner && self.sources.env,
            owner: (!owner).then(|| {
                let Sources { undertow, lrclib, key_file, env, .. } = &self.sources;
                let (undertow, lrclib, key_file) = (undertow.clone(), lrclib.clone(), key_file.clone());
                Box::new(Sources { undertow, lrclib, key_file, env: *env, owner: None })
            }),
        };
        let deepl = &self.translator.deepl;
        let translator = Translator {
            file: own(&self.translator.file),
            deepl: DeepL { server: deepl.server.clone(), key_file: own(&deepl.key_file), env: owner && deepl.env },
            google: self.translator.google.clone(),
            addresses: (!owner).then(|| self.translator.file.clone()),
        };
        Person { sources, translator }
    }

    fn redo(&self) -> MutexGuard<'_, Redo> {
        self.redo.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Refuses other separating work while every song is being redone.
    fn not_redoing(&self) -> Result<(), Failure> {
        if self.redo().running {
            return Err(fail(StatusCode::CONFLICT, "Every song's vocals are being separated again. Stop that in Settings first."));
        }
        Ok(())
    }

    /// The songs with vocals, and how many of them still have the older kind.
    fn separated(&self) -> Result<(Vec<PathBuf>, usize), Failure> {
        let songs = self.songs().map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let all: Vec<PathBuf> = songs.into_iter().filter(|s| s.audio && s.vocals).map(|s| s.path).collect();
        let old = all.iter().filter(|song| !pipeline::in_stereo(song)).count();
        Ok((all, old))
    }

    /// The path of a song in the folder. Only names the folder itself lists are accepted.
    pub(crate) fn song(&self, file: &str) -> Result<PathBuf, Failure> {
        // Only the names are looked at: reading every song's details for each request made a
        // page of covers cost the square of the library's size.
        self.folder
            .read_dir()
            .with_context(|| format!("Could not read {}", self.folder.display()))
            .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        self.tidy();
        let all = library::songs_in(&self.folder);
        let found = all.iter().find(|path| path.file_name().is_some_and(|name| name.to_str() == Some(file)));
        // Lyrics with audio of the same name are part of that song, not one of their own.
        found
            .filter(|path| is_audio(path) || !all.iter().any(|other| is_audio(other) && other.file_stem() == path.file_stem()))
            .cloned()
            .ok_or_else(|| fail(StatusCode::NOT_FOUND, "That song isn't in the folder."))
    }

    /// The folder for the files of the song with this name, whether or not it is there yet.
    fn home(&self, name: &str) -> PathBuf {
        let there = library::songs_in(&self.folder).into_iter().find(|path| {
            path.file_stem().is_some_and(|stem| stem.to_string_lossy() == name) && path.parent() != Some(&self.folder)
        });
        match there.as_deref().and_then(Path::parent) {
            Some(folder) => folder.to_path_buf(),
            None => self.folder.join(library::folder_name(name)),
        }
    }

    /// Puts any loose songs into folders of their own.
    fn tidy(&self) {
        // One at a time, so two requests don't move the same file.
        static MOVING: Mutex<()> = Mutex::new(());
        let _held = MOVING.lock().unwrap_or_else(|e| e.into_inner());
        for from in self.loose.iter().chain([&self.folder]) {
            library::tidy(from, &self.folder);
        }
    }

    pub(crate) fn songs(&self) -> Result<Vec<Song>> {
        self.folder.read_dir().with_context(|| format!("Could not read {}", self.folder.display()))?;
        self.tidy();
        let (audio, mut own): (Vec<PathBuf>, Vec<PathBuf>) =
            library::songs_in(&self.folder).into_iter().partition(|path| is_audio(path));
        let with_audio: HashSet<_> = audio.iter().filter_map(|path| path.file_stem()).collect();
        own.retain(|path| path.file_stem().is_some_and(|stem| !with_audio.contains(stem)));
        let mut listed = HashSet::new();
        let fixes = Fixes::load(self);
        let mut songs: Vec<Song> = audio
            .into_iter()
            .chain(own)
            .filter_map(|path| self.describe(path, &fixes))
            // The page names a song by its file, so a copy in a second folder is left out.
            .filter(|song| listed.insert(song.file.clone()))
            .collect();
        songs.sort_by_key(|s| s.name.to_lowercase());
        Ok(songs)
    }

    fn describe(&self, path: PathBuf, fixes: &Fixes) -> Option<Song> {
        let file = path.file_name()?.to_str()?.to_string();
        let has = |suffix| beside(&path, suffix).is_file();
        let cover = std::fs::read_to_string(beside(&path, COVER)).ok();
        let since = |time: std::time::SystemTime| time.duration_since(std::time::UNIX_EPOCH).ok();
        let modified = path.metadata().and_then(|m| m.modified()).ok().and_then(since);
        let tags = library::tags(&path);
        let marks = tags.unwrap_or_default();
        let video = video_of(&path);
        let fixed = fixes.song(&path).cloned();
        let fixed_cover = fixed.as_ref().and_then(|f| f.cover.clone());
        // Timings from before this was noted are the owner's, like the TTMLs.
        let synced_id = has(ENHANCED).then(|| crate::work::synced(&path).map_or_else(|| accounts::OWNER.into(), |s| s.by));
        let ttml_id = has(OWN).then(|| crate::work::author(&path));
        let name_of = |id: &Option<String>| id.as_ref().and_then(|id| self.accounts.public(id)).map(|p| p.said());
        Some(Song {
            synced_mine: false,
            ttml_mine: false,
            ttml_by: name_of(&ttml_id),
            source: crate::details::source_of(&path),
            synced_by: name_of(&synced_id),
            synced_id,
            ttml_id,
            video: video.as_ref().filter(|_| has(VIDEO)).and_then(|v| v.as_ref()).map(|v| v.offset),
            video_nudge: video.as_ref().and_then(|v| v.as_ref()).map_or(0.0, |v| v.nudge),
            video_checked: video.is_some(),
            explicit: fixed.as_ref().and_then(|f| f.explicit).unwrap_or(marks.explicit),
            ai: marks.ai,
            ai_from: marks.ai_from,
            tagged: tags.is_some_and(|t| !t.due(crate::player::youtube_labels(self, accounts::OWNER), self.sources.has_key())),
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            audio: is_audio(&path),
            lyrics: lyrics_of(&path).is_some(),
            aligned: has(ENHANCED),
            ttml: has(OWN),
            vocals: has(VOCALS),
            karaoke: has(INSTRUMENTAL),
            cover: if fixed_cover.is_some() {
                fixed_cover
            } else if has(PICTURE) {
                Some(format!("/api/songs/{}/art", percent(&file)))
            } else {
                cover.filter(|url| url.starts_with("https://"))
            },
            added: modified.map_or(0, |d| d.as_secs()),
            file,
            path,
            fixed,
        })
    }

    /// Moves a song and the files that belong to it into a folder of their own under `_removed`.
    fn remove(&self, file: &str) -> Result<(), Failure> {
        let song = self.song(file)?;
        let songs = self.songs().map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let name = song.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let home = song.parent().unwrap_or(&self.folder).to_path_buf();
        let mut moving = vec![file.to_string()];
        // Another audio file of the same name still needs the lyrics.
        if !songs.iter().any(|s| s.name == name && s.file != file) {
            moving.extend(library::suffixes().map(|s| format!("{name}{s}")));
        }
        moving.retain(|f| home.join(f).is_file());
        moving.dedup();
        let bin = self.folder.join(REMOVED);
        std::fs::create_dir_all(&bin).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let into = (0..1000)
            .map(|n| bin.join(format!("{now}-{n}")))
            .find(|dir| std::fs::create_dir(dir).is_ok())
            .ok_or_else(|| fail(StatusCode::INTERNAL_SERVER_ERROR, "Could not make a folder to move the song into."))?;
        for file in moving {
            std::fs::rename(home.join(&file), into.join(&file))
                .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not move {file}: {e}")))?;
        }
        // Only goes if nothing is left in it.
        if home != self.folder {
            let _ = std::fs::remove_dir(home);
        }
        Ok(())
    }
}

/// A file name as one part of a URL.
fn percent(name: &str) -> String {
    name.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Saves the picture inside an audio file, if it has one.
fn extract_picture(song: &Path, out: &Path) -> bool {
    let part = out.with_extension("part.jpg");
    let done = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-max_pixels", crate::audio::MOST_PIXELS, "-i"])
        .arg(song)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale='min(640,iw)':-2"])
        .arg(&part)
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    let kept = done && std::fs::rename(&part, out).is_ok();
    if !kept {
        let _ = std::fs::remove_file(&part);
    }
    kept
}

async fn songs(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<Song>>, Failure> {
    let mut songs = app.songs().map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    for song in &mut songs {
        song.synced_mine = song.synced_id.as_deref() == Some(&who.id);
        song.ttml_mine = song.ttml_id.as_deref() == Some(&who.id);
    }
    Ok(Json(songs))
}

async fn job(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(which): Query<crate::work::Which>) -> Response {
    // A sync running here is what the page is following, whatever else waits for the same song.
    if which.karaoke.is_none() {
        let job = app.job().clone();
        if which.song.as_deref() == Some(job.song.as_str()) && !job.karaoke && matches!(job.stage, "separating" | "finding" | "aligning") {
            return Json(job).into_response();
        }
    }
    match crate::work::view(&app, &who, &which) {
        Some(task) => Json(task).into_response(),
        None => Json(app.job().clone()).into_response(),
    }
}

async fn timing(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<Json<Vec<Vec<Word>>>, Failure> {
    let song = app.song(&file)?;
    let text = std::fs::read_to_string(beside(&song, ENHANCED))
        .map_err(|_| fail(StatusCode::NOT_FOUND, "This song has no word timings yet."))?;
    let line = |words: Vec<lrc::Word>| {
        words.into_iter().map(|w| Word { text: w.text, begin: w.begin, end: w.end }).collect()
    };
    Ok(Json(lrc::parse_enhanced(&text).into_iter().map(line).collect()))
}

async fn file(app: &App, song: &str, suffix: Option<&str>, request: Request) -> Result<Response, Failure> {
    let song = app.song(song)?;
    let path = suffix.map_or(song.clone(), |s| beside(&song, s));
    // Answers range requests, which seeking needs.
    match ServeFile::new(path).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

async fn audio(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    if !is_audio(Path::new(&song)) {
        return Err(fail(StatusCode::NOT_FOUND, "This song has no audio yet."));
    }
    file(&app, &song, None, request).await
}

/// Keeps a copy of a cover that is only known by its address. The page can't read the colours of another
/// site's picture, so it asks for it from here.
pub(crate) fn keep_picture(song: &Path) {
    let picture = beside(song, PICTURE);
    let url = std::fs::read_to_string(beside(song, COVER)).ok().filter(|url| url.starts_with("https://"));
    let Some(url) = url.filter(|_| !picture.is_file()) else { return };
    let Ok(response) = sources::agent().get(url.trim()).call() else { return };
    if response.status().as_u16() != 200 {
        return;
    }
    let Ok(bytes) = response.into_body().with_config().limit(10 * 1024 * 1024).read_to_vec() else { return };
    let part = picture.with_extension("part.jpg");
    if std::fs::write(&part, bytes).and_then(|()| std::fs::rename(&part, &picture)).is_err() {
        let _ = std::fs::remove_file(&part);
    }
}

#[derive(Deserialize)]
struct ArtSize {
    small: Option<String>,
}

async fn art(
    State(app): State<Arc<App>>,
    UrlPath(song): UrlPath<String>,
    Query(size): Query<ArtSize>,
    request: Request,
) -> Result<Response, Failure> {
    let path = app.song(&song)?;
    let small = size.small.is_some();
    let chosen = Fixes::load(&app).song(&path).and_then(|f| f.cover.clone());
    if let Some(picture) = chosen.and_then(|c| crate::details::cover_file(&app, &c)) {
        let bytes = std::fs::read(picture).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        return Ok(cached(request.headers(), "image/jpeg", Bytes::from(bytes), false));
    }
    let shrunk = blocking(move || {
        keep_picture(&path);
        Ok(small.then(|| thumbnail(&beside(&path, PICTURE))).flatten())
    })
    .await?;
    if let Some(bytes) = shrunk {
        return Ok(cached(request.headers(), "image/jpeg", bytes, false));
    }
    file(&app, &song, Some(PICTURE), request).await
}

/// Gets a cover for a song that has none: from inside its file, or else from the music server.
fn find_cover(app: &App, sources: &Sources, file: &str) -> Result<StatusCode, Failure> {
    let song = app.song(file)?;
    let kept = beside(&song, COVER);
    let picture = beside(&song, PICTURE);
    if kept.is_file() || picture.is_file() || (is_audio(&song) && extract_picture(&song, &picture)) {
        return Ok(StatusCode::NO_CONTENT);
    }
    let name = crate::details::shown_name(&Fixes::load(app), &song);
    let url = sources.find_cover(&name).map_err(upstream)?;
    let url = url.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No cover was found for this song."))?;
    std::fs::write(kept, url).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn cover(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(song): UrlPath<String>) -> Result<StatusCode, Failure> {
    blocking(move || find_cover(&app, &app.person(&who).sources, &song)).await
}

#[derive(Deserialize)]
struct Which {
    /// "own" or "made"
    source: Option<String>,
    lang: Option<String>,
}

fn language(code: &str) -> Result<String, Failure> {
    let code = code.to_uppercase();
    if library::is_language(&code) {
        Ok(code)
    } else {
        Err(fail(StatusCode::BAD_REQUEST, "That isn't a language code."))
    }
}

/// Timed lyrics as TTML, with translated lines when a language is asked for.
fn as_ttml(app: &App, file: &str, source: Source, lang: Option<&str>) -> Result<Response, Failure> {
    let song = app.song(file)?;
    let mut text = library::timed(&song, source)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "This song has no word timings yet."))?;
    if let Some(lang) = lang {
        let lang = language(lang)?;
        let saved = library::translations(&song).remove(&lang).unwrap_or_default();
        text = crate::ttml::translated(&text, &lang, &saved)
            .map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    }
    Ok(([(header::CONTENT_TYPE, "application/ttml+xml; charset=utf-8")], text).into_response())
}

async fn own_ttml(
    State(app): State<Arc<App>>,
    UrlPath(song): UrlPath<String>,
    Query(which): Query<Which>,
) -> Result<Response, Failure> {
    as_ttml(&app, &song, Source::Own, which.lang.as_deref())
}

/// The word timings made here, as TTML.
async fn made_ttml(
    State(app): State<Arc<App>>,
    UrlPath(song): UrlPath<String>,
    Query(which): Query<Which>,
) -> Result<Response, Failure> {
    as_ttml(&app, &song, Source::Made, which.lang.as_deref())
}

/* Moving covers. Which are on and the Spotify cookie are kept with the keys, outside the songs folder. */

fn allowed(app: &App, who: &Who) -> Allowed {
    let text = std::fs::read_to_string(app.accounts.home(&who.id).join("motion.json"));
    text.ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn cookie_file(app: &App, who: &Who) -> PathBuf {
    app.accounts.home(&who.id).join("spotify-cookie.txt")
}

fn keep_private(path: &Path, text: &str) -> Result<(), Failure> {
    let failed = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(failed)?;
    }
    crate::library::write_secret(&path, text).map_err(failed)
}

#[derive(Serialize)]
struct MotionSettings {
    #[serde(flatten)]
    allowed: Allowed,
    /// Only whether there is one: the cookie is never sent back.
    cookie: bool,
}

async fn motion_settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Json<MotionSettings> {
    Json(MotionSettings { allowed: allowed(&app, &who), cookie: cookie_file(&app, &who).is_file() })
}

async fn allow_motion(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Allowed>) -> Result<StatusCode, Failure> {
    let text = serde_json::to_string(&wanted).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    keep_private(&app.accounts.home(&who.id).join("motion.json"), &text)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Saves the Spotify cookie, or forgets it when nothing is sent.
async fn save_cookie(State(app): State<Arc<App>>, Extension(who): Extension<Who>, text: String) -> Result<StatusCode, Failure> {
    let cookie = text.trim().trim_start_matches("sp_dc=").trim_end_matches(';');
    let path = cookie_file(&app, &who);
    if cookie.is_empty() {
        let _ = std::fs::remove_file(path);
    } else if cookie.len() > 1000 || !cookie.bytes().all(|b| b.is_ascii_graphic() && b != b';' && b != b',') {
        return Err(fail(StatusCode::BAD_REQUEST, "Paste only the value of the sp_dc cookie."));
    } else {
        keep_private(&path, cookie)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct Motions {
    apple: bool,
    canvas: bool,
}

/// Which moving covers are saved for a song.
async fn motions(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<Json<Motions>, Failure> {
    let song = app.song(&file)?;
    let has = |kind: Kind| beside(&song, kind.suffix()).is_file();
    Ok(Json(Motions { apple: has(Kind::Apple), canvas: has(Kind::Canvas) }))
}

fn motion_kind(name: &str) -> Result<Kind, Failure> {
    Kind::parse(name).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such moving cover."))
}

async fn show_motion(
    State(app): State<Arc<App>>,
    UrlPath((song, kind)): UrlPath<(String, String)>,
    request: Request,
) -> Result<Response, Failure> {
    let suffix = motion_kind(&kind)?.suffix();
    file(&app, &song, Some(suffix), request).await
}

/// Tracks on Spotify that may be this song, to choose one to get the Canvas of.
async fn find_on_spotify(
    State(app): State<Arc<App>>, Extension(who): Extension<Who>,
    UrlPath(file): UrlPath<String>,
    typed: String,
) -> Result<Json<Vec<crate::motion::Match>>, Failure> {
    if !allowed(&app, &who).spotify {
        return Err(fail(StatusCode::FORBIDDEN, "Turn that on first."));
    }
    let song = app.song(&file)?;
    let cookie = std::fs::read_to_string(cookie_file(&app, &who)).ok();
    blocking(move || {
        crate::motion::search(&song, &typed, cookie.as_deref().map(str::trim))
            .map(Json)
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))
    })
    .await
}

async fn fetch_motion(
    State(app): State<Arc<App>>, Extension(who): Extension<Who>,
    UrlPath((file, kind)): UrlPath<(String, String)>,
    link: String,
) -> Result<StatusCode, Failure> {
    let kind = motion_kind(&kind)?;
    let on = allowed(&app, &who);
    if !(if kind == Kind::Apple { on.apple } else { on.spotify }) {
        return Err(fail(StatusCode::FORBIDDEN, "Turn that on first."));
    }
    let song = app.song(&file)?;
    let cookie = std::fs::read_to_string(cookie_file(&app, &who)).ok();
    blocking(move || {
        crate::motion::fetch(kind, &song, &link, cookie.as_deref().map(str::trim))
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The lyrics as they came, to time by hand.
async fn words(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<String, Failure> {
    let song = app.song(&file)?;
    let path = lyrics_of(&song).ok_or_else(|| fail(StatusCode::NOT_FOUND, "This song has no lyrics."))?;
    std::fs::read_to_string(path).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))
}

async fn set_tags(
    State(app): State<Arc<App>>,
    UrlPath(file): UrlPath<String>,
    Json(tags): Json<Tags>,
) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    let mut kept = library::tags(&song).unwrap_or_default();
    // Changing the AI mark settles it; changing only the explicit one leaves it to the services.
    if tags.ai != kept.ai {
        (kept.ai, kept.ai_hand, kept.ai_from) = (tags.ai, true, None);
    }
    kept.explicit = tags.explicit;
    kept.unanswered = false;
    library::save_tags(&song, kept).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    crate::details::forget_explicit(&app, &song)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Looks for a song's marks in its file, on the music server and, for the AI one, on Unison and
/// (when the owner asks for it) YouTube.
fn look_up_tags(app: &App, file: &str) -> Result<StatusCode, Failure> {
    let song = app.song(file)?;
    let ask_youtube = crate::player::youtube_labels(app, accounts::OWNER);
    let old = library::tags(&song);
    if old.is_some_and(|t| !t.due(ask_youtube, app.sources.has_key())) {
        return Ok(StatusCode::NO_CONTENT);
    }
    let in_file = old.is_none() && is_audio(&song) && library::file_says_explicit(&song);
    let name = crate::details::shown_name(&Fixes::load(app), &song);
    let mut tags = old.unwrap_or_default();
    tags.explicit |= in_file;
    let want_explicit = old.is_none() || tags.unanswered;
    let mut from = None;
    let mut unreachable = None;
    match app.sources.named(&name) {
        Ok(tracks) => {
            // A title can be out both clean and explicit; only say what every match says.
            let all = |pick: fn((bool, bool)) -> bool| !tracks.is_empty() && tracks.iter().all(|t| pick(t.marks()));
            if want_explicit {
                tags.explicit |= all(|m| m.0);
            }
            from = all(|m| m.1).then_some(crate::aimade::From::Undertow);
            tags.unanswered = false;
        }
        Err(e) => {
            tags.unanswered = want_explicit;
            // Without a key there is nothing to wait for.
            if !matches!(e, sources::Error::Key(_)) {
                unreachable = Some(e);
            }
        }
    }
    let mut complete = true;
    if !tags.ai_hand && !tags.ai {
        if from.is_none() {
            let source = crate::details::source_of(&song);
            let video = source.as_deref().and_then(|id| id.strip_prefix(youtube::PREFIX));
            let (artists, title) = name.split_once(" - ").unwrap_or(("", &name));
            let asked = crate::lyrics::Song { title: title.into(), artists: artists.into(), album: String::new(), duration: None };
            (from, complete) = crate::aimade::elsewhere(ask_youtube, video, &asked);
        }
        (tags.ai, tags.ai_from) = (from.is_some(), from);
    }
    // Left at nothing when a service couldn't be reached, so that it is asked again.
    tags.ai_asked = if complete && unreachable.is_none() { library::now() } else { 0 };
    tags.youtube_asked = ask_youtube;
    library::save_tags(&song, tags).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    match unreachable {
        Some(e) if !tags.ai => Err(upstream(e)),
        _ => Ok(StatusCode::NO_CONTENT),
    }
}

async fn find_tags(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>) -> Result<StatusCode, Failure> {
    blocking(move || look_up_tags(&app, &song)).await
}

#[derive(Serialize)]
struct Translated {
    text: String,
    translation: Option<String>,
}

/// The lines of a song's timed lyrics with their translation into one language.
fn lines_in(song: &Path, source: Source, lang: &str) -> Result<Vec<Translated>, Failure> {
    let text = library::timed(song, source)
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "Time this song's words first."))?;
    let bad = |e: anyhow::Error| fail(StatusCode::BAD_REQUEST, format!("{e:#}"));
    let saved = library::translations(song).remove(lang).unwrap_or_default();
    let found = crate::ttml::translations(&text, lang, &saved).map_err(bad)?;
    let lines = crate::ttml::parse(&text).map_err(bad)?;
    Ok(lines.iter().zip(found).map(|(line, translation)| Translated { text: line.text(), translation }).collect())
}

async fn translation(
    State(app): State<Arc<App>>,
    UrlPath((file, lang)): UrlPath<(String, String)>,
    Query(which): Query<Which>,
) -> Result<Json<Vec<Translated>>, Failure> {
    let song = app.song(&file)?;
    let source = Source::pick(&song, which.source.as_deref());
    lines_in(&song, source, &language(&lang)?).map(Json)
}

fn keep(song: &Path, lang: &str, pairs: impl IntoIterator<Item = (String, String)>) -> Result<(), Failure> {
    // A lock of its own: an import holds its one for as long as a download takes.
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = library::translations(song);
    let into = all.entry(lang.to_string()).or_default();
    for (line, translation) in pairs {
        // An empty one is kept, so a line cleared by hand stays clear.
        into.insert(line, translation.trim().to_string());
    }
    library::save_translations(song, &all).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// The languages a song already has a translation in.
async fn translated_into(
    State(app): State<Arc<App>>,
    UrlPath(file): UrlPath<String>,
    Query(which): Query<Which>,
) -> Result<Json<Vec<String>>, Failure> {
    let song = app.song(&file)?;
    let source = Source::pick(&song, which.source.as_deref());
    let mut codes: Vec<String> = library::translations(&song)
        .into_iter()
        .filter(|(_, lines)| lines.values().any(|t| !t.is_empty()))
        .map(|(code, _)| code)
        .collect();
    if let Some(text) = library::timed(&song, source) {
        codes.extend(crate::ttml::languages(&text).into_iter().map(|c| c.to_ascii_lowercase()));
    }
    codes.retain(|c| library::is_language(c));
    codes.sort();
    codes.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    Ok(Json(codes))
}

/// Saves translations typed by hand, one per line in order.
async fn edit_translation(
    State(app): State<Arc<App>>,
    UrlPath((file, lang)): UrlPath<(String, String)>,
    Query(which): Query<Which>,
    Json(typed): Json<Vec<String>>,
) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    let lang = language(&lang)?;
    let source = Source::pick(&song, which.source.as_deref());
    if typed.iter().any(|line| line.len() > crate::ttml::LONGEST_TRANSLATION) {
        return Err(fail(StatusCode::BAD_REQUEST, "A translated line is too long."));
    }
    let lines = lines_in(&song, source, &lang)?;
    if lines.len() != typed.len() {
        return Err(fail(StatusCode::CONFLICT, "The lyrics changed. Open them again."));
    }
    let changed = lines.into_iter().zip(typed).filter(|(l, new)| l.translation.as_deref().unwrap_or("") != new.trim());
    keep(&song, &lang, changed.map(|(l, new)| (l.text, new)))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Has DeepL translate the lines that have no translation yet. `?again=true` redoes all of them.
async fn translate(
    State(app): State<Arc<App>>, Extension(who): Extension<Who>,
    UrlPath((file, lang)): UrlPath<(String, String)>,
    Query(which): Query<Which>,
    Query(how): Query<Again>,
) -> Result<StatusCode, Failure> {
    blocking(move || {
        let song = app.song(&file)?;
        let lang = language(&lang)?;
        let source = Source::pick(&song, which.source.as_deref());
        let mut wanted: Vec<String> = vec![];
        let mut listed = HashSet::new();
        for line in lines_in(&song, source, &lang)? {
            if (how.again || line.translation.is_none()) && listed.insert(line.text.clone()) {
                wanted.push(line.text);
            }
        }
        if wanted.is_empty() {
            return Ok(StatusCode::NO_CONTENT);
        }
        let done = app.person(&who).translator.translate(&wanted, &lang).map_err(upstream)?;
        keep(&song, &lang, wanted.into_iter().zip(done))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

#[derive(Deserialize)]
struct Again {
    #[serde(default)]
    again: bool,
}

async fn languages(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<crate::deepl::Language>>, Failure> {
    blocking(move || app.person(&who).translator.languages().map(Json).map_err(upstream)).await
}

async fn save_deepl_key(State(app): State<Arc<App>>, Extension(who): Extension<Who>, key: String) -> Result<StatusCode, Failure> {
    let path = &app.person(&who).translator.deepl.key_file;
    let folder = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder)
        .and_then(|()| crate::library::write_secret(&path, key.trim()))
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct Shown {
    #[serde(flatten)]
    settings: Settings,
    /// Whether a DeepL key is saved. The key itself is never sent back.
    deepl_key: bool,
}

async fn settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Shown>, Failure> {
    blocking(move || {
        let translator = app.person(&who).translator;
        Ok(Json(Shown { deepl_key: translator.deepl.key_file.is_file(), settings: translator.settings() }))
    })
    .await
}

/// Asked apart from the settings: where Ollama isn't running, finding that out takes seconds, and
/// no menu should wait for it.
async fn ollama_models(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<String>>, Failure> {
    blocking(move || {
        let translator = app.person(&who).translator;
        Ok(Json(translator.models(&translator.settings().ollama_url)))
    })
    .await
}

async fn save_settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Settings>) -> Result<StatusCode, Failure> {
    app.person(&who).translator.save(&wanted).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize)]
struct Share {
    /// Where other devices open this page, or null when the network is off.
    page: Option<String>,
    /// Where other apps find the API.
    url: Option<String>,
    key: Option<String>,
}

/// This computer's address on the home network. Connecting a UDP socket sends nothing.
fn network_address() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", 0)).ok()?;
    socket.connect(("192.0.2.1", 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

impl App {
    /// Where other devices open this page, when the network is on. For links sent to people.
    pub(crate) fn page_address(&self, headers: &HeaderMap) -> Option<String> {
        if let Some(public) = self.accounts.public_url() {
            return Some(public);
        }
        let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
        // Opened by any other name than this computer's own, the page's address will do.
        let (name, port) = host.rsplit_once(':')?;
        if self.shared.is_none() || !matches!(name, "127.0.0.1" | "localhost") {
            return None;
        }
        Some(format!("http://{}:{port}", network_address()?))
    }
}

/// Only the page on this computer can ask for the key.
async fn share(State(app): State<Arc<App>>, headers: HeaderMap, Extension(who): Extension<Who>) -> Result<Json<Share>, Failure> {
    who.only_owner()?;
    let Some(port) = app.shared else { return Ok(Json(Share { page: None, url: None, key: None })) };
    let key = crate::api::key(&api_key_file(&app)).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let address = network_address().map_or_else(|| "this-computer".into(), |a| a.to_string());
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let page = host.rsplit_once(':').map_or("8317", |(_, port)| port);
    let page = Some(format!("http://{address}:{page}"));
    Ok(Json(Share { page, url: Some(format!("http://{address}:{port}")), key: Some(key) }))
}

fn api_key_file(app: &App) -> PathBuf {
    app.sources.key_file.with_file_name("api-key.txt")
}

async fn remove(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(file): UrlPath<String>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    {
        let job = app.job();
        if matches!(job.stage, "separating" | "finding" | "aligning") && job.song == file {
            return Err(fail(StatusCode::CONFLICT, "Wait until this song is timed."));
        }
    }
    {
        let redo = app.redo();
        if redo.running && redo.file == file {
            return Err(fail(StatusCode::CONFLICT, "Wait until this song's vocals are separated."));
        }
    }
    app.remove(&file)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn vocals(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    file(&app, &song, Some(VOCALS), request).await
}

#[derive(Deserialize)]
struct InKey {
    /// Semitones up, or down if negative.
    #[serde(default)]
    key: i8,
}

async fn instrumental(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, Query(in_key): Query<InKey>, request: Request) -> Result<Response, Failure> {
    if in_key.key == 0 {
        return file(&app, &song, Some(INSTRUMENTAL), request).await;
    }
    let track = beside(&app.song(&song)?, INSTRUMENTAL);
    let moved = blocking(move || crate::key::shifted(&track, in_key.key).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))).await?;
    match ServeFile::new(moved).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

#[derive(Serialize)]
struct Tune {
    step: f64,
    notes: Vec<u16>,
}

/// The notes of the song's vocals, which the page scores a singer against. The singing itself
/// stays in their browser.
async fn tune(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>) -> Result<Json<Tune>, Failure> {
    let kept = beside(&app.song(&song)?, VOCALS);
    if !kept.is_file() {
        return Err(fail(StatusCode::NOT_FOUND, "This song has no separated vocals to score against."));
    }
    // One at a time: each takes the whole song into memory.
    static READING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _held = READING.lock().await;
    blocking(move || {
        let vocals = crate::audio::read_mono(&kept).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        Ok(Json(Tune { step: crate::pitch::STEP, notes: crate::pitch::track(&vocals) }))
    })
    .await
}

/// Gets the song's karaoke track ready. 204 when it is; 202 when the vocals have to be separated first,
/// which /api/job follows.
async fn karaoke(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(file): UrlPath<String>) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    if !is_audio(&song) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add the song's audio first."));
    }
    let kept = beside(&song, VOCALS);
    let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    // Vocals already kept only need taking out of the song, which is quick enough to wait for.
    if time(&kept).is_some() && time(&kept) > time(&song) {
        return blocking(move || {
            pipeline::instrumental(&song, &kept, &app.models, &|_| {})
                .map(|()| StatusCode::NO_CONTENT)
                .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))
        })
        .await;
    }
    crate::work::request(&app, &who, file, song, AiKind::Karaoke)?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Serialize)]
struct RedoState {
    #[serde(flatten)]
    redo: Redo,
    /// Songs with vocals, and those of them not yet separated in stereo.
    songs: usize,
    old: usize,
}

async fn redo_state(State(app): State<Arc<App>>) -> Result<Json<RedoState>, Failure> {
    let (all, old) = app.separated()?;
    let redo = app.redo().clone();
    Ok(Json(RedoState { redo, songs: all.len(), old }))
}

/// Separates the vocals of every song again, one at a time. Songs already done in stereo are passed over,
/// so a run that was stopped carries on where it left off. Lyrics and timing are not touched.
async fn redo_vocals(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    if !app.accounts.server_ai() {
        return Err(fail(StatusCode::CONFLICT, "Processing on this computer is switched off."));
    }
    let (all, _) = app.separated()?;
    let songs: Vec<PathBuf> = all.into_iter().filter(|song| !pipeline::in_stereo(song)).collect();
    if songs.is_empty() {
        return Ok(StatusCode::NO_CONTENT);
    }
    {
        let job = app.job();
        app.not_redoing()?;
        if matches!(job.stage, "separating" | "finding" | "aligning") {
            return Err(fail(StatusCode::CONFLICT, format!("Still working on {}.", job.song)));
        }
        *app.redo() = Redo { running: true, total: songs.len(), ..Redo::default() };
    }
    std::thread::spawn(move || {
        for song in songs {
            let name = song.file_name().unwrap_or_default().to_string_lossy().into_owned();
            {
                let mut redo = app.redo();
                if redo.stopping {
                    break;
                }
                (redo.file, redo.piece, redo.pieces) = (name.clone(), 0, 0);
            }
            let report = |done, all| {
                let mut redo = app.redo();
                (redo.piece, redo.pieces) = (done, all);
                !redo.stopping
            };
            let steps = crate::log::Steps::new(format!("Redoing the vocals of \"{name}\""));
            steps.at("separating the vocals");
            let run = || pipeline::separate_again(&song, &beside(&song, VOCALS), &app.models, &report);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
            match &result {
                Ok(Ok(_)) => steps.end("done"),
                Ok(Err(e)) => steps.end(&format!("stopped: {e:#}")),
                Err(_) => steps.end("crashed"),
            }
            let mut redo = app.redo();
            match result {
                Ok(Ok(_)) => redo.done += 1,
                Ok(Err(_)) if redo.stopping => break,
                Ok(Err(e)) => redo.failed.push(format!("{name}: {e:#}")),
                Err(_) => redo.failed.push(format!("{name}: separating crashed")),
            }
        }
        let mut redo = app.redo();
        redo.running = false;
        redo.file.clear();
    });
    Ok(StatusCode::ACCEPTED)
}

async fn stop_redo(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let mut redo = app.redo();
    redo.stopping = redo.running;
    Ok(StatusCode::NO_CONTENT)
}

async fn enhanced(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    file(&app, &song, Some(ENHANCED), request).await
}

/// What was found when a video was last looked for: None when never, Some(None) when nothing fit.
fn video_of(song: &Path) -> Option<Option<Video>> {
    serde_json::from_str(&std::fs::read_to_string(beside(song, VIDEO_INFO)).ok()?).ok()
}

pub(crate) fn keep_video(song: &Path, video: Option<&Video>) -> Result<(), Failure> {
    let text = serde_json::to_string(&video).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    std::fs::write(beside(song, VIDEO_INFO), text)
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save that: {e}")))
}

#[derive(Serialize)]
struct Looked {
    found: bool,
    note: Option<&'static str>,
}

const OUT_OF_STEP: &str = "Its sound doesn't match this song, so it may be out of step.";

#[derive(Serialize)]
struct Linked {
    set: bool,
}

/// Whether an addon link is saved. The link itself never goes back to a browser.
async fn eclipse_link(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Linked>, Failure> {
    who.only_owner()?;
    Ok(Json(Linked { set: crate::eclipse::saved(&app.sources.key_file).is_some() }))
}

async fn save_eclipse_link(State(app): State<Arc<App>>, Extension(who): Extension<Who>, link: String) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    crate::eclipse::save(&app.sources.key_file, &link).map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Looks for the song's music video, or takes the one at the link sent.
fn fetch_video(app: &App, file: &str, link: &str) -> Result<Looked, Failure> {
    let song = app.song(file)?;
    if !is_audio(&song) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add the song's audio first."));
    }
    let chosen = match link.trim() {
        "" => None,
        link => Some(video::id_of(link).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That isn't a YouTube video link."))?),
    };
    let _one = app.watching.lock().unwrap_or_else(|e| e.into_inner());
    let to = beside(&song, VIDEO);
    let failed = |e: anyhow::Error| {
        let said = format!("{e:#}");
        let restricted = said.contains("confirm your age");
        fail(StatusCode::BAD_GATEWAY, if restricted { "YouTube age-restricts this video, so AlignLyrics can't get it.".into() } else { said })
    };
    let progress = || app.progress.lock().unwrap_or_else(|e| e.into_inner());
    let report = |step| *progress() = Some((file.to_string(), step));
    let Some(id) = chosen else {
        // Another tab may have found it while this one waited its turn.
        if let Some(known) = video_of(&song) {
            return Ok(Looked { found: known.is_some() && to.is_file(), note: None });
        }
        let name = crate::details::shown_name(&Fixes::load(app), &song);
        let found = video::get(crate::eclipse::saved(&app.sources.key_file).as_ref(), None, &name, &song, &to, &report);
        *progress() = None;
        let found = found.map_err(failed)?;
        let note = found.as_ref().is_some_and(|(_, matched)| !matched).then_some(OUT_OF_STEP);
        let found = found.map(|(video, _)| video);
        keep_video(&song, found.as_ref())?;
        return Ok(Looked { found: found.is_some(), note });
    };
    let taken = video::take(&id, &song, &to, &report);
    *progress() = None;
    let (video, matched) = taken.map_err(failed)?;
    keep_video(&song, Some(&video))?;
    let note = (!matched).then_some(OUT_OF_STEP);
    Ok(Looked { found: true, note })
}

async fn find_video(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, link: String) -> Result<Json<Looked>, Failure> {
    blocking(move || fetch_video(&app, &song, &link).map(Json)).await
}

async fn video_progress(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>) -> Json<Step> {
    let waiting = |text: &str| Step { text: text.to_string(), percent: None };
    Json(match app.progress.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        Some((file, step)) if *file == song => step.clone(),
        Some(_) => waiting("Waiting for another song's video to finish"),
        None => waiting("Starting"),
    })
}

async fn show_video(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    let mut response = file(&app, &song, Some(VIDEO), request).await?;
    // Another video takes the same address, so the browser asks whether its copy is still the one.
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    Ok(response)
}

/// Keeps the user's own correction to where the song starts in its video.
async fn nudge_video(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>, seconds: String) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    let seconds = seconds.trim().parse::<f64>().ok().filter(|s| s.abs() <= 600.0);
    let seconds = seconds.ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That isn't a number of seconds."))?;
    let mut video = video_of(&song).flatten().ok_or_else(|| fail(StatusCode::NOT_FOUND, "This song has no video."))?;
    video.nudge = seconds;
    keep_video(&song, Some(&video))?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes the video and remembers that this song has none, so it isn't fetched again.
async fn drop_video(State(app): State<Arc<App>>, UrlPath(file): UrlPath<String>) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    keep_video(&song, None)?;
    let _ = std::fs::remove_file(beside(&song, VIDEO));
    Ok(StatusCode::NO_CONTENT)
}

async fn align(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(file): UrlPath<String>) -> Result<StatusCode, Failure> {
    let song = app.song(&file)?;
    if !is_audio(&song) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add the song's audio first."));
    }
    if lyrics_of(&song).is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "Add the song's lyrics first."));
    }
    crate::work::request(&app, &who, file, song, AiKind::Sync)?;
    Ok(StatusCode::ACCEPTED)
}

impl App {
    /// Whether this computer has no AI work of its own going on.
    pub(crate) fn server_free(&self) -> bool {
        !matches!(self.job().stage, "separating" | "finding" | "aligning") && !self.redo().running
    }

    /// The song this computer is separating now.
    pub(crate) fn separating_here(&self) -> Option<String> {
        let job = self.job();
        (job.stage == "separating").then(|| job.song.clone())
    }

    /// Does a task on this computer, charging for it now.
    pub(crate) fn run_here(self: &Arc<Self>, who: &Who, file: String, song: PathBuf, kind: AiKind) -> Result<(), Failure> {
        let app = self.clone();
        let asker = who.id.clone();
        let charge;
        {
            let mut job = app.job();
            app.not_redoing()?;
            if matches!(job.stage, "separating" | "finding" | "aligning") {
                return Err(fail(StatusCode::CONFLICT, format!("Still working on {}.", job.song)));
            }
            charge = app.accounts.charge(who, kind.work())?;
            *job = Job { song: file, stage: "separating", karaoke: kind == AiKind::Karaoke, ..Job::default() };
        }
        let by = app.accounts.public(&asker).map_or_else(|| "someone".to_string(), |p| p.said());
        let what = format!("{} of \"{}\"", if kind == AiKind::Karaoke { "Karaoke" } else { "Sync" }, app.job().song);
        crate::say!("{what}: asked for by {by}, running on {}", crate::gpu::name());
        std::thread::spawn(move || {
            let steps = crate::log::Steps::new(what);
            let report = |progress| {
                steps.follow(&progress);
                let mut job = app.job();
                match progress {
                    Progress::Separating(done, total) => (job.stage, job.done, job.total) = ("separating", done, total),
                    Progress::FindingLines(done, total) => (job.stage, job.done, job.total) = ("finding", done, total),
                    Progress::Aligning(done, total) => (job.stage, job.done, job.total) = ("aligning", done, total),
                    Progress::Note(note) => job.notes.push(note),
                }
            };
            let run = || match kind {
                AiKind::Karaoke => pipeline::instrumental(&song, &beside(&song, VOCALS), &app.models, &report),
                AiKind::Sync => {
                    let lyrics = lyrics_of(&song).context("The lyrics are gone.")?;
                    pipeline::run(&song, &lyrics, &app.models, &beside(&song, ENHANCED), false, &report).map(|_| ())
                }
            };
            let started = std::time::Instant::now();
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run));
            if let Ok(Ok(())) = result {
                app.accounts.shared_work(crate::accounts::OWNER, &asker, started.elapsed());
                if kind == AiKind::Sync {
                    crate::work::mark(&song, &asker);
                }
                // Credits not kept here go back when `charge` is dropped.
                if let Some(charge) = &charge {
                    charge.keep();
                }
            }
            match &result {
                Ok(Ok(())) => steps.end("done"),
                Ok(Err(e)) => steps.end(&format!("failed: {e:#}")),
                Err(_) => steps.end("crashed"),
            }
            let mut job = app.job();
            match result {
                Ok(Ok(())) => job.stage = "done",
                Ok(Err(e)) => (job.stage, job.error) = ("failed", Some(format!("{e:#}"))),
                Err(_) => (job.stage, job.error) = ("failed", Some("The work crashed. See the console window.".into())),
            }
        });
        Ok(())
    }
}

/// Runs work that waits on the network away from the threads that serve the page.
pub(crate) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Failure> + Send + 'static) -> Result<T, Failure> {
    let failed = |_| fail(StatusCode::INTERNAL_SERVER_ERROR, "That crashed. See the console window.");
    tokio::task::spawn_blocking(work).await.map_err(failed)?
}

/// 428 tells the page to ask for a key.
fn upstream(error: sources::Error) -> Failure {
    let status = match error {
        sources::Error::Key(_) => StatusCode::PRECONDITION_REQUIRED,
        sources::Error::Other(_) => StatusCode::BAD_GATEWAY,
    };
    fail(status, error)
}

fn youtube_failed(error: anyhow::Error) -> Failure {
    fail(StatusCode::BAD_GATEWAY, format!("{error:#}"))
}

#[derive(Deserialize)]
struct Search {
    q: String,
}

async fn search(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(search): Query<Search>) -> Result<Json<Vec<Found>>, Failure> {
    blocking(move || {
        if !youtube::is_link(&search.q) {
            return app.person(&who).sources.search(&search.q).map(Json).map_err(upstream);
        }
        // A link is the one song it points at.
        let id = video::id_of(&search.q)
            .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "Paste the link to one song, not a playlist or channel."))?;
        let track = youtube::track(&id).map_err(youtube_failed)?;
        Ok(Json(vec![Found::from(track)]))
    })
    .await
}

async fn save_key(State(app): State<Arc<App>>, Extension(who): Extension<Who>, key: String) -> Result<StatusCode, Failure> {
    let key = key.trim();
    if key.is_empty() || key.len() > 500 || !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(fail(StatusCode::BAD_REQUEST, "That doesn't look like an API key."));
    }
    app.person(&who).sources.save_key(key).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Import {
    id: String,
}

#[derive(Serialize)]
struct Imported {
    file: String,
    notes: Vec<String>,
    /// Whether this request downloaded it, told while nobody else could add it.
    #[serde(skip)]
    new: bool,
}

/// Downloads a search result into the folder, then looks for its lyrics.
fn fetch_song(app: &App, sources: &Sources, id: &str) -> Result<Imported, Failure> {
    let _one = app.importing.lock().unwrap_or_else(|e| e.into_inner());
    let link = match id.strip_prefix(youtube::PREFIX) {
        Some(id) => Some(video::id_of(id).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That isn't a YouTube video."))?),
        None => None,
    };
    let mut track = match &link {
        Some(id) => youtube::track(id).map_err(youtube_failed)?,
        None => sources.track(id).map_err(upstream)?,
    };
    let fixes = Fixes::load(app);
    let fix = fixes.get(id);
    if let Some(fix) = fix {
        track.correct(fix);
    }
    let stem = track.file_stem();
    let mut notes = vec![];
    let songs = app.songs().map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let same = |name: &str| name.to_lowercase() == stem.to_lowercase();
    let kept = |song: &Song| song.source.as_deref() == Some(id) || same(&song.name);
    let mut new = false;
    let (file, song) = match songs.into_iter().find(|song| song.audio && kept(song)) {
        Some(song) => {
            notes.push("That song is already in the folder.".to_string());
            (song.file, song.path)
        }
        None => {
            let home = app.home(&stem);
            std::fs::create_dir_all(&home).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
            let downloaded = match &link {
                Some(id) => youtube::download(id, &home, &stem).map_err(youtube_failed),
                None => sources.download(id, &home, &stem).map_err(upstream),
            };
            // Leaves no empty folder behind when the download fails.
            let _ = std::fs::remove_dir(&home);
            let file = downloaded?;
            new = true;
            let song = home.join(&file);
            app.tidy();
            (file, song)
        }
    };
    let _ = std::fs::write(beside(&song, crate::details::SOURCE), id);
    // The server's word on the song, kept unless the user has already marked it.
    if link.is_none() && library::tags(&song).is_none() {
        let (explicit, ai) = track.marks();
        if let Err(e) = library::save_tags(&song, Tags { explicit, ai, ai_from: ai.then_some(crate::aimade::From::Undertow), ..Tags::default() }) {
            crate::say!("{e:#}");
        }
    }
    match track.cover(640) {
        // YouTube's picture is wide, so it is cut square and kept as a file.
        Some(url) if link.is_some() => {
            let picture = beside(&song, PICTURE);
            if !picture.is_file() && !beside(&song, COVER).is_file() {
                // A song without a picture is still a song.
                if let Err(e) = youtube::keep_cover(&url, &picture) {
                    crate::say!("No cover from YouTube: {e:#}");
                }
            }
        }
        Some(url) => {
            let kept = std::fs::File::create_new(beside(&song, COVER));
            // A song without a picture is still a song.
            let _ = kept.and_then(|mut file| std::io::Write::write_all(&mut file, url.as_bytes()));
        }
        None => {}
    }
    if beside(&song, OWN).is_file() {
        notes.push("Using your TTML for this song.".to_string());
        return Ok(Imported { file, notes, new });
    }
    if lyrics_of(&song).is_some() {
        return Ok(Imported { file, notes, new });
    }
    let (lyrics, more) = sources.lyrics(&track);
    match lyrics {
        Some(lyrics) => {
            let path = beside(&song, if lyrics.synced { ".lrc" } else { ".txt" });
            let written = std::fs::File::create_new(&path)
                .and_then(|mut file| std::io::Write::write_all(&mut file, lyrics.text.as_bytes()));
            written.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save the lyrics: {e}")))?;
            let kind = if lyrics.synced { "line-synced" } else { "plain" };
            notes.push(format!("Found {kind} lyrics on {}.", lyrics.from));
        }
        None => {
            notes.extend(more);
            notes.push("No lyrics found. Paste them to time this song.".to_string());
        }
    }
    Ok(Imported { file, notes, new })
}

async fn import(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Import>) -> Result<Json<Imported>, Failure> {
    // Each account's wait their turn here, where waiting holds no thread the others need.
    static TURNS: std::sync::Mutex<BTreeMap<String, Arc<tokio::sync::Mutex<()>>>> = std::sync::Mutex::new(BTreeMap::new());
    let turn = TURNS.lock().unwrap_or_else(|e| e.into_inner()).entry(who.id.clone()).or_default().clone();
    let turn = turn.lock_owned().await;
    // Who pays is settled now: a bot removed while this waits still counts against its manager.
    let payer = app.accounts.payer(&who.id);
    blocking(move || {
        let _turn = turn;
        crate::work::has_room(&app, &who)?;
        let mut got = fetch_song(&app, &app.person(&who).sources, &wanted.id)?;
        if payer != accounts::OWNER && got.new {
            got.file = crate::work::shrink(&app, &payer, &got.file)?;
        }
        Ok(Json(got))
    })
    .await
}

#[derive(Deserialize)]
struct Upload {
    /// Lets a new TTML take the place of the old one, which is kept under another name.
    #[serde(default)]
    replace: bool,
}

/// Adds a song or its lyrics to the folder. Only the user's own TTML can be replaced, and the old one is kept.
async fn upload(
    State(app): State<Arc<App>>,
    UrlPath(name): UrlPath<String>,
    Query(how): Query<Upload>,
    Extension(who): Extension<Who>,
    body: Bytes,
) -> Result<StatusCode, Failure> {
    let path = Path::new(&name);
    let plain = path.file_name().is_some_and(|f| f == name.as_str()) && !name.contains(['/', '\\', ':']);
    let own = has_extension(path, "ttml");
    let is_lyrics = own || has_extension(path, "lrc") || has_extension(path, "txt");
    if !plain || !(is_lyrics || is_audio(path)) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add an audio file, or lyrics as .ttml, .lrc or .txt."));
    }
    // A name ending like one of the files kept beside a song would be taken for it.
    if name.to_lowercase().ends_with(crate::library::ENHANCED) {
        return Err(fail(StatusCode::BAD_REQUEST, "Add lyrics as .ttml, .lrc or .txt."));
    }
    if is_lyrics && body.len() > crate::lrc::MOST_TEXT {
        return Err(fail(StatusCode::PAYLOAD_TOO_LARGE, "Those lyrics are too big to be a song's."));
    }
    if own && !std::str::from_utf8(&body).is_ok_and(|text| text.contains("<tt")) {
        return Err(fail(StatusCode::BAD_REQUEST, "That file isn't TTML."));
    }
    // Held until the file is counted, so uploads side by side can't all fit in the same room.
    static ADDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _adding = is_audio(path).then(|| ADDING.lock().unwrap_or_else(|e| e.into_inner()));
    if is_audio(path) {
        crate::work::may_add(&app, &who, path, &body)?;
    }
    // Always saved in lower case, so the song is found on every file system.
    let failed = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
    // Loose songs are filed first, so a file of the same name is found where it now is.
    app.tidy();
    let home = app.home(&path.file_stem().unwrap_or_default().to_string_lossy());
    std::fs::create_dir_all(&home).map_err(failed)?;
    let target = if own { home.join(path.with_extension("ttml")) } else { home.join(&name) };
    if own && how.replace && target.is_file() {
        let old = (1..100)
            .map(|n| PathBuf::from(format!("{}.old{n}", target.display())))
            .find(|old| !old.exists())
            .ok_or_else(|| fail(StatusCode::CONFLICT, "Too many old copies of this TTML are kept."))?;
        std::fs::rename(&target, old).map_err(failed)?;
    }
    let mut file = std::fs::File::create_new(&target).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => fail(StatusCode::CONFLICT, format!("{name} is already in the folder.")),
        _ => failed(e),
    })?;
    std::io::Write::write_all(&mut file, &body).map_err(failed)?;
    if own {
        crate::work::wrote(&target, &who.id);
    }
    if is_audio(&target) {
        crate::work::added(&app, &who, &target);
    }
    Ok(StatusCode::CREATED)
}

/// An address of this computer or of a home network: nothing out on the internet.
pub(crate) fn is_home(address: IpAddr) -> bool {
    match address.to_canonical() {
        // 100.64.0.0/10 is what VPNs such as Tailscale hand out.
        IpAddr::V4(a) => {
            a.is_loopback() || a.is_private() || a.is_link_local() || (a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64)
        }
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

/// Whether the page was asked for by a name that can only mean this computer. A website's own
/// name pointed at this computer (DNS rebinding) is refused.
pub(crate) fn is_ours(host: &str, on_network: bool) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    };
    if matches!(name, "127.0.0.1" | "localhost") {
        return true;
    }
    if !on_network {
        return false;
    }
    let address = name.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>();
    // Linux doesn't hand HOSTNAME to programs, so the file it comes from is read.
    let computer = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::fs::read_to_string("/etc/hostname"))
        .unwrap_or_default();
    let computer = computer.trim();
    let named = !computer.is_empty()
        && (name.eq_ignore_ascii_case(computer) || name.eq_ignore_ascii_case(&format!("{computer}.local")));
    named || address.is_ok_and(is_home)
}

/// Headers a proxy or tunnel adds. Having one only ever makes a request count for less.
pub(crate) const FORWARDED: [&str; 6] = ["cf-connecting-ip", "cf-ray", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "forwarded"];

/// Marks the sign-in cookie so the browser never sends it unencrypted.
fn only_over_https(headers: &mut HeaderMap) {
    let cookies: Vec<HeaderValue> = headers.get_all(header::SET_COOKIE).iter().cloned().collect();
    headers.remove(header::SET_COOKIE);
    for cookie in cookies {
        let marked = cookie.to_str().ok().filter(|c| c.starts_with(accounts::COOKIE)).and_then(|c| HeaderValue::from_str(&format!("{c}; Secure")).ok());
        headers.append(header::SET_COOKIE, marked.unwrap_or(cookie));
    }
}

/// Keeps other websites open in a browser from reading the folder or starting work here, and, when
/// the page is on the network, keeps out anything that isn't on the home network.
async fn guard(State(app): State<Arc<App>>, headers: HeaderMap, method: Method, mut request: Request, next: Next) -> Response {
    let text = |name| headers.get(name).and_then(|v: &header::HeaderValue| v.to_str().ok());
    let host = text(header::HOST).unwrap_or_default();
    // Through a tunnel: asked for by the public address, or passed on by something that says so.
    let public = app.accounts.public_url();
    let by_public = public.as_deref().and_then(|u| u.split_once("://")).is_some_and(|(_, h)| host.eq_ignore_ascii_case(h));
    let outside = by_public || FORWARDED.iter().any(|name| headers.contains_key(*name));
    // A bot's key, which a browser never adds by itself, so there is no other website to keep out.
    let key = text(header::AUTHORIZATION).and_then(|v| v.strip_prefix("Bearer ")).filter(|k| k.starts_with(accounts::bots::KEY));
    // The public API is there for other websites to read.
    let anyones = method == Method::GET && crate::public::is_api(request.uri().path());
    let same_origin = key.is_some() || anyones || match text(header::ORIGIN) {
        Some(origin) => origin.strip_prefix("http://") == Some(host) || outside && origin.strip_prefix("https://") == Some(host),
        None => method == Method::GET || method == Method::HEAD,
    };
    // Absent only in tests, which call the router without a connection.
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    if !(by_public || is_ours(host, app.shared.is_some())) || !same_origin || !peer.is_none_or(is_home) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let secure = public.as_deref().is_some_and(|u| u.starts_with("https://"));
    // The password and cookie must not cross the internet in the clear.
    if by_public && secure && text(HeaderName::from_static("x-forwarded-proto")) == Some("http") {
        let to = format!("{}{}", public.unwrap_or_default(), request.uri().path_and_query().map_or("/", |p| p.as_str()));
        return Redirect::permanent(&to).into_response();
    }
    // A tunnel's visitors are not on this computer, or on the machine the tunnel runs on.
    let peer = if outside {
        let local = peer.is_none_or(|p| p.to_canonical().is_loopback());
        // The visitor's address is believed only from a tunnel running here, or the one the owner named.
        let named = app.accounts.tunnel().is_some_and(|t| peer.is_some_and(|p| p.to_canonical() == t));
        let told = text(HeaderName::from_static("cf-connecting-ip")).and_then(|v| v.parse::<IpAddr>().ok());
        // A proxy at home that says nothing is not its visitor, who is out on the internet.
        let seen = told.filter(|t| (local || named) && !t.to_canonical().is_loopback()).or(peer.filter(|p| !local && !is_home(*p)));
        let seen = seen.unwrap_or(IpAddr::from([192, 0, 2, 1]));
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(seen, 0)));
        Some(seen)
    } else {
        peer
    };
    let path = request.uri().path().to_string();
    // With a bot's key it is the bot asking, whatever cookies came too.
    let bot = match key.map(|key| app.accounts.bot_of(key)) {
        None => None,
        Some(None) => return (StatusCode::UNAUTHORIZED, "That bot key doesn't work.").into_response(),
        Some(Some(bot)) if !accounts::bots::may(&method, &path, &bot.uses) => {
            return (StatusCode::FORBIDDEN, "This bot isn't made for that.").into_response();
        }
        Some(Some(bot)) => Some(bot.who),
    };
    // The hidden browser that draws a video can't sign in. It is given a pass for that one video,
    // which only works from this computer, and acts as whoever asked for the video.
    let here = peer.is_none_or(|p| p.to_canonical().is_loopback());
    let query = request.uri().query().unwrap_or_default();
    let brought = query.split('&').find_map(|p| p.strip_prefix("pass=")).filter(|_| path == "/").map(String::from);
    let pass = brought.clone().or_else(|| accounts::cookie_of(&headers, exports::PASS));
    let filming = pass.filter(|_| here).and_then(|pass| exports::account_of(&pass).map(|id| (pass, id)));
    // A lending computer's key opens only what taking work needs.
    let computer = (path.starts_with("/api/work/") || path.starts_with("/api/helper/models"))
        .then(|| accounts::cookie_of(&headers, accounts::computers::DEVICE))
        .flatten()
        .and_then(|token| app.accounts.computer_of(&token));
    let who = match (&filming, &computer) {
        _ if bot.is_some() => bot,
        (Some((_, id)), _) => Some(Who { id: id.clone(), role: accounts::Role::User }),
        (None, Some(computer)) => Some(Who { id: computer.account.clone(), role: accounts::Role::User }),
        (None, None) => accounts::session_of(&headers).and_then(|token| app.accounts.who(&token)),
    };
    if let Some(computer) = computer {
        request.extensions_mut().insert(computer);
    }
    if !accounts::open_to_all(&path) {
        let admin = who.as_ref().is_some_and(|w| w.role == accounts::Role::Admin);
        // The admin manages accounts and nothing else.
        let barred = admin && !path.starts_with("/api/account/") && !path.starts_with("/api/admin/");
        if who.is_none() || barred {
            return match () {
                // A stranger from the internet is told what this is first.
                () if path == "/" && outside && who.is_none() && crate::public::on(&app) => Redirect::to("/about").into_response(),
                () if path == "/" => Redirect::to("/accounts").into_response(),
                () if barred => (StatusCode::FORBIDDEN, "The admin account only manages accounts.").into_response(),
                () => (StatusCode::UNAUTHORIZED, [("x-sign-in", "1")], "Sign in again.").into_response(),
            };
        }
    }
    if let Some(who) = &who {
        request.extensions_mut().insert(who.clone());
    }
    // What changes something, what goes wrong and what is downloaded is worth a line.
    let asked = (request.method().clone(), crate::log::readable(&path), std::time::Instant::now());
    let name = who.as_ref().and_then(|w| app.accounts.public(&w.id)).map_or_else(|| "someone".to_string(), |p| p.said());
    let mut response = next.run(request).await;
    response = note(response, asked, &name, peer).await;
    // A lyrics file is someone's upload: opened by itself, it must not run as a page of this site.
    let headers = response.headers_mut();
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    if headers.get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"application/ttml+xml")) {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    }
    if outside && secure {
        only_over_https(response.headers_mut());
    }
    if let (Some((pass, _)), true) = (filming, brought.is_some()) {
        let cookie = format!("{}={pass}; Path=/; HttpOnly; SameSite=Strict", exports::PASS);
        if let Ok(cookie) = HeaderValue::from_str(&cookie) {
            response.headers_mut().append(header::SET_COOKIE, cookie);
        }
    }
    response
}

/// Writes the log line for a request, when it is one worth having, and passes the answer on.
/// Marks an answer whose reason is already in the log, so asking again doesn't add to it.
#[derive(Clone)]
pub(crate) struct Said;

async fn note(response: Response, asked: (Method, String, std::time::Instant), name: &str, peer: Option<IpAddr>) -> Response {
    let (method, path, started) = asked;
    let status = response.status();
    if response.extensions().get::<Said>().is_some() {
        return response;
    }
    // Asked every few seconds; what they lead to is logged where it happens.
    let often = path == "/api/playing" || path == "/api/work/next" || path.ends_with("/progress");
    let download = path.starts_with("/api/helper/model") && path != "/api/helper/models" || path == "/api/helper/program";
    let failed = status.is_client_error() || status.is_server_error();
    if (often || method == Method::GET && !download) && !failed {
        return response;
    }
    // A picture or cover that isn't there is how the page finds that out.
    if status == StatusCode::NOT_FOUND && method == Method::GET && !download {
        return response;
    }
    let path = match path.split_once("/join/").map(|_| "/join/***").or_else(|| path.split_once("/credits/").map(|_| "/credits/***")) {
        Some(hidden) => hidden.to_string(),
        None => path,
    };
    let from = peer.map_or_else(String::new, |p| format!(" from {}", p.to_canonical()));
    let line = format!("{name}{from}: {method} {path} -> {} ({:.1} s)", status.as_u16(), started.elapsed().as_secs_f64());
    let text = response.headers().get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/plain"));
    if !(failed && text) {
        crate::say!("{line}");
        return response;
    }
    // The reason is the answer's own text.
    let (parts, body) = response.into_parts();
    let body = axum::body::to_bytes(body, 1 << 16).await.unwrap_or_default();
    crate::say!("{line}: {}", String::from_utf8_lossy(&body));
    Response::from_parts(parts, axum::body::Body::from(body))
}

/// A cover no wider than the library shows it, a fraction of the size over a slow link. Made
/// once and held in memory until the picture changes.
fn thumbnail(picture: &Path) -> Option<Bytes> {
    static MADE: Mutex<BTreeMap<PathBuf, (std::time::SystemTime, Bytes)>> = Mutex::new(BTreeMap::new());
    let changed = picture.metadata().and_then(|m| m.modified()).ok()?;
    let held = MADE.lock().unwrap_or_else(|e| e.into_inner()).get(picture).filter(|(at, _)| *at == changed).map(|(_, b)| b.clone());
    if held.is_some() {
        return held;
    }
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(picture)
        .args(["-frames:v", "1", "-vf", "scale='min(400,iw)':-2", "-q:v", "4", "-f", "mjpeg", "pipe:1"])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.is_empty() {
        return None;
    }
    let bytes = Bytes::from(out.stdout);
    MADE.lock().unwrap_or_else(|e| e.into_inner()).insert(picture.to_path_buf(), (changed, bytes.clone()));
    Some(bytes)
}

/// A file built into the app, with its gzipped copy when there is one.
fn asset(request: &HeaderMap, kind: &'static str, plain: &'static [u8], packed: Option<&'static [u8]>) -> Response {
    let takes = request.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("gzip"));
    match packed.filter(|_| takes) {
        Some(packed) => cached(request, kind, Bytes::from_static(packed), true),
        None => cached(request, kind, Bytes::from_static(plain), false),
    }
}

/// Sends `bytes` under a tag made from them. They can change, so the browser asks again each
/// time, and is told to keep what it has when they haven't.
fn cached(request: &HeaderMap, kind: &'static str, bytes: Bytes, packed: bool) -> Response {
    let tag = format!("\"{}\"", Sha1::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>());
    let headers = [(header::CACHE_CONTROL, "no-cache".to_string()), (header::VARY, "accept-encoding".to_string()), (header::ETAG, tag.clone())];
    if request.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains(&tag)) {
        return (StatusCode::NOT_MODIFIED, headers).into_response();
    }
    let mut response = (headers, [(header::CONTENT_TYPE, kind)], bytes).into_response();
    if packed {
        response.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    response
}

fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("../web/index.html")) }))
        .route("/app.js", get(|h: HeaderMap| async move { asset(&h, "text/javascript", include_bytes!("../web/dist/app.js"), Some(include_bytes!("../web/dist/app.js.gz"))) }))
        .route("/app.css", get(|h: HeaderMap| async move { asset(&h, "text/css", include_bytes!("../web/dist/app.css"), Some(include_bytes!("../web/dist/app.css.gz"))) }))
        .route("/font.woff2", get(|h: HeaderMap| async move { asset(&h, "font/woff2", include_bytes!("../web/dist/font.woff2"), None) }))
        .route("/account.js", get(|h: HeaderMap| async move { asset(&h, "text/javascript", include_bytes!("../web/dist/account.js"), Some(include_bytes!("../web/dist/account.js.gz"))) }))
        .route("/account.css", get(|h: HeaderMap| async move { asset(&h, "text/css", include_bytes!("../web/dist/account.css"), Some(include_bytes!("../web/dist/account.css.gz"))) }))
        .route("/public.js", get(|h: HeaderMap| async move { asset(&h, "text/javascript", include_bytes!("../web/dist/public.js"), Some(include_bytes!("../web/dist/public.js.gz"))) }))
        .route("/public.css", get(|h: HeaderMap| async move { asset(&h, "text/css", include_bytes!("../web/dist/public.css"), Some(include_bytes!("../web/dist/public.css.gz"))) }))
        .merge(accounts::routes())
        .route("/api/helper/program", get(program))
        .route("/api/helper/programs", get(programs))
        .route("/api/helper/models", get(models))
        .route("/api/helper/models/{name}", get(model))
        .route("/api/songs", get(songs))
        .route("/api/job", get(job).delete(crate::work::cancel))
        .route("/api/search", get(search))
        .route("/api/key", put(save_key))
        .route("/api/eclipse", get(eclipse_link).put(save_eclipse_link))
        .route("/api/import", post(import))
        .route("/api/files/{name}", put(upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/api/songs/{song}", delete(remove))
        .route("/api/songs/{song}/align", post(align))
        .route("/api/songs/{song}/art", get(art))
        .merge(crate::exports::routes())
        .merge(crate::feed::routes())
        .merge(crate::links::routes())
        .merge(crate::work::routes())
        .merge(crate::social::routes())
        .merge(crate::details::routes())
        .merge(crate::upload::routes())
        .merge(crate::featured::routes())
        .merge(crate::player::routes())
        .merge(crate::family::routes())
        .merge(crate::public::routes(app.clone()))
        .merge(crate::legal::routes())
        .route("/api/songs/{song}/motion", get(motions))
        .route("/api/songs/{song}/motion/{kind}", get(show_motion).post(fetch_motion))
        .route("/api/motion", get(motion_settings).put(allow_motion))
        .route("/api/spotify-cookie", put(save_cookie))
        .route("/api/songs/{song}/video", get(show_video).post(find_video).delete(drop_video))
        .route("/api/songs/{song}/video/progress", get(video_progress))
        .route("/api/songs/{song}/video/nudge", put(nudge_video))
        .route("/api/songs/{song}/cover", post(cover))
        .route("/api/songs/{song}/ttml", get(own_ttml))
        .route("/api/songs/{song}/generated", get(made_ttml))
        .route("/api/songs/{song}/timing", get(timing))
        .route("/api/songs/{song}/audio", get(audio))
        .route("/api/songs/{song}/vocals", get(vocals))
        .route("/api/songs/{song}/enhanced", get(enhanced))
        .route("/api/songs/{song}/instrumental", get(instrumental))
        .route("/api/songs/{song}/tune", get(tune))
        .route("/api/songs/{song}/karaoke", post(karaoke))
        .route("/api/redo-vocals", get(redo_state).post(redo_vocals).delete(stop_redo))
        .route("/api/songs/{song}/lyrics", get(words))
        .route("/api/songs/{song}/tags", put(set_tags).post(find_tags))
        .route("/api/songs/{song}/spotify-matches", post(find_on_spotify))
        .route("/api/songs/{song}/translations", get(translated_into))
        .route("/api/songs/{song}/translations/{lang}", get(translation).put(edit_translation).post(translate))
        .route("/api/languages", get(languages))
        .route("/api/deepl-key", put(save_deepl_key))
        .route("/api/share", get(share))
        .route("/presence.js", get(|h: HeaderMap| async move { asset(&h, "text/javascript", include_bytes!("../web/presence.js"), None) }))
        .route("/api/playing", put(crate::discord::report))
        .route("/api/discord", get(crate::discord::choice).put(crate::discord::choose))
        .route("/api/settings", get(settings).put(save_settings))
        .route("/api/ollama-models", get(ollama_models))
                .layer(DefaultBodyLimit::max(MOST_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

pub(crate) fn open_browser(url: &str) {
    let opened = if cfg!(windows) {
        std::process::Command::new("cmd").args(["/C", "start", "", url]).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(url).spawn()
    };
    if opened.is_err() {
        crate::say!("Open {url} in your browser.");
    }
}

/* For the helper a Member runs on their own PC: the program itself, and the models it syncs with. */

#[derive(Serialize)]
struct Model {
    name: &'static str,
    size: u64,
}

async fn models(State(app): State<Arc<App>>) -> Json<Vec<Model>> {
    let size = |name| app.models.join(name).metadata().ok().filter(|m| m.is_file()).map(|m| Model { name, size: m.len() });
    Json(pipeline::MODELS.into_iter().filter_map(size).collect())
}

async fn model(State(app): State<Arc<App>>, UrlPath(name): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    if !pipeline::MODELS.contains(&name.as_str()) {
        return Err(fail(StatusCode::NOT_FOUND, "No such model."));
    }
    match ServeFile::new(app.models.join(name)).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

/// This program, to be run as the helper (it knows to by its name), zipped with the libraries
/// built beside it, which it may not start without.
fn zipped() -> anyhow::Result<Vec<u8>> {
    use std::io::Write;
    let program = std::env::current_exe()?;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
    zip.start_file(format!("alignlyrics-helper{}", std::env::consts::EXE_SUFFIX), options)?;
    zip.write_all(&std::fs::read(&program)?)?;
    let beside = program.parent().context("The program has no folder.")?;
    for entry in beside.read_dir()?.flatten() {
        let name = entry.file_name();
        let library = Path::new(&name).extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e == "so");
        // A link left pointing nowhere is passed over.
        if let (true, Ok(bytes)) = (library, std::fs::read(entry.path())) {
            zip.start_file(name.to_string_lossy(), options)?;
            zip.write_all(&bytes)?;
        }
    }
    Ok(zip.finish()?.into_inner())
}

/// Writes the helper for this kind of computer, for a server on another kind to hand out.
pub fn pack_helper(out: &Path) -> Result<()> {
    anyhow::ensure!(!cfg!(feature = "load-dynamic"), "This build doesn't carry ONNX Runtime, so it can't be a helper. Build it without load-dynamic.");
    std::fs::write(out, zipped()?).with_context(|| format!("Could not write {}", out.display()))
}

/// The kinds of computer a helper can be for.
const SYSTEMS: [&str; 2] = ["windows", "linux"];

/// A helper zip made on a computer of that system: kept with the settings, or in a helpers folder
/// beside where the server was started.
fn packed(app: &App, os: &str) -> PathBuf {
    let name = format!("alignlyrics-helper-{os}.zip");
    let kept = config_folder(&app.sources).join("helpers").join(&name);
    let beside = Path::new("helpers").join(&name);
    if !kept.is_file() && beside.is_file() { beside } else { kept }
}

/// Whether this program can itself be handed out as the helper for `os`.
fn is_own(os: &str) -> bool {
    os == std::env::consts::OS && !cfg!(feature = "load-dynamic")
}

/// Which helpers there are to download.
async fn programs(State(app): State<Arc<App>>) -> Json<Vec<&'static str>> {
    Json(SYSTEMS.into_iter().filter(|os| is_own(os) || packed(&app, os).is_file()).collect())
}

#[derive(Deserialize)]
struct System {
    os: Option<String>,
}

async fn program(State(app): State<Arc<App>>, Query(wanted): Query<System>) -> Result<Response, Failure> {
    let wanted = wanted.os.unwrap_or_else(|| std::env::consts::OS.into());
    let os = SYSTEMS.into_iter().find(|os| *os == wanted).ok_or_else(|| fail(StatusCode::NOT_FOUND, "There is no helper for that system."))?;
    let stored = packed(&app, os);
    let bytes = blocking(move || {
        let bytes = if is_own(os) { zipped() } else { std::fs::read(&stored).context("This server has no helper for that system yet.") };
        bytes.map_err(|e| fail(StatusCode::NOT_FOUND, e.to_string()))
    })
    .await?;
    let headers = [(header::CONTENT_TYPE, "application/zip"), (header::CONTENT_DISPOSITION, "attachment; filename=alignlyrics-helper.zip")];
    Ok((headers, bytes).into_response())
}

/// Where keys, settings and accounts are kept.
fn config_folder(sources: &Sources) -> PathBuf {
    sources.key_file.parent().map(Path::to_path_buf).unwrap_or_default()
}

/// Sets a new password for an account, from the computer itself.
pub fn reset_password(username: &str, password: &str) -> Result<()> {
    Accounts::open(&config_folder(&Sources::default()))?.reset_password(username, password)
}

/// Switches AI work on this computer on or off, from the computer itself with the app closed.
pub fn set_server_ai(on: bool) -> Result<()> {
    Accounts::open(&config_folder(&Sources::default()))?.set_server_ai(on)
}

/// Makes one lyrics video from the files in `library`, for a PC lent to a server. The app runs
/// for as long as it takes, on a port of its own that only this PC can reach.
pub(crate) fn film_here(
    library: &Path,
    settings: &Path,
    wanted: crate::exports::Wanted,
    tell: &dyn Fn(bool, u8) -> bool,
) -> Result<Vec<u8>> {
    let folder = std::path::absolute(library)?;
    let sources = Sources { undertow: String::new(), lrclib: String::new(), key_file: settings.join("key"), env: false, owner: None };
    let deepl = DeepL { server: None, key_file: settings.join("deepl"), env: false };
    let translator = Translator { file: settings.join("translator.json"), deepl, google: None, addresses: None };
    let accounts = Accounts::open(settings)?;
    // Set up before anything listens, with passwords nobody knows, so no other program can.
    let nobody = |name: &str| -> Result<accounts::New> {
        Ok(accounts::New { username: name.into(), name: String::new(), password: accounts::random(32).map_err(|(_, why)| anyhow::anyhow!(why))? })
    };
    let _ = accounts.first(&nobody("admin")?, &nobody("me")?);
    let (job, importing, watching, progress) = Default::default();
    let app = Arc::new(App { folder, loose: None, models: settings.into(), job, sources, translator, accounts, work: Default::default(), shared: None, importing, watching, progress, redo: Default::default() });
    let runtime = tokio::runtime::Runtime::new()?;
    let listener = runtime.block_on(tokio::net::TcpListener::bind(("127.0.0.1", 0)))?;
    let port = listener.local_addr()?.port();
    let serving = router(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    runtime.spawn(async move { axum::serve(listener, serving).await });
    let who = Who { id: crate::accounts::OWNER.into(), role: accounts::Role::User };
    let id = crate::exports::enqueue(&app, who, wanted, port, None).map_err(|(_, why)| anyhow::anyhow!(why))?;
    let made = app.folder.join(crate::exports::FOLDER).join(format!("{id}.mp4"));
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let state = crate::exports::state(&id);
        match state {
            Some((stage, percent, error)) => {
                if let Some(error) = error {
                    crate::exports::forget(&id);
                    anyhow::bail!(error);
                }
                if !tell(stage == "encoding", percent) {
                    crate::exports::forget(&id);
                    anyhow::bail!("Stopped.");
                }
            }
            // Gone from the queue once it is filed.
            None => break,
        }
    }
    std::fs::read(&made).context("No video was made.")
}

pub fn run(folder: PathBuf, loose: Option<PathBuf>, models: PathBuf, port: u16, open: bool, lan: Option<u16>) -> Result<()> {
    let folder = std::path::absolute(folder)?;
    let loose = loose.map(std::path::absolute).transpose()?;
    std::fs::create_dir_all(&folder).with_context(|| format!("Could not make {}", folder.display()))?;
    // Songs removed before there were song folders stay with the rest.
    if let Some(old) = loose.as_ref().map(|l| l.join(REMOVED)) {
        if old.is_dir() && !folder.join(REMOVED).exists() {
            if let Err(e) = std::fs::rename(&old, folder.join(REMOVED)) {
                crate::say!("Could not move {}: {e}", old.display());
            }
        }
    }
    let sources = Sources::default();
    let deepl = DeepL { server: None, key_file: sources.key_file.with_file_name("deepl-key.txt"), env: true };
    let translator = Translator { file: sources.key_file.with_file_name("translator.json"), deepl, google: None, addresses: None };
    crate::log::keep_in(&config_folder(&sources).join("server.log"));
    crate::say!("Starting AlignLyrics {} on {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
    let accounts = Accounts::open(&config_folder(&sources))?;
    let (job, importing, watching, progress) = Default::default();
    let app = Arc::new(App { folder, loose, models, job, sources, translator, accounts, work: Default::default(), shared: lan, importing, watching, progress, redo: Default::default() });
    let songs = app.songs()?.len();
    let found: Vec<&str> = pipeline::MODELS.into_iter().filter(|name| app.models.join(name).is_file()).collect();
    crate::say!("{songs} songs. Models in {}: {}", app.models.display(), if found.is_empty() { "none".into() } else { found.join(", ") });
    crate::say!("AI work on this computer is {}. It runs on {}.", if app.accounts.server_ai() { "on" } else { "off" }, crate::gpu::name());
    let tools: Vec<String> = ["ffmpeg", "yt-dlp"]
        .into_iter()
        .map(|tool| {
            let there = std::process::Command::new(tool).arg(if tool == "ffmpeg" { "-version" } else { "--version" }).output().is_ok();
            format!("{tool} {}", if there { "found" } else { "MISSING" })
        })
        .collect();
    crate::say!("{}", tools.join(", "));
    tokio::runtime::Runtime::new()?.block_on(async {
        // With --lan, phones and other devices on the network can open the page too.
        let listen = if lan.is_some() { "0.0.0.0" } else { "127.0.0.1" };
        let listener = tokio::net::TcpListener::bind((listen, port))
            .await
            .with_context(|| format!("Could not use port {port}. Is AlignLyrics already running?"))?;
        let url = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        crate::exports::listening(listener.local_addr()?.port());
        crate::say!("AlignLyrics is running at {url}\nSongs folder: {}\nClose this window to stop it.", app.folder.display());
        if let Some(port) = lan {
            if let Some(address) = network_address() {
                crate::say!("On your phone, open http://{address}:{}", listener.local_addr()?.port());
            }
            // A computer with no screen is set up from another one, which has to know this code.
            if let Some(code) = app.accounts.new_setup_code()? {
                println!("No accounts yet. To set them up from another device, use this code: {code}");
            }
            let key: Arc<str> = crate::api::key(&api_key_file(&app))?.into();
            // A port of its own, so nothing that changes the library is ever on the network.
            let shared = tokio::net::TcpListener::bind(("0.0.0.0", port))
                .await
                .with_context(|| format!("Could not use port {port} for the network."))?;
            crate::say!("Sharing lyrics with your network on port {port}. The page shows the key.");
            let api = crate::api::router(app.clone(), key);
            tokio::spawn(async move {
                if let Err(e) = axum::serve(shared, api).await {
                    crate::say!("Stopped sharing lyrics: {e}");
                }
            });
        }
        let queue = app.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            crate::work::dispatch(&queue);
        });
        crate::discord::start(app.clone(), app.sources.key_file.parent().map(Path::to_path_buf).unwrap_or_default());
        if open {
            open_browser(&url);
        }
        Ok(axum::serve(listener, router(app).into_make_service_with_connect_info::<SocketAddr>()).await?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    /// Accounts kept in a folder of the test's own, with the two first ones made.
    fn accounts(folder: &Path) -> (Arc<Accounts>, String) {
        let accounts = Accounts::open(&folder.join("config")).unwrap();
        let new = |name: &str| accounts::New { username: name.into(), name: String::new(), password: "password1".into() };
        let _ = accounts.first(&new("admin"), &new("me"));
        let token = accounts.sign_in(accounts::OWNER).unwrap();
        (accounts, format!("{}={token}", accounts::COOKIE))
    }

    async fn status(method: &str, uri: &str, headers: &[(&str, &str)], folder: &Path) -> StatusCode {
        status_with(method, uri, headers, Body::from("x"), folder).await
    }

    fn test_app(folder: &Path) -> (Arc<App>, String) {
        let sources = Sources { undertow: String::new(), lrclib: String::new(), key_file: folder.join("no-key"), env: false, owner: None };
        let (job, importing, watching, progress) = Default::default();
        let deepl = DeepL { server: None, key_file: folder.join("no-deepl"), env: false };
        let translator = Translator { file: folder.join("no-settings"), deepl, google: None, addresses: None };
        let (accounts, cookie) = accounts(folder);
        let app = App { accounts, work: Default::default(), folder: folder.into(), loose: None, models: folder.into(), job, sources, translator, shared: None, importing, watching, progress, redo: Default::default() };
        (Arc::new(app), cookie)
    }

    async fn status_with(method: &str, uri: &str, headers: &[(&str, &str)], body: Body, folder: &Path) -> StatusCode {
        let (app, cookie) = test_app(folder);
        let mut request = Request::builder().method(method).uri(uri).header("cookie", cookie);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        router(app).oneshot(request.body(body).unwrap()).await.unwrap().status()
    }

    #[tokio::test]
    async fn guards_the_folder() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let host = ("host", "127.0.0.1:8317");
        let origin = ("origin", "http://127.0.0.1:8317");
        let put = |uri, headers: &'static [(&'static str, &'static str)]| (uri, headers);
        assert_eq!(status("GET", "/api/songs", &[host], &folder).await, StatusCode::OK);
        assert_eq!(status("GET", "/api/songs", &[("host", "evil.example")], &folder).await, StatusCode::FORBIDDEN);
        for (uri, headers) in [
            put("/api/files/a.mp3", &[("host", "127.0.0.1:8317")]),
            put("/api/files/a.mp3", &[("host", "127.0.0.1:8317"), ("origin", "https://evil.example")]),
        ] {
            assert_eq!(status("PUT", uri, headers, &folder).await, StatusCode::FORBIDDEN);
        }
        assert_eq!(status("PUT", "/api/files/a.mp3", &[host, origin], &folder).await, StatusCode::CREATED);
        assert_eq!(status("PUT", "/api/files/a.mp3", &[host, origin], &folder).await, StatusCode::CONFLICT);
        for bad in ["/api/files/a.exe", "/api/files/..%2Fa.mp3", "/api/files/..%5Ca.mp3", "/api/files/C:a.mp3"] {
            assert_eq!(status("PUT", bad, &[host, origin], &folder).await, StatusCode::BAD_REQUEST, "{bad}");
        }
        assert_eq!(status("GET", "/api/songs/a.mp3/audio", &[host], &folder).await, StatusCode::OK);
        assert_eq!(status("GET", "/api/songs/..%2Fa.mp3/audio", &[host], &folder).await, StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Nobody can make the server hold a large request, least of all before signing in.
    #[tokio::test]
    async fn a_new_password_ends_what_the_old_one_made() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-password-{}", std::process::id()));
        let (app, cookie) = test_app(&folder);
        let send = |method: &str, uri: &str, cookie: &str, body: &str| {
            let request = Request::builder().method(method).uri(uri).header("cookie", cookie).header("content-type", "application/json");
            let request = request.header("host", "127.0.0.1:8317").header("origin", "http://127.0.0.1:8317");
            router(app.clone()).oneshot(request.body(Body::from(body.to_string())).unwrap())
        };
        let made = send("POST", "/api/account/bots", &cookie, r#"{"username":"helper","name":"","about":"","uses":["read"]}"#).await.unwrap();
        assert_eq!(made.status(), StatusCode::OK);
        let made: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(made.into_body(), 4096).await.unwrap()).unwrap();
        let bearer = format!("Bearer {}", made["key"].as_str().unwrap());
        let as_bot = || router(app.clone()).oneshot(Request::builder().uri("/api/bot/me").header("host", "127.0.0.1:8317").header("authorization", &bearer).body(Body::empty()).unwrap());
        assert_eq!(as_bot().await.unwrap().status(), StatusCode::OK);
        let changed = send("PUT", "/api/account/password", &cookie, r#"{"old":"password1","new":"password2"}"#).await.unwrap();
        assert_eq!(changed.status(), StatusCode::NO_CONTENT);
        assert_eq!(as_bot().await.unwrap().status(), StatusCode::UNAUTHORIZED);
        // The old sign-in is over, and guessing from a new one runs out.
        let new = changed.headers()["set-cookie"].to_str().unwrap().split(';').next().unwrap().to_string();
        let guess = r#"{"old":"wrong","new":"password3"}"#;
        assert_eq!(send("PUT", "/api/account/password", &cookie, guess).await.unwrap().status(), StatusCode::UNAUTHORIZED);
        for _ in 0..5 {
            assert_eq!(send("PUT", "/api/account/password", &new, guess).await.unwrap().status(), StatusCode::FORBIDDEN);
        }
        assert_eq!(send("PUT", "/api/account/password", &new, guess).await.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[tokio::test]
    async fn keeps_requests_small() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-small-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let headers = [("host", "127.0.0.1:8317"), ("origin", "http://127.0.0.1:8317"), ("content-type", "application/json")];
        let large = |bytes: usize| Body::from(format!("\"{}\"", "a".repeat(bytes)));
        for uri in ["/api/account/login", "/api/account/setup", "/api/account/invite", "/api/account/join"] {
            assert_eq!(status_with("POST", uri, &headers, large(64 * 1024), &folder).await, StatusCode::PAYLOAD_TOO_LARGE, "{uri}");
        }
        assert_eq!(status_with("PUT", "/api/settings", &headers, large(3 << 20), &folder).await, StatusCode::PAYLOAD_TOO_LARGE);
        // A song may still be large.
        assert_eq!(status_with("PUT", "/api/files/a.mp3", &headers, large(3 << 20), &folder).await, StatusCode::CREATED);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// A tunnel on another machine is believed about its visitors only once the owner names it,
    /// and never counts as this computer.
    #[tokio::test]
    async fn believes_the_named_tunnel() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-tunnel-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let sources = Sources { undertow: String::new(), lrclib: String::new(), key_file: folder.join("no-key"), env: false, owner: None };
        let (job, importing, watching, progress) = Default::default();
        let deepl = DeepL { server: None, key_file: folder.join("no-deepl"), env: false };
        let translator = Translator { file: folder.join("no-settings"), deepl, google: None, addresses: None };
        let (accounts, cookie) = accounts(&folder);
        let app = App { accounts, work: Default::default(), folder: folder.clone(), loose: None, models: folder.clone(), job, sources, translator, shared: Some(1), importing, watching, progress, redo: Default::default() };
        let router = router(Arc::new(app));
        let send = |method: &'static str, uri: &'static str, from: &'static str, visitor: Option<String>, body: String| {
            let router = router.clone();
            let cookie = cookie.clone();
            async move {
                let host = if visitor.is_some() { "music.example.com" } else { "127.0.0.1:1" };
                let origin = if visitor.is_some() { "https://music.example.com" } else { "http://127.0.0.1:1" };
                let mut request = Request::builder().method(method).uri(uri).header("host", host).header("origin", origin);
                request = request.header("content-type", "application/json").header("cookie", cookie);
                if let Some(visitor) = visitor {
                    request = request.header("cf-connecting-ip", visitor).header("x-forwarded-proto", "https");
                }
                let mut request = request.body(Body::from(body)).unwrap();
                request.extensions_mut().insert(ConnectInfo(SocketAddr::new(from.parse().unwrap(), 5000)));
                let response = router.oneshot(request).await.unwrap();
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), 100_000).await.unwrap();
                (status, String::from_utf8_lossy(&body).into_owned())
            }
        };
        // More wrong tries than one address is allowed, each said to be from someone else.
        let limited = |from: &'static str, round: u32| {
            let send = &send;
            async move {
                let mut limited = false;
                for i in 0..25 {
                    let body = format!(r#"{{"username":"nobody{round}-{i}","password":"wrong-password"}}"#);
                    let (status, _) = send("POST", "/api/account/login", from, Some(format!("203.0.{round}.{i}")), body).await;
                    limited |= status == StatusCode::TOO_MANY_REQUESTS;
                }
                limited
            }
        };
        let public = |tunnel: &str| format!(r#"{{"url":"music.example.com","tunnel":"{tunnel}"}}"#);
        assert_eq!(send("PUT", "/api/account/public", "127.0.0.1", None, public("")).await.0, StatusCode::NO_CONTENT);
        assert!(limited("192.168.0.20", 1).await, "an unnamed machine is one visitor whatever it says");
        assert_eq!(send("PUT", "/api/account/public", "127.0.0.1", None, public("192.168.0.20")).await.0, StatusCode::NO_CONTENT);
        assert!(!limited("192.168.0.20", 2).await, "the named tunnel's visitors count apart");
        assert!(limited("192.168.0.21", 3).await, "another machine is still not believed");
        for claimed in [None, Some("127.0.0.1".to_string()), Some("203.0.113.1".to_string())] {
            let (status, said) = send("GET", "/api/account/session", "192.168.0.20", claimed.clone(), String::new()).await;
            if status == StatusCode::OK {
                assert!(said.contains(r#""here":false"#), "{claimed:?} {said}");
            }
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[tokio::test]
    async fn only_the_owner_features_artists() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-featured-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (app, owner) = test_app(&folder);
        let ask = |method: &str, uri: &str, cookie: &str, body: &str| {
            let request = Request::builder().method(method).uri(uri).header("content-type", "application/json").header("host", "127.0.0.1:1").header("origin", "http://127.0.0.1:1").header("cookie", cookie);
            let response = router(app.clone()).oneshot(request.body(Body::from(body.to_string())).unwrap());
            async move {
                let response = response.await.unwrap();
                let status = response.status();
                (status, String::from_utf8_lossy(&axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap()).into_owned())
            }
        };
        let session = |id: &str| format!("{}={}", accounts::COOKIE, app.accounts.sign_in(id).unwrap());
        let admin = session("admin");
        assert_eq!(ask("POST", "/api/admin/accounts", &admin, r#"{"username":"friend","password":"password1"}"#).await.0, StatusCode::CREATED);
        let friend: serde_json::Value = serde_json::from_str(&ask("GET", "/api/admin/accounts", &admin, "").await.1).unwrap();
        let text = friend.to_string();
        let friend = friend["accounts"].as_array().unwrap().iter().find(|a| a["username"] == "friend").unwrap_or_else(|| panic!("{text}"));
        let member = session(friend["id"].as_str().unwrap());

        let add = r#"{"name":"Tyler, The Creator","on":true}"#;
        assert_eq!(ask("PUT", "/api/featured", &member, add).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask("PUT", "/api/featured", &admin, add).await.0, StatusCode::FORBIDDEN);
        assert_eq!(ask("GET", "/api/featured", &member, "").await.1, "[]");
        assert_eq!(ask("PUT", "/api/featured", &owner, add).await.0, StatusCode::OK);
        assert_eq!(ask("GET", "/api/featured", &member, "").await.1, r#"["Tyler, The Creator"]"#);
        assert_eq!(ask("PUT", "/api/featured", &owner, r#"{"name":"tyler, the creator","on":false}"#).await.1, "[]");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[tokio::test]
    async fn keeps_own_ttml() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-ttml-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let headers = [("host", "127.0.0.1:1"), ("origin", "http://127.0.0.1:1")];
        let put = |uri: &'static str| status("PUT", uri, &headers, &folder);
        // The body is "x", which is not TTML.
        assert_eq!(put("/api/files/a.ttml").await, StatusCode::BAD_REQUEST);
        std::fs::write(folder.join("a.ttml"), "<tt>mine</tt>").unwrap();
        // A TTML with no audio is a song of its own, with nothing to play or time.
        assert_eq!(status("GET", "/api/songs/a.ttml/ttml", &headers, &folder).await, StatusCode::OK);
        assert_eq!(status("GET", "/api/songs/a.ttml/audio", &headers, &folder).await, StatusCode::NOT_FOUND);
        assert_eq!(status("POST", "/api/songs/a.ttml/align", &headers, &folder).await, StatusCode::BAD_REQUEST);
        // Removing moves the files aside.
        assert_eq!(status("DELETE", "/api/songs/a.ttml", &headers, &folder).await, StatusCode::NO_CONTENT);
        assert!(!folder.join("a.ttml").exists());
        let kept = folder.join(REMOVED).read_dir().unwrap().next().unwrap().unwrap().path();
        assert_eq!(std::fs::read_to_string(kept.join("a.ttml")).unwrap(), "<tt>mine</tt>");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    /// Stands in for both Undertow and LRCLIB.
    async fn fake_services() -> String {
        use axum::extract::Query;
        use std::collections::HashMap;
        let track = || {
            Json(serde_json::json!({
                "id": "7", "title": "Song?", "artists": [{ "id": "1", "name": "Someone" }], "duration": 100,
                "album": { "id": "2", "title": "Record", "cover": { "1280x1280": "big", "80x80": "small" } }
            }))
        };
        let keyed = |headers: HeaderMap| headers.get(header::AUTHORIZATION).is_some_and(|v| v == "Bearer ut_test");
        let fake = Router::new()
            .route(
                "/search",
                get(move |headers: HeaderMap| async move {
                    if keyed(headers) {
                        Ok(Json(serde_json::json!({ "tracks": [track().0] })))
                    } else {
                        Err(StatusCode::UNAUTHORIZED)
                    }
                }),
            )
            .route("/tracks/7", get(move || async move { track() }))
            .route("/tracks/7/stream", get(|| async { ([(header::CONTENT_TYPE, "audio/flac")], "sound") }))
            .route("/tracks/7/lyrics", get(|| async { StatusCode::FORBIDDEN }))
            .route("/get", get(|| async { StatusCode::NOT_FOUND }))
            .route(
                "/api/search",
                get(|Query(q): Query<HashMap<String, String>>| async move {
                    assert_eq!(q["artist_name"], "Someone");
                    Json(serde_json::json!([
                        { "duration": 140.0, "syncedLyrics": "[00:01.00]Wrong edit" },
                        { "duration": 101.0, "syncedLyrics": null, "plainLyrics": "Right words" }
                    ]))
                }),
            );
        // LRCLIB's paths are under /api here, so the two searches don't collide.
        let fake = fake.route("/api/get", get(|| async { StatusCode::NOT_FOUND }));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, fake).await.unwrap() });
        url
    }

    #[tokio::test]
    async fn gets_a_song_and_its_lyrics() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-import-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let url = fake_services().await;
        let key_file = folder.join("config").join("key");
        let sources = Sources { undertow: url.clone(), lrclib: format!("{url}/api"), key_file, env: false, owner: None };
        let (job, importing, watching, progress) = Default::default();
        let deepl = DeepL { server: Some(url.clone()), key_file: folder.join("config").join("deepl"), env: false };
        let translator = Translator { file: folder.join("config").join("translator.json"), deepl, google: None, addresses: None };
        let (accounts, cookie) = accounts(&folder);
        let app = Arc::new(App { accounts, work: Default::default(), folder: folder.clone(), models: folder.clone(), loose: None, job, sources, translator, shared: None, importing, watching, progress, redo: Default::default() });
        let send = |method: &str, uri: &str, body: &str| {
            let request = Request::builder()
                .method(method)
                .uri(uri)
                .header("host", "localhost:1")
                .header("origin", "http://localhost:1")
                .header("content-type", "application/json")
                .header("cookie", &cookie)
                .body(Body::from(body.to_string()))
                .unwrap();
            let router = router(app.clone());
            async move {
                let response = router.oneshot(request).await.unwrap();
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                (status, String::from_utf8_lossy(&body).into_owned())
            }
        };
        // Without a key, and with a wrong one, the page is told to ask for it.
        assert_eq!(send("GET", "/api/search?q=song", "").await.0, StatusCode::PRECONDITION_REQUIRED);
        assert_eq!(send("PUT", "/api/key", "ut_wrong").await.0, StatusCode::NO_CONTENT);
        assert_eq!(send("GET", "/api/search?q=song", "").await.0, StatusCode::PRECONDITION_REQUIRED);
        assert_eq!(send("PUT", "/api/key", " ut_test\n").await.0, StatusCode::NO_CONTENT);
        let (status, found) = send("GET", "/api/search?q=song", "").await;
        assert_eq!(status, StatusCode::OK);
        assert!(found.contains(r#""cover":"small""#), "{found}");

        let (status, got) = send("POST", "/api/import", r#"{"id":"7"}"#).await;
        assert_eq!(status, StatusCode::OK, "{got}");
        assert!(got.contains("Someone - Song_.flac") && got.contains("plain lyrics on LRCLIB"), "{got}");
        assert_eq!(std::fs::read_to_string(folder.join("Someone - Song_/Someone - Song_.flac")).unwrap(), "sound");
        assert_eq!(std::fs::read_to_string(folder.join("Someone - Song_/Someone - Song_.txt")).unwrap(), "Right words");
        // Asking again downloads and overwrites nothing.
        std::fs::write(folder.join("Someone - Song_/Someone - Song_.txt"), "My edit").unwrap();
        let (status, again) = send("POST", "/api/import", r#"{"id":"7"}"#).await;
        assert!(status == StatusCode::OK && again.contains("already in the folder"), "{again}");
        assert_eq!(std::fs::read_to_string(folder.join("Someone - Song_/Someone - Song_.txt")).unwrap(), "My edit");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[tokio::test]
    async fn marks_translates_and_shares() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-api-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Someone - Song.flac"), "sound").unwrap();
        std::fs::write(
            folder.join("Someone - Song.enhanced.lrc"),
            "[00:01.00]<00:01.00>Hello <00:01.50>there<00:02.00>\n[00:03.00]<00:03.00>Bye<00:04.00>\n",
        )
        .unwrap();
        // Stands in for DeepL: puts "ro " before every line.
        let fake = Router::new()
            .route("/v2/translate", post(|Json(v): Json<serde_json::Value>| async move {
                assert_eq!(v["target_lang"], "RO");
                let done: Vec<_> = v["text"].as_array().unwrap().iter()
                    .map(|t| serde_json::json!({ "text": format!("ro {}", t.as_str().unwrap()) })).collect();
                Json(serde_json::json!({ "translations": done }))
            }))
            // Google runs the second and third lines together when asked for all at once.
            .route("/translate_a/single", post(|body: String| async move {
                let q = body.strip_prefix("q=").unwrap().replace('+', " ").replace("%0A", "\n");
                let done = if q.contains('\n') { "g all of it".to_string() } else { format!("g {q}") };
                Json(serde_json::json!([[[done, q]]]))
            }))
            .route("/api/tags", get(|| async { Json(serde_json::json!({ "models": [{ "name": "tiny" }] })) }))
            .route("/api/chat", post(|Json(v): Json<serde_json::Value>| async move {
                assert_eq!(v["model"], "tiny");
                let n = v["format"]["properties"]["translations"]["minItems"].as_u64().unwrap();
                let content = serde_json::json!({ "translations": vec!["o"; n as usize] }).to_string();
                Json(serde_json::json!({ "message": { "content": content } }))
            }))
            .route("/languages", get(|| async { Json(serde_json::json!([{ "code": "ro", "name": "Romanian" }])) }))
            .route("/translate", post(|Json(v): Json<serde_json::Value>| async move {
                assert_eq!(v["target"], "ro");
                let done: Vec<_> = v["q"].as_array().unwrap().iter().map(|_| "l").collect();
                Json(serde_json::json!({ "translatedText": done }))
            }));
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async { axum::serve(listener, fake).await.unwrap() });

        let sources = Sources { undertow: url.clone(), lrclib: url.clone(), key_file: folder.join("config/key"), env: false, owner: None };
        std::fs::create_dir_all(folder.join("config")).unwrap();
        std::fs::write(folder.join("config/deepl"), "k:fx").unwrap();
        let deepl = DeepL { server: Some(url.clone()), key_file: folder.join("config/deepl"), env: false };
        let translator = Translator { file: folder.join("config/translator.json"), deepl, google: Some(url.clone()), addresses: None };
        let (job, importing, watching, progress) = Default::default();
        let (accounts, cookie) = accounts(&folder);
        let app = Arc::new(App { accounts, work: Default::default(), folder: folder.clone(), models: folder.clone(), loose: None, job, sources, translator, shared: Some(1), importing, watching, progress, redo: Default::default() });
        let call = |router: Router, method: &str, uri: &str, headers: &[(&str, &str)], body: &str| {
            let mut request = Request::builder().method(method).uri(uri).header("content-type", "application/json");
            // The page is signed in; other apps have the key instead.
            if !uri.starts_with("/v1/") {
                request = request.header("cookie", &cookie);
            }
            for (name, value) in headers {
                request = request.header(*name, *value);
            }
            let request = request.body(Body::from(body.to_string())).unwrap();
            async move {
                let response = router.oneshot(request).await.unwrap();
                let status = response.status();
                let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
                (status, String::from_utf8_lossy(&body).into_owned())
            }
        };
        let local = [("host", "127.0.0.1:1"), ("origin", "http://127.0.0.1:1")];
        let page = |method: &'static str, uri: &'static str, body: &'static str| call(router(app.clone()), method, uri, &local, body);

        assert_eq!(page("PUT", "/api/songs/Someone%20-%20Song.flac/tags", r#"{"explicit":true,"ai":true}"#).await.0, StatusCode::NO_CONTENT);
        assert!(page("GET", "/api/songs", "").await.1.contains(r#""explicit":true,"ai":true,"ai_from":null,"tagged":true"#));
        let translate = "/api/songs/Someone%20-%20Song.flac/translations/ro";
        // Google is the default; the others are picked in the settings.
        let again: &str = "/api/songs/Someone%20-%20Song.flac/translations/ro?again=true";
        assert_eq!(page("POST", again, "").await.0, StatusCode::NO_CONTENT);
        assert!(page("GET", translate, "").await.1.contains("g Hello there"));
        for (service, expected) in [("ollama", r#""translation":"o""#), ("libretranslate", r#""translation":"l""#)] {
            let chosen = serde_json::json!({ "service": service, "ollama_url": &url, "libre_url": &url }).to_string();
            assert_eq!(call(router(app.clone()), "PUT", "/api/settings", &local, &chosen).await.0, StatusCode::NO_CONTENT);
            assert_eq!(page("POST", again, "").await.0, StatusCode::NO_CONTENT);
            assert!(page("GET", translate, "").await.1.contains(expected), "{service}");
        }
        assert_eq!(page("PUT", "/api/settings", r#"{"service":"deepl"}"#).await.0, StatusCode::NO_CONTENT);
        assert_eq!(page("POST", again, "").await.0, StatusCode::NO_CONTENT);
        assert_eq!(page("POST", translate, "").await.0, StatusCode::NO_CONTENT);
        assert!(page("GET", translate, "").await.1.contains("ro Hello there"));
        // A line fixed by hand survives asking DeepL again for the missing ones.
        assert_eq!(page("PUT", translate, r#"["Salut","ro Bye"]"#).await.0, StatusCode::NO_CONTENT);
        assert_eq!(page("POST", translate, "").await.0, StatusCode::NO_CONTENT);
        assert!(page("GET", translate, "").await.1.contains("Salut"));
        let ttml = page("GET", "/api/songs/Someone%20-%20Song.flac/generated?lang=ro", "").await.1;
        assert!(ttml.contains(r#"<text for="L1">Salut</text>"#), "{ttml}");

        let lan = |method: &'static str, uri: &'static str, headers: &'static [(&str, &str)]| {
            call(crate::api::router(app.clone(), "secret".into()), method, uri, headers, "")
        };
        assert_eq!(lan("GET", "/v1/songs", &[]).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(lan("GET", "/v1/songs?key=wrong!", &[]).await.0, StatusCode::UNAUTHORIZED);
        // The page's own routes are not on the network at all.
        assert_eq!(lan("GET", "/api/songs?key=secret", &[]).await.0, StatusCode::NOT_FOUND);
        assert_eq!(lan("DELETE", "/v1/songs/Someone%20-%20Song?key=secret", &[]).await.0, StatusCode::METHOD_NOT_ALLOWED);
        let list = lan("GET", "/v1/songs?q=song", &[("x-api-key", "secret")]).await.1;
        assert!(list.contains(r#""lyrics":"generated","languages":["RO"]"#), "{list}");
        let found = lan("GET", "/v1/lyrics?artist=someone&title=SONG&format=lrc&lang=ro", &[("authorization", "Bearer secret")]).await;
        assert_eq!(found, (StatusCode::OK, "[00:01.00]Salut\n[00:03.00]ro Bye\n".to_string()));
        let elrc = lan("GET", "/v1/songs/Someone%20-%20Song/lyrics?format=elrc&key=secret", &[]).await.1;
        assert!(elrc.starts_with("[00:01.00]<00:01.00>Hello <00:01.50>there"), "{elrc}");
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn opens_to_the_home_network_only() {
        for host in ["127.0.0.1:8317", "192.168.1.20:8317", "10.0.0.5:8317", "100.101.2.3:8317", "[fd00::1]:8317"] {
            assert!(is_ours(host, true), "{host}");
        }
        for host in ["evil.example:8317", "8.8.8.8:8317", "192.168.1.20.evil.example", ""] {
            assert!(!is_ours(host, true), "{host}");
        }
        assert!(!is_ours("192.168.1.20:8317", false) && is_ours("localhost:8317", false));
        assert!(is_home("::ffff:192.168.0.2".parse().unwrap()) && !is_home("93.184.216.34".parse().unwrap()));
    }
}
