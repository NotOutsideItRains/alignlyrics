//! The lyrics provider for other apps on the home network: read-only, and only with the key.
use crate::library;
use crate::server::{blocking, fail, App, Failure, Song};
use anyhow::{Context, Result};
use axum::{
    extract::{Path as UrlPath, Query, Request, State},
    http::{header, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

/// The key other apps send, made the first time it is needed and kept in `file`.
pub fn key(file: &Path) -> Result<String> {
    if let Some(key) = std::fs::read_to_string(file).ok().map(|k| k.trim().to_string()).filter(|k| !k.is_empty()) {
        return Ok(key);
    }
    let mut bytes = [0u8; 20];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("Could not make an API key: {e}"))?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let folder = file.parent().context("The key file has no folder.")?;
    std::fs::create_dir_all(folder)?;
    crate::library::write_secret(file, &key).with_context(|| format!("Could not write {}", file.display()))?;
    Ok(key)
}

#[derive(Deserialize, Default)]
struct Params {
    q: Option<String>,
    artist: Option<String>,
    title: Option<String>,
    format: Option<String>,
    lang: Option<String>,
}

#[derive(Serialize)]
struct Entry {
    id: String,
    title: String,
    artist: String,
    explicit: bool,
    ai: bool,
    /// "own", "generated", "untimed" or null.
    lyrics: Option<&'static str>,
    languages: Vec<String>,
}

/// "Artist - Title" file names split in two.
fn split(name: &str) -> (&str, &str) {
    name.split_once(" - ").unwrap_or(("", name))
}

/// The corrected artist and title, or else the file name's.
fn called(song: &Song) -> (&str, &str) {
    match &song.fixed {
        Some(fixed) => (&fixed.artists, &fixed.title),
        None => split(&song.name),
    }
}

fn entry(song: &Song) -> Entry {
    let (artist, title) = called(song);
    let lyrics = if song.ttml {
        Some("own")
    } else if song.aligned {
        Some("generated")
    } else {
        song.lyrics.then_some("untimed")
    };
    Entry {
        id: song.name.clone(),
        title: title.into(),
        artist: artist.into(),
        explicit: song.explicit,
        ai: song.ai,
        lyrics,
        languages: library::translations(&song.path).into_keys().collect(),
    }
}

fn songs_of(app: &App) -> Result<Vec<Song>, Failure> {
    app.songs().map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))
}

/// Letters and digits only, so punctuation and case don't matter.
fn plain(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn list(State(app): State<Arc<App>>, Query(params): Query<Params>) -> Result<Json<Vec<Entry>>, Failure> {
    blocking(move || {
        let q = plain(params.q.as_deref().unwrap_or_default());
        let songs = songs_of(&app)?;
        let named = |s: &Song| {
            let (artist, title) = called(s);
            plain(&s.name).contains(&q) || plain(&format!("{artist} - {title}")).contains(&q)
        };
        let wanted = songs.iter().filter(|s| named(s));
        Ok(Json(wanted.map(|s| entry(s)).collect()))
    })
    .await
}

async fn one(State(app): State<Arc<App>>, UrlPath(id): UrlPath<String>) -> Result<Json<Entry>, Failure> {
    blocking(move || {
        let songs = songs_of(&app)?;
        let song = songs.iter().find(|s| s.name == id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such song."))?;
        Ok(Json(entry(song)))
    })
    .await
}

fn lyrics(song: &Song, params: &Params) -> Result<Response, Failure> {
    let format = params.format.as_deref().unwrap_or("ttml");
    let kind = match format {
        "ttml" => "application/ttml+xml; charset=utf-8",
        "elrc" | "lrc" | "txt" => "text/plain; charset=utf-8",
        _ => return Err(fail(StatusCode::BAD_REQUEST, "Ask for format=ttml, elrc, lrc or txt.")),
    };
    let lang = params.lang.as_deref().map(str::to_uppercase);
    if lang.as_deref().is_some_and(|l| !library::is_language(l)) {
        return Err(fail(StatusCode::BAD_REQUEST, "That isn't a language code."));
    }
    let text = library::export(&song.path, format, lang.as_deref())
        .map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}")))?
        .ok_or_else(|| fail(StatusCode::NOT_FOUND, "This song has no lyrics in that form."))?;
    Ok(([(header::CONTENT_TYPE, kind)], text).into_response())
}

async fn by_id(
    State(app): State<Arc<App>>,
    UrlPath(id): UrlPath<String>,
    Query(params): Query<Params>,
) -> Result<Response, Failure> {
    blocking(move || {
        let songs = songs_of(&app)?;
        let song = songs.iter().find(|s| s.name == id).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such song."))?;
        lyrics(song, &params)
    })
    .await
}

/// For a player that knows what it is playing but not our ids.
async fn by_name(State(app): State<Arc<App>>, Query(params): Query<Params>) -> Result<Response, Failure> {
    blocking(move || {
        let title = plain(params.title.as_deref().unwrap_or_default());
        if title.is_empty() {
            return Err(fail(StatusCode::BAD_REQUEST, "Give a title, and an artist if you know it."));
        }
        let artist = format!(" {} ", plain(params.artist.as_deref().unwrap_or_default()));
        let songs = songs_of(&app)?;
        // The same title, by an artist the two names share.
        let fits = |(theirs, name): (&str, &str)| {
            let theirs = format!(" {} ", plain(theirs));
            plain(name) == title && (artist.trim().is_empty() || theirs.contains(&artist) || artist.contains(&theirs))
        };
        // A player may still know the song by what it was called before a correction.
        let song = songs.iter().find(|s| fits(called(s))).or_else(|| songs.iter().find(|s| fits(split(&s.name))));
        let song = song.ok_or_else(|| fail(StatusCode::NOT_FOUND, "No such song."))?;
        lyrics(song, &params)
    })
    .await
}

/// `?key=`, `X-Api-Key` or `Authorization: Bearer`.
fn sent_key(request: &Request) -> Option<String> {
    let header = |name: &str| request.headers().get(name).and_then(|v| v.to_str().ok());
    let bearer = header("authorization").and_then(|v| v.strip_prefix("Bearer "));
    let query = request.uri().query().and_then(|q| q.split('&').find_map(|p| p.strip_prefix("key=")));
    header("x-api-key").or(bearer).or(query).map(str::to_string)
}

async fn keyed(State(key): State<Arc<str>>, request: Request, next: Next) -> Response {
    // Takes the same time however much of a wrong key is right.
    let right = |sent: &str| {
        sent.len() == key.len() && sent.bytes().zip(key.bytes()).fold(0, |all, (a, b)| all | (a ^ b)) == 0
    };
    // Browsers ask before sending a header, without the key.
    let mut response = if request.method() == Method::OPTIONS {
        (StatusCode::NO_CONTENT, [(header::ACCESS_CONTROL_ALLOW_HEADERS, "authorization, x-api-key")]).into_response()
    } else if sent_key(&request).is_some_and(|sent| right(&sent)) {
        next.run(request).await
    } else {
        (StatusCode::UNAUTHORIZED, "Send the API key from AlignLyrics.").into_response()
    };
    response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    response
}

/// Everything another device can reach. Nothing here changes the library.
pub(crate) fn router(app: Arc<App>, key: Arc<str>) -> Router {
    Router::new()
        .route("/v1/songs", get(list))
        .route("/v1/songs/{id}", get(one))
        .route("/v1/songs/{id}/lyrics", get(by_id))
        .route("/v1/lyrics", get(by_name))
        .layer(middleware::from_fn_with_state(key, keyed))
        .with_state(app)
}
