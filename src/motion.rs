//! Moving covers for lyrics videos: Apple Music's animated artwork and Spotify's Canvas. Both are off
//! until turned on, and nothing is sent anywhere while they are.
//!
//! The Canvas request follows https://github.com/Delitefully/spotify-canvas-downloader (GPL-3.0), and
//! the sign-in that replaced the one there follows https://github.com/goszc/spotify-lyrics-api.
//! Apple's covers come from the public API of https://github.com/m8tec/apple-music-animated-artworks.
use crate::sources::agent;
use anyhow::{anyhow, bail, ensure, Context, Result};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use std::path::Path;
use std::process::{Command, Stdio};

/// What the user has turned on.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Allowed {
    pub apple: bool,
    pub spotify: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Apple,
    Canvas,
}

impl Kind {
    pub fn parse(name: &str) -> Option<Kind> {
        match name {
            "apple" => Some(Kind::Apple),
            "canvas" => Some(Kind::Canvas),
            _ => None,
        }
    }

    pub fn suffix(self) -> &'static str {
        match self {
            Kind::Apple => crate::library::APPLE,
            Kind::Canvas => crate::library::CANVAS,
        }
    }
}

const BROWSER: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/127.0.0.0 Safari/537.36";
const SPOTIFY: &str = "https://open.spotify.com";
const CANVASES: &str = "https://gew1-spclient.spotify.com/canvaz-cache/v0/canvases";
/// Spotify's sign-in needs a key that changes now and then. This list is kept up to date by others.
const KEYS: &str = "https://raw.githubusercontent.com/xyloflake/spot-secrets-go/main/secrets/secretDict.json";

fn get(url: &str, headers: &[(&str, &str)]) -> Result<(u16, Vec<u8>)> {
    let mut request = agent().get(url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.call()?;
    let status = response.status().as_u16();
    Ok((status, response.into_body().with_config().limit(4 * 1024 * 1024).read_to_vec()?))
}

/* ---------- Apple ---------- */

fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// The album named in the audio file's own tags.
fn album_of(song: &Path) -> Option<String> {
    let run = Command::new("ffmpeg").args(["-hide_banner", "-nostdin", "-i"]).arg(song).output().ok()?;
    String::from_utf8_lossy(&run.stderr).lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        (key.trim().eq_ignore_ascii_case("album") && !value.trim().is_empty()).then(|| value.trim().to_string())
    })
}

/// The address of the animated cover's playlist, from a pasted Apple Music link or the song's names.
fn apple_playlist(song: &Path, link: &str) -> Result<String> {
    let url = if link.is_empty() {
        let name = song.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let (artist, title) = name.split_once(" - ").context("Name the file \"Artist - Title\", or paste the Apple Music link.")?;
        // A single is often its own album.
        let album = album_of(song).unwrap_or_else(|| title.to_string());
        format!(
            "https://artwork.m8tec.top/api/v1/artwork/search?artist={}&album={}&title={}",
            encode(artist),
            encode(&album),
            encode(title)
        )
    } else {
        ensure!(link.starts_with("https://music.apple.com/"), "Paste a link that starts with https://music.apple.com/.");
        format!("https://artwork.m8tec.top/api/v1/artwork/url?url={}", encode(link))
    };
    let (status, body) = get(&url, &[]).context("Could not reach artwork.m8tec.top.")?;
    ensure!(status != 429, "artwork.m8tec.top is busy. Try again in a minute.");
    let found: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    match found["url"].as_str() {
        Some(url) if status == 200 && url.starts_with("https://mvod.itunes.apple.com/") => Ok(url.to_string()),
        _ => bail!("Apple has no animated cover for this album, or it wasn't found. Pasting its Apple Music link may help."),
    }
}

/// Of the sizes in a master playlist, the smallest H.264 one that is at least 600 wide.
fn pick_variant(master: &str) -> Option<&str> {
    let mut lines = master.lines();
    let mut found: Vec<(bool, u32, &str)> = vec![];
    while let Some(line) = lines.next() {
        let Some(info) = line.strip_prefix("#EXT-X-STREAM-INF:") else { continue };
        let width = info.split("RESOLUTION=").nth(1).and_then(|r| r.split('x').next()?.parse().ok()).unwrap_or(0u32);
        let url = lines.next()?.trim();
        found.push((info.contains("avc1"), width, url));
    }
    found.sort_by_key(|&(avc, width, _)| (!avc, width < 600, if width < 600 { u32::MAX - width } else { width }));
    found.first().map(|f| f.2)
}

