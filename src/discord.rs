//! Shows on Discord what is playing, how many songs were timed here and how many are kept.
//!
//! Talks to the Discord app on this computer through its local pipe. It is off until it is turned
//! on in the settings, and needs `discord-app-id.txt` to hold an application ID from https://discord.com/developers/applications.
use crate::accounts::Who;
use axum::Extension;
use crate::{library::COVER, pipeline::beside, server::App, sources};
use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const ID_FILE: &str = "discord-app-id.txt";
/// Its presence in the settings folder is the user's yes.
const ON_FILE: &str = "discord-on";
const HANDSHAKE: u32 = 0;
const FRAME: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;
/// A page that stops reporting, such as a locked phone or a closed tab, is taken to have stopped.
const SILENCE: Duration = Duration::from_secs(75);

/// What a page says its player is doing.
#[derive(Deserialize)]
pub struct Report {
    /// Which page this is, so that one pausing doesn't hide another that is playing.
    client: String,
    /// The song's file name in the library.
    file: String,
    playing: bool,
    /// Seconds into the song.
    position: f64,
    /// The song's length in seconds, when the page knows it.
    duration: Option<f64>,
    rate: Option<f64>,
}

#[derive(Clone)]
struct Playing {
    client: String,
    file: String,
    /// Milliseconds since 1970.
    start: u64,
    end: Option<u64>,
    seen: Instant,
}

static PLAYING: Mutex<Option<Playing>> = Mutex::new(None);

fn playing() -> MutexGuard<'static, Option<Playing>> {
    PLAYING.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) async fn report(Extension(who): Extension<Who>, Json(r): Json<Report>) -> StatusCode {
    // The status is the owner's, so what others play doesn't go on it.
    if !who.owner() {
        return StatusCode::NO_CONTENT;
    }
    let mut now_playing = playing();
    if r.playing {
        let rate = r.rate.filter(|r| r.is_finite() && *r > 0.0).unwrap_or(1.0);
        let millis = |seconds: f64| (seconds.clamp(0.0, 86_400.0) * 1000.0 / rate) as u64;
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
        let start = now.saturating_sub(millis(r.position));
        let end = r.duration.filter(|d| d.is_finite() && *d > 0.0).map(|d| start + millis(d));
        *now_playing = Some(Playing { client: r.client, file: r.file, start, end, seen: Instant::now() });
    } else if now_playing.as_ref().is_some_and(|p| p.client == r.client) {
        *now_playing = None;
    }
    StatusCode::NO_CONTENT
}

#[derive(Serialize, Deserialize)]
pub struct Choice {
    on: bool,
}

/// The folder the app keeps its keys and settings in.
fn settings_folder(app: &App) -> PathBuf {
    app.sources.key_file.parent().map(Path::to_path_buf).unwrap_or_default()
}

fn is_on(settings: &Path) -> bool {
    settings.join(ON_FILE).is_file()
}

pub(crate) async fn choice(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Json<Choice> {
    Json(Choice { on: who.owner() && is_on(&settings_folder(&app)) })
}

pub(crate) async fn choose(
    State(app): State<Arc<App>>,
    Extension(who): Extension<Who>,
    Json(wanted): Json<Choice>,
) -> Result<StatusCode, (StatusCode, String)> {
    who.only_owner()?;
    let folder = settings_folder(&app);
    let kept = if wanted.on {
        std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join(ON_FILE), ""))
    } else {
        match std::fs::remove_file(folder.join(ON_FILE)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    };
    kept.map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Default, Clone, Copy)]
struct Counts {
    library: usize,
    aligned: usize,
}

/// Discord takes 2 to 128 characters.
fn fit(text: &str) -> String {
    let mut text: String = text.trim().chars().take(128).collect();
    while text.chars().count() < 2 {
        text.push(' ');
    }
    text
}

/// "01 - Artist - Title" as (Title, Artist).
fn names(file: &str) -> (&str, Option<&str>) {
    let mut name = Path::new(file).file_stem().and_then(|s| s.to_str()).unwrap_or(file);
    if let Some((number, rest)) = name.split_once(" - ") {
        if (1..=3).contains(&number.len()) && number.bytes().all(|b| b.is_ascii_digit()) {
            name = rest;
        }
    }
    match name.split_once(" - ") {
        Some((artist, title)) => (title, Some(artist)),
        None => (name, None),
    }
}

/// Discord fetches pictures itself and shows their address to others, so only a public music
/// service's covers are given to it, never an address on the user's own server.
fn public(url: &str) -> Option<String> {
    let url = url.trim();
    (url.starts_with("https://resources.tidal.com/") && url.len() <= 256).then(|| url.to_string())
}

/// The album cover's public address: the one kept beside the song, or else, for a song whose
/// cover is inside its own file, the one the music server knows it by.
fn cover_of(app: &App, file: &str, looked: &mut HashMap<String, Option<String>>) -> Option<String> {
    let song = app.songs().ok()?.into_iter().find(|s| s.file == file)?;
    if let Some(url) = std::fs::read_to_string(beside(&song.path, COVER)).ok().and_then(|url| public(&url)) {
        return Some(url);
    }
    let found = looked.entry(file.to_string()).or_insert_with(|| {
        let name = Path::new(file).file_stem()?.to_str()?;
        public(&app.sources.find_cover(name).ok()??)
    });
    found.clone()
}

