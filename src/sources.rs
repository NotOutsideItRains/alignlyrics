//! Song search and audio from the Undertow metadata API, and lyrics from LRCLIB or Undertow.
use crate::youtube;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;
use ureq::http::{header, Response};
use ureq::tls::{RootCerts, TlsConfig};
use ureq::{Agent, Body};

/// Holds the Undertow server's address, beside `start.bat` or in the settings folder. There is no
/// address built in: it is each person's own server.
const URL_FILE: &str = "undertow-url.txt";
pub const LRCLIB: &str = "https://lrclib.net/api";
const KEY_FILE: &str = "undertow-key.txt";
const MAX_AUDIO: u64 = 1024 * 1024 * 1024;
/// How far a lyrics entry's length may be from the song's before it counts as another edit.
const DURATION_SLACK: f64 = 3.0;

/// Where the services are and where the key is kept.
pub struct Sources {
    pub undertow: String,
    pub lrclib: String,
    /// Outside the songs folder, which may be synced to a cloud drive.
    pub key_file: PathBuf,
    /// Whether `UNDERTOW_API_KEY` counts: it is the key of whoever runs the app, not of other accounts.
    pub env: bool,
    /// For another account: the owner's sources, whose key is used while it has none of its own.
    pub owner: Option<Box<Sources>>,
}

