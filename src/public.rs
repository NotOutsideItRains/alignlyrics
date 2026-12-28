//! The public face: a page saying what this is, and a read-only API anyone may ask without an
//! account. It gives out facts about the library's songs (title, artist, marks, language) and a
//! few totals. Never audio, lyrics, covers, file names, accounts or keys, and it never asks an
//! outside service anything. The owner can switch it off.
use crate::accounts::Who;
use crate::pipeline::beside;
use crate::server::{blocking, fail, App, Failure, Said, Song};
use crate::{library, lrc, romanian, youtube};
use axum::{
    extract::{ConnectInfo, Path as UrlPath, Query, Request, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::{get, put},
    Extension, Json, Router,
};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

/// Asked for without signing in.
pub(crate) fn open(path: &str) -> bool {
    matches!(path, "/about" | "/public.js" | "/public.css") || is_api(path)
}

/// The routes other websites may read from a browser.
pub(crate) fn is_api(path: &str) -> bool {
    path == "/api/public" || path.starts_with("/api/public/")
}

/// Kept as a file that is there only when the owner has switched this off.
fn switch(app: &App) -> PathBuf {
    app.accounts.folder.join("public-page.off")
}

pub(crate) fn on(app: &App) -> bool {
    !switch(app).exists()
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/* ---------- Limits ---------- */

/// Requests one address may make in a minute.
const PER_MINUTE: u32 = 120;
const MINUTE: Duration = Duration::from_secs(60);
/// Addresses remembered at once.
const MOST_ADDRESSES: usize = 10_000;

/// One IPv6 household has a whole /64 to itself, so it counts as one.
fn visitor(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(a) => IpAddr::V6((u128::from(a) & (u128::MAX << 64)).into()),
        v4 => v4,
    }
}

fn allowed(address: IpAddr, now: Instant) -> bool {
    static SEEN: Mutex<Option<HashMap<IpAddr, (Instant, u32)>>> = Mutex::new(None);
    let mut seen = lock(&SEEN);
    let seen = seen.get_or_insert_with(HashMap::new);
    if seen.len() >= MOST_ADDRESSES {
        seen.retain(|_, (since, _)| now.duration_since(*since) < MINUTE);
        if seen.len() >= MOST_ADDRESSES {
            seen.clear();
        }
    }
    let entry = seen.entry(visitor(address)).or_insert((now, 0));
    if now.duration_since(entry.0) >= MINUTE {
        *entry = (now, 0);
    }
    entry.1 = entry.1.saturating_add(1);
    entry.1 <= PER_MINUTE
}

/// What every API answer goes through: the owner's switch, the limit, and leave for other sites.
async fn gate(State(app): State<Arc<App>>, request: Request, next: Next) -> Response {
    let address = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let mut response = if !on(&app) {
        (StatusCode::NOT_FOUND, "The public API is switched off.").into_response()
    } else if address.is_some_and(|a| !allowed(a, Instant::now())) {
        (StatusCode::TOO_MANY_REQUESTS, [(header::RETRY_AFTER, "60")], "Too many requests. Wait a minute.").into_response()
    } else {
        next.run(request).await
    };
    // Strangers asking for what isn't there would fill the log.
    response.extensions_mut().insert(Said);
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

/* ---------- Songs ---------- */

#[derive(Serialize, Clone)]
struct Entry {
    /// Made from the file name, without giving it away.
    id: String,
    title: String,
    artist: String,
    /// False means not marked.
    explicit: bool,
    /// True when marked, false when someone here took the mark off, null when nothing is known.
    ai: Option<bool>,
    /// "undertow", "unison", "youtube", "hand" or null.
    ai_source: Option<&'static str>,
    language: Option<String>,
    /// Languages the lyrics are translated into.
    translations: Vec<String>,
    isrc: Option<String>,
    youtube: Option<String>,
    #[serde(skip)]
    other_video: Option<String>,
    #[serde(skip)]
    synced: bool,
}

fn id_of(name: &str) -> String {
    Sha1::digest(name.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// An ISRC is two letters, three letters or digits, and seven digits.
fn isrc_of(typed: &str) -> Option<String> {
    let code: String = typed.chars().filter(|c| *c != '-' && !c.is_whitespace()).collect::<String>().to_ascii_uppercase();
    let b = code.as_bytes();
    let right = b.len() == 12
        && b[..2].iter().all(u8::is_ascii_uppercase)
        && b[2..5].iter().all(u8::is_ascii_alphanumeric)
        && b[5..].iter().all(u8::is_ascii_digit);
    right.then_some(code)
}

/// The ISRC written in the audio file's own tags. Read once for each file.
fn isrc_in(song: &Path) -> Option<String> {
    type Read = HashMap<PathBuf, (Option<SystemTime>, Option<String>)>;
    static READ: Mutex<Option<Read>> = Mutex::new(None);
    if !library::is_audio(song) {
        return None;
    }
    let changed = song.metadata().and_then(|m| m.modified()).ok();
    if let Some((_, code)) = lock(&READ).get_or_insert_with(HashMap::new).get(song).filter(|(at, _)| *at == changed) {
        return code.clone();
    }
    let run = std::process::Command::new("ffmpeg").args(["-hide_banner", "-nostdin", "-i"]).arg(song).output();
    let code = run.ok().and_then(|out| {
        String::from_utf8_lossy(&out.stderr).lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            let key = key.trim();
            (key.eq_ignore_ascii_case("isrc") || key.eq_ignore_ascii_case("tsrc")).then(|| isrc_of(value))?
        })
    });
    lock(&READ).get_or_insert_with(HashMap::new).insert(song.to_path_buf(), (changed, code.clone()));
    code
}

/// What the TTML says its language is, or Romanian when the words are. Nothing is guessed beyond that.
fn language_of(song: &Path) -> Option<String> {
    if let Ok(text) = std::fs::read_to_string(beside(song, library::OWN)) {
        let root = text.split_once("<tt").map(|(_, rest)| rest.split('>').next().unwrap_or_default())?;
        let said = root.split_once("xml:lang=").and_then(|(_, rest)| {
            let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            rest[1..].split(quote).next()
        });
        return said.filter(|l| library::is_language(l)).map(str::to_string);
    }
    let text = std::fs::read_to_string(beside(song, library::ENHANCED)).ok()?;
    let lines: Vec<Vec<String>> = lrc::parse_enhanced(&text).into_iter().map(|l| l.into_iter().map(|w| w.text).collect()).collect();
    let romanian = romanian::lines(lines.iter().map(Vec::as_slice));
    (romanian.iter().filter(|r| **r).count() * 2 > lines.len()).then(|| "ro".to_string())
}

fn video_of(song: &Path) -> Option<String> {
    let info = std::fs::read_to_string(beside(song, library::VIDEO_INFO)).ok()?;
    let info: serde_json::Value = serde_json::from_str(&info).ok()?;
    info["id"].as_str().map(str::to_string)
}

fn entry(song: &Song) -> Entry {
    let (artist, title) = match &song.fixed {
        Some(fixed) => (fixed.artists.clone(), fixed.title.clone()),
        None => {
            let (artist, title) = song.name.split_once(" - ").unwrap_or(("", &song.name));
            (artist.into(), title.into())
        }
    };
    let tags = library::tags(&song.path).unwrap_or_default();
    let ai = if song.ai { Some(true) } else { tags.ai_hand.then_some(false) };
    let ai_source = if tags.ai_hand {
        Some("hand")
    } else {
        tags.ai_from.filter(|_| song.ai).map(|from| match from {
            crate::aimade::From::Undertow => "undertow",
            crate::aimade::From::Unison => "unison",
            crate::aimade::From::YouTube => "youtube",
        })
    };
    let source = crate::details::source_of(&song.path);
    let imported = source.as_deref().and_then(|id| id.strip_prefix(youtube::PREFIX)).map(str::to_string);
    let video = video_of(&song.path);
    Entry {
        id: id_of(&song.name),
        title,
        artist,
        explicit: song.explicit,
        ai,
        ai_source,
        language: language_of(&song.path),
        translations: library::translations(&song.path).into_keys().collect(),
        isrc: isrc_in(&song.path),
        youtube: imported.or_else(|| video.clone()),
        other_video: video,
        synced: song.aligned || song.ttml,
    }
}

/// How long a list is served before the folder is read again, so visitors can't keep it busy.
const FRESH: Duration = Duration::from_secs(30);

fn entries(app: &App) -> Result<Arc<Vec<Entry>>, Failure> {
    type Held = HashMap<PathBuf, (Instant, Arc<Vec<Entry>>)>;
    static HELD: Mutex<Option<Held>> = Mutex::new(None);
    // Held while reading, so many visitors at once read the folder once.
    let mut held = lock(&HELD);
    let held = held.get_or_insert_with(HashMap::new);
    if let Some((_, list)) = held.get(&app.folder).filter(|(at, _)| at.elapsed() < FRESH) {
        return Ok(list.clone());
    }
    let songs = app.songs().map_err(|e| {
        crate::say!("{e:#}");
        fail(StatusCode::INTERNAL_SERVER_ERROR, "The library can't be read just now.")
    })?;
    let list: Arc<Vec<Entry>> = Arc::new(songs.iter().map(entry).collect());
    held.insert(app.folder.clone(), (Instant::now(), list.clone()));
    Ok(list)
}

/// Letters and digits only, so punctuation and case don't matter.
fn plain(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wanted {
    q: Option<String>,
    ai: Option<bool>,
    explicit: Option<bool>,
    language: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

#[derive(Serialize)]
struct Page {
    total: usize,
    songs: Vec<Entry>,
}

fn filtered(all: &[Entry], wanted: &Wanted) -> Page {
    let q = plain(wanted.q.as_deref().unwrap_or_default());
    let fits = |e: &&Entry| {
        plain(&format!("{} {}", e.artist, e.title)).contains(&q)
            // `ai=false` is only the songs someone here said aren't, never the unknown ones.
            && wanted.ai.is_none_or(|ai| e.ai == Some(ai))
            && wanted.explicit.is_none_or(|x| e.explicit == x)
            && wanted.language.as_deref().is_none_or(|l| e.language.as_deref().is_some_and(|have| have.eq_ignore_ascii_case(l)))
    };
    let found: Vec<&Entry> = all.iter().filter(fits).collect();
    let limit = wanted.limit.unwrap_or(50).clamp(1, 200);
    Page { total: found.len(), songs: found.into_iter().skip(wanted.offset.unwrap_or(0)).take(limit).cloned().collect() }
}

async fn list(State(app): State<Arc<App>>, Query(wanted): Query<Wanted>) -> Result<Json<Page>, Failure> {
    blocking(move || Ok(Json(filtered(&*entries(&app)?, &wanted)))).await
}

fn missing() -> Failure {
    fail(StatusCode::NOT_FOUND, "Not in this library, so nothing is known about it here.")
}

async fn one(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Json<Entry>, Failure> {
    blocking(move || entries(&app)?.iter().find(|e| e.id == id).cloned().map(Json).ok_or_else(missing)).await
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Sought {
    isrc: Option<String>,
    youtube: Option<String>,
    artist: Option<String>,
    title: Option<String>,
}

/// The video id in a YouTube link, or the id itself.
fn video_id(typed: &str) -> Option<&str> {
    let typed = typed.trim();
    let after = |mark: &str| typed.split_once(mark).map(|(_, rest)| rest);
    let id = after("?v=").or_else(|| after("&v=")).or_else(|| after("youtu.be/")).or_else(|| after("/shorts/")).unwrap_or(typed);
    let id = id.split(['&', '?', '#', '/']).next()?;
    (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(id)
}

fn find<'a>(all: &'a [Entry], sought: &Sought) -> Result<&'a Entry, Failure> {
    let bad = |m: &str| fail(StatusCode::BAD_REQUEST, m);
    let found = if let Some(typed) = &sought.isrc {
        let isrc = isrc_of(typed).ok_or_else(|| bad("That isn't an ISRC."))?;
        all.iter().find(|e| e.isrc.as_deref() == Some(&isrc))
    } else if let Some(typed) = &sought.youtube {
        let id = video_id(typed).ok_or_else(|| bad("That isn't a YouTube link or video id."))?;
        all.iter().find(|e| e.youtube.as_deref() == Some(id) || e.other_video.as_deref() == Some(id))
    } else {
        let title = plain(sought.title.as_deref().unwrap_or_default());
        if title.is_empty() {
            return Err(bad("Give isrc, youtube, or a title (with an artist if you know it)."));
        }
        let artist = plain(sought.artist.as_deref().unwrap_or_default());
        let spaced = |text: &str| format!(" {text} ");
        all.iter().find(|e| {
            let theirs = spaced(&plain(&e.artist));
            plain(&e.title) == title
                && (artist.is_empty() || theirs.contains(&spaced(&artist)) || (theirs.trim() != "" && spaced(&artist).contains(&theirs)))
        })
    };
    found.ok_or_else(missing)
}

async fn lookup(State(app): State<Arc<App>>, Query(sought): Query<Sought>) -> Result<Json<Entry>, Failure> {
    blocking(move || find(&*entries(&app)?, &sought).cloned().map(Json)).await
}

/* ---------- Totals ---------- */

#[derive(Serialize)]
struct Totals {
    songs: usize,
    synced: usize,
    ai: usize,
    explicit: usize,
    /// Hours lent computers have worked for other people.
    lent_hours: f64,
}

fn hours(seconds: f64) -> f64 {
    (seconds / 36.0).round() / 100.0
}

async fn stats(State(app): State<Arc<App>>) -> Result<Json<Totals>, Failure> {
    blocking(move || {
        let all = entries(&app)?;
        Ok(Json(Totals {
            songs: all.len(),
            synced: all.iter().filter(|e| e.synced).count(),
            ai: all.iter().filter(|e| e.ai == Some(true)).count(),
            explicit: all.iter().filter(|e| e.explicit).count(),
            lent_hours: hours(app.accounts.lent_in_all()),
        }))
    })
    .await
}

#[derive(Serialize)]
struct Lender {
    name: String,
    lent_hours: f64,
    used_hours: f64,
    /// Lent over used. Null when nothing has been used, which ranks first.
    ratio: Option<f64>,
}

async fn leaders(State(app): State<Arc<App>>) -> Json<Vec<Lender>> {
    let lender = |(name, lent, used): (String, f64, f64)| Lender {
        name,
        lent_hours: hours(lent),
        used_hours: hours(used),
        ratio: (used > 0.0).then(|| (lent / used * 100.0).round() / 100.0),
    };
    Json(app.accounts.leaders(20).into_iter().map(lender).collect())
}

/// What there is to ask.
async fn index() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "about": "/about",
        "limit_per_minute": PER_MINUTE,
        "routes": [
            "/api/public/songs?q=&ai=&explicit=&language=&limit=&offset=",
            "/api/public/songs/{id}",
            "/api/public/lookup?isrc= | youtube= | title=&artist=",
            "/api/public/stats",
            "/api/public/leaderboard",
        ],
    }))
}

/* ---------- The page ---------- */

const PAGE: &str = include_str!("../web/public.html");

async fn about(State(app): State<Arc<App>>, headers: HeaderMap) -> Response {
    if !on(&app) {
        return Redirect::to("/accounts").into_response();
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or_default();
    let base = app.accounts.public_url().unwrap_or_else(|| format!("http://{host}"));
    let escaped = base.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    ([(header::CACHE_CONTROL, "no-cache")], Html(PAGE.replace("{base}", &escaped))).into_response()
}

#[derive(Serialize, Deserialize)]
struct Switch {
    on: bool,
}

async fn show_switch(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Switch>, Failure> {
    who.only_owner()?;
    Ok(Json(Switch { on: on(&app) }))
}

async fn set_switch(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Switch>) -> Result<StatusCode, Failure> {
    who.only_owner()?;
    let file = switch(&app);
    let done = if wanted.on {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    } else {
        std::fs::create_dir_all(&app.accounts.folder).and_then(|()| std::fs::write(&file, ""))
    };
    done.map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save that: {e}")))?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) fn routes(app: Arc<App>) -> Router<Arc<App>> {
    let api = Router::new()
        .route("/api/public", get(index))
        .route("/api/public/songs", get(list))
        .route("/api/public/songs/{id}", get(one))
        .route("/api/public/lookup", get(lookup))
        .route("/api/public/stats", get(stats))
        .route("/api/public/leaderboard", get(leaders))
        .route_layer(middleware::from_fn_with_state(app, gate));
    api.route("/about", get(about))
        .route("/api/account/public-page", put(set_switch).get(show_switch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str, ai: Option<bool>) -> Entry {
        Entry {
            id: id_of(title),
            title: title.into(),
            artist: artist.into(),
            explicit: false,
            ai,
            ai_source: None,
            language: None,
            translations: vec![],
            isrc: (title == "ash.").then(|| "QT65Y2504716".into()),
            youtube: (title == "ash.").then(|| "h6gDLCZVGRc".into()),
            other_video: None,
            synced: false,
        }
    }

    #[test]
    fn finds_by_isrc_video_or_name() {
        let all = [song("ash.", "someone & other", None), song("Two", "Them", Some(true))];
        let by = |sought: Sought| find(&all, &sought).map(|e| e.title.clone()).map_err(|e| e.0);
        let ash = Ok("ash.".to_string());
        assert_eq!(by(Sought { isrc: Some("qt-65y-25-04716".into()), ..Sought::default() }), ash);
        for link in ["h6gDLCZVGRc", "https://youtu.be/h6gDLCZVGRc?si=x", "https://music.youtube.com/watch?v=h6gDLCZVGRc&list=1"] {
            assert_eq!(by(Sought { youtube: Some(link.into()), ..Sought::default() }), ash, "{link}");
        }
        assert_eq!(by(Sought { title: Some("ASH".into()), artist: Some("Someone".into()), ..Sought::default() }), ash);
        let other = Sought { title: Some("ash".into()), artist: Some("Nobody".into()), ..Sought::default() };
        assert_eq!(by(other), Err(StatusCode::NOT_FOUND));
        assert_eq!(by(Sought::default()), Err(StatusCode::BAD_REQUEST));
        assert_eq!(by(Sought { isrc: Some("nope".into()), ..Sought::default() }), Err(StatusCode::BAD_REQUEST));
    }

    #[test]
    fn unknown_is_never_not_ai() {
        let all = [song("unknown", "a", None), song("marked", "a", Some(true)), song("cleared", "a", Some(false))];
        let titles = |ai| filtered(&all, &Wanted { ai, ..Wanted::default() }).songs.iter().map(|e| e.title.clone()).collect::<Vec<_>>();
        assert_eq!(titles(Some(true)), ["marked"]);
        assert_eq!(titles(Some(false)), ["cleared"]);
        assert_eq!(titles(None).len(), 3);
        assert!(serde_json::to_string(&all[0]).unwrap().contains("\"ai\":null"));
    }

    #[test]
    fn limits_each_visitor() {
        let now = Instant::now();
        let one: IpAddr = "2001:db8:1:2::1".parse().unwrap();
        let neighbour: IpAddr = "2001:db8:1:2::ffff".parse().unwrap();
        for _ in 0..PER_MINUTE {
            assert!(allowed(one, now));
        }
        assert!(!allowed(neighbour, now));
        assert!(allowed("203.0.113.9".parse().unwrap(), now));
        assert!(allowed(one, now + MINUTE));
    }
}