/* ---------- Spotify ---------- */

/// The six digits Spotify's web player sends with a sign-in.
fn code(key: &[u8], seconds: u64) -> String {
    let mut mac = Hmac::<Sha1>::new_from_slice(key).expect("any length of key works");
    mac.update(&(seconds / 30).to_be_bytes());
    let hash = mac.finalize().into_bytes();
    let at = (hash[19] & 0x0f) as usize;
    let number = u32::from_be_bytes([hash[at], hash[at + 1], hash[at + 2], hash[at + 3]]) & 0x7fff_ffff;
    format!("{:06}", number % 1_000_000)
}

/// The newest key in the list, and its version.
fn newest_key(list: &[u8]) -> Result<(u32, Vec<u8>)> {
    let all: std::collections::HashMap<String, Vec<u8>> = serde_json::from_slice(list).context("The key list could not be read.")?;
    let (version, cipher) = all
        .iter()
        .filter_map(|(version, cipher)| Some((version.parse::<u32>().ok()?, cipher)))
        .max_by_key(|(version, _)| *version)
        .context("The key list is empty.")?;
    let key = cipher.iter().enumerate().map(|(i, byte)| (byte ^ ((i % 33) as u8 + 9)).to_string()).collect::<String>();
    Ok((version, key.into_bytes()))
}

/// Signs in as the owner of the cookie and returns a short-lived token.
fn token(cookie: &str) -> Result<String> {
    let (status, list) = get(KEYS, &[]).context("Could not reach GitHub for Spotify's sign-in key.")?;
    ensure!(status == 200, "GitHub did not give the sign-in key ({status}).");
    let (version, key) = newest_key(&list)?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs();
    let server = get(&format!("{SPOTIFY}/api/server-time"), &[("User-Agent", BROWSER)])
        .ok()
        .and_then(|(_, body)| serde_json::from_slice::<serde_json::Value>(&body).ok()?["serverTime"].as_u64())
        .unwrap_or(now);
    let url = format!(
        "{SPOTIFY}/api/token?reason=init&productType=web-player&totp={}&totpServer={}&totpVer={version}",
        code(&key, now),
        code(&key, server)
    );
    let cookie = format!("sp_dc={cookie}");
    let headers = [("User-Agent", BROWSER), ("App-Platform", "WebPlayer"), ("Referer", SPOTIFY), ("Cookie", cookie.as_str())];
    let (status, body) = get(&url, &headers).context("Could not reach Spotify.")?;
    let answer: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    // A cookie that has run out still gets a token, but a signed-out one.
    ensure!(
        !matches!(status, 401 | 403) && answer["isAnonymous"].as_bool() != Some(true),
        "Spotify didn't accept the cookie. Copy a fresh sp_dc from open.spotify.com and save it again."
    );
    answer["accessToken"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow!("Spotify refused to sign in ({status}). It may have changed how it does this."))
}

/// The 22-character id in a track link.
pub fn track_id(link: &str) -> Option<&str> {
    let rest = link.trim().strip_prefix("spotify:track:").or_else(|| {
        let path = link.trim().strip_prefix("https://open.spotify.com/")?;
        path.split_once("track/").map(|(_, rest)| rest)
    })?;
    let id = rest.split(['?', '/', '#']).next()?;
    (id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(id)
}

/// One length-prefixed protobuf field. Everything sent here is shorter than 128 bytes.
fn field(number: u8, bytes: &[u8]) -> Vec<u8> {
    let mut out = vec![number << 3 | 2, bytes.len() as u8];
    out.extend_from_slice(bytes);
    out
}

fn varint(bytes: &mut &[u8]) -> Option<u64> {
    let mut value = 0u64;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = bytes.split_first()?;
        *bytes = rest;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Some(value);
        }
    }
    None
}

/// The text and message fields with this number in a protobuf message.
fn fields(mut bytes: &[u8], wanted: u64) -> Vec<&[u8]> {
    let mut found = vec![];
    while let Some(tag) = varint(&mut bytes) {
        let skip = match tag & 7 {
            0 => varint(&mut bytes).map(|_| 0),
            1 => Some(8),
            2 => varint(&mut bytes).and_then(|n| usize::try_from(n).ok()),
            5 => Some(4),
            _ => None,
        };
        let Some((value, rest)) = skip.and_then(|n| bytes.split_at_checked(n)) else { break };
        if tag >> 3 == wanted && tag & 7 == 2 {
            found.push(value);
        }
        bytes = rest;
    }
    found
}

