//! A song from a YouTube or YouTube Music link, for music the music server doesn't have.
//!
//! The link is best an Art Track (YouTube Music's song: the cover with the audio), which names the
//! artist, title and album. The audio is kept as YouTube has it, usually Opus, and is not converted.
use crate::library::is_audio;
use crate::sources::{self, Track};
use crate::video::{self, Scratch};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

/// What a track id from a link starts with.
pub const PREFIX: &str = "yt:";
/// Anything longer is a mix or a stream, not a song.
const LONGEST: f64 = 1800.0;

/// Whether the search box holds a YouTube address rather than words to search for.
pub fn is_link(text: &str) -> bool {
    let text = text.trim();
    let rest = text.strip_prefix("https://").or_else(|| text.strip_prefix("http://")).unwrap_or(text);
    let host = rest.split('/').next().unwrap_or_default();
    let host = ["www.", "m.", "music."].iter().find_map(|sub| host.strip_prefix(sub)).unwrap_or(host);
    matches!(host, "youtube.com" | "youtu.be")
}

/// The song at a video id, as the rest of the app knows songs.
pub fn track(id: &str) -> Result<Track> {
    let info = video::json(&["-J", "--no-playlist", "--", &video::page(id)])?;
    track_of(id, &info)
}

/// A title without the bracketed notes of an upload, such as "(Official Video)".
fn without_notes(title: &str) -> String {
    let notes = ["official", "video", "audio", "lyric", "lyrics", "visualizer", "visualiser", "mv", "hd", "4k"];
    let is_note = |part: &str| part.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| notes.contains(&w));
    let mut out = String::new();
    let mut rest = title;
    while let Some(open) = rest.find(['(', '[']) {
        let close = if rest[open..].starts_with('(') { ')' } else { ']' };
        let Some(length) = rest[open..].find(close) else { break };
        let end = open + length + 1;
        out.push_str(&rest[..open]);
        if !is_note(&rest[open..end]) {
            out.push_str(&rest[open..end]);
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn track_of(id: &str, info: &Value) -> Result<Track> {
    let text = |key: &str| info[key].as_str().map(str::trim).filter(|s| !s.is_empty());
    let title = text("title").ok_or_else(|| anyhow!("That video has no title."))?;
    let Some(duration) = info["duration"].as_f64().filter(|d| *d > 0.0 && *d <= LONGEST) else {
        bail!("That video is too long for a song, or is a live stream.");
    };
    let mut artists: Vec<&str> = info["artists"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    if artists.is_empty() {
        artists.extend(text("artist"));
    }
    let mut artists: Vec<String> = artists.into_iter().map(String::from).collect();
    let mut seen = std::collections::HashSet::new();
    artists.retain(|a| seen.insert(a.to_lowercase()));
    // Ordinary uploads are usually titled "Artist - Title" and say nothing else about the song.
    let title = match text("track") {
        Some(track) if !artists.is_empty() => track.to_string(),
        _ => {
            let title = without_notes(title);
            let channel = text("channel").or_else(|| text("uploader")).unwrap_or_default();
            let channel = channel.trim_end_matches(" - Topic").trim_end_matches("VEVO").trim();
            let (artist, song) = match title.split_once(" - ").or_else(|| title.split_once(" – ")) {
                Some((artist, song)) => (artist.trim(), song.trim()),
                None => (channel, title.as_str()),
            };
            if artists.is_empty() && !artist.is_empty() {
                artists.push(artist.to_string());
            }
            song.to_string()
        }
    };
    let cover = text("thumbnail").filter(|url| url.starts_with("https://"));
    Ok(Track::from_youtube(format!("{PREFIX}{id}"), title, artists, text("album"), duration.round() as u32, cover))
}

/// Saves the audio as `<stem>.opus`, or `.m4a` and the like, in `folder` and returns the file's name.
pub fn download(id: &str, folder: &Path, stem: &str) -> Result<String> {
    fetch_audio(id, folder, stem, None).map(|(name, ..)| name)
}

/// The text of a `Cookie:` header as the cookie file yt-dlp reads.
fn cookie_file(header: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for (name, value) in header.split(';').filter_map(|part| part.trim().split_once('=')) {
        out += &format!(".youtube.com\tTRUE\t/\tTRUE\t2147483647\t{name}\t{value}\n");
    }
    out
}

/// The file's name, which of YouTube's formats it is, and why it isn't a Premium one.
pub type Audio = (String, Option<String>, Option<String>);

/// YouTube's 256 kbps formats.
pub fn is_premium_format(format: Option<&str>) -> bool {
    matches!(format, Some("774" | "141"))
}

/// `download`, saying also which of YouTube's formats came. With a signed-in `cookie` it asks as
/// that account through YouTube Music, where Premium has 256 kbps audio (774 is Opus, 141 AAC).
pub fn fetch_audio(id: &str, folder: &Path, stem: &str, cookie: Option<&str>) -> Result<Audio> {
    let Some(cookie) = cookie else { return attempt(id, folder, stem, None) };
    // YouTube Music's client is the one with Premium's formats. An age check is passed by others,
    // so a signed-in request that fails is asked once more through them.
    attempt(id, folder, stem, Some((cookie, "web_music,default", "774/141/ba[acodec=opus]/ba")))
        .or_else(|_| attempt(id, folder, stem, Some((cookie, "default,web_creator", "774/141/ba[acodec=opus]/ba/b"))))
}

/// The warnings that explain why signing in didn't work, after the error itself.
fn clues(stderr: &str, cookie: &str) -> String {
    let telling = ["no longer valid", "rotated", "challenge", "JavaScript runtime", "PO Token", "age-verification", "PO token"];
    let mut found: Vec<&str> = vec![];
    for line in stderr.lines().filter(|l| l.starts_with("WARNING") && telling.iter().any(|t| l.contains(t))) {
        if !found.contains(&line) && found.len() < 4 {
            found.push(line);
        }
    }
    if !cookie.split(';').any(|part| part.trim().starts_with("LOGIN_INFO=")) {
        found.push("The saved cookie has no LOGIN_INFO part, so yt-dlp doesn't count it as signed in.");
    }
    found.iter().map(|line| format!(" | {line}")).collect()
}

/// Whether yt-dlp stopped at YouTube's age check.
pub fn is_age_check(said: &str) -> bool {
    said.contains("confirm your age") || said.contains("age-restricted") || said.contains("inappropriate for some users")
}

/// One run of yt-dlp. `signed` is the cookie, the clients to ask as and the formats wanted.
fn attempt(id: &str, folder: &Path, stem: &str, signed: Option<(&str, &str, &str)>) -> Result<Audio> {
    // Each song has a folder of its own, as two may be on their way at once.
    let scratch = Scratch::new(&format!("audio-{stem}"))?;
    let mut command = if signed.is_some() { video::yt_dlp_warning() } else { video::yt_dlp() };
    command.args(["--no-playlist", "--no-part", "--force-overwrites", "-x", "--no-simulate", "--print", "%(format_id)s"]);
    // No live streams or recordings of hours, which would fill the disk.
    command.args(["--match-filter", "!is_live & duration<=?1800", "--max-filesize", "500M"]);
    let page = match signed {
        Some((cookie, clients, formats)) => {
            let jar = scratch.0.join("cookies.txt");
            std::fs::write(&jar, cookie_file(cookie))?;
            command.arg("--cookies").arg(jar);
            command.args(["--extractor-args", &format!("youtube:player_client={clients}"), "-f", formats]);
            format!("https://music.youtube.com/watch?v={id}")
        }
        None => {
            command.args(["-f", "ba[acodec=opus]/ba"]);
            video::page(id)
        }
    };
    // `-x` moves the sound out of its video wrapping without encoding it again.
    let output = command.arg("-o").arg(scratch.0.join("audio.%(ext)s")).args(["--", &page]).output().context(video::NOT_STARTED)?;
    if !output.status.success() {
        let error = video::refusal(&output.stderr);
        let Some((cookie, ..)) = signed else { return Err(error) };
        return Err(anyhow!("{error}{}", clues(&String::from_utf8_lossy(&output.stderr), cookie)));
    }
    let said = output.stdout;
    let format = String::from_utf8_lossy(&said).lines().next().map(str::trim).filter(|l| !l.is_empty()).map(String::from);
    let got = scratch.0.read_dir()?.flatten().map(|e| e.path()).find(|p| is_audio(p)).context("yt-dlp saved no audio.")?;
    let extension = got.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    let name = format!("{stem}.{extension}");
    // The songs folder may be on another drive than the temporary one.
    let part = folder.join(format!("{name}.part"));
    let saved = std::fs::copy(&got, &part).and_then(|_| std::fs::rename(&part, folder.join(&name)));
    saved.map_err(|e| {
        let _ = std::fs::remove_file(&part);
        anyhow!("Could not save the audio: {e}")
    })?;
    // A sign-in that didn't count still gets the normal quality, with only a warning to say so.
    let note = signed.filter(|_| !is_premium_format(format.as_deref())).map(|(cookie, ..)| {
        let why = clues(&String::from_utf8_lossy(&output.stderr), cookie);
        if why.is_empty() { "YouTube offered this sign-in no 256 kbps format.".into() } else { why.trim_start_matches(" | ").to_string() }
    });
    Ok((name, format, note))
}

/// Keeps the picture at `url` as a square cover. An Art Track's picture is the cover with bars at
/// its sides, which cutting out the middle removes.
pub fn keep_cover(url: &str, to: &Path) -> Result<()> {
    let scratch = Scratch::new("cover")?;
    let file = scratch.0.join("picture");
    let response = sources::agent().get(url).call()?;
    if !response.status().is_success() {
        bail!("YouTube sent no picture.");
    }
    let mut body = response.into_body();
    std::io::copy(&mut body.with_config().limit(20 * 1024 * 1024).reader(), &mut std::fs::File::create(&file)?)?;
    let square = scratch.0.join("cover.jpg");
    let cut = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-i"])
        .arg(&file)
        .args(["-vf", "crop='min(iw,ih)':'min(iw,ih)'", "-frames:v", "1", "-q:v", "2"])
        .arg(&square)
        .status()?;
    if !cut.success() {
        bail!("ffmpeg could not read the picture.");
    }
    std::fs::copy(&square, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn keeps_the_telling_warnings() {
        let said = "WARNING: something else\nWARNING: cookies are no longer valid\nWARNING: cookies are no longer valid\nERROR: x";
        assert_eq!(clues(said, "LOGIN_INFO=1; A=2"), " | WARNING: cookies are no longer valid");
        assert!(clues("", "A=2").contains("LOGIN_INFO"));
    }

    #[test]
    fn writes_a_cookie_file() {
        let file = cookie_file("A=1; __Secure-3PAPISID=x=y");
        assert!(file.contains(".youtube.com\tTRUE\t/\tTRUE\t2147483647\tA\t1\n"));
        assert!(file.ends_with("\t__Secure-3PAPISID\tx=y\n"));
    }

    #[test]
    fn knows_links_from_words() {
        for link in ["https://music.youtube.com/watch?v=dQw4w9WgXcQ", "youtu.be/dQw4w9WgXcQ", " https://www.youtube.com/playlist?list=x"] {
            assert!(is_link(link), "{link}");
        }
        for words in ["undertow", "hello world", "youtube.com.evil/x", "https://example.com/youtube.com/"] {
            assert!(!is_link(words), "{words}");
        }
    }

    #[test]
    fn reads_an_art_track() {
        let info = json!({ "title": "Song", "track": "Song", "artists": ["A", "B", "a"], "album": "Record",
            "duration": 100.6, "channel": "A - Topic", "thumbnail": "https://i.ytimg.com/x.jpg" });
        let track = track_of("dQw4w9WgXcQ", &info).unwrap();
        assert_eq!(track.file_stem(), "A, B - Song");
        assert_eq!(track.cover(640).as_deref(), Some("https://i.ytimg.com/x.jpg"));
    }

    #[test]
    fn reads_an_upload() {
        let info = json!({ "title": "Someone - Song (feat. Other) [Official Music Video]", "duration": 60, "channel": "SomeoneVEVO" });
        assert_eq!(track_of("x", &info).unwrap().file_stem(), "Someone - Song (feat. Other)");
        let info = json!({ "title": "Just a Song (Lyrics)", "duration": 60, "channel": "Someone" });
        assert_eq!(track_of("x", &info).unwrap().file_stem(), "Someone - Just a Song");
        assert!(track_of("x", &json!({ "title": "Stream", "channel": "x" })).is_err());
    }
}