/// The application's own icon, shown when a song has no public cover.
fn app_icon(id: &str) -> Option<String> {
    let url = format!("https://discord.com/api/v10/applications/{id}/rpc");
    let mut response = sources::agent().get(url).call().ok()?;
    let about: Value = response.body_mut().read_json().ok()?;
    Some(format!("https://cdn.discordapp.com/app-icons/{id}/{}.png?size=512", about["icon"].as_str()?))
}

fn activity(counts: Counts, now: Option<&Playing>, picture: Option<&str>) -> Value {
    let kept = format!("{} aligned with AI · {} in library", counts.aligned, counts.library);
    let Some(song) = now else {
        return json!({ "type": 0, "details": "Syncing lyrics", "state": kept });
    };
    let (title, artist) = names(&song.file);
    let mut activity = json!({
        "type": 2,
        // Puts the song, not the app's name, in the member list.
        "status_display_type": 2,
        "details": fit(title),
        "state": artist.map_or_else(|| kept.clone(), fit),
        "timestamps": { "start": song.start },
    });
    // The picture's caption is the third line of a "Listening to" card.
    if let Some(picture) = picture {
        activity["assets"] = json!({ "large_image": picture, "large_text": kept });
    }
    if let Some(end) = song.end {
        activity["timestamps"]["end"] = json!(end);
    }
    activity
}

/// Whether two activities differ by more than the jitter in when a report arrived.
fn differs(a: &Value, b: &Value) -> bool {
    let time = |v: &Value| v["timestamps"]["start"].as_u64().unwrap_or(0);
    let rest = |v: &Value| {
        let mut v = v.clone();
        v.as_object_mut().map(|o| o.remove("timestamps"));
        v
    };
    rest(a) != rest(b) || time(a).abs_diff(time(b)) > 2000
}

#[cfg(windows)]
type Pipe = std::fs::File;
#[cfg(unix)]
type Pipe = std::os::unix::net::UnixStream;

#[cfg(windows)]
fn open() -> Option<Pipe> {
    (0..10).find_map(|n| std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{n}")).ok())
}

#[cfg(unix)]
fn open() -> Option<Pipe> {
    let folder = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"].iter().find_map(std::env::var_os);
    let folder = folder.map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    // Discord from Flatpak or Snap keeps its socket in a folder of its own.
    let places = ["", "app/com.discordapp.Discord", "snap.discord", ".flatpak/com.discordapp.Discord/xdg-run"];
    let pipe = places.iter().find_map(|place| {
        (0..10).find_map(|n| Pipe::connect(folder.join(place).join(format!("discord-ipc-{n}"))).ok())
    })?;
    pipe.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
    Some(pipe)
}

fn send(pipe: &mut Pipe, opcode: u32, body: &[u8]) -> io::Result<()> {
    let mut frame = Vec::with_capacity(body.len() + 8);
    frame.extend(opcode.to_le_bytes());
    frame.extend((body.len() as u32).to_le_bytes());
    frame.extend(body);
    pipe.write_all(&frame)
}

/// Discord's next answer. Fails if it closes the connection.
fn receive(pipe: &mut Pipe) -> io::Result<Value> {
    loop {
        let mut head = [0; 8];
        pipe.read_exact(&mut head)?;
        let [a, b, c, d, e, f, g, h] = head;
        let (opcode, length) = (u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes([e, f, g, h]));
        if length > 1 << 20 {
            return Err(io::Error::other("Discord sent too much"));
        }
        let mut body = vec![0; length as usize];
        pipe.read_exact(&mut body)?;
        match opcode {
            PING => send(pipe, PONG, &body)?,
            CLOSE => return Err(io::Error::other(String::from_utf8_lossy(&body).into_owned())),
            _ => return Ok(serde_json::from_slice(&body)?),
        }
    }
}

fn connect(id: &str) -> io::Result<Option<Pipe>> {
    // No pipe means Discord isn't open.
    let Some(mut pipe) = open() else { return Ok(None) };
    send(&mut pipe, HANDSHAKE, json!({ "v": 1, "client_id": id }).to_string().as_bytes())?;
    receive(&mut pipe)?;
    Ok(Some(pipe))
}

fn set(pipe: &mut Pipe, activity: &Value, nonce: u64) -> io::Result<()> {
    let command = json!({
        "cmd": "SET_ACTIVITY",
        "args": { "pid": std::process::id(), "activity": activity },
        "nonce": nonce.to_string(),
    });
    send(pipe, FRAME, command.to_string().as_bytes())?;
    let answer = receive(pipe)?;
    if answer["evt"] == "ERROR" {
        crate::say!("Discord refused the status: {}", answer["data"]["message"]);
    }
    Ok(())
}

/// The application ID, from beside `start.bat` or from the settings folder.
fn app_id(settings: &Path) -> Option<String> {
    let text = [PathBuf::from(ID_FILE), settings.join(ID_FILE)].iter().find_map(|p| std::fs::read_to_string(p).ok())?;
    let id = text.trim_start_matches('\u{feff}').trim();
    (!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())).then(|| id.to_string())
}