/// The address of a track's Canvas video.
fn canvas_url(cookie: &str, link: &str) -> Result<String> {
    let id = track_id(link).context("Paste the song's Spotify link (Share, then Copy song link).")?;
    let token = token(cookie)?;
    let body = field(1, &field(1, format!("spotify:track:{id}").as_bytes()));
    let response = agent()
        .post(CANVASES)
        .header("Authorization", &format!("Bearer {token}"))
        .header("Content-Type", "application/x-protobuf")
        .header("User-Agent", BROWSER)
        .send(&body[..])
        .context("Could not reach Spotify.")?;
    ensure!(response.status().as_u16() == 200, "Spotify didn't give the Canvas ({}).", response.status());
    let answer = response.into_body().with_config().limit(1024 * 1024).read_to_vec()?;
    // Field 1 is each canvas, and field 2 of that its address. Some are still pictures.
    fields(&answer, 1)
        .into_iter()
        .flat_map(|canvas| fields(canvas, 2))
        .filter_map(|url| std::str::from_utf8(url).ok())
        .find(|url| url.starts_with("https://canvaz.scdn.co/") && url.split('?').next().is_some_and(|u| u.ends_with(".mp4")))
        .map(String::from)
        .context("This track has no Canvas video.")
}

/* ---------- Spotify search ---------- */

/// The web player's own search. Spotify names each of its queries by a hash, which changes when they
/// change the player, so a newer one is read from the player when this one is refused.
const SEARCH: &str = "https://api-partner.spotify.com/pathfinder/v2/query";
const SEARCH_HASH: &str = "b02683192a98dde7966b5e6655a79eeb62713eab703eda9902c932818dd52751";
const SCRIPTS: &str = "https://open.spotifycdn.com/cdn/build/web-player/";

/// A track that may be the song.
#[derive(Debug, PartialEq, Serialize)]
pub struct Match {
    pub id: String,
    pub title: String,
    pub artists: String,
    pub album: String,
    pub seconds: u64,
}

fn text_of(url: &str) -> Result<String> {
    let response = agent().get(url).header("User-Agent", BROWSER).call().context("Could not reach Spotify.")?;
    ensure!(response.status().as_u16() == 200, "Spotify didn't give its web player ({}).", response.status());
    Ok(String::from_utf8_lossy(&response.into_body().with_config().limit(32 * 1024 * 1024).read_to_vec()?).into_owned())
}

/// The addresses the search page's script may be at, from the web player's main script.
fn search_scripts(main: &str) -> Vec<String> {
    let name = "xpui-routes-search";
    let Some((before, _)) = main.split_once(&format!(":\"{name}\"")) else { return vec![] };
    let id = &before[before.trim_end_matches(|c: char| c.is_ascii_digit()).len()..];
    if id.is_empty() {
        return vec![];
    }
    main.match_indices(&format!("{id}:\""))
        .filter_map(|(at, found)| {
            // Not the tail of a longer number.
            if main[..at].ends_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            let hash = main.get(at + found.len()..at + found.len() + 9)?.strip_suffix('"')?;
            hash.bytes().all(|b| b.is_ascii_hexdigit()).then(|| format!("{SCRIPTS}{name}.{hash}.js"))
        })
        .collect()
}

