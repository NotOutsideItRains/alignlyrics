//! The music player side: YouTube Music and the music server, without adding anything to the
//! library. Search, recommendations and up next come from the same web API music.youtube.com
//! uses; audio is fetched with yt-dlp, or from the music server, into a cache that empties itself.
//!
//! Searching and playing are asking for music. Recommendations tell YouTube what is being listened
//! to, so they stay off until the person turns them on.
use crate::aimade;
use crate::accounts::Who;
use crate::details::Fixes;
use crate::library::is_audio;
use crate::server::{blocking, fail, App, Failure};
use crate::sources::{self, Track};
use crate::video::Step;
use crate::{automix, lyrics, video, youtube};
use axum::extract::{Path as UrlPath, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;
use tower_http::services::ServeFile;

const MUSIC: &str = "https://music.youtube.com";
const CLIENT: &str = "1.20261201.01.00";
/// How much streamed audio is kept for playing again.
const CACHE_LIMIT: u64 = 2 * 1024 * 1024 * 1024;

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/player/settings", get(settings).put(save_settings))
        .route("/api/player/cookie", put(save_cookie))
        .route("/api/player/home", get(home))
        .route("/api/player/library", get(library))
        .route("/api/player/search", get(search))
        .route("/api/player/next", get(next))
        .route("/api/player/list", get(list))
        .route("/api/player/artist", get(artist))
        .route("/api/player/ready/{id}", post(ready))
        .route("/api/player/stream/{id}", get(stream))
        .route("/api/player/lyrics", get(lyrics))
        .route("/api/player/video/{id}", get(show_video).post(find_video))
        .route("/api/player/video/{id}/progress", get(video_progress))
        .route("/api/player/quality/{song}", get(quality))
        .route("/api/player/debug/{id}", get(debug))
        .route("/api/player/automix", post(prepare_automix))
        .route("/api/player/beats/{id}", post(beats))
        .route("/api/player/art", get(art))
        .route("/api/player/ai", get(made_with_ai))
}

/// A song, or a playlist or album of them.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub(crate) struct Item {
    /// "song", "list" or "artist".
    kind: &'static str,
    /// `yt:<video>` or a music server id for a song; a browse id for a list.
    id: String,
    title: String,
    artists: String,
    album: String,
    duration: Option<u32>,
    cover: Option<String>,
    /// Set only by a correction: the services' lists don't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    explicit: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    year: Option<u16>,
    /// The music video YouTube Music pairs with this song, when it says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    video: Option<String>,
}

/// Lays people's corrections over what the services say.
fn correct<'a>(fixes: &Fixes, items: impl IntoIterator<Item = &'a mut Item>) {
    for item in items.into_iter().filter(|item| item.kind == "song") {
        let Some(fix) = fixes.get(&item.id) else { continue };
        item.title = fix.title.clone();
        item.artists = fix.artists.clone();
        if !fix.album.is_empty() {
            item.album = fix.album.clone();
        }
        if fix.cover.is_some() {
            item.cover = fix.cover.clone();
        }
        item.explicit = fix.explicit;
        item.year = fix.year;
    }
}

#[derive(Serialize)]
struct Shelf {
    title: String,
    items: Vec<Item>,
}

#[derive(Serialize, Deserialize)]
struct Choices {
    /// The first-run setup has been gone through.
    #[serde(default)]
    setup: bool,
    #[serde(default)]
    recommendations: bool,
    /// Ask for Premium's audio when there is a cookie. On unless switched off.
    #[serde(default = "yes")]
    premium: bool,
    /// Read YouTube's "Made with AI" label too. The owner's choice also covers the library.
    #[serde(default)]
    youtube_labels: bool,
}

fn yes() -> bool {
    true
}

#[derive(Serialize)]
struct Shown {
    setup: bool,
    recommendations: bool,
    premium: bool,
    youtube_labels: bool,
    signed_in: bool,
    server: bool,
}

/// One account's own file of settings or secrets.
fn config(app: &App, who: &Who, name: &str) -> PathBuf {
    app.accounts.home(&who.id).join(name)
}

fn choices(app: &App, who: &Who) -> Choices {
    std::fs::read_to_string(config(app, who, "player.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Choices { setup: false, recommendations: false, premium: true, youtube_labels: false })
}

fn write(path: &Path, text: &str) -> Result<(), Failure> {
    let failed = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("Could not save: {e}"));
    std::fs::create_dir_all(path.parent().unwrap_or(Path::new("."))).map_err(failed)?;
    std::fs::write(path, text).map_err(failed)
}

async fn settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Json<Shown> {
    let c = choices(&app, &who);
    let person = app.person(&who);
    Json(Shown {
        setup: c.setup,
        recommendations: c.recommendations,
        premium: c.premium,
        youtube_labels: c.youtube_labels,
        signed_in: config(&app, &who, "ytmusic-cookie.txt").is_file(),
        server: person.sources.has_key(),
    })
}

async fn save_settings(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Choices>) -> Result<StatusCode, Failure> {
    write(&config(&app, &who, "player.json"), &json!(wanted).to_string())?;
    Ok(StatusCode::NO_CONTENT)
}

/// Whether an account asked for YouTube's AI label to be read.
pub(crate) fn youtube_labels(app: &App, account: &str) -> bool {
    let text = std::fs::read_to_string(app.accounts.home(account).join("player.json")).ok();
    text.and_then(|t| serde_json::from_str::<Choices>(&t).ok()).is_some_and(|c| c.youtube_labels)
}

/// Whether a song from outside the library is labelled as made with AI, and by whom.
async fn made_with_ai(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Labelled>) -> Result<Json<Value>, Failure> {
    blocking(move || {
        let sources = app.person(&who).sources;
        let video = wanted.id.strip_prefix(youtube::PREFIX);
        // The music server knows its own songs by id; others only by name.
        let ours = match video {
            None => sources.track(&wanted.id).is_ok_and(|t| t.marks().1),
            Some(_) => sources.named(&format!("{} - {}", wanted.artists, wanted.title)).is_ok_and(|t| !t.is_empty() && t.iter().all(|t| t.marks().1)),
        };
        let from = if ours {
            Some(aimade::From::Undertow)
        } else {
            let song = lyrics::Song { title: wanted.title, artists: wanted.artists, album: String::new(), duration: wanted.duration };
            aimade::elsewhere(youtube_labels(&app, &who.id), video, &song).0
        };
        Ok(Json(json!({ "ai": from.is_some(), "from": from })))
    })
    .await
}

#[derive(Deserialize)]
struct Labelled {
    id: String,
    title: String,
    artists: String,
    duration: Option<u32>,
}

/// The value of one cookie in a `Cookie:` header's text.
fn cookie_value<'a>(cookie: &'a str, name: &str) -> Option<&'a str> {
    cookie.split(';').filter_map(|part| part.trim().split_once('=')).find(|(n, _)| *n == name).map(|(_, v)| v)
}