impl Default for Sources {
    fn default() -> Self {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let config = var("APPDATA")
            .or_else(|| var("XDG_CONFIG_HOME"))
            .or_else(|| var("HOME").map(|home| home.join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        Sources {
            undertow: std::env::var("UNDERTOW_URL").ok().or_else(|| server_url(&config.join("alignlyrics"))).unwrap_or_default(),
            lrclib: LRCLIB.into(),
            key_file: config.join("alignlyrics").join(KEY_FILE),
            env: true,
            owner: None,
        }
    }
}

fn server_url(settings: &std::path::Path) -> Option<String> {
    let text = [PathBuf::from(URL_FILE), settings.join(URL_FILE)].iter().find_map(|p| std::fs::read_to_string(p).ok())?;
    let url = text.trim_start_matches('\u{feff}').trim().trim_end_matches('/');
    (!url.is_empty()).then(|| url.to_string())
}

/// Something that went wrong, in words for the page.
#[derive(Debug)]
pub enum Error {
    /// No key is saved, or the server refused it.
    Key(String),
    Other(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Error::Key(message) | Error::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

fn other(message: impl ToString) -> Error {
    Error::Other(message.to_string())
}

#[derive(Deserialize)]
struct Artist {
    name: String,
}

#[derive(Deserialize)]
struct Album {
    title: String,
    cover: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Deserialize)]
pub struct Track {
    id: String,
    title: String,
    version: Option<String>,
    #[serde(default)]
    artists: Vec<Artist>,
    album: Option<Album>,
    duration: Option<u32>,
    #[serde(default)]
    explicit: bool,
    /// TIDAL marks music made by AI. False means unmarked, not proven human.
    #[serde(default)]
    ai: bool,
    source: Option<String>,
}

impl Track {
    /// A song known from a YouTube link, not from the music server.
    pub fn from_youtube(
        id: String,
        title: String,
        artists: Vec<String>,
        album: Option<&str>,
        duration: u32,
        cover: Option<&str>,
    ) -> Track {
        let cover = cover.map(|url| [("1280x720".to_string(), url.to_string())].into());
        let album = (album.is_some() || cover.is_some())
            .then(|| Album { title: album.unwrap_or_default().to_string(), cover });
        Track {
            id,
            title,
            version: None,
            artists: artists.into_iter().map(|name| Artist { name }).collect(),
            album,
            duration: Some(duration),
            explicit: false,
            ai: false,
            source: Some("YouTube".into()),
        }
    }

    /// Takes the details someone has corrected, before the song is named and its lyrics looked for.
    pub(crate) fn correct(&mut self, fix: &crate::details::Details) {
        self.title = fix.title.clone();
        self.version = None;
        // Kept as one name: a band's own name can have a comma in it.
        if !fix.artists.is_empty() {
            self.artists = vec![Artist { name: fix.artists.clone() }];
        }
        if !fix.album.is_empty() {
            match &mut self.album {
                Some(album) => album.title = fix.album.clone(),
                None => self.album = Some(Album { title: fix.album.clone(), cover: None }),
            }
        }
        if let Some(explicit) = fix.explicit {
            self.explicit = explicit;
        }
    }

    pub fn marks(&self) -> (bool, bool) {
        (self.explicit, self.ai)
    }

    fn full_title(&self) -> String {
        match self.version.as_deref().filter(|v| !v.is_empty()) {
            Some(version) => format!("{} ({version})", self.title),
            None => self.title.clone(),
        }
    }

    /// "Artist - Title", safe to use as a file name on Windows.
    pub fn file_stem(&self) -> String {
        let artists: Vec<&str> = self.artists.iter().map(|a| a.name.as_str()).collect();
        let artists = if artists.is_empty() { "Unknown artist".into() } else { artists.join(", ") };
        let name = format!("{artists} - {}", self.full_title());
        let safe = |c: char| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c };
        // Short enough to leave room for the suffixes, in the bytes other file systems count.
        let mut stem = String::new();
        for c in name.chars().map(safe) {
            if stem.len() + c.len_utf8() > 180 {
                break;
            }
            stem.push(c);
        }
        stem.trim().trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']).to_string()
    }
}

/// A search result as the page shows it.
#[derive(Serialize)]
pub struct Found {
    id: String,
    title: String,
    artists: String,
    album: String,
    duration: Option<u32>,
    cover: Option<String>,
    explicit: bool,
    ai: bool,
    source: String,
}

impl Track {
    /// The album cover whose width is closest to `wanted` from above, or the largest there is.
    pub fn cover(&self, wanted: u32) -> Option<String> {
        let cover = self.album.as_ref()?.cover.as_ref()?;
        let width = |size: &str| size.split('x').next().and_then(|s| s.parse().ok()).unwrap_or(0u32);
        let mut sizes: Vec<(u32, &String)> = cover.iter().map(|(size, url)| (width(size), url)).collect();
        sizes.sort();
        let at = sizes.iter().position(|(size, _)| *size >= wanted).unwrap_or(sizes.len().saturating_sub(1));
        sizes.get(at).map(|(_, url)| (*url).clone())
    }
}

/// Letters and digits only, so punctuation and case don't keep two names apart.
fn words(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Track {
    /// Whether a file called `name` is this track.
    fn is_named(&self, name: &str) -> bool {
        if words(&self.file_stem()) == words(name) {
            return true;
        }
        let Some((artists, title)) = name.split_once(" - ") else { return false };
        let artists = format!(" {} ", words(artists));
        let title = words(title);
        (title == words(&self.title) || title == words(&self.full_title()))
            && self.artists.iter().any(|a| !words(&a.name).is_empty() && artists.contains(&format!(" {} ", words(&a.name))))
    }
}

impl From<Track> for Found {
    fn from(track: Track) -> Self {
        let title = track.full_title();
        let artists = track.artists.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        // The smallest picture that still looks sharp as a thumbnail.
        let cover = track.cover(80);
        let album = track.album.map(|a| a.title).unwrap_or_default();
        let source = track.source.unwrap_or_default();
        Found { id: track.id, title, artists, album, duration: track.duration, cover, explicit: track.explicit, ai: track.ai, source }
    }
}

/// Lyrics ready to save beside a song.
#[derive(Debug, PartialEq)]
pub struct Lyrics {
    pub text: String,
    pub synced: bool,
    pub from: &'static str,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LrclibEntry {
    duration: Option<f64>,
    #[serde(default)]
    instrumental: bool,
    plain_lyrics: Option<String>,
    synced_lyrics: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiLine {
    start_ms: u64,
    #[serde(default)]
    duration_ms: u64,
    #[serde(default)]
    text: String,
    background: Option<String>,
    #[serde(default)]
    words: Vec<ApiWord>,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct ApiWord {
    start_ms: u64,
    duration_ms: u64,
    text: String,
    background: bool,
}

/// A line's start, end and words, each word with its own start and end, all in milliseconds.
pub type TimedLine = (u64, u64, Vec<(u64, u64, String)>);

/// The API's word timings. A word keeps a space after it where the line has one there, so that the
/// parts of one word stay together. Backing vocals follow the main words, in brackets.
fn words_of(lines: &[ApiLine]) -> Vec<TimedLine> {
    let mut out = vec![];
    for line in lines {
        let mut words: Vec<(u64, u64, String)> = vec![];
        for back in [false, true] {
            let whole = if back { line.background.as_deref().unwrap_or(&line.text) } else { &line.text };
            let mut rest = whole;
            let mine: Vec<&ApiWord> = line.words.iter().filter(|w| w.background == back && !w.text.trim().is_empty()).collect();
            for (i, word) in mine.iter().enumerate() {
                let bare = word.text.trim();
                let spaced = match rest.find(bare) {
                    Some(at) => {
                        rest = &rest[at + bare.len()..];
                        rest.starts_with(char::is_whitespace) || word.text.ends_with(char::is_whitespace)
                    }
                    None => true,
                };
                let mut text = bare.to_string();
                if back && i == 0 && !text.starts_with('(') {
                    text.insert(0, '(');
                }
                if back && i + 1 == mine.len() && !text.ends_with(')') {
                    text.push(')');
                }
                if spaced || i + 1 == mine.len() {
                    text.push(' ');
                }
                words.push((word.start_ms, word.start_ms + word.duration_ms, text));
            }
        }
        let begin = words.iter().map(|w| w.0).min();
        let end = words.iter().map(|w| w.1).max();
        if let (Some(begin), Some(end)) = (begin, end) {
            out.push((begin, end, words));
        }
    }
    out
}

#[derive(Deserialize)]
struct ApiLyrics {
    lines: Option<Vec<ApiLine>>,
    text: Option<String>,
}

/// Line-synced LRC from the API's lines, with a blank timed line wherever the singing pauses.
fn lrc_of(lines: &[ApiLine]) -> String {
    let stamp = |ms: u64| format!("[{:02}:{:02}.{:02}]", ms / 60_000, ms / 1000 % 60, ms / 10 % 100);
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let mut text = line.text.trim().to_string();
        if let Some(back) = line.background.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            let back = if back.starts_with('(') { back.to_string() } else { format!("({back})") };
            text = format!("{text} {back}").trim().to_string();
        }
        let _ = writeln!(out, "{}{text}", stamp(line.start_ms));
        let end = line.start_ms + line.duration_ms;
        if line.duration_ms > 0 && lines.get(i + 1).is_none_or(|next| next.start_ms > end + 1000) {
            let _ = writeln!(out, "{}", stamp(end));
        }
    }
    out
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// A track id as part of a path. The server wants the colons of "sub:<server>:<song>" as they are,
/// whatever its description says about encoding them: `%3A` gets "No such endpoint".
fn segment(id: &str) -> String {
    encode(id).replace("%3A", ":")
}

/// The file extension for what the stream sent. Subsonic servers send songs in whatever format they keep.
fn extension_of(content_type: &str) -> Option<&'static str> {
    Some(match content_type.split(';').next()?.trim().to_ascii_lowercase().as_str() {
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "m4a",
        "audio/aac" | "audio/aacp" => "aac",
        "audio/mpeg" | "audio/mp3" => "mp3",
        "audio/ogg" | "application/ogg" => "ogg",
        "audio/opus" => "opus",
        "audio/webm" => "webm",
        "audio/wav" | "audio/x-wav" => "wav",
        _ => return None,
    })
}

pub(crate) fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(15)))
        // The first request for a track can take a while to prepare.
        .timeout_recv_response(Some(Duration::from_secs(90)))
        .timeout_recv_body(Some(Duration::from_secs(600)))
        .user_agent("AlignLyrics/0.1")
        // Trusts what Windows trusts, such as an antivirus that reads HTTPS traffic.
        .tls_config(TlsConfig::builder().root_certs(RootCerts::PlatformVerifier).build())
        .build()
        .into()
}