pub(crate) fn start(app: Arc<App>, settings: PathBuf) {
    std::thread::spawn(move || run(app, &settings));
}

fn run(app: Arc<App>, settings: &Path) {
    let mut pipe: Option<Pipe> = None;
    let mut shown = Value::Null;
    let mut counts = Counts::default();
    let (mut counted, mut sent, mut tried): (Option<Instant>, Option<Instant>, Option<Instant>) = (None, None, None);
    let mut nonce = 0;
    let mut covers = HashMap::new();
    let mut icon = None;
    let older = |at: Option<Instant>, seconds| at.is_none_or(|at| at.elapsed() >= Duration::from_secs(seconds));
    loop {
        std::thread::sleep(Duration::from_secs(1));
        // Off, nothing goes to Discord and no cover is looked for.
        if !is_on(settings) {
            if let Some(mut open) = pipe.take() {
                nonce += 1;
                // Closing the pipe clears the status too, should this not arrive.
                let _ = set(&mut open, &Value::Null, nonce);
                crate::say!("Stopped showing your status on Discord.");
            }
            tried = None;
            continue;
        }
        if pipe.is_none() {
            if !older(tried, 15) {
                continue;
            }
            tried = Some(Instant::now());
            let Some(id) = app_id(settings) else { continue };
            match connect(&id) {
                Ok(Some(open)) => {
                    crate::say!("Showing your status on Discord.");
                    icon = app_icon(&id);
                    (pipe, shown, sent) = (Some(open), Value::Null, None);
                }
                Ok(None) => continue,
                Err(e) => {
                    crate::say!("Could not connect to Discord: {e}");
                    continue;
                }
            }
        }
        if older(counted, 20) {
            if let Ok(songs) = app.songs() {
                counts = Counts { library: songs.len(), aligned: songs.iter().filter(|s| s.aligned).count() };
                counted = Some(Instant::now());
            }
        }
        let now = {
            let mut now = playing();
            if now.as_ref().is_some_and(|p| p.seen.elapsed() > SILENCE) {
                *now = None;
            }
            now.clone()
        };
        let cover = now.as_ref().and_then(|p| cover_of(&app, &p.file, &mut covers));
        let mut now = now;
        if let Some(p) = &mut now {
            let fixes = crate::details::Fixes::load(&app);
            if let Ok(song) = app.song(&p.file) {
                if fixes.song(&song).is_some() {
                    // Read back the way a file name is.
                    p.file = format!("{}.song", crate::details::shown_name(&fixes, &song));
                }
            }
        }
        let wanted = activity(counts, now.as_ref(), cover.as_deref().or(icon.as_deref()));
        // Discord limits how often this may change. Sending again now and then notices a restart.
        if older(sent, 60) || (differs(&wanted, &shown) && older(sent, 4)) {
            let Some(open) = pipe.as_mut() else { continue };
            nonce += 1;
            match set(open, &wanted, nonce) {
                Ok(()) => (shown, sent) = (wanted, Some(Instant::now())),
                Err(e) => {
                    crate::say!("Lost Discord: {e}");
                    pipe = None;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_songs() {
        assert_eq!(names("01 - Hyperpup - RAW MEAT.flac"), ("RAW MEAT", Some("Hyperpup")));
        assert_eq!(names("osquinn - ash..opus"), ("ash.", Some("osquinn")));
        assert_eq!(names("demo.ttml"), ("demo", None));
        assert_eq!(fit("a").chars().count(), 2);
    }

    #[test]
    fn says_what_is_playing() {
        let counts = Counts { library: 9, aligned: 4 };
        assert_eq!(activity(counts, None, None)["state"], "4 aligned with AI · 9 in library");
        let song = Playing { client: "a".into(), file: "Ann - Bee.opus".into(), start: 10_000, end: Some(70_000), seen: Instant::now() };
        let shown = activity(counts, Some(&song), Some("https://resources.tidal.com/a.jpg"));
        assert_eq!((shown["type"].as_u64(), shown["details"].as_str()), (Some(2), Some("Bee")));
        assert_eq!(shown["state"], "Ann");
        assert_eq!(shown["assets"]["large_text"], "4 aligned with AI · 9 in library");
        let cover = Some("https://resources.tidal.com/a.jpg");
        assert!(public("http://192.168.0.10/a.jpg").is_none() && public("https://example.com/a.jpg").is_none());
        let later = activity(counts, Some(&Playing { start: 11_000, ..song.clone() }), cover);
        assert!(!differs(&shown, &later));
        assert!(differs(&shown, &activity(counts, Some(&Playing { start: 30_000, ..song }), cover)));
    }
}