/// The hash of the track search, as written in a script.
fn hash_in(script: &str) -> Option<&str> {
    let (_, rest) = script.split_once("\"searchTracks\",\"query\",\"")?;
    rest.get(..64).filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Reads the current hash from Spotify's web player.
fn current_hash() -> Result<String> {
    let page = text_of(SPOTIFY)?;
    let main = page
        .split('"')
        .find(|part| part.starts_with(&format!("{SCRIPTS}web-player.")) && part.ends_with(".js"))
        .context("Spotify's web player has changed, so it can't be searched. Paste the song's link instead.")?;
    let main = text_of(main)?;
    if let Some(hash) = hash_in(&main) {
        return Ok(hash.to_string());
    }
    for url in search_scripts(&main) {
        if let Some(hash) = text_of(&url).ok().as_deref().and_then(hash_in) {
            return Ok(hash.to_string());
        }
    }
    bail!("Spotify's web player has changed, so it can't be searched. Paste the song's link instead.")
}

fn ask_search(token: &str, words: &str, hash: &str) -> Result<(u16, String)> {
    let query = serde_json::json!({
        "variables": {
            "searchTerm": words, "offset": 0, "limit": 5, "numberOfTopResults": 5, "includeAudiobooks": false,
            "includePreReleases": false, "includeAuthors": false, "includeArtistHasConcertsField": false,
        },
        "operationName": "searchTracks",
        "extensions": { "persistedQuery": { "version": 1, "sha256Hash": hash } },
    });
    let response = agent()
        .post(SEARCH)
        .header("Authorization", &format!("Bearer {token}"))
        .header("App-Platform", "WebPlayer")
        .header("Content-Type", "application/json")
        .header("User-Agent", BROWSER)
        .header("Origin", SPOTIFY)
        .send(query.to_string().as_bytes())
        .context("Could not reach Spotify.")?;
    let status = response.status().as_u16();
    let body = response.into_body().with_config().limit(4 * 1024 * 1024).read_to_vec()?;
    Ok((status, String::from_utf8_lossy(&body).into_owned()))
}

/// The tracks in a search answer.
fn matches(answer: &serde_json::Value) -> Vec<Match> {
    let text = |v: &serde_json::Value| v.as_str().unwrap_or_default().to_string();
    answer["data"]["searchV2"]["tracksV2"]["items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| {
            let track = &item["item"]["data"];
            let id = track["uri"].as_str()?.strip_prefix("spotify:track:")?.to_string();
            let artists: Vec<String> = track["artists"]["items"].as_array()?.iter().map(|a| text(&a["profile"]["name"])).collect();
            Some(Match {
                id,
                title: text(&track["name"]),
                artists: artists.join(", "),
                album: text(&track["albumOfTrack"]["name"]),
                seconds: (track["duration"]["totalMilliseconds"].as_u64().unwrap_or(0) + 500) / 1000,
            })
        })
        .collect()
}

/// How long the audio file is, in seconds.
fn length_of(song: &Path) -> Option<u64> {
    let run = Command::new("ffmpeg").args(["-hide_banner", "-nostdin", "-i"]).arg(song).output().ok()?;
    let text = String::from_utf8_lossy(&run.stderr);
    let clock = text.split_once("Duration: ")?.1.split(',').next()?;
    let seconds = clock.split(':').try_fold(0.0, |sum, part| Some(sum * 60.0 + part.trim().parse::<f64>().ok()?))?;
    Some(seconds.round() as u64)
}

/// Looks the song up on Spotify, by what was typed or else by the file's "Artist - Title".
pub fn search(song: &Path, typed: &str, cookie: Option<&str>) -> Result<Vec<Match>> {
    let cookie = cookie.context("Save your Spotify cookie first.")?;
    let name = song.file_stem().unwrap_or_default().to_string_lossy().replacen(" - ", " ", 1);
    let words: String = if typed.trim().is_empty() { name.trim() } else { typed.trim() }.chars().take(200).collect();
    let token = token(cookie)?;
    let (mut status, mut body) = ask_search(&token, &words, SEARCH_HASH)?;
    if status == 412 || body.contains("PersistedQueryNotFound") || body.contains("Invalid query hash") {
        (status, body) = ask_search(&token, &words, &current_hash()?)?;
    }
    ensure!(status != 429, "Spotify is busy. Try again in a minute.");
    ensure!(status == 200, "Spotify didn't answer the search ({status}). Paste the song's link instead.");
    let answer: serde_json::Value = serde_json::from_str(&body).context("Spotify's answer could not be read.")?;
    ensure!(answer["data"]["searchV2"].is_object(), "Spotify didn't answer the search. Paste the song's link instead.");
    let mut found = matches(&answer);
    // A track as long as the file is most likely the same recording, so those go first.
    if let Some(length) = length_of(song) {
        found.sort_by_key(|m| m.seconds.abs_diff(length) > 3);
    }
    Ok(found)
}

/* ---------- Saving ---------- */