impl Sources {
    fn key(&self) -> Option<String> {
        let own = std::env::var("UNDERTOW_API_KEY").ok().filter(|_| self.env).or_else(|| std::fs::read_to_string(&self.key_file).ok());
        let own = own.map(|key| key.trim().trim_start_matches('\u{feff}').to_string()).filter(|key| !key.is_empty());
        own.or_else(|| self.owner.as_ref()?.key())
    }

    pub fn has_key(&self) -> bool {
        self.key().is_some()
    }

    pub fn save_key(&self, key: &str) -> Result<()> {
        let folder = self.key_file.parent().context("The key file has no folder.")?;
        std::fs::create_dir_all(folder)?;
        crate::library::write_secret(&self.key_file, key.trim())
            .with_context(|| format!("Could not write {}", self.key_file.display()))
    }

    /// A GET with the key. The key goes to the Undertow server only.
    fn undertow(&self, path: &str) -> Result<Response<Body>, Error> {
        let missing = match self.owner {
            Some(_) => "The owner of this AlignLyrics needs to add an Undertow API key. You can also add your own.",
            None => "Add your Undertow API key to search.",
        };
        let key = self.key().ok_or_else(|| Error::Key(missing.into()))?;
        if self.undertow.is_empty() {
            return Err(Error::Key("No Undertow server is set. Put its address in undertow-url.txt and restart.".into()));
        }
        let response = agent()
            .get(format!("{}{path}", self.undertow))
            .header(header::AUTHORIZATION, format!("Bearer {key}"))
            .call()
            .map_err(|e| other(format!("Could not reach the music server: {e}")))?;
        let status = response.status().as_u16();
        match status {
            200..=299 => Ok(response),
            401 => Err(Error::Key("The music server didn't accept the API key.".into())),
            429 => Err(other("The API key's request limit was reached. Wait a minute and try again.")),
            _ => {
                let mut body = response.into_body();
                let said = body.read_json::<serde_json::Value>().ok();
                let said = said.as_ref().and_then(|v| v["error"]["message"].as_str());
                Err(other(format!("The music server said {status}: {}", said.unwrap_or("no reason given"))))
            }
        }
    }