/// Signs in with the cookie of the person's own YouTube Music, for their own recommendations.
/// Empty forgets it. It is kept beside the other keys and never sent back to the page.
async fn save_cookie(State(app): State<Arc<App>>, Extension(who): Extension<Who>, text: String) -> Result<StatusCode, Failure> {
    let cookie = from_cookie_file(&text).unwrap_or_else(|| text.trim().trim_start_matches("Cookie:").trim().to_string());
    let path = config(&app, &who, "ytmusic-cookie.txt");
    if cookie.is_empty() {
        let _ = std::fs::remove_file(path);
        return Ok(StatusCode::NO_CONTENT);
    }
    let plain = cookie.len() < 20_000 && cookie.chars().all(|c| c == ' ' || c.is_ascii_graphic());
    if !plain || cookie_value(&cookie, "__Secure-3PAPISID").or_else(|| cookie_value(&cookie, "SAPISID")).is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a signed-in YouTube Music cookie. It has a part named __Secure-3PAPISID."));
    }
    write(&path, &cookie)?;
    // Only the owner's cookie decides which copies are kept.
    if who.owner() {
        forget_normal_copies();
    }
    Ok(StatusCode::NO_CONTENT)
}

/// The Cookie header that a `cookies.txt` holds for YouTube, when that is what was pasted.
fn from_cookie_file(text: &str) -> Option<String> {
    let parts: Vec<String> = text
        .lines()
        .filter_map(|line| {
            let line = line.trim_end_matches('\r');
            // HttpOnly cookies look like comments, and the sign-in ones are among them.
            let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
            let fields: Vec<&str> = line.split('\t').collect();
            let ours = fields.len() == 7 && !line.starts_with('#') && fields[0].trim_start_matches('.').ends_with("youtube.com");
            ours.then(|| format!("{}={}", fields[5], fields[6]))
        })
        .collect();
    (!parts.is_empty()).then(|| parts.join("; "))
}

/// Drops cached YouTube audio of normal quality, so a new sign-in is tried on the next play.
fn forget_normal_copies() {
    for entry in std::fs::read_dir(cache()).into_iter().flatten().flatten() {
        let note = entry.path();
        if note.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Some(got) = std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str::<Got>(&t).ok()) else { continue };
        if got.id.is_none() && got.from == "YouTube Music" && !youtube::is_premium_format(got.format_id.as_deref()) {
            let Some(stem) = note.file_stem().and_then(|s| s.to_str()) else { continue };
            if let Some(audio) = cached(&cache(), stem) {
                let _ = std::fs::remove_file(audio);
            }
        }
    }
}

/// What YouTube wants to see beside a cookie: a hash of the time and one of the cookie's values.
fn authorization(cookie: &str, now: u64) -> Option<String> {
    let secret = cookie_value(cookie, "__Secure-3PAPISID").or_else(|| cookie_value(cookie, "SAPISID"))?;
    let hash = Sha1::digest(format!("{now} {secret} {MUSIC}").as_bytes());
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    Some(format!("SAPISIDHASH {now}_{hex}"))
}

/// One call to music.youtube.com's web API, signed in when `cookie` is given.
fn music(endpoint: &str, mut body: Value, cookie: Option<&str>) -> Result<Value, Failure> {
    body["context"] = json!({ "client": { "clientName": "WEB_REMIX", "clientVersion": CLIENT, "hl": "en" } });
    let failed = |e: String| fail(StatusCode::BAD_GATEWAY, format!("Could not ask YouTube Music: {e}"));
    let mut request = sources::agent()
        .post(format!("{MUSIC}/youtubei/v1/{endpoint}prettyPrint=false"))
        .header(header::ORIGIN, MUSIC);
    if let Some(cookie) = cookie {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        if let Some(auth) = authorization(cookie, now) {
            request = request.header(header::COOKIE, cookie).header(header::AUTHORIZATION, auth).header("X-Goog-AuthUser", "0");
        }
    }
    let response = request.send_json(&body).map_err(|e| failed(e.to_string()))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(failed(match status {
            401 | 403 if cookie.is_some() => "it refused the cookie. Sign in again in the player's settings.".into(),
            _ => format!("it answered {status}."),
        }));
    }
    response.into_body().with_config().limit(20 * 1024 * 1024).read_json().map_err(|e| failed(e.to_string()))
}