/// Finds the moving cover and saves it beside the song as a small silent MP4.
pub fn fetch(kind: Kind, song: &Path, link: &str, cookie: Option<&str>) -> Result<()> {
    let link = link.trim();
    let source = match kind {
        Kind::Canvas => canvas_url(cookie.context("Save your Spotify cookie first.")?, link)?,
        Kind::Apple => {
            let master = apple_playlist(song, link)?;
            let (status, body) = get(&master, &[("User-Agent", BROWSER)]).context("Could not reach Apple.")?;
            ensure!(status == 200, "Apple didn't give the cover ({status}).");
            match pick_variant(&String::from_utf8_lossy(&body)) {
                Some(url) if url.starts_with("https://mvod.itunes.apple.com/") => url.to_string(),
                Some(url) if !url.contains("://") => format!("{}/{url}", master.rsplit_once('/').map_or("", |m| m.0)),
                Some(_) => bail!("Apple's playlist points somewhere unexpected."),
                None => master,
            }
        }
    };
    let target = crate::pipeline::beside(song, kind.suffix());
    let part = target.with_extension("part.mp4");
    let done = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-protocol_whitelist", "https,tls,tcp,crypto", "-i"])
        .arg(&source)
        .args(["-t", "30", "-an", "-vf", "scale='min(720,iw)':-2", "-c:v", "libx264", "-preset", "veryfast"])
        .args(["-crf", "20", "-pix_fmt", "yuv420p", "-threads", "4", "-movflags", "+faststart"])
        .arg(&part)
        .stdout(Stdio::null())
        .output()
        .context("Could not start ffmpeg. Is it installed?")?;
    if !done.status.success() || std::fs::rename(&part, &target).is_err() {
        let _ = std::fs::remove_file(&part);
        bail!("The clip could not be saved: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_in_codes_and_links() {
        // RFC 6238's SHA-1 example.
        assert_eq!(code(b"12345678901234567890", 59), "287082");
        let (version, key) = newest_key(br#"{"9":[1],"61":[9,10]}"#).unwrap();
        assert_eq!((version, key), (61, b"00".to_vec()));
        let id = "4uLU6hMCjMI75M1A2tKUQC";
        assert_eq!(track_id(&format!("https://open.spotify.com/intl-de/track/{id}?si=x")), Some(id));
        assert_eq!(track_id(&format!("spotify:track:{id}")), Some(id));
        assert_eq!(track_id("https://example.com/track/4uLU6hMCjMI75M1A2tKUQC"), None);
    }

    #[test]
    fn reads_searches() {
        let main = r#"x={4406:"xpui-routes-search",1:"a"}[e]+{14406:"ffffffff",4406:"57c7d794"}[e]"#;
        assert_eq!(search_scripts(main), [format!("{SCRIPTS}xpui-routes-search.57c7d794.js")]);
        let hash = "ab".repeat(32);
        assert_eq!(hash_in(&format!(r#"new l("searchTracks","query","{hash}",null)"#)), Some(hash.as_str()));
        let answer = serde_json::json!({"data": {"searchV2": {"tracksV2": {"items": [{"item": {"data": {
            "uri": "spotify:track:0q6LuUqGLUiCPP1cbdwFs3", "name": "On Melancholy Hill",
            "artists": {"items": [{"profile": {"name": "Gorillaz"}}]},
            "albumOfTrack": {"name": "Plastic Beach"}, "duration": {"totalMilliseconds": 233866}}}}]}}}});
        let found = matches(&answer);
        assert_eq!((found[0].artists.as_str(), found[0].seconds, found.len()), ("Gorillaz", 234, 1));
    }

    #[test]
    fn reads_answers() {
        let canvas = field(2, b"https://canvaz.scdn.co/a.cnvs.mp4");
        let answer = field(1, &canvas);
        assert_eq!(fields(fields(&answer, 1)[0], 2)[0], b"https://canvaz.scdn.co/a.cnvs.mp4");
        assert!(fields(&[0x0a, 0xff], 1).is_empty());
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:CODECS=\"hvc1\",RESOLUTION=768x768\nh\n#EXT-X-STREAM-INF:CODECS=\"avc1\",RESOLUTION=486x486\ns\n#EXT-X-STREAM-INF:CODECS=\"avc1\",RESOLUTION=2160x2160\nbig\n#EXT-X-STREAM-INF:CODECS=\"avc1\",RESOLUTION=768x768\nright\n";
        assert_eq!(pick_variant(master), Some("right"));
    }
}