    fn undertow_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        let mut body = self.undertow(path)?.into_body();
        body.read_json().map_err(|e| other(format!("The music server's answer made no sense: {e}")))
    }

    pub fn search(&self, query: &str) -> Result<Vec<Found>, Error> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            tracks: Vec<Track>,
        }
        let page: Page = self.undertow_json(&format!("/search?type=track&limit=25&q={}", encode(query)))?;
        Ok(page.tracks.into_iter().map(Found::from).collect())
    }

    /// The tracks a file name ("Artist - Title") stands for. A wrong match is worse than none, so
    /// only the same title by one of the same artists counts.
    pub fn named(&self, name: &str) -> Result<Vec<Track>, Error> {
        #[derive(Deserialize)]
        struct Page {
            #[serde(default)]
            tracks: Vec<Track>,
        }
        let query = name.replacen(" - ", " ", 1);
        let page: Page = self.undertow_json(&format!("/search?type=track&limit=25&q={}", encode(&query)))?;
        Ok(page.tracks.into_iter().filter(|track| track.is_named(name)).collect())
    }

    /// The server's copy of a song found elsewhere: the same title by the same artist, of about the
    /// same length, so that a remix or a live take doesn't stand in for it.
    pub fn same_song(&self, artists: &str, title: &str, duration: Option<u32>) -> Option<String> {
        let close = |t: &Track| match (t.duration, duration) {
            (Some(theirs), Some(ours)) => (f64::from(theirs) - f64::from(ours)).abs() <= DURATION_SLACK,
            _ => true,
        };
        let found = self.named(&format!("{artists} - {title}")).ok()?;
        found.into_iter().find(close).map(|t| t.id)
    }

    /// The cover of the song a file is named after.
    pub fn find_cover(&self, name: &str) -> Result<Option<String>, Error> {
        Ok(self.named(name)?.iter().filter_map(|track| track.cover(640)).find(|url| url.starts_with("https://")))
    }

    pub fn track(&self, id: &str) -> Result<Track, Error> {
        self.undertow_json(&format!("/tracks/{}", segment(id)))
    }

    /// Saves the track's audio as `<stem>.flac`, `.mp3` or the like in `folder` and returns the file's name.
    pub fn download(&self, id: &str, folder: &Path, stem: &str) -> Result<String, Error> {
        self.download_as(id, folder, stem, "CD")
    }

    /// Where the server has a track from, as it reports it: "Tidal", or "Subsonic" for any of its
    /// Subsonic servers. None when it doesn't say.
    pub fn source_of(&self, id: &str) -> Option<String> {
        let track: serde_json::Value = self.undertow_json(&format!("/tracks/{}", segment(id))).ok()?;
        let source = track["source"].as_str().filter(|s| !s.is_empty())?;
        Some(if source.eq_ignore_ascii_case("tidal") { "Tidal" } else { "Subsonic" }.to_string())
    }

    /// `download` in one of the server's qualities: "CD" is 16-bit FLAC, "HI_RES" the best it has.
    pub fn download_as(&self, id: &str, folder: &Path, stem: &str, quality: &str) -> Result<String, Error> {
        let response = self.undertow(&format!("/tracks/{}/stream?quality={quality}", segment(id)))?;
        let kind = response.headers().get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or_default();
        let extension =
            extension_of(kind).ok_or_else(|| other(format!("The music server sent {kind:?} instead of audio.")))?;
        let name = format!("{stem}.{extension}");
        let part = folder.join(format!("{name}.part"));
        let save = || -> std::io::Result<()> {
            let mut body = response.into_body();
            let mut reader = body.with_config().limit(MAX_AUDIO).reader();
            let mut file = std::fs::File::create(&part)?;
            std::io::copy(&mut reader, &mut file)?;
            std::fs::rename(&part, folder.join(&name))
        };
        save().map_err(|e| {
            let _ = std::fs::remove_file(&part);
            other(format!("The download stopped: {e}"))
        })?;
        Ok(name)
    }

    fn lrclib<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Option<T>, Error> {
        let fail = |e: ureq::Error| other(format!("Could not ask LRCLIB: {e}"));
        let response = agent().get(format!("{}{path}", self.lrclib)).call().map_err(fail)?;
        match response.status().as_u16() {
            200 => response.into_body().read_json().map(Some).map_err(fail),
            404 => Ok(None),
            status => Err(other(format!("LRCLIB said {status}."))),
        }
    }

    /// LRCLIB's entries for the track: the exact match first, then search results of about the same length.
    fn lrclib_entries(&self, track: &Track) -> Result<Vec<LrclibEntry>, Error> {
        let Some(artist) = track.artists.first().map(|a| encode(&a.name)) else { return Ok(vec![]) };
        let title = encode(&track.full_title());
        let mut found = vec![];
        let album = track.album.as_ref().filter(|a| !a.title.is_empty());
        if let (Some(album), Some(duration)) = (album, track.duration) {
            let album = encode(&album.title);
            let path = format!("/get?artist_name={artist}&track_name={title}&album_name={album}&duration={duration}");
            found.extend(self.lrclib::<LrclibEntry>(&path)?);
        }
        if found.iter().any(|e| e.synced_lyrics.is_some() || e.instrumental) {
            return Ok(found);
        }
        let close = |e: &LrclibEntry| match (e.duration, track.duration) {
            (Some(theirs), Some(ours)) => (theirs - f64::from(ours)).abs() <= DURATION_SLACK,
            _ => false,
        };
        let mut titles = vec![title, encode(&track.title)];
        titles.dedup();
        for title in titles {
            let path = format!("/search?artist_name={artist}&track_name={title}");
            let results: Vec<LrclibEntry> = self.lrclib(&path)?.unwrap_or_default();
            found.extend(results.into_iter().filter(close));
        }
        Ok(found)
    }

    /// A song from a link has no id on the server, but the server may still have it by name.
    fn server_id(&self, track: &Track) -> Option<String> {
        if !track.id.starts_with(youtube::PREFIX) {
            return Some(track.id.clone());
        }
        self.named(&track.file_stem()).ok().and_then(|found| found.into_iter().next()).map(|t| t.id)
    }

    /// The server's word-by-word lyrics for a track, when it has them.
    pub fn timed_words(&self, track: &Track) -> Option<Vec<TimedLine>> {
        let id = self.server_id(track)?;
        let ours = self.undertow_json::<ApiLyrics>(&format!("/tracks/{}/lyrics", segment(&id))).ok()?;
        Some(words_of(&ours.lines?)).filter(|l| !l.is_empty())
    }

    /// The best lyrics for a track: LRCLIB's synced, Undertow's synced, then plain in the same order.
    /// The second value says what could not be asked.
    pub fn lyrics(&self, track: &Track) -> (Option<Lyrics>, Vec<String>) {
        let mut notes = vec![];
        let entries = self.lrclib_entries(track).unwrap_or_else(|e| {
            notes.push(e.to_string());
            vec![]
        });
        let filled = |s: &&String| !s.trim().is_empty();
        let lrclib = |text: &String, synced| Lyrics { text: text.clone(), synced, from: "LRCLIB" };
        if let Some(text) = entries.iter().find_map(|e| e.synced_lyrics.as_ref().filter(filled)) {
            return (Some(lrclib(text, true)), notes);
        }
        // A key without lyrics access gets 403, and a song without lyrics 404. Both are worth saying.
        let ours = self.server_id(track).and_then(|id| {
            let ours = self.undertow_json::<ApiLyrics>(&format!("/tracks/{}/lyrics", segment(&id)));
            ours.map_err(|e| notes.push(format!("No lyrics from Undertow. {e}"))).ok()
        });
        if let Some(lines) = ours.as_ref().and_then(|l| l.lines.as_deref()).filter(|l| !l.is_empty()) {
            return (Some(Lyrics { text: lrc_of(lines), synced: true, from: "Undertow" }), notes);
        }
        if let Some(text) = entries.iter().find_map(|e| e.plain_lyrics.as_ref().filter(filled)) {
            return (Some(lrclib(text, false)), notes);
        }
        if let Some(text) = ours.and_then(|l| l.text).filter(|t| !t.trim().is_empty()) {
            return (Some(Lyrics { text, synced: false, from: "Undertow" }), notes);
        }
        if entries.iter().any(|e| e.instrumental) {
            notes.push("LRCLIB lists this song as instrumental.".into());
        }
        (None, notes)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_member_uses_the_owners_key_until_they_have_their_own() {
        let folder = std::env::temp_dir().join(format!("alignlyrics-keys-{}", std::process::id()));
        let sources = |name: &str, owner| super::Sources { undertow: String::new(), lrclib: String::new(), key_file: folder.join(name), env: false, owner };
        let member = sources("member", Some(Box::new(sources("owner", None))));
        assert!(!member.has_key());
        sources("owner", None).save_key("ut_owner").unwrap();
        assert_eq!(member.key().as_deref(), Some("ut_owner"));
        member.save_key("ut_mine").unwrap();
        assert_eq!(member.key().as_deref(), Some("ut_mine"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}

#[cfg(test)]
mod more_tests {
    use super::*;

    #[test]
    fn keeps_the_servers_word_timings() {
        let line: ApiLine = serde_json::from_str(
            r#"{"startMs":100,"text":"Sunlight now","background":"yeah","words":[{"startMs":100,"durationMs":100,"text":"Sun"},{"startMs":200,"durationMs":100,"text":"light "},{"startMs":300,"durationMs":100,"text":"now"},{"startMs":150,"durationMs":50,"text":"yeah","background":true}]}"#,
        )
        .unwrap();
        let lines = words_of(&[line]);
        let text: Vec<&str> = lines[0].2.iter().map(|w| w.2.as_str()).collect();
        assert_eq!(text, ["Sun", "light ", "now ", "(yeah) "]);
        assert_eq!((lines[0].0, lines[0].1), (100, 400));
    }

    fn track(title: &str, artist: &str) -> Track {
        serde_json::from_value(serde_json::json!({ "id": "1", "title": title, "artists": [{ "name": artist }] })).unwrap()
    }

    #[test]
    fn names_an_import_as_corrected() {
        let mut track = Track::from_youtube("yt:a".into(), "Unstuck (feat. starxrayne)".into(), vec!["BBpanzu".into()], None, 100, None);
        let fix = crate::details::Details { title: "Unstuck".into(), artists: "BBpanzu, starxrayne".into(), album: "One".into(), ..Default::default() };
        track.correct(&fix);
        assert_eq!(track.file_stem(), "BBpanzu, starxrayne - Unstuck");
    }

    #[test]
    fn names_files_safely() {
        assert_eq!(track("What?/Why: <3.", "AC\\DC").file_stem(), "AC_DC - What__Why_ _3");
        assert_eq!(track("Title", "..").file_stem(), "- Title");
        assert!(track(&"é".repeat(300), "A").file_stem().len() <= 180);
    }

    #[test]
    fn encodes_queries() {
        assert_eq!(encode("a b&c=1/é"), "a%20b%26c%3D1%2F%C3%A9");
        assert_eq!(segment("sub:0a1f:b c/d"), "sub:0a1f:b%20c%2Fd");
        assert_eq!(extension_of("audio/mpeg; charset=binary"), Some("mp3"));
        assert_eq!(extension_of("text/html"), None);
    }

    #[test]
    fn writes_lines_with_pauses() {
        let line = |start_ms, duration_ms, text: &str, background: Option<&str>| ApiLine { words: vec![],
            start_ms,
            duration_ms,
            text: text.into(),
            background: background.map(String::from),
        };
        let lines = [line(1000, 2000, "One", None), line(3200, 1000, "Two", Some("oh")), line(61_000, 500, "Three", None)];
        assert_eq!(
            lrc_of(&lines),
            "[00:01.00]One\n[00:03.20]Two (oh)\n[00:04.20]\n[01:01.00]Three\n[01:01.50]\n"
        );
    }
}

#[cfg(test)]
mod cover_tests {
    use super::*;

    #[test]
    fn matches_a_file_name_to_a_track() {
        let track: Track = serde_json::from_value(serde_json::json!({
            "id": "1", "title": "ash.", "artists": [{ "name": "shteppi" }, { "name": "Teto" }]
        }))
        .unwrap();
        assert!(track.is_named("shteppi - ash."));
        assert!(track.is_named("shteppi, Teto - Ash"));
        assert!(!track.is_named("someone - ash"));
        assert!(!track.is_named("shteppi - ashes"));
    }
}
