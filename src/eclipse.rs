//! Music videos from the Undertow server, asked for the way the Eclipse app asks: through the
//! owner's personal addon link. The link is a password, so it stays in a file beside the keys, is
//! never sent to a browser and is left out of every message.
use crate::sources::agent;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The file the link is kept in, beside the owner's keys.
const FILE: &str = "undertow-eclipse-link.txt";
/// The server saves at most 80 MB of a video.
const MAX_VIDEO: u64 = 200 * 1024 * 1024;

pub struct Link(String);

pub(crate) fn file(key_file: &Path) -> PathBuf {
    key_file.with_file_name(FILE)
}

/// The addon's address from a pasted link, with or without `/eclipse` or `/manifest.json`.
pub(crate) fn parse(text: &str) -> Option<Link> {
    let text = text.trim().trim_start_matches('\u{feff}');
    let text = text.split(['?', '#']).next()?.trim_end_matches('/');
    let text = text.strip_suffix("/manifest.json").unwrap_or(text);
    let text = text.strip_suffix("/eclipse").unwrap_or(text);
    let (server, token) = text.rsplit_once('/')?;
    let host = server.strip_prefix("https://").or_else(|| server.strip_prefix("http://"))?;
    let token_fits = (16..=64).contains(&token.len()) && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    (!host.is_empty() && !host.contains(char::is_whitespace) && token_fits).then(|| Link(format!("{server}/{token}/eclipse")))
}

/// The saved link, if there is one.
pub(crate) fn saved(key_file: &Path) -> Option<Link> {
    parse(&std::fs::read_to_string(file(key_file)).ok()?)
}

/// Keeps the link. An empty one forgets it.
pub(crate) fn save(key_file: &Path, text: &str) -> Result<()> {
    let path = file(key_file);
    if text.trim().is_empty() {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    let link = parse(text).context("That isn't an addon link from Undertow.")?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    crate::library::write_secret(&path, link.0).context("Could not save the link.")
}

/// The answer to a GET, or None for "there is nothing here".
fn get(url: &str, query: &[(&str, &str)]) -> Result<Option<ureq::Body>> {
    let mut request = agent().get(url);
    for (name, value) in query {
        request = request.query(*name, *value);
    }
    // A video that wasn't looked up yet is searched for and downloaded while this waits.
    // The error is not passed on: it can hold the link.
    let Ok(response) = request.config().timeout_recv_response(Some(Duration::from_secs(180))).build().call() else {
        bail!("Could not reach Undertow.");
    };
    match response.status().as_u16() {
        200..=299 => Ok(Some(response.into_body())),
        404 => Ok(None),
        401 | 403 => bail!("Undertow refused the addon link. It may be switched off or out of date."),
        429 => bail!("The addon link's play limit was reached."),
        status => bail!("Undertow said {status}."),
    }
}

impl Link {
    fn json(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>> {
        let Some(mut body) = get(&format!("{}{path}", self.0), query)? else { return Ok(None) };
        body.read_json().map(Some).ok().context("Undertow's answer made no sense.")
    }

    /// Saves the song's music video as `to`. None when Undertow has none. The second value is the
    /// video's YouTube id. `length` is the song's, in seconds.
    pub(crate) fn fetch(&self, artists: &str, title: &str, length: f64, to: &Path) -> Result<Option<String>> {
        let length = format!("{:.0}", length * 1000.0);
        let query = [("title", title), ("artist", artists), ("durationMs", &length), ("name", "AlignLyrics")];
        let Some(found) = self.json("/resolve", &query)? else { return Ok(None) };
        let Some(id) = found["item"]["id"].as_str() else { return Ok(None) };
        // Ids of the server's Subsonic songs have colons, which it wants as they are.
        let id: String = id.chars().filter(|c| c.is_ascii_alphanumeric() || ":-_.~".contains(*c)).collect();
        // Eclipse learns of a video from the answer that says how to play the song. The lowest
        // quality, as the audio isn't wanted and the server may prepare it.
        let Some(stream) = self.json(&format!("/stream/{id}"), &[("quality", "LOW"), ("name", "AlignLyrics")])? else { return Ok(None) };
        let Some(url) = stream["video"]["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://")) else {
            return Ok(None);
        };
        let Some(body) = get(url, &[])? else { return Ok(None) };
        let mut file = std::fs::File::create(to)?;
        let size = std::io::copy(&mut body.into_reader().take(MAX_VIDEO + 1), &mut file).ok().context("The video stopped coming.")?;
        if size > MAX_VIDEO {
            bail!("The video is too big.");
        }
        // ffmpeg opens a file as whatever it looks like, and a playlist can name other files here.
        if !is_video(to)? {
            bail!("Undertow didn't send a video.");
        }
        let id = url.split(['?', '#']).next().and_then(|u| u.rsplit('/').next()).and_then(crate::video::id_of);
        Ok(Some(id.unwrap_or_else(|| "undertow".into())))
    }
}

/// Whether a file starts the way an MP4 or a WebM does.
fn is_video(path: &Path) -> Result<bool> {
    let mut start = Vec::new();
    std::fs::File::open(path)?.take(12).read_to_end(&mut start)?;
    Ok(start.get(4..8) == Some(b"ftyp") || start.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addon_links() {
        let token = "abcdefghij0123456789";
        let base = format!("https://music.example.com/{token}/eclipse");
        for text in [
            base.clone(),
            format!("https://music.example.com/{token}"),
            format!(" {base}/manifest.json?name=Phone\n"),
            format!("\u{feff}{base}/"),
        ] {
            assert_eq!(parse(&text).map(|l| l.0), Some(base.clone()), "{text}");
        }
        for text in ["", "https://music.example.com", "https://music.example.com/short", "music.example.com/abcdefghij0123456789"] {
            assert!(parse(text).is_none(), "{text}");
        }
    }
}