/// Every value filed under `key`, however deep, in the order they appear.
fn all<'a>(value: &'a Value, key: &str, out: &mut Vec<&'a Value>) {
    match value {
        Value::Object(map) => {
            for (name, inside) in map {
                if name == key {
                    out.push(inside);
                } else {
                    all(inside, key, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|inside| all(inside, key, out)),
        _ => {}
    }
}

fn first<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    let mut found = vec![];
    all(value, key, &mut found);
    found.first().copied()
}

/// The words of a `runs` list.
fn text(value: &Value) -> String {
    value["runs"].as_array().into_iter().flatten().filter_map(|r| r["text"].as_str()).collect()
}

/// "3:34" or "1:02:03" in seconds.
fn seconds(text: &str) -> Option<u32> {
    let parts: Vec<u32> = text.split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    (2..=3).contains(&parts.len()).then(|| parts.iter().fold(0, |total, p| total * 60 + p))
}

/// The biggest picture offered, asked for at a size that looks sharp.
fn picture(value: &Value) -> Option<String> {
    let url = first(value, "thumbnails")?.as_array()?.last()?["url"].as_str()?;
    let url = match url.split_once("=w") {
        Some((start, _)) if url.contains("googleusercontent.com") => format!("{start}=w544-h544-l90-rj"),
        _ => url.to_string(),
    };
    url.starts_with("https://").then_some(url)
}

/// "Artist • Album • 3:34" taken apart. Words such as "Song" and play counts are left out.
fn byline(line: &str) -> (String, String, Option<u32>) {
    let mut artists = String::new();
    let mut album = String::new();
    let mut duration = None;
    for part in line.split('•').map(str::trim).filter(|p| !p.is_empty()) {
        let count = ["views", "plays", "likes", "subscribers"].iter().any(|w| part.ends_with(w));
        if let Some(s) = seconds(part) {
            duration = Some(s);
        } else if count || matches!(part, "Song" | "Video" | "Album" | "Single" | "EP" | "Playlist") || part.parse::<u16>().is_ok() {
            continue;
        } else if artists.is_empty() {
            artists = part.to_string();
        } else if album.is_empty() {
            album = part.to_string();
        }
    }
    (artists, album, duration)
}

fn song(video: &str, title: String, line: &str, cover: Option<String>, duration: Option<u32>) -> Option<Item> {
    let (artists, album, found) = byline(line);
    let id = format!("{}{}", youtube::PREFIX, video::id_of(video)?);
    (!title.is_empty()).then_some(Item { kind: "song", id, title, artists, album, duration: duration.or(found), cover, explicit: None, year: None, video: None })
}

/// A row of a list or a search.
fn row(value: &Value) -> Option<Item> {
    let video = value["playlistItemData"]["videoId"]
        .as_str()
        .or_else(|| first(&value["overlay"], "watchEndpoint").and_then(|w| w["videoId"].as_str()))?;
    let column = |i: usize| text(&value["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]);
    let length = text(&value["fixedColumns"][0]["musicResponsiveListItemFixedColumnRenderer"]["text"]);
    let line: Vec<String> = [column(1), column(2)].into_iter().filter(|c| !c.is_empty()).collect();
    song(video, column(0), &line.join(" • "), picture(&value["thumbnail"]), seconds(&length))
}

/// A square card of a shelf: a song, or a playlist or album.
fn card(value: &Value) -> Option<Item> {
    let title = text(&value["title"]);
    let line = text(&value["subtitle"]);
    let cover = picture(&value["thumbnailRenderer"]);
    let to = &value["navigationEndpoint"];
    if let Some(video) = to["watchEndpoint"]["videoId"].as_str() {
        return song(video, title, &line, cover, None);
    }
    let id = to["browseEndpoint"]["browseId"].as_str()?;
    let kind = kind_of_page(id)?;
    Some(Item { kind, id: id.into(), title, artists: line, album: String::new(), duration: None, cover, explicit: None, year: None, video: None })
}

/// What a browse id opens: a playlist or album, or an artist. Other pages are not shown.
fn kind_of_page(id: &str) -> Option<&'static str> {
    if ["VL", "MPRE"].iter().any(|start| id.starts_with(start)) {
        Some("list")
    } else {
        id.starts_with("UC").then_some("artist")
    }
}

/// An album or artist found by a search, which is a row that leads to a page.
fn page_row(value: &Value) -> Option<Item> {
    let id = value["navigationEndpoint"]["browseEndpoint"]["browseId"].as_str()?;
    let column = |i: usize| text(&value["flexColumns"][i]["musicResponsiveListItemFlexColumnRenderer"]["text"]);
    let title = column(0);
    let kind = kind_of_page(id)?;
    let item = Item { kind, id: id.into(), title, artists: column(1), album: String::new(), duration: None, cover: picture(&value["thumbnail"]), explicit: None, year: None, video: None };
    (!item.title.is_empty()).then_some(item)
}

fn items(contents: &Value) -> Vec<Item> {
    contents
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| row(&c["musicResponsiveListItemRenderer"]).or_else(|| card(&c["musicTwoRowItemRenderer"])))
        .collect()
}

fn shelves_of(page: &Value) -> Vec<Shelf> {
    let mut found = vec![];
    all(page, "musicCarouselShelfRenderer", &mut found);
    found
        .into_iter()
        .filter_map(|s| {
            let title = text(&s["header"]["musicCarouselShelfBasicHeaderRenderer"]["title"]);
            let items = items(&s["contents"]);
            (!items.is_empty()).then_some(Shelf { title, items })
        })
        .collect()
}

fn signed_in(app: &App, who: &Who) -> Option<String> {
    std::fs::read_to_string(config(app, who, "ytmusic-cookie.txt")).ok().map(|c| c.trim().to_string()).filter(|c| !c.is_empty())
}

fn allowed(app: &App, who: &Who) -> Result<(), Failure> {
    choices(app, who)
        .recommendations
        .then_some(())
        .ok_or_else(|| fail(StatusCode::FORBIDDEN, "Recommendations are off. Turn them on in the player's settings."))
}

/// The YouTube Music home page: the person's own when signed in, the general one otherwise.
async fn home(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Vec<Shelf>>, Failure> {
    allowed(&app, &who)?;
    blocking(move || {
        let cookie = signed_in(&app, &who);
        let mut page = music("browse?", json!({ "browseId": "FEmusic_home" }), cookie.as_deref())?;
        let mut shelves = shelves_of(&page);
        // The page comes a few shelves at a time.
        for _ in 0..3 {
            let Some(token) = first(&page, "nextContinuationData").and_then(|c| c["continuation"].as_str()) else { break };
            let path = format!("browse?ctoken={token}&continuation={token}&type=next&");
            let Ok(more) = music(&path, json!({}), cookie.as_deref()) else { break };
            page = more;
            shelves.extend(shelves_of(&page));
        }
        correct(&Fixes::load(&app), shelves.iter_mut().flat_map(|s| &mut s.items));
        Ok(Json(shelves))
    })
    .await
}

/// The token for the rest of a long list.
fn next_page(value: &Value) -> Option<String> {
    first(value, "continuationCommand").and_then(|c| c["token"].as_str()).map(String::from)
}

#[derive(Serialize)]
struct Mine {
    /// Whether there is a cookie to ask with.
    signed_in: bool,
    shelves: Vec<Shelf>,
}

/// Whether YouTube Music took the request as coming from someone signed in.
fn logged_out(page: &Value) -> bool {
    let mut lists = vec![];
    all(&page["responseContext"], "params", &mut lists);
    lists.iter().filter_map(|l| l.as_array()).flatten().any(|p| p["key"] == "logged_in" && p["value"] == "0")
}

/// The person's own playlists and saved albums.
async fn library(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Json<Mine>, Failure> {
    blocking(move || {
        let Some(cookie) = signed_in(&app, &who) else { return Ok(Json(Mine { signed_in: false, shelves: vec![] })) };
        let mut shelves = vec![];
        for (title, id) in [("Playlists", "FEmusic_liked_playlists"), ("Albums", "FEmusic_liked_albums")] {
            let mut page = music("browse?", json!({ "browseId": id }), Some(&cookie))?;
            if logged_out(&page) {
                return Err(fail(StatusCode::UNAUTHORIZED, "YouTube Music didn't accept the saved cookie. It may have expired: paste a new one."));
            }
            let mut items = vec![];
            for _ in 0..10 {
                let mut cards = vec![];
                all(&page, "musicTwoRowItemRenderer", &mut cards);
                items.extend(cards.into_iter().filter_map(card));
                let Some(token) = first(&page, "nextContinuationData").and_then(|c| c["continuation"].as_str()) else { break };
                let path = format!("browse?ctoken={token}&continuation={token}&type=next&");
                let Ok(more) = music(&path, json!({}), Some(&cookie)) else { break };
                page = more;
            }
            if !items.is_empty() {
                shelves.push(Shelf { title: title.into(), items });
            }
        }
        correct(&Fixes::load(&app), shelves.iter_mut().flat_map(|s| &mut s.items));
        Ok(Json(Mine { signed_in: true, shelves }))
    })
    .await
}

#[derive(Deserialize)]
struct Search {
    q: String,
    /// "albums" or "artists"; songs when left out.
    #[serde(default)]
    kind: String,
}

#[derive(Serialize)]
struct Results {
    youtube: Vec<Item>,
    server: Vec<Item>,
    notes: Vec<String>,
}

async fn search(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Search>) -> Result<Json<Results>, Failure> {
    blocking(move || {
        let mut notes = vec![];
        // The filters are the ones the site itself sends.
        let filter = match wanted.kind.as_str() {
            "albums" => Some("EgWKAQIYAWoKEAkQBRAKEAMQBA=="),
            "artists" => Some("EgWKAQIgAWoKEAkQBRAKEAMQBA=="),
            _ => None,
        };
        if let Some(filter) = filter {
            let page = music("search?", json!({ "query": wanted.q, "params": filter }), None)?;
            let mut rows = vec![];
            all(&page, "musicResponsiveListItemRenderer", &mut rows);
            let youtube = rows.into_iter().filter_map(page_row).collect();
            return Ok(Json(Results { youtube, server: vec![], notes }));
        }
        if youtube::is_link(&wanted.q) {
            let id = video::id_of(&wanted.q)
                .ok_or_else(|| fail(StatusCode::BAD_REQUEST, "Paste the link to one song, not a playlist or channel."))?;
            let found = youtube::track(&id).map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
            let item = serde_json::to_value(sources::Found::from(found)).unwrap_or_default();
            let mut server = vec![from_found(&item)];
            correct(&Fixes::load(&app), &mut server);
            return Ok(Json(Results { youtube: vec![], server, notes }));
        }
        // "Songs" only: the filter the site itself sends.
        let body = json!({ "query": wanted.q, "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA==" });
        let youtube = match music("search?", body, None) {
            Ok(page) => {
                let mut rows = vec![];
                all(&page, "musicResponsiveListItemRenderer", &mut rows);
                rows.into_iter().filter_map(row).collect()
            }
            Err((_, message)) => {
                notes.push(message);
                vec![]
            }
        };
        let server = match app.person(&who).sources.search(&wanted.q) {
            Ok(found) => found.iter().map(|f| from_found(&serde_json::to_value(f).unwrap_or_default())).collect(),
            // No key just means no music server, which is fine here.
            Err(sources::Error::Key(_)) => vec![],
            Err(e) => {
                notes.push(e.to_string());
                vec![]
            }
        };
        let (mut youtube, mut server) = (youtube, server);
        let fixes = Fixes::load(&app);
        correct(&fixes, youtube.iter_mut().chain(&mut server));
        Ok(Json(Results { youtube, server, notes }))
    })
    .await
}

/// A search result of the library's side as the player lists songs.
fn from_found(found: &Value) -> Item {
    let field = |name: &str| found[name].as_str().unwrap_or_default().to_string();
    Item {
        kind: "song",
        id: field("id"),
        title: field("title"),
        artists: field("artists"),
        album: field("album"),
        duration: found["duration"].as_u64().map(|d| d as u32),
        cover: found["cover"].as_str().map(String::from),
        explicit: None,
        year: None,
        video: None,
    }
}

#[derive(Deserialize)]
struct Next {
    title: Option<String>,
    /// The song to carry on from: a video id, or else words to find it by.
    id: Option<String>,
    q: Option<String>,
}

fn queued(v: &Value) -> Option<Item> {
    let length = seconds(&text(&v["lengthText"]));
    song(v["videoId"].as_str()?, text(&v["title"]), &text(&v["longBylineText"]), picture(&v["thumbnail"]), length)
}

/// "MUSIC_VIDEO_TYPE_ATV" for the audio of a release, other words for videos.
fn kind_of(v: &Value) -> &str {
    v["navigationEndpoint"]["watchEndpoint"]["watchEndpointMusicSupportedConfigs"]["watchEndpointMusicConfig"]["musicVideoType"]
        .as_str()
        .unwrap_or_default()
}

/// The songs of a radio. An entry that has both a song and its music video is one song: the audio
/// release is queued, and the video is remembered beside it.
fn queue_of(page: &Value) -> Vec<Item> {
    fn walk(value: &Value, out: &mut Vec<Item>) {
        match value {
            Value::Object(map) => {
                for (name, inside) in map {
                    match name.as_str() {
                        "playlistPanelVideoWrapperRenderer" => out.extend(paired(inside)),
                        "playlistPanelVideoRenderer" => out.extend(queued(inside)),
                        _ => walk(inside, out),
                    }
                }
            }
            Value::Array(items) => items.iter().for_each(|inside| walk(inside, out)),
            _ => {}
        }
    }
    fn paired(wrapper: &Value) -> Option<Item> {
        let mut one = &wrapper["primaryRenderer"]["playlistPanelVideoRenderer"];
        let mut two = &wrapper["counterpart"][0]["counterpartRenderer"]["playlistPanelVideoRenderer"];
        if kind_of(two).ends_with("_ATV") {
            std::mem::swap(&mut one, &mut two);
        }
        let mut item = queued(one)?;
        if kind_of(one).ends_with("_ATV") {
            item.video = two["videoId"].as_str().and_then(video::id_of);
        }
        Some(item)
    }
    let mut found = vec![];
    walk(page, &mut found);
    found
}

/// What YouTube Music would play after a song.
async fn next(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Next>) -> Result<Json<Vec<Item>>, Failure> {
    allowed(&app, &who)?;
    blocking(move || {
        let cookie = signed_in(&app, &who);
        let found = |query: &str| -> Result<Vec<Item>, Failure> {
            let body = json!({ "query": query, "params": "EgWKAQIIAWoKEAkQBRAKEAMQBA==" });
            let page = music("search?", body, None)?;
            let mut rows = vec![];
            all(&page, "musicResponsiveListItemRenderer", &mut rows);
            Ok(rows.into_iter().filter_map(row).filter(|i| i.id.starts_with(youtube::PREFIX)).collect())
        };
        // The account's own radio first, then anyone's: a stale cookie shouldn't empty the queue.
        let radio = |id: &str| -> Result<Vec<Item>, Failure> {
            let body = json!({ "videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": true });
            let mut queue = vec![];
            if let Some(cookie) = cookie.as_deref() {
                queue = music("next?", body.clone(), Some(cookie)).map(|page| queue_of(&page)).unwrap_or_default();
            }
            if queue.len() < 2 {
                queue = queue_of(&music("next?", body, None)?);
            }
            // The first is the song itself.
            queue.retain(|i| i.id != format!("{}{id}", youtube::PREFIX));
            Ok(queue)
        };
        let own = wanted.id.as_deref().and_then(|id| id.strip_prefix(youtube::PREFIX)).and_then(video::id_of);
        let mut queue = match &own {
            Some(id) => radio(id)?,
            None => vec![],
        };
        if queue.is_empty() {
            // A very new, little-known or age-checked song has no radio. A search for it, and then
            // for others of its name, finds one that does.
            let title = wanted.title.unwrap_or_default();
            let mut failed = None;
            'searches: for (query, any) in searches(wanted.q.as_deref().unwrap_or_default(), &title) {
                let songs = match found(&query) {
                    Ok(songs) => songs,
                    Err(e) => {
                        failed = Some(e);
                        continue;
                    }
                };
                let fits = |song: &&Item| any || plain_words(&song.title).contains(&plain_words(&query));
                for song in songs.iter().filter(fits).take(3) {
                    queue = radio(song.id.strip_prefix(youtube::PREFIX).unwrap_or_default())?;
                    if !queue.is_empty() {
                        break 'searches;
                    }
                }
            }
            if let (true, Some(e)) = (queue.is_empty(), failed) {
                return Err(e);
            }
        }
        correct(&Fixes::load(&app), &mut queue);
        Ok(Json(queue))
    })
    .await
}

fn plain_words(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What to search for, in turn, to start a radio from a song. The flag says whether any result will
/// do; for a bare title only a song of that name will.
fn searches(query: &str, title: &str) -> Vec<(String, bool)> {
    let mut out = vec![];
    // YouTube has refused some searches for their punctuation, so the bare words are tried too.
    for (text, any) in [(query.to_string(), true), (plain_words(query), true)] {
        if !text.is_empty() && !out.iter().any(|(t, _)| *t == text) {
            out.push((text, any));
        }
    }
    let bracketed = title.split_once('(').and_then(|(_, rest)| rest.split_once(')')).map(|(inside, _)| inside);
    for name in [Some(title), bracketed].into_iter().flatten() {
        let name = plain_words(name);
        // A word or two names too many different songs.
        if name.split(' ').count() > 2 && !out.iter().any(|(t, _)| *t == name) {
            out.push((name, false));
        }
    }
    out
}

#[derive(Serialize)]
struct Artist {
    name: String,
    about: String,
    /// Such as "274M monthly audience".
    listeners: String,
    cover: Option<String>,
    /// Their most played songs.
    songs: Vec<Item>,
    /// The playlist holding all of those.
    all_songs: Option<String>,
    shelves: Vec<Shelf>,
}

fn artist_of(page: &Value) -> Artist {
    let none = Value::Null;
    let head = first(page, "musicImmersiveHeaderRenderer").or_else(|| first(page, "musicVisualHeaderRenderer")).unwrap_or(&none);
    let top = first(page, "musicShelfRenderer").unwrap_or(&none);
    let mut rows = vec![];
    all(top, "musicResponsiveListItemRenderer", &mut rows);
    Artist {
        name: text(&head["title"]),
        about: text(&head["description"]),
        listeners: text(&head["monthlyListenerCount"]),
        cover: picture(&head["thumbnail"]),
        songs: rows.into_iter().filter_map(row).collect(),
        all_songs: top["bottomEndpoint"]["browseEndpoint"]["browseId"].as_str().map(String::from),
        shelves: shelves_of(page),
    }
}

async fn artist(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Listed>) -> Result<Json<Artist>, Failure> {
    if !wanted.id.starts_with("UC") || wanted.id.len() > 100 || !wanted.id.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't an artist."));
    }
    blocking(move || {
        let mut artist = artist_of(&music("browse?", json!({ "browseId": wanted.id }), signed_in(&app, &who).as_deref())?);
        let songs = artist.songs.iter_mut().chain(artist.shelves.iter_mut().flat_map(|s| &mut s.items));
        correct(&Fixes::load(&app), songs);
        Ok(Json(artist))
    })
    .await
}

#[derive(Deserialize)]
struct Listed {
    id: String,
}

/// A playlist or album, and what its page says about it.
#[derive(Serialize)]
struct Collection {
    title: String,
    /// Such as "Single • 2026".
    kind: String,
    /// Who made it.
    by: String,
    /// Such as "2 songs • 6 minutes".
    length: String,
    cover: Option<String>,
    songs: Vec<Item>,
}

fn collection(page: &Value, more: &[Value]) -> Collection {
    let mut rows = vec![];
    // A playlist's own songs, without the suggestions a page may add under them.
    let own = first(page, "musicPlaylistShelfRenderer").unwrap_or(page);
    all(own, "musicResponsiveListItemRenderer", &mut rows);
    more.iter().for_each(|next| all(next, "musicResponsiveListItemRenderer", &mut rows));
    let mut songs: Vec<Item> = rows.into_iter().filter_map(row).collect();
    let none = Value::Null;
    let head = first(page, "musicResponsiveHeaderRenderer").unwrap_or(&none);
    let cover = picture(&head["thumbnail"]);
    let by = text(&head["straplineTextOne"]);
    // An album's rows leave out what its header says once for all of them.
    for song in &mut songs {
        if song.cover.is_none() {
            song.cover.clone_from(&cover);
        }
        if song.artists.is_empty() {
            song.artists.clone_from(&by);
        }
    }
    Collection { title: text(&head["title"]), kind: text(&head["subtitle"]), by, length: text(&head["secondSubtitle"]), cover, songs }
}

async fn list(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Listed>) -> Result<Json<Collection>, Failure> {
    if wanted.id.len() > 100 || !wanted.id.chars().all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)) {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a playlist."));
    }
    blocking(move || {
        let cookie = signed_in(&app, &who);
        let page = music("browse?", json!({ "browseId": wanted.id }), cookie.as_deref())?;
        // A long playlist comes a hundred songs at a time.
        let mut more: Vec<Value> = vec![];
        let mut token = first(&page, "musicPlaylistShelfRenderer").and_then(next_page);
        while let Some(wanted) = token.take().filter(|_| more.len() < 30) {
            let Ok(next) = music("browse?", json!({ "continuation": wanted }), cookie.as_deref()) else { break };
            token = next_page(&next);
            more.push(next);
        }
        let mut found = collection(&page, &more);
        correct(&Fixes::load(&app), &mut found.songs);
        Ok(Json(found))
    })
    .await
}

