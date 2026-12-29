//! Family friendly mode: a copy of a song's sound with the swear words taken out. The page says
//! when they are sung; ffmpeg silences those moments, or fills them from the karaoke track when
//! the song has one, so the music carries on. A beep, or a sound of the person's own, can be laid
//! over those moments. The copy is kept for playing again.
use crate::accounts::Who;
use crate::library::{INSTRUMENTAL, VOCALS};
use crate::pipeline::beside;
use crate::player;
use crate::server::{blocking, fail, App, Failure};
use anyhow::{ensure, Context, Result};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Request, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;
use tower::ServiceExt;
use tower_http::services::ServeFile;

/// How much censored sound is kept.
const LIMIT: u64 = 1024 * 1024 * 1024;
/// More moments than any song has.
const MOST: usize = 1500;
/// The largest sound that can be uploaded to lay over words.
const MOST_SOUND: usize = 5 * 1024 * 1024;
/// A person's own sound, in their account's folder.
const OWN_SOUND: &str = "bleep.wav";
/// A person's own picture, shown over starred words, in their account's folder.
const OWN_PICTURE: &str = "censor.picture";
const MOST_PICTURE: usize = 3 * 1024 * 1024;
/// The sample rate of the track laid over the song.
const RATE: u32 = 48_000;

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/api/clean", post(make))
        .route("/api/clean/{name}", get(serve))
        .route("/api/family/sound", get(own_sound).put(save_sound).layer(DefaultBodyLimit::max(MOST_SOUND)))
        .route("/api/family/picture", get(own_picture).put(save_picture).layer(DefaultBodyLimit::max(MOST_PICTURE)))
}

/// What is heard over a taken out word.
#[derive(Clone, Debug)]
pub(crate) enum Overlay {
    Beep,
    Own(PathBuf),
}

impl Overlay {
    /// What an account chose: "beep", "own", or else silence. Silence too when "own" was chosen
    /// but this account has no sound saved.
    pub(crate) fn chosen(app: &App, account: &str, choice: Option<&str>) -> Option<Overlay> {
        match choice? {
            "beep" => Some(Overlay::Beep),
            "own" => Some(app.accounts.home(account).join(OWN_SOUND)).filter(|p| p.is_file()).map(Overlay::Own),
            _ => None,
        }
    }

    /// The sound once, mono or stereo as frames of two, for laying at each moment.
    fn clip(&self) -> Result<Option<Vec<[f32; 2]>>> {
        let Overlay::Own(path) = self else { return Ok(None) };
        let mut reader = hound::WavReader::open(path).context("Your sound could not be read. Upload it again.")?;
        let samples = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
        // Brought to one loudness, so a quiet recording is still heard and a loud one doesn't blast.
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0).max(1);
        let gain = 0.5 / f32::from(peak);
        Ok(Some(samples.chunks_exact(2).map(|f| [f32::from(f[0]) * gain, f32::from(f[1]) * gain]).collect()))
    }

    /// Writes a track that is silent but for the sound during each of `spans`. A sound shorter than
    /// the word repeats; a longer one is cut off with it.
    pub(crate) fn track(&self, spans: &[[f64; 2]], to: &Path) -> Result<()> {
        let clip = self.clip()?;
        let spec = hound::WavSpec { channels: 2, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(to, spec)?;
        let frame = |seconds: f64| (seconds * f64::from(RATE)).round() as usize;
        // A few thousandths of a second to fade in and out, so the ends don't click.
        let fade = frame(0.005) as f32;
        let mut at = 0;
        for &[from, until] in spans {
            let (from, until) = (frame(from), frame(until));
            while at < from {
                writer.write_sample(0i16)?;
                writer.write_sample(0i16)?;
                at += 1;
            }
            while at < until {
                let n = at - from;
                let sound = match &clip {
                    Some(clip) if !clip.is_empty() => clip[n % clip.len()],
                    _ => [0.2 * (std::f32::consts::TAU * 1000.0 * n as f32 / RATE as f32).sin(); 2],
                };
                let soft = (n as f32 / fade).min((until - at) as f32 / fade).min(1.0);
                for sample in sound {
                    writer.write_sample((sample * soft * 32767.0) as i16)?;
                }
                at += 1;
            }
        }
        writer.finalize()?;
        Ok(())
    }
}

/// Turns whatever was uploaded into the short WAV that is kept.
fn keep_sound(upload: &Path, to: &Path) -> Result<()> {
    let done = Command::new("ffmpeg")
        // Only plain audio and video files: a playlist could point ffmpeg at other files here.
        .args(["-v", "error", "-nostdin", "-y", "-format_whitelist", "mp3,wav,ogg,flac,mov,mp4,m4a,matroska,webm,aac"])
        // Ten minutes is plenty to find the sound in.
        .args(["-t", "600", "-i"])
        .arg(upload)
        // Silence before the sound would be all that is heard over a short word.
        .args(["-vn", "-af", "silenceremove=start_periods=1:start_threshold=-50dB", "-t", "10"])
        .args(["-ac", "2", "-ar", &RATE.to_string(), "-c:a", "pcm_s16le", "-f", "wav"])
        .arg(to)
        .output()
        .context("Could not start ffmpeg. Is it installed?")?;
    ensure!(done.status.success(), "That file isn't a sound this can read. Try an MP3, WAV, OGG or M4A.");
    ensure!(hound::WavReader::open(to)?.duration() > 0, "That sound is silent.");
    Ok(())
}

async fn save_sound(State(app): State<Arc<App>>, Extension(who): Extension<Who>, body: Bytes) -> Result<StatusCode, Failure> {
    blocking(move || {
        let home = app.accounts.home(&who.id);
        let broke = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
        std::fs::create_dir_all(&home).map_err(broke)?;
        let (upload, part) = (home.join("bleep.upload"), home.join("bleep.part"));
        std::fs::write(&upload, &body).map_err(broke)?;
        let kept = keep_sound(&upload, &part).and_then(|()| Ok(std::fs::rename(&part, home.join(OWN_SOUND))?));
        let _ = std::fs::remove_file(&upload);
        let _ = std::fs::remove_file(&part);
        kept.map_err(|e| fail(StatusCode::BAD_REQUEST, format!("{e:#}")))?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn own_sound(State(app): State<Arc<App>>, Extension(who): Extension<Who>, request: Request) -> Result<Response, Failure> {
    match ServeFile::new(app.accounts.home(&who.id).join(OWN_SOUND)).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

#[derive(Deserialize)]
struct Wanted {
    /// A library song, or else `id`, a streamed one the player has fetched.
    file: Option<String>,
    id: Option<String>,
    /// Its separated vocals in place of the whole song.
    #[serde(default)]
    vocals: bool,
    /// Start and end of each moment to take out, in seconds.
    spans: Vec<[f64; 2]>,
    /// "beep" or "own" to be heard over them; silence without.
    sound: Option<String>,
}

#[derive(Serialize)]
struct Made {
    url: String,
}

/// The moments in order, with those that touch joined. Refuses nonsense.
pub(crate) fn tidy(mut spans: Vec<[f64; 2]>) -> Result<Vec<[f64; 2]>> {
    ensure!(spans.len() <= MOST, "Too many words to take out.");
    ensure!(spans.iter().all(|&[a, b]| a >= 0.0 && b >= a && b < 36_000.0), "Bad word timing.");
    spans.sort_by(|x, y| x[0].total_cmp(&y[0]));
    let mut joined: Vec<[f64; 2]> = vec![];
    for [a, b] in spans {
        match joined.last_mut() {
            Some(last) if a <= last[1] => last[1] = last[1].max(b),
            _ => joined.push([a, b]),
        }
    }
    Ok(joined)
}

/// What of the moments falls before `end`.
pub(crate) fn within(spans: Vec<[f64; 2]>, end: f64) -> Vec<[f64; 2]> {
    spans.into_iter().filter(|&[from, _]| from < end).map(|[from, to]| [from, to.min(end)]).collect()
}

/// An ffmpeg filter chain that is silent during `spans` and leaves the rest alone. The sound is cut
/// into small pieces first, as a filter is only switched between pieces; and the moments are
/// shared out over several filters, as ffmpeg limits how long one expression can be.
pub(crate) fn silence(spans: &[[f64; 2]]) -> String {
    let mut chain = "asetnsamples=n=256".to_string();
    for some in spans.chunks(20) {
        let when: Vec<String> = some.iter().map(|[a, b]| format!("between(t,{a:.3},{b:.3})")).collect();
        chain.push_str(&format!(",volume=0:enable='{}'", when.join("+")));
    }
    chain
}

/// Everything outside `spans`.
pub(crate) fn outside(spans: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut gaps = vec![];
    let mut from = 0.0;
    for &[a, b] in spans {
        if a > from {
            gaps.push([from, a]);
        }
        from = b;
    }
    gaps.push([from, 36_000.0]);
    gaps
}

fn render(song: &Path, instrumental: Option<&Path>, spans: &[[f64; 2]], over: Option<&Path>, to: &Path, lossless: bool) -> Result<()> {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-i"]).arg(song);
    let mut filter = format!("[0:a:0]{}[s]", silence(spans));
    let mut mixed = vec!["[s]".to_string()];
    if let Some(track) = instrumental {
        command.arg("-i").arg(track);
        filter.push_str(&format!(";[1:a:0]{}[k]", silence(&outside(spans))));
        mixed.push("[k]".into());
    }
    if let Some(track) = over {
        command.arg("-i").arg(track);
        mixed.push(format!("[{}:a:0]", mixed.len()));
    }
    filter.push_str(&format!(";{}amix=inputs={}:duration=first:normalize=0[a]", mixed.concat(), mixed.len()));
    command.args(["-filter_complex", &filter, "-map", "[a]", "-map_metadata", "-1"]);
    if lossless {
        command.args(["-c:a", "flac"]);
    } else {
        command.args(["-c:a", "aac", "-b:a", "256k", "-movflags", "+faststart"]);
    }
    let done = command.arg(to).output().context("Could not start ffmpeg. Is it installed?")?;
    ensure!(done.status.success(), "ffmpeg could not censor the song: {}", String::from_utf8_lossy(&done.stderr).trim());
    Ok(())
}

fn folder() -> PathBuf {
    player::cache().join("clean")
}

fn changed(path: &Path) -> Option<SystemTime> {
    path.metadata().and_then(|m| m.modified()).ok()
}

/// The song without its vocals, to fill the taken out moments with so the music carries on. Made
/// from the kept vocals when that hasn't been done; None for a song never separated.
pub(crate) fn karaoke_track(song: &Path) -> Option<PathBuf> {
    let (track, vocals) = (beside(song, INSTRUMENTAL), beside(song, VOCALS));
    // Only one made from this very audio. Taking kept vocals out needs no model.
    let fresh = |p: &Path| p.is_file() && changed(p) >= changed(song);
    if !fresh(&track) && fresh(&vocals) && changed(&vocals) > changed(song) {
        if let Err(e) = crate::pipeline::instrumental(song, &vocals, Path::new(""), &|_| {}) {
            crate::say!("No karaoke track for {}: {e:#}", song.display());
        }
    }
    Some(track).filter(|t| fresh(t))
}

async fn make(State(app): State<Arc<App>>, Extension(who): Extension<Who>, Json(wanted): Json<Wanted>) -> Result<Json<Made>, Failure> {
    blocking(move || {
        let Wanted { file, id, vocals, spans, sound } = wanted;
        let over = Overlay::chosen(&app, &who.id, sound.as_deref());
        let spans = tidy(spans).map_err(|e| fail(StatusCode::BAD_REQUEST, e))?;
        let missing = || fail(StatusCode::NOT_FOUND, "That song isn't ready.");
        let (song, instrumental) = match (&file, &id) {
            (Some(file), _) => {
                let song = app.song(file)?;
                if vocals {
                    (beside(&song, VOCALS), None)
                } else {
                    let track = karaoke_track(&song);
                    (song, track)
                }
            }
            (None, Some(id)) => (player::cached_song(id).ok_or_else(missing)?, None),
            _ => return Err(missing()),
        };
        if !song.is_file() {
            return Err(missing());
        }
        // Nothing past the end of the song, or the track written over it would be as long as asked.
        let end = crate::work::length(&song).unwrap_or(crate::audio::MOST_SECONDS as f64) + 1.0;
        let spans = within(spans, end);
        let extension = song.extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        let lossless = matches!(extension.as_str(), "flac" | "wav");
        let size = |p: &Path| p.metadata().map_or(0, |m| m.len());
        // A streamed song's date changes each time it is played, so its size stands for it.
        let heard = match &over {
            Some(Overlay::Own(path)) => format!("{}|{}|{:?}", path.display(), size(path), changed(path)),
            other => format!("{other:?}"),
        };
        let made_from = format!("{}|{}|{:?}|{spans:?}|{heard}", song.display(), size(&song), instrumental.as_deref().map(|t| (size(t), changed(t))));
        let key: String = Sha1::digest(made_from.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
        let name = format!("{key}.{}", if lossless { "flac" } else { "m4a" });
        let folder = folder();
        std::fs::create_dir_all(&folder).map_err(|e| fail(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        let to = folder.join(&name);
        // One at a time, so the computer stays usable and no file is written twice at once.
        static BUSY: Mutex<()> = Mutex::new(());
        let _held = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        if !to.is_file() {
            let part = folder.join(format!("part-{name}"));
            let track = folder.join(format!("part-{key}.over.wav"));
            let made = over.as_ref().map(|o| o.track(&spans, &track)).transpose();
            let made = made.and_then(|o| render(&song, instrumental.as_deref(), &spans, o.map(|()| track.as_path()), &part, lossless));
            let _ = std::fs::remove_file(&track);
            made.and_then(|()| Ok(std::fs::rename(&part, &to)?))
                .map_err(|e| {
                    let _ = std::fs::remove_file(&part);
                    fail(StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
                })?;
        }
        player::trim(&folder, LIMIT, &to);
        Ok(Json(Made { url: format!("/api/clean/{name}") }))
    })
    .await
}

async fn serve(UrlPath(name): UrlPath<String>, request: Request) -> Result<Response, Failure> {
    let known = name.split_once('.').is_some_and(|(key, ext)| key.len() == 40 && key.bytes().all(|b| b.is_ascii_hexdigit()) && matches!(ext, "flac" | "m4a"));
    if !known {
        return Err(fail(StatusCode::NOT_FOUND, "No such song."));
    }
    match ServeFile::new(folder().join(name)).oneshot(request).await {
        Ok(response) => Ok(response.into_response()),
        Err(never) => match never {},
    }
}

/// The kind of picture these bytes are. Only plain pictures: an SVG can carry script.
fn kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

async fn save_picture(State(app): State<Arc<App>>, Extension(who): Extension<Who>, body: Bytes) -> Result<StatusCode, Failure> {
    if kind(&body).is_none() {
        return Err(fail(StatusCode::BAD_REQUEST, "The image has to be a PNG, JPEG, GIF or WebP."));
    }
    blocking(move || {
        let home = app.accounts.home(&who.id);
        let broke = |e: std::io::Error| fail(StatusCode::INTERNAL_SERVER_ERROR, e);
        std::fs::create_dir_all(&home).map_err(broke)?;
        let part = home.join("censor.part");
        std::fs::write(&part, &body).map_err(broke)?;
        std::fs::rename(&part, home.join(OWN_PICTURE)).map_err(broke)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
}

async fn own_picture(State(app): State<Arc<App>>, Extension(who): Extension<Who>) -> Result<Response, Failure> {
    let bytes = std::fs::read(app.accounts.home(&who.id).join(OWN_PICTURE)).ok();
    let (bytes, kind) = bytes.and_then(|b| kind(&b).map(|k| (b, k))).ok_or_else(|| fail(StatusCode::NOT_FOUND, "No image."))?;
    let headers = [(header::CONTENT_TYPE, kind), (header::X_CONTENT_TYPE_OPTIONS, "nosniff"), (header::CACHE_CONTROL, "no-cache")];
    Ok((headers, bytes).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loudness of one stretch of a file, in decibels.
    fn loudness(path: &Path, from: f64, to: f64) -> f64 {
        let out = Command::new("ffmpeg")
            .args(["-nostdin", "-i"])
            .arg(path)
            .args(["-af", &format!("atrim={from}:{to},volumedetect"), "-f", "null", "-"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        said.split("mean_volume: ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap()
    }

    fn tone(path: &Path, hz: u32) {
        let done = Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("sine=frequency={hz}:duration=6:sample_rate=48000")])
            .arg(path)
            .status()
            .unwrap();
        assert!(done.success());
    }

    #[test]
    fn takes_only_plain_pictures() {
        assert_eq!(kind(b"\x89PNG\r\n"), Some("image/png"));
        assert_eq!(kind(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(kind(b"<svg xmlns='http://www.w3.org/2000/svg'/>"), None);
    }

    #[test]
    fn joins_and_checks_the_moments() {
        assert_eq!(tidy(vec![[3.0, 4.0], [1.0, 2.0], [1.5, 2.5]]).unwrap(), vec![[1.0, 2.5], [3.0, 4.0]]);
        assert!(tidy(vec![[2.0, 1.0]]).is_err());
        assert!(tidy(vec![[0.0, f64::NAN]]).is_err());
        assert!(tidy(vec![[0.0, 1.0]; MOST + 1]).is_err());
    }

    #[test]
    fn takes_out_only_those_moments() {
        let dir = std::env::temp_dir().join(format!("alignlyrics-family-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (song, track) = (dir.join("song.flac"), dir.join("track.wav"));
        tone(&song, 440);
        tone(&track, 220);
        // More moments than one filter takes.
        let mut spans: Vec<[f64; 2]> = (0..50).map(|i| [0.01 * f64::from(i), 0.01 * f64::from(i) + 0.005]).collect();
        spans.push([2.0, 3.0]);
        let spans = tidy(spans).unwrap();
        for lossless in [true, false] {
            let out = dir.join(if lossless { "a.flac" } else { "a.m4a" });
            render(&song, None, &spans, None, &out, lossless).unwrap();
            assert!(loudness(&out, 2.1, 2.9) < -60.0);
            assert!(loudness(&out, 1.0, 1.9) > -30.0);
            assert!(loudness(&out, 3.1, 4.0) > -30.0);
            // With a karaoke track the moment is filled from it.
            render(&song, Some(&track), &spans, None, &out, lossless).unwrap();
            assert!(loudness(&out, 2.1, 2.9) > -30.0);
            assert!(loudness(&out, 1.0, 1.9) > -30.0);
        }
        // A beep, or a sound of one's own, is heard during the moment and nowhere else.
        let (bleep, quack, kept) = (dir.join("over.wav"), dir.join("quack.mp3"), dir.join("own.wav"));
        tone(&quack, 700);
        keep_sound(&quack, &kept).unwrap();
        for over in [Overlay::Beep, Overlay::Own(kept)] {
            over.track(&spans, &bleep).unwrap();
            assert!(loudness(&bleep, 2.1, 2.9) > -30.0);
            assert!(loudness(&bleep, 1.0, 1.9) < -60.0);
            let out = dir.join("b.flac");
            render(&song, None, &spans, Some(&bleep), &out, true).unwrap();
            assert!(loudness(&out, 2.1, 2.9) > -30.0);
            assert!(loudness(&out, 3.1, 4.0) > -30.0);
        }
        std::fs::write(dir.join("list.m3u8"), "#EXTM3U\nsong.flac\n").unwrap();
        assert!(keep_sound(&dir.join("list.m3u8"), &dir.join("no.wav")).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