pub(crate) fn cache() -> PathBuf {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    var("LOCALAPPDATA")
        .or_else(|| var("XDG_CACHE_HOME"))
        // Not /tmp, which on Debian is kept in memory.
        .or_else(|| var("HOME").map(|home| home.join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("alignlyrics-player")
}

/// The file name an id is cached under.
fn key(id: &str) -> String {
    Sha1::digest(id.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn cached(folder: &Path, key: &str) -> Option<PathBuf> {
    folder
        .read_dir()
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| is_audio(p) && p.file_stem().is_some_and(|s| s == key))
}

/// The cached audio of a streamed song.
pub(crate) fn cached_song(id: &str) -> Option<PathBuf> {
    cached(&cache(), &key(id))
}

/// Deletes the longest unplayed files until the cache is back under its limit.
pub(crate) fn trim(folder: &Path, limit: u64, keep: &Path) {
    let Ok(entries) = folder.read_dir() else { return };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let data = e.metadata().ok().filter(|m| m.is_file())?;
            Some((data.modified().ok()?, data.len(), e.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, size, path) in files {
        if total <= limit {
            break;
        }
        if path != keep && std::fs::remove_file(&path).is_ok() {
            total -= size;
        }
    }
}

/// Where a cached song's audio came from.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Got {
    /// "Undertow" or "YouTube Music".
    from: String,
    /// Such as "flac" or "opus".
    format: String,
    /// The music server's id, when the audio came from there.
    #[serde(default)]
    id: Option<String>,
    /// Where the music server has it from: "Tidal" or "Subsonic".
    #[serde(default)]
    source: Option<String>,
    #[serde(flatten)]
    quality: Quality,
    /// YouTube's number for the format that came.
    #[serde(default)]
    format_id: Option<String>,
    /// Premium audio was asked for, whether or not there was any.
    #[serde(default)]
    premium: bool,
    /// Why the signed-in try failed, when it did.
    #[serde(default)]
    note: Option<String>,
    /// Which version of the player cached it.
    #[serde(default)]
    made: u8,
}

/// Raised when the music server should be asked again for what an older version cached.
const MADE: u8 = 3;

#[derive(Serialize, Deserialize, Clone, Copy, Default, Debug, PartialEq)]
struct Quality {
    #[serde(default)]
    lossless: bool,
    /// More than 16 bits, or more than 48,000 samples a second.
    #[serde(default)]
    hires: bool,
}

/// Read from the file itself, as the format's name alone doesn't say.
fn quality_of(path: &Path) -> Quality {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    let mut head = [0; 42];
    let read = std::fs::File::open(path).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head));
    match extension.as_str() {
        "flac" if read.is_ok() && head.starts_with(b"fLaC") => {
            let rate = u32::from(head[18]) << 12 | u32::from(head[19]) << 4 | u32::from(head[20]) >> 4;
            let bits = ((head[20] & 1) << 4 | head[21] >> 4) + 1;
            Quality { lossless: true, hires: bits > 16 || rate > 48_000 }
        }
        // The plain kind of WAV header: the rate at byte 24 and the bits at 34.
        "wav" if read.is_ok() && head.starts_with(b"RIFF") => {
            let rate = u32::from_le_bytes([head[24], head[25], head[26], head[27]]);
            Quality { lossless: true, hires: head[34] > 16 || rate > 48_000 }
        }
        "flac" | "wav" => Quality { lossless: true, hires: false },
        _ => Quality::default(),
    }
}

/// The real figures of an audio file, as ffprobe reads them, for the debug panel.
fn probe(path: &Path) -> Value {
    let run = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-of", "json", "-show_entries"])
        .arg("stream=codec_name,profile,sample_rate,channels,bits_per_raw_sample,bits_per_sample,bit_rate:format=format_name,bit_rate,size,duration")
        .arg(path)
        .output();
    match run {
        Ok(out) if out.status.success() => serde_json::from_slice(&out.stdout).unwrap_or(Value::Null),
        Ok(out) => json!({ "error": String::from_utf8_lossy(&out.stderr).trim() }),
        Err(e) => json!({ "error": format!("Could not start ffprobe: {e}") }),
    }
}

/// What is known about the audio of a song: one in the cache, or a library song (`lib:<file>`).
async fn debug(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Json<Value>, Failure> {
    blocking(move || {
        let (path, got) = match id.strip_prefix("lib:") {
            Some(file) => (app.song(file)?, Value::Null),
            None => {
                let note = cache().join(format!("{}.json", key(&id)));
                let got = std::fs::read_to_string(note).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
                (cached(&cache(), &key(&id)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That song isn't ready."))?, got)
            }
        };
        Ok(Json(json!({ "got": got, "file": probe(&path) })))
    })
    .await
}

/// The quality of a library song's file.
async fn quality(State(app): State<Arc<App>>, UrlPath(song): UrlPath<String>) -> Result<Json<Quality>, Failure> {
    Ok(Json(quality_of(&app.song(&song)?)))
}

/// What the page knows of a song, for finding it on the music server.
#[derive(Deserialize, Default)]
struct Hint {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: String,
    duration: Option<u32>,
}

/// What to tell the person when YouTube gives no audio: a plain first line, and under it what
/// yt-dlp said, which the debug panel shows. `signed` is what the signed-in try said.
fn refused(plain: &str, cookie: bool, signed: Option<&str>) -> String {
    let said = signed.unwrap_or(plain);
    if !youtube::is_age_check(plain) {
        return format!("YouTube wouldn't give the audio.\n{said}");
    }
    let todo = match (cookie, signed) {
        (true, Some(s)) if s.contains("no longer valid") || s.contains("LOGIN_INFO") => {
            "The saved cookie doesn't count as signed in any more. Copy a fresh one from a private window, then close that window."
        }
        (true, Some(s)) if s.contains("challenge") || s.contains("JavaScript runtime") => {
            "Signed-in playback needs Deno on this PC, and an up-to-date yt-dlp."
        }
        (false, _) => "Add your YouTube Music cookie in TunePlayer's settings to play it.",
        (true, None) => "Turn on \"Premium audio\" in TunePlayer's settings, so it is fetched signed in.",
        (true, Some(_)) => "Signing in didn't get past it. The debug panel's last error says why.",
    };
    format!("It's age-restricted. {todo}\n{said}")
}

/// The cookie to ask YouTube for Premium audio with, when that is wanted.
fn premium_cookie(app: &App, who: &Who) -> Option<String> {
    choices(app, who).premium.then(|| signed_in(app, who)).flatten()
}

/// Fetches a song into `folder` as `<key>.<ext>`: from the music server when it has it, as that can
/// be lossless, and from YouTube otherwise.
fn download(app: &App, who: &Who, id: &str, hint: &Hint, folder: &Path, key: &str) -> Result<(String, Got), Failure> {
    let sources = app.person(who).sources;
    let server = |id: &str| {
        sources.download_as(id, folder, key, "HI_RES").map(|name| {
            let got = Got { from: "Undertow".into(), id: Some(id.to_string()), source: sources.source_of(id), ..Got::default() };
            (name, got)
        })
    };
    let Some(link) = id.strip_prefix(youtube::PREFIX) else {
        return server(id).map_err(|e| fail(StatusCode::BAD_GATEWAY, e));
    };
    let link = video::id_of(link).ok_or_else(|| fail(StatusCode::BAD_REQUEST, "That isn't a YouTube video."))?;
    if !hint.title.is_empty() && !hint.artists.is_empty() {
        // Anything going wrong on the server's side is what the backup is for.
        let found = sources.same_song(&hint.artists, &hint.title, hint.duration);
        if let Some(got) = found.and_then(|id| server(&id).ok()) {
            return Ok(got);
        }
    }
    let mut got = Got { from: "YouTube Music".into(), ..Got::default() };
    if let Some(cookie) = premium_cookie(app, who) {
        got.premium = true;
        match youtube::fetch_audio(&link, folder, key, Some(&cookie)) {
            Ok((name, format_id, note)) => return Ok((name, Got { format_id, note, ..got })),
            // The normal quality, asked without the account, still plays the song.
            Err(e) => got.note = Some(format!("{e:#}")),
        }
    }
    let cookie = signed_in(app, who).is_some();
    let (name, format_id, _) = youtube::fetch_audio(&link, folder, key, None)
        .map_err(|e| fail(StatusCode::BAD_GATEWAY, refused(&format!("{e:#}"), cookie, got.note.as_deref())))?;
    Ok((name, Got { format_id, ..got }))
}

/// Has a song's audio in the cache. Songs are fetched one at a time each, so the next one can be
/// got ready while this one plays, and asking twice waits for the first.
fn fetch(app: &App, who: &Who, id: &str, hint: &Hint) -> Result<Got, Failure> {
    static BUSY: Mutex<Option<HashMap<String, Arc<Mutex<()>>>>> = Mutex::new(None);
    let lock = BUSY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().entry(id.to_string()).or_default().clone();
    let _one = lock.lock().unwrap_or_else(|e| e.into_inner());
    // The locks nobody holds are let go, or the list only grows.
    BUSY.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().retain(|_, one| Arc::strong_count(one) > 1);
    let folder = cache();
    std::fs::create_dir_all(&folder).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let key = key(id);
    let note = folder.join(format!("{key}.json"));
    let known = || std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str::<Got>(&t).ok()).unwrap_or_default();
    if let Some(old) = cached(&folder, &key) {
        let was = known();
        // An older version took CD quality only; and a YouTube copy from before Premium audio was
        // wanted is fetched again.
        let dated = was.made < 2 && was.id.is_some();
        let normal = was.id.is_none() && !youtube::is_premium_format(was.format_id.as_deref());
        let plain = normal && (!was.premium || was.made < MADE) && premium_cookie(app, who).is_some();
        if dated || plain {
            let _ = std::fs::remove_file(old);
        }
    }
    let (path, got) = match cached(&folder, &key) {
        Some(path) => {
            // Played again, so it is the last to be thrown out.
            let _ = std::fs::File::options().write(true).open(&path).and_then(|f| f.set_modified(std::time::SystemTime::now()));
            let got = Got { quality: quality_of(&path), ..known() };
            (path, got)
        }
        None => {
            let (name, got) = download(app, who, id, hint, &folder, &key)?;
            let path = folder.join(name);
            let format = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_string();
            let got = Got { format, quality: quality_of(&path), made: MADE, ..got };
            let _ = std::fs::write(&note, json!(got).to_string());
            (path, got)
        }
    };
    trim(&folder, CACHE_LIMIT, &path);
    Ok(got)
}

async fn ready(State(app): State<Arc<App>>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Query(hint): Query<Hint>) -> Result<Json<Got>, Failure> {
    blocking(move || fetch(&app, &who, &id, &hint).map(Json)).await
}

/// Only what `ready` has fetched is served, so a bare link can't start a download.
async fn stream(UrlPath(id): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    let path = cached(&cache(), &key(&id)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That song isn't ready."))?;
    match ServeFile::new(path).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

/// Where the video of a streamed song is kept, and what is known about it.
fn video_files(id: &str) -> (PathBuf, PathBuf) {
    let folder = cache();
    let key = key(id);
    (folder.join(format!("{key}.mv.mp4")), folder.join(format!("{key}.video.json")))
}

#[derive(Deserialize)]
struct Paired {
    #[serde(default)]
    title: String,
    #[serde(default)]
    artists: String,
    /// The video YouTube Music pairs with the song.
    video: Option<String>,
}

/// Finds the music video of a song that is in the cache, lined up with its sound. Null when there
/// is none that fits.
async fn find_video(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>, Query(wanted): Query<Paired>) -> Result<Json<Option<video::Video>>, Failure> {
    blocking(move || {
        let song = cached(&cache(), &key(&id)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That song isn't ready."))?;
        let (to, note) = video_files(&id);
        let _one = app.watching.lock().unwrap_or_else(|e| e.into_inner());
        let known: Option<Option<video::Video>> = std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str(&t).ok());
        match known {
            Some(None) => return Ok(Json(None)),
            Some(Some(found)) if to.is_file() => return Ok(Json(Some(found))),
            _ => {}
        }
        let report = |step| *app.progress.lock().unwrap_or_else(|e| e.into_inner()) = Some((id.clone(), step));
        let link = crate::eclipse::saved(&app.sources.key_file);
        let paired = wanted.video.as_deref().and_then(video::id_of);
        let name = format!("{} - {}", wanted.artists, wanted.title);
        let found = video::get(link.as_ref(), paired.as_deref(), &name, &song, &to, &report).map(|found| found.map(|(video, _)| video));
        *app.progress.lock().unwrap_or_else(|e| e.into_inner()) = None;
        let found = found.map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("{e:#}")))?;
        let _ = std::fs::write(note, json!(found).to_string());
        trim(&cache(), CACHE_LIMIT, &to);
        Ok(Json(found))
    })
    .await
}

async fn video_progress(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Json<Step> {
    let step = app.progress.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(song, _)| *song == id).map(|(_, s)| s.clone());
    Json(step.unwrap_or(Step { text: "Waiting to start".into(), percent: None }))
}

async fn show_video(UrlPath(id): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    let (path, _) = video_files(&id);
    if !path.is_file() {
        return Err(fail(StatusCode::NOT_FOUND, "No video."));
    }
    match ServeFile::new(path).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

#[derive(Deserialize)]
struct Wanted {
    title: String,
    artists: String,
    #[serde(default)]
    album: String,
    duration: Option<u32>,
}

/// Lyrics for a song that isn't in the library, from everywhere that has them, best first.
/// Nothing is saved.
async fn lyrics(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Query(wanted): Query<Wanted>) -> Result<Json<Vec<lyrics::Found>>, Failure> {
    blocking(move || {
        let artists = wanted.artists.split([',', '&']).map(str::trim).filter(|a| !a.is_empty()).map(String::from).collect();
        let album = Some(wanted.album.as_str()).filter(|a| !a.is_empty());
        // Marked as from a link, so the music server is asked by name and not by this made-up id.
        let id = format!("{}player", youtube::PREFIX);
        let track = Track::from_youtube(id, wanted.title.clone(), artists, album, wanted.duration.unwrap_or(0), None);
        let song = lyrics::Song { title: wanted.title, artists: wanted.artists, album: wanted.album, duration: wanted.duration };
        Ok(Json(lyrics::find(&app.person(&who).sources, &song, &track)))
    })
    .await
}

/// Gets the beat model, the first time automix is turned on.
async fn prepare_automix(State(app): State<Arc<App>>) -> Result<StatusCode, Failure> {
    blocking(move || {
        automix::fetch_model(&app.accounts.folder.join(automix::MODEL_NAME))
            .map(|()| StatusCode::NO_CONTENT)
            .map_err(|e| fail(StatusCode::BAD_GATEWAY, format!("Could not get the beat model. {e:#}")))
    })
    .await
}

/// The beats of a song that is in the cache, or of a library song (`lib:<file>`).
async fn beats(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Json<automix::Analysis>, Failure> {
    blocking(move || {
        let model = app.accounts.folder.join(automix::MODEL_NAME);
        if !model.is_file() {
            return Err(fail(StatusCode::PRECONDITION_REQUIRED, "Automix isn't set up."));
        }
        let path = match id.strip_prefix("lib:") {
            Some(file) => app.song(file)?,
            None => cached(&cache(), &key(&id)).ok_or_else(|| fail(StatusCode::NOT_FOUND, "That song isn't ready."))?,
        };
        let note = cache().join(format!("{}.beats", key(&id)));
        if let Some(known) = std::fs::read_to_string(&note).ok().and_then(|t| serde_json::from_str(&t).ok()) {
            return Ok(Json(known));
        }
        let found = automix::analyse(&model, &path).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?;
        let _ = std::fs::create_dir_all(cache()).and_then(|()| std::fs::write(note, json!(found).to_string()));
        Ok(Json(found))
    })
    .await
}

#[derive(Deserialize)]
struct Art {
    u: String,
}

/// Whether a picture's address is one of the places covers come from.
fn is_cover(url: &str, server: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let ours = server.split("//").nth(1).and_then(|s| s.split('/').next());
    // Only a plain name can be one of these: `[::1].ytimg.com` or `who@host` go somewhere else.
    let plain = host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let known = ["googleusercontent.com", "ytimg.com", "ggpht.com", "tidal.com"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")));
    (plain && known) || Some(host) == ours
}

/// Kinds of picture that can't run anything when opened by themselves, which SVG can.
fn is_picture(kind: &str) -> bool {
    let kind = kind.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
    matches!(kind.as_str(), "image/jpeg" | "image/png" | "image/webp" | "image/gif" | "image/avif")
}

/// A cover by way of this server, which lets the page take its colours.
async fn art(State(app): State<Arc<App>>, Query(wanted): Query<Art>) -> Result<Response, Failure> {
    blocking(move || {
        let failed = |e: ureq::Error| fail(StatusCode::BAD_GATEWAY, e);
        let agent = sources::agent();
        let mut url = wanted.u;
        let mut hops = 0;
        // Each place it is sent on to has to be a place covers come from too.
        let response = loop {
            if !is_cover(&url, &app.sources.undertow) {
                return Err(fail(StatusCode::BAD_REQUEST, "That isn't a cover."));
            }
            let response = agent.get(&url).config().max_redirects(0).build().call().map_err(failed)?;
            let next = response.headers().get(header::LOCATION).and_then(|v| v.to_str().ok());
            match next {
                Some(next) if response.status().is_redirection() && hops < 5 => {
                    url = match next.strip_prefix('/').filter(|n| !n.starts_with('/')) {
                        Some(path) => format!("https://{}/{path}", url["https://".len()..].split(['/', '?', '#']).next().unwrap_or_default()),
                        None => next.to_string(),
                    };
                    hops += 1;
                }
                _ => break response,
            }
        };
        let kind = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
        if !response.status().is_success() || !is_picture(&kind) {
            return Err(fail(StatusCode::NOT_FOUND, "No cover."));
        }
        let bytes = response.into_body().with_config().limit(10 * 1024 * 1024).read_to_vec().map_err(failed)?;
        let headers = [
            (header::CONTENT_TYPE, kind),
            (header::CACHE_CONTROL, "max-age=86400".into()),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::CONTENT_SECURITY_POLICY, "sandbox".into()),
        ];
        Ok((headers, bytes).into_response())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(text: &str) -> Value {
        json!({ "runs": [{ "text": text }] })
    }

    #[test]
    fn takes_a_byline_apart() {
        assert_eq!(byline("Song • A & B • Record • 3:05"), ("A & B".into(), "Record".into(), Some(185)));
        assert_eq!(byline("Rick Astley • 1.8B views • 19M likes"), ("Rick Astley".into(), "".into(), None));
        assert_eq!(seconds("1:02:03"), Some(3723));
        assert_eq!(seconds("2019"), None);
    }

    #[test]
    fn reads_shelves_and_queues() {
        let thumbs = json!({ "thumbnails": [{ "url": "https://lh3.googleusercontent.com/x=w60-h60-l90-rj" }] });
        let card = json!({ "musicTwoRowItemRenderer": { "title": runs("Mix"), "subtitle": runs("Playlist • Someone"),
            "thumbnailRenderer": thumbs, "navigationEndpoint": { "browseEndpoint": { "browseId": "VLabc" } } } });
        let page = json!({ "a": [{ "musicCarouselShelfRenderer": {
            "header": { "musicCarouselShelfBasicHeaderRenderer": { "title": runs("For you") } }, "contents": [card] } }] });
        let shelves = shelves_of(&page);
        assert_eq!(shelves[0].title, "For you");
        assert_eq!((shelves[0].items[0].kind, shelves[0].items[0].id.as_str()), ("list", "VLabc"));
        assert_eq!(shelves[0].items[0].cover.as_deref(), Some("https://lh3.googleusercontent.com/x=w544-h544-l90-rj"));
        let queue = json!({ "playlistPanelVideoRenderer": { "videoId": "dQw4w9WgXcQ", "title": runs("Song"),
            "longBylineText": runs("Artist • 2 views"), "lengthText": runs("3:34"), "thumbnail": thumbs } });
        let got = queue_of(&queue);
        assert_eq!((got[0].id.as_str(), got[0].artists.as_str(), got[0].duration), ("yt:dQw4w9WgXcQ", "Artist", Some(214)));
    }

    #[test]
    fn queues_a_song_and_its_video_once() {
        let entry = |id: &str, kind: &str| json!({ "playlistPanelVideoRenderer": { "videoId": id, "title": runs("Song"), "longBylineText": runs("A"),
            "navigationEndpoint": { "watchEndpoint": { "watchEndpointMusicSupportedConfigs": { "watchEndpointMusicConfig": { "musicVideoType": kind } } } } } });
        let page = json!({ "contents": [
            { "playlistPanelVideoWrapperRenderer": { "primaryRenderer": entry("aaaaaaaaaaa", "MUSIC_VIDEO_TYPE_OMV"),
                "counterpart": [{ "counterpartRenderer": entry("bbbbbbbbbbb", "MUSIC_VIDEO_TYPE_ATV") }] } },
            entry("ccccccccccc", "MUSIC_VIDEO_TYPE_ATV"),
        ] });
        let got = queue_of(&page);
        assert_eq!(got.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["yt:bbbbbbbbbbb", "yt:ccccccccccc"]);
        assert_eq!(got[0].video.as_deref(), Some("aaaaaaaaaaa"));
    }

    #[test]
    fn reads_quality_from_a_flac() {
        let flac = |rate: u32, bits: u8| {
            let mut head = [0u8; 42];
            head[..4].copy_from_slice(b"fLaC");
            head[18] = (rate >> 12) as u8;
            head[19] = (rate >> 4) as u8;
            head[20] = ((rate & 15) << 4) as u8 | 2 | ((bits - 1) >> 4);
            head[21] = (bits - 1) << 4;
            let path = std::env::temp_dir().join(format!("alignlyrics-q-{rate}-{bits}-{}.flac", std::process::id()));
            std::fs::write(&path, head).unwrap();
            let found = quality_of(&path);
            std::fs::remove_file(path).unwrap();
            found
        };
        assert_eq!(flac(44_100, 16), Quality { lossless: true, hires: false });
        assert!(flac(44_100, 24).hires && flac(96_000, 16).hires && flac(192_000, 24).hires);
    }

    #[test]
    fn searches_for_a_radio() {
        let got = searches("Some One DR. X (IN THE CRIB)", "DR. X (IN THE CRIB)");
        let text: Vec<&str> = got.iter().map(|g| g.0.as_str()).collect();
        assert_eq!(text, ["Some One DR. X (IN THE CRIB)", "some one dr x in the crib", "dr x in the crib", "in the crib"]);
        assert!(got[1].1 && !got[2].1);
    }

    #[test]
    fn reads_a_cookies_file() {
        let file = "# Netscape HTTP Cookie File\r\n.youtube.com\tTRUE\t/\tTRUE\t0\tSAPISID\ta\r\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tLOGIN_INFO\tb\r\n.example.com\tTRUE\t/\tTRUE\t0\tX\tc\r\n";
        assert_eq!(from_cookie_file(file).as_deref(), Some("SAPISID=a; LOGIN_INFO=b"));
        assert_eq!(from_cookie_file("SAPISID=a; B=c"), None);
    }

    #[test]
    fn explains_an_age_check() {
        let said = "yt-dlp said: ERROR: Sign in to confirm your age.";
        assert!(refused(said, false, None).starts_with("It's age-restricted. Add your"));
        assert!(refused(said, true, None).contains("Turn on"));
        assert!(refused(said, true, Some("x")).contains("last error"));
        assert!(refused(said, true, Some("cookies are no longer valid")).contains("private window"));
        assert!(refused(said, true, Some("n challenge solving failed")).contains("Deno"));
        assert!(refused("nothing", true, Some("x")).starts_with("YouTube wouldn't"));
    }

    #[test]
    fn signs_a_request() {
        let cookie = "A=1; __Secure-3PAPISID=secret; B=2";
        assert_eq!(cookie_value(cookie, "B"), Some("2"));
        let auth = authorization(cookie, 5).unwrap();
        assert!(auth.starts_with("SAPISIDHASH 5_") && auth.len() == "SAPISIDHASH 5_".len() + 40);
        assert!(authorization("A=1", 5).is_none());
    }

    #[test]
    fn only_fetches_covers() {
        let server = "https://music.example/v1";
        assert!(is_cover("https://lh3.googleusercontent.com/a", server));
        for no in ["https://[::1].ytimg.com/a", "https://10.0.0.1\\.ytimg.com/a", "https://who@host.ytimg.com/a"] {
            assert!(!is_cover(no, server), "{no}");
        }
        assert!(is_picture("image/JPEG; q=1") && !is_picture("image/svg+xml") && !is_picture("text/html"));
        assert!(is_cover("https://music.example/art/1", server));
        for no in ["http://i.ytimg.com/a", "https://evil.com/i.ytimg.com", "https://ytimg.com.evil.com/a", "https://127.0.0.1/a", "https://i.ytimg.com@evil.com/a"] {
            assert!(!is_cover(no, server), "{no}");
        }
    }

    #[test]
    fn empties_the_oldest_first() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-trim-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for (i, name) in ["old.opus", "new.opus"].iter().enumerate() {
            std::fs::write(folder.join(name), [0; 10]).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + i as u64);
            std::fs::File::options().write(true).open(folder.join(name)).unwrap().set_modified(at).unwrap();
        }
        trim(&folder, 15, &folder.join("new.opus"));
        assert!(!folder.join("old.opus").exists() && folder.join("new.opus").exists());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
