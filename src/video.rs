//! A music video for a song, found and fetched with yt-dlp.
//!
//! YouTube Music's "Art Tracks" (ATV: the cover with the audio, made by YouTube) and uploads that are
//! one still picture are left out. A video is only kept when its sound lines up with the song, which
//! also says how far into the video the song starts.
use anyhow::{anyhow, bail, Context, Result};
use realfft::RealFftPlanner;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// How often per second the loudness of two recordings is compared.
const RATE: usize = 100;
/// Audio is read at this rate to be compared.
const HEARD: usize = 8_000;
/// How far the song may start before the video, or after it, in seconds.
const EARLY: usize = 30;
const LATE: usize = 240;
/// This alike over the whole song is the same recording without looking further.
const ALIKE: f32 = 0.6;
/// The share of the picture that has to differ from the usual one for it to count as moving.
const MOVING: f32 = 0.08;
/// Frames are compared at this size.
const WIDTH: usize = 64;
const HEIGHT: usize = 36;
/// How many videos are downloaded and checked before giving up.
const TRIES: usize = 5;

/// What is being done right now, for the page to show.
#[derive(Clone, Default, Serialize)]
pub struct Step {
    pub text: String,
    /// How far a download is, from 0 to 100.
    pub percent: Option<u8>,
}

/// Told of each step as it starts, and of a download's progress.
pub type Report<'a> = &'a dyn Fn(Step);

fn step(report: Report, text: impl Into<String>, percent: Option<u8>) {
    report(Step { text: text.into(), percent });
}

/// Whether YouTube is refusing this computer, so that trying another video would fail the same way.
fn is_blocked(error: &anyhow::Error) -> bool {
    let said = error.to_string();
    ["not a bot", "HTTP Error 429", "Too Many Requests", "rate-limited"].iter().any(|sign| said.contains(sign))
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Video {
    pub id: String,
    pub title: String,
    /// Where in the video the song starts, in seconds. Negative when the video starts late.
    pub offset: f64,
    /// Seconds the user added to that, to put the picture right by hand.
    #[serde(default)]
    pub nudge: f64,
    /// The account whose room it takes, for one somebody uploaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
}

/// The id of an uploaded video. Too short to be taken for a YouTube id.
const UPLOADED: &str = "upload";
/// The biggest saved copy of an uploaded video.
const MOST_SAVED: &str = "1073741824";

/// A search result worth a closer look.
#[derive(Debug, Clone)]
struct Candidate {
    id: String,
    title: String,
}

pub(crate) fn yt_dlp() -> Command {
    let mut command = yt_dlp_warning();
    command.arg("--no-warnings");
    command
}

/// `yt_dlp` with its warnings, which say why a signed-in request came to nothing.
pub(crate) fn yt_dlp_warning() -> Command {
    let mut command = Command::new(std::env::var_os("YT_DLP").unwrap_or_else(|| "yt-dlp".into()));
    // YouTube needs a JavaScript runtime; Deno is the usual one, and these also work.
    command.args(["--ignore-config", "--no-progress", "--encoding", "utf-8"]);
    command.args(["--js-runtimes", "deno", "--js-runtimes", "node", "--js-runtimes", "bun"]);
    // A connection that goes quiet ends in an error rather than a wait with no end.
    command.args(["--socket-timeout", "30", "--retries", "3"]);
    command.env("PYTHONIOENCODING", "utf-8");
    command
}

pub(crate) const NOT_STARTED: &str = "Could not start yt-dlp. Install it and make sure it is on PATH.";

pub(crate) fn refusal(stderr: &[u8]) -> anyhow::Error {
    let said = String::from_utf8_lossy(stderr);
    let last = said.lines().rev().find(|l| l.starts_with("ERROR")).or_else(|| said.lines().last());
    anyhow!("yt-dlp said: {}", last.unwrap_or("nothing").trim())
}

pub(crate) fn run(command: &mut Command) -> Result<Vec<u8>> {
    let output = command.output().context(NOT_STARTED)?;
    if !output.status.success() {
        return Err(refusal(&output.stderr));
    }
    Ok(output.stdout)
}

/// The percentage in a progress line:
/// "@ <bytes so far> <size> <estimated size> <pieces so far> <pieces>".
fn percent(line: &str) -> Option<u8> {
    let mut fields = line.strip_prefix("@ ")?.split_whitespace().map(|f| f.parse::<f64>().ok());
    let done = fields.next()??;
    let size = fields.next()?;
    let size = size.or(fields.next()?);
    // A download in pieces only guesses its size, so the pieces are counted instead.
    let (done, size) = match (fields.next().flatten(), fields.next().flatten()) {
        (Some(piece), Some(pieces)) => (piece, pieces),
        _ => (done, size?),
    };
    (size > 0.0).then(|| (done / size * 100.0).clamp(0.0, 100.0) as u8)
}

pub(crate) fn json(args: &[&str]) -> Result<Value> {
    Ok(serde_json::from_slice(&run(yt_dlp().args(args))?)?)
}

pub(crate) fn page(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// The video id in a YouTube link, or the id itself.
pub fn id_of(link: &str) -> Option<String> {
    let link = link.trim();
    let rest = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
    let rest = rest.strip_prefix("www.").or_else(|| rest.strip_prefix("m.")).or_else(|| rest.strip_prefix("music.")).unwrap_or(rest);
    let id = if let Some(rest) = rest.strip_prefix("youtu.be/").or_else(|| rest.strip_prefix("youtube.com/shorts/")) {
        rest
    } else if let Some(query) = rest.strip_prefix("youtube.com/watch?") {
        query.split('&').find_map(|part| part.strip_prefix("v="))?
    } else {
        link
    };
    let id = id.split(['?', '&', '#', '/']).next()?;
    let valid = id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    valid.then(|| id.to_string())
}

/// Letters and digits only, lower case, with a space at both ends so whole words can be looked for.
fn words(text: &str) -> String {
    let spaced: String = text.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    format!(" {} ", spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" "))
}

/// A title without the bracketed parts that videos seldom repeat, such as "(Remastered)".
fn bare(title: &str) -> &str {
    match title.find(['(', '[']) {
        Some(at) if at > 0 => title[..at].trim(),
        _ => title.trim(),
    }
}

/// How much a result looks like the song's own music video, or None when it is something else.
/// `name` is "Artist - Title".
fn rank(name: &str, title: &str, channel: &str) -> Option<i32> {
    let (artists, song) = name.split_once(" - ").unwrap_or(("", name));
    let heading = words(title);
    let by = channel.strip_suffix(" - Topic");
    // A "Topic" channel holds Art Tracks only.
    if by.is_some() || !heading.contains(&words(bare(song))) {
        return None;
    }
    let ours = words(song);
    let unwanted = [
        "lyric", "lyrics", "audio", "visualizer", "visualiser", "cover", "karaoke", "instrumental", "reaction",
        "live", "remix", "slowed", "reverb", "sped up", "nightcore", "8d", "1 hour", "tutorial", "teaser", "trailer",
    ];
    if unwanted.iter().any(|w| heading.contains(&format!(" {w} ")) && !ours.contains(&format!(" {w} "))) {
        return None;
    }
    let channel = words(channel);
    let artists: Vec<String> = artists.split([',', '&']).map(words).filter(|a| !a.trim().is_empty()).collect();
    let squashed = |s: &str| s.replace(' ', "");
    let own = artists.iter().any(|a| squashed(&channel).contains(&squashed(a)));
    if !artists.is_empty() && !own && !artists.iter().any(|a| heading.contains(a)) {
        return None;
    }
    let mut score = 0;
    if own {
        score += 4;
    }
    if heading.contains(" official ") {
        score += 2;
    }
    if heading.contains(" video ") || heading.contains(" mv ") {
        score += 2;
    }
    Some(score)
}

/// Results from YouTube Music's "Videos" (which has no Art Tracks) and from YouTube, best first.
fn search(name: &str) -> Result<Vec<Candidate>> {
    let query = name.replacen(" - ", " ", 1);
    let encoded: String = query
        .bytes()
        .map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect();
    let music = format!("https://music.youtube.com/search?q={encoded}#videos");
    let youtube = format!("ytsearch10:{query} official video");
    let mut found: Vec<(i32, Candidate)> = vec![];
    let mut failed = None;
    for (place, bonus) in [(&youtube, 0), (&music, 1)] {
        let list = json(&["--flat-playlist", "-J", "--playlist-items", "1-10", "--", place]);
        let list = match list {
            Ok(list) => list,
            Err(e) => {
                failed = Some(e);
                continue;
            }
        };
        for entry in list["entries"].as_array().into_iter().flatten() {
            let (Some(id), Some(title)) = (entry["id"].as_str().and_then(id_of), entry["title"].as_str()) else {
                continue;
            };
            let channel = entry["channel"].as_str();
            // YouTube Music's results name no channel; it is checked once the video is looked at.
            let score = match channel {
                Some(channel) => rank(name, title, channel),
                None => rank(name, title, name.split_once(" - ").map_or("", |p| p.0)).map(|score| score - 4),
            };
            let Some(score) = score else { continue };
            match found.iter_mut().find(|(_, c)| c.id == id) {
                Some(known) => known.0 += bonus,
                None => found.push((score + bonus, Candidate { id, title: title.to_string() })),
            }
        }
    }
    if found.is_empty() {
        if let Some(e) = failed {
            return Err(e);
        }
    }
    // Stable, so the site's own order decides between equals.
    found.sort_by_key(|(score, _)| -score);
    Ok(found.into_iter().map(|(_, c)| c).collect())
}

/// An Art Track: the cover and the audio, made by YouTube from what a label sent in.
fn is_art_track(info: &Value) -> bool {
    let text = |key: &str| info[key].as_str().unwrap_or_default();
    text("channel").ends_with(" - Topic")
        || text("description").contains("Auto-generated by YouTube")
        || text("description").starts_with("Provided to YouTube by")
}

fn download(id: &str, format: &str, to: &Path, progress: &dyn Fn(u8)) -> Result<()> {
    let template = "download:@ %(progress.downloaded_bytes)s %(progress.total_bytes)s %(progress.total_bytes_estimate)s %(progress.fragment_index)s %(progress.fragment_count)s";
    let mut child = yt_dlp()
        .args(["--no-playlist", "--no-part", "--force-overwrites", "--progress", "--newline"])
        .args(["--progress-template", template, "-f", format, "-o"])
        .arg(to)
        .args(["--", &page(id)])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context(NOT_STARTED)?;
    // Read on the side, so that neither pipe fills up while the other is waited on.
    let mut errors = child.stderr.take().context(NOT_STARTED)?;
    let errors = std::thread::spawn(move || {
        let mut said = vec![];
        let _ = errors.read_to_end(&mut said);
        said
    });
    let lines = BufReader::new(child.stdout.take().context(NOT_STARTED)?);
    lines.split(b'\n').map_while(Result::ok).filter_map(|l| percent(String::from_utf8_lossy(&l).trim())).for_each(progress);
    let status = child.wait()?;
    if !status.success() {
        return Err(refusal(&errors.join().unwrap_or_default()));
    }
    if !to.is_file() {
        bail!("yt-dlp saved nothing.");
    }
    Ok(())
}

fn ffmpeg(input: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(input)
        .args(args)
        .arg("-")
        .output()
        .context("Could not start ffmpeg. Install it and make sure it is on PATH.")?;
    if !output.status.success() {
        bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
    }
    Ok(output.stdout)
}

/// The typical share of the picture that differs from the usual picture. A still cover scores close
/// to nothing, a cover with moving bars a little, and film a lot. `frames` are grey, WIDTH by HEIGHT.
fn motion(frames: &[u8]) -> f32 {
    let frames: Vec<&[u8]> = frames.chunks_exact(WIDTH * HEIGHT).collect();
    if frames.len() < 2 {
        return 0.0;
    }
    let mut column = vec![0; frames.len()];
    let usual: Vec<u8> = (0..WIDTH * HEIGHT)
        .map(|i| {
            column.iter_mut().zip(&frames).for_each(|(v, f)| *v = f[i]);
            column.sort_unstable();
            column[column.len() / 2]
        })
        .collect();
    let mut shares: Vec<f32> = frames
        .iter()
        .map(|f| f.iter().zip(&usual).filter(|(a, b)| a.abs_diff(**b) > 24).count() as f32 / usual.len() as f32)
        .collect();
    shares.sort_by(f32::total_cmp);
    // Three quarters up, so an intro on black doesn't count and a film with one long still shot does.
    shares[shares.len() * 3 / 4]
}

fn is_moving(video: &Path) -> Result<bool> {
    let filter = format!("fps=1/3,scale={WIDTH}:{HEIGHT},format=gray");
    let frames = ffmpeg(video, &["-map", "0:v:0", "-vf", &filter, "-f", "rawvideo"])?;
    Ok(motion(&frames) > MOVING)
}

/// The frequency bands compared.
const BANDS: usize = 32;
/// The samples each look at the sound covers.
const LOOK: usize = 512;
/// The stretches, in frames, that each have to agree on where the song starts, and how far either
/// side of the whole song's answer each one looks.
const STRETCH: usize = 15 * RATE;
const AROUND: usize = 8 * RATE;

/// Where each band gets louder, RATE times a second, centred on its average: what two masters of one
/// recording share. Loudness alone is not enough, as heavily limited songs hardly change in it.
fn rises(samples: &[i16]) -> Vec<Vec<f32>> {
    let step = HEARD / RATE;
    let frames = samples.len().saturating_sub(LOOK) / step;
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(LOOK);
    let window: Vec<f32> =
        (0..LOOK).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / LOOK as f32).cos()).collect();
    // Bands of equal width in pitch, from 60 Hz up.
    let mut edges: Vec<usize> =
        (0..=BANDS).map(|i| (4.0 * 64f32.powf(i as f32 / BANDS as f32)) as usize).collect();
    edges.dedup();
    let mut bands = vec![vec![0.0; frames]; edges.len() - 1];
    let mut last = vec![0.0; bands.len()];
    let (mut input, mut output) = (fft.make_input_vec(), fft.make_output_vec());
    for frame in 0..frames {
        for ((x, &s), w) in input.iter_mut().zip(&samples[frame * step..]).zip(&window) {
            *x = f32::from(s) / 32768.0 * w;
        }
        if fft.process(&mut input, &mut output).is_err() {
            break;
        }
        for (band, edge) in edges.windows(2).enumerate() {
            let level = (1.0 + output[edge[0]..edge[1]].iter().map(|c| c.norm()).sum::<f32>() * 10.0).ln();
            bands[band][frame] = (level - last[band]).max(0.0);
            last[band] = level;
        }
    }
    for band in &mut bands {
        let mean = band.iter().sum::<f32>() / band.len().max(1) as f32;
        band.iter_mut().for_each(|v| *v -= mean);
    }
    bands
}

/// The lag between `lowest` and `highest` frames at which `b` is most like `a`, and how alike, from
/// 0 to 1. A positive lag means `a` starts that far into `b`. At least `least` frames must overlap.
fn best_lag(a: &[&[f32]], b: &[&[f32]], lowest: isize, highest: isize, least: usize) -> Option<(isize, f32)> {
    let (la, lb) = (a.first()?.len(), b.first()?.len());
    let size = (la + lb).next_power_of_two();
    let mut planner = RealFftPlanner::<f32>::new();
    let (forward, back) = (planner.plan_fft_forward(size), planner.plan_fft_inverse(size));
    let spectrum = |x: &[f32]| {
        let mut input = forward.make_input_vec();
        input[..x.len()].copy_from_slice(x);
        let mut output = forward.make_output_vec();
        forward.process(&mut input, &mut output).ok().map(|()| output)
    };
    // All bands' correlations are added up before the way back, so there is only one.
    let mut sum = back.make_input_vec();
    for (x, y) in a.iter().zip(b) {
        for ((s, x), y) in sum.iter_mut().zip(spectrum(x)?).zip(spectrum(y)?) {
            *s += x.conj() * y;
        }
    }
    let mut correlation = back.make_output_vec();
    back.process(&mut sum, &mut correlation).ok()?;
    let energy = |x: &[&[f32]], len: usize| {
        let mut total = vec![0.0f64; len + 1];
        for i in 0..len {
            total[i + 1] = total[i] + x.iter().map(|band| f64::from(band[i] * band[i])).sum::<f64>();
        }
        total
    };
    let (ea, eb) = (energy(a, la), energy(b, lb));
    let mut best = None;
    for lag in lowest..=highest {
        let (i, j) = if lag < 0 { (lag.unsigned_abs(), 0) } else { (0, lag as usize) };
        if i >= la || j >= lb {
            continue;
        }
        let n = (la - i).min(lb - j);
        if n < least {
            continue;
        }
        let scale = ((ea[i + n] - ea[i]) * (eb[j + n] - eb[j])).sqrt().max(1e-9);
        let score = (f64::from(correlation[lag.rem_euclid(size as isize) as usize]) / size as f64 / scale) as f32;
        if best.is_none_or(|(_, s)| score > s) {
            best = Some((lag, score));
        }
    }
    best
}

/// Where in the video the song starts, and whether the two are the same recording there.
fn line_up(song: &[Vec<f32>], video: &[Vec<f32>]) -> (f64, bool) {
    let a: Vec<&[f32]> = song.iter().map(Vec::as_slice).collect();
    let b: Vec<&[f32]> = video.iter().map(Vec::as_slice).collect();
    let length = a.first().map_or(0, |band| band.len());
    let video_length = b.first().map_or(0, |band| band.len());
    let (early, late) = (-((EARLY * RATE) as isize), (LATE * RATE) as isize);
    // A short overlap can match by chance.
    let Some((lag, score)) = best_lag(&a, &b, early, late, length * 6 / 10) else { return (0.0, false) };
    // The same recording puts its stretches at the same place; another one scatters them.
    let (mut agree, mut all) = (0, 0);
    for start in (0..length.saturating_sub(STRETCH - 1)).step_by(STRETCH) {
        let expected = start as isize + lag;
        let from = (expected - AROUND as isize).max(0) as usize;
        let to = ((expected + (STRETCH + AROUND) as isize).max(0) as usize).min(video_length);
        if to < from + STRETCH {
            continue;
        }
        let part: Vec<&[f32]> = a.iter().map(|band| &band[start..start + STRETCH]).collect();
        let near: Vec<&[f32]> = b.iter().map(|band| &band[from..to]).collect();
        let Some((found, _)) = best_lag(&part, &near, 0, (to - from - STRETCH) as isize, STRETCH) else { continue };
        all += 1;
        if (from as isize + found - expected).unsigned_abs() <= RATE / 10 {
            agree += 1;
        }
    }
    let same = score >= ALIKE || (all >= 3 && agree * 2 >= all);
    (lag as f64 / RATE as f64, same)
}

fn heard(path: &Path) -> Result<Vec<Vec<f32>>> {
    let most = crate::audio::MOST_SECONDS.to_string();
    let bytes = ffmpeg(path, &["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-t", &most, "-f", "s16le"])?;
    Ok(rises(&bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()))
}

/// A folder for files on their way, removed when dropped.
pub(crate) struct Scratch(pub(crate) PathBuf);

impl Scratch {
    /// Each kind of work has its own, as a video search and a song download can run at once.
    pub(crate) fn new(kind: &str) -> Result<Self> {
        // A name nobody else can guess, and only for this user: a cookie may be written in it.
        let mut name = [0u8; 8];
        getrandom::fill(&mut name).map_err(|e| anyhow::anyhow!("No random numbers: {e}"))?;
        let path = std::env::temp_dir().join(format!("alignlyrics-{kind}-{:016x}", u64::from_le_bytes(name)));
        let mut folder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        folder.create(&path)?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The picture at up to 720p in H.264, which phones and browsers all play. It is shown muted.
fn save(id: &str, scratch: &Path, to: &Path, report: Report) -> Result<()> {
    let file = scratch.join("full.mp4");
    let label = "Downloading the video";
    step(report, label, None);
    let format = "bv*[height<=720][vcodec^=avc1][ext=mp4]/b[height<=720][ext=mp4]";
    download(id, format, &file, &|p| step(report, label, Some(p)))?;
    // The songs folder may be on another drive than the temporary one.
    let part = to.with_extension("part");
    std::fs::copy(&file, &part)?;
    std::fs::rename(&part, to)?;
    Ok(())
}

/// A file name without the track number ripped files start with, as in "01 - Artist - Title".
fn unnumbered(name: &str) -> &str {
    let rest = name.trim_start_matches(|c: char| c.is_ascii_digit());
    let digits = name.len() - rest.len();
    match rest.strip_prefix(" - ").or_else(|| rest.strip_prefix(". ")) {
        Some(after) if (1..=3).contains(&digits) && (name.starts_with('0') || after.contains(" - ")) => after,
        _ => name,
    }
}

/// Finds the song's music video and saves it as `to`, or gives None when there is none that fits.
/// `name` is "Artist - Title".
pub fn find(name: &str, song: &Path, to: &Path, report: Report) -> Result<Option<Video>> {
    let name = unnumbered(name);
    step(report, "Searching YouTube", None);
    let candidates = search(name)?;
    if candidates.is_empty() {
        return Ok(None);
    }
    let ours = heard(song)?;
    let length = ours.first().map_or(0, Vec::len) as f64 / RATE as f64;
    let scratch = Scratch::new("video")?;
    let (low, sound) = (scratch.0.join("low"), scratch.0.join("sound"));
    let mut tried = 0;
    let mut failed = None;
    let most = candidates.len().min(TRIES);
    for candidate in candidates {
        if tried == TRIES {
            break;
        }
        let at = format!("Video {} of up to {most}", tried + 1);
        let check = || -> Result<Option<Video>> {
            step(report, format!("{at}: looking at “{}”", candidate.title), None);
            let info = json(&["-J", "--no-playlist", "--", &page(&candidate.id)])?;
            let title = info["title"].as_str().unwrap_or(&candidate.title).to_string();
            let channel = info["channel"].as_str().unwrap_or_default();
            let fits = info["duration"].as_f64().is_some_and(|d| d > length * 0.7 && d < length + LATE as f64);
            if is_art_track(&info) || !fits || rank(name, &title, channel).is_none() {
                return Ok(None);
            }
            let preview = format!("{at}: checking it isn't a still picture");
            step(report, preview.clone(), None);
            download(&candidate.id, "bv*[height<=240]/wv*", &low, &|p| step(report, preview.clone(), Some(p)))?;
            if !is_moving(&low)? {
                return Ok(None);
            }
            let compare = format!("{at}: comparing its sound with your song");
            step(report, compare.clone(), None);
            download(&candidate.id, "wa[protocol^=http]/wa/ba", &sound, &|p| step(report, compare.clone(), Some(p)))?;
            let (offset, same) = line_up(&ours, &heard(&sound)?);
            if !same {
                return Ok(None);
            }
            save(&candidate.id, &scratch.0, to, report)?;
            Ok(Some(Video { id: candidate.id.clone(), title, offset, nudge: 0.0, by: None }))
        };
        tried += 1;
        match check() {
            Ok(Some(video)) => return Ok(Some(video)),
            Ok(None) => {}
            Err(e) if is_blocked(&e) => return Err(e),
            Err(e) => failed = Some(e),
        }
    }
    // A download that failed may have been the right one, so it is not the same as finding none.
    match failed {
        Some(e) => Err(e),
        None => Ok(None),
    }
}

/// Takes the music video Undertow has for the song, or None when it has none. The second value is
/// false when its sound doesn't match the song, so it starts with the song rather than lined up.
pub fn from_undertow(link: &crate::eclipse::Link, artists: &str, title: &str, song: &Path, to: &Path, report: Report) -> Result<Option<(Video, bool)>> {
    step(report, "Asking Undertow for the video", None);
    let ours = heard(song)?;
    let length = ours.first().map_or(0, Vec::len) as f64 / RATE as f64;
    let scratch = Scratch::new("undertow")?;
    let full = scratch.0.join("full.mp4");
    let Some(id) = link.fetch(artists, title, length, &full)? else { return Ok(None) };
    step(report, "Comparing its sound with your song", None);
    let (offset, matched) = line_up(&ours, &heard(&full)?);
    // It comes with sound, which is never played.
    let part = to.with_extension("part");
    let done = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-y", "-i"])
        .arg(&full)
        .args(["-map", "0:v:0", "-c:v", "copy", "-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .output()
        .context("Could not start ffmpeg. Install it and make sure it is on PATH.")?;
    if !done.status.success() {
        let _ = std::fs::remove_file(&part);
        bail!("ffmpeg: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    std::fs::rename(&part, to)?;
    let video = Video { id, title: format!("{artists} - {title}"), offset: if matched { offset } else { 0.0 }, nudge: 0.0, by: None };
    Ok(Some((video, matched)))
}

/// The music video for a song: from Undertow when there is an addon link, else from YouTube, where
/// `paired` is the video YouTube Music gives the song. `name` is "Artist - Title". The second value
/// is false when the video's sound doesn't match the song.
pub fn get(
    link: Option<&crate::eclipse::Link>,
    paired: Option<&str>,
    name: &str,
    song: &Path,
    to: &Path,
    report: Report,
) -> Result<Option<(Video, bool)>> {
    let (artists, title) = unnumbered(name).split_once(" - ").unwrap_or(("", unnumbered(name)));
    // One that doesn't match the song waits here, in case YouTube has nothing better.
    let spare = to.with_extension("undertow");
    let undertow = link.and_then(|link| {
        from_undertow(link, artists, title, song, &spare, report).unwrap_or_else(|e| {
            say!("No video from Undertow: {e:#}");
            None
        })
    });
    if let Some((video, true)) = undertow {
        std::fs::rename(&spare, to)?;
        return Ok(Some((video, true)));
    }
    let youtube = match paired {
        Some(id) => take(id, song, to, report).map(|(video, matched)| Some((video, matched))),
        None => find(name, song, to, report).map(|video| video.map(|video| (video, true))),
    };
    // Undertow's own, out of step, is better than none, and than a paired video that doesn't match.
    match (youtube, undertow) {
        (Ok(Some((video, true))), _) => {
            let _ = std::fs::remove_file(&spare);
            Ok(Some((video, true)))
        }
        (_, Some(spared)) => {
            std::fs::rename(&spare, to)?;
            Ok(Some(spared))
        }
        (youtube, None) => youtube,
    }
}

/// Saves the video the user chose. The second value is false when its sound doesn't match the song,
/// so it starts with the song rather than lined up to it.
pub fn take(id: &str, song: &Path, to: &Path, report: Report) -> Result<(Video, bool)> {
    step(report, "Looking at that video", None);
    let info = json(&["-J", "--no-playlist", "--", &page(id)])?;
    let title = info["title"].as_str().ok_or_else(|| anyhow!("That video has no title."))?.to_string();
    if info["duration"].as_f64().is_none_or(|d| d > 1800.0) {
        bail!("That video is too long, or is a live stream.");
    }
    let scratch = Scratch::new("video")?;
    let sound = scratch.0.join("sound");
    let compare = "Comparing its sound with your song";
    step(report, compare, None);
    download(id, "wa[protocol^=http]/wa/ba", &sound, &|p| step(report, compare, Some(p)))?;
    let (offset, matched) = line_up(&heard(song)?, &heard(&sound)?);
    save(id, &scratch.0, to, report)?;
    Ok((Video { id: id.to_string(), title, offset: if matched { offset } else { 0.0 }, nudge: 0.0, by: None }, matched))
}

/// The ffmpeg format of an uploaded file, by how it starts: MP4 and MOV, or WebM and MKV. Anything
/// else is not handed to ffmpeg, which would open it as whatever it looked like.
pub(crate) fn upload_kind(start: &[u8]) -> Option<&'static str> {
    if start.get(4..8) == Some(b"ftyp") {
        Some("mov")
    } else if start.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("matroska")
    } else {
        None
    }
}

/// ffmpeg reading a stranger's file: as that one format, and nothing but files on this computer.
fn reading(kind: &str, from: &Path) -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error", "-nostdin", "-y", "-protocol_whitelist", "file"]);
    command.args(["-max_pixels", crate::audio::MOST_PIXELS, "-f", kind, "-i"]).arg(from);
    command
}

/// Saves an uploaded video as `to`, silent, in H.264 at up to 720p, lined up with the song when its
/// sound matches. The second value is false when it doesn't, so it starts with the song.
pub fn keep_upload(from: &Path, title: &str, song: &Path, to: &Path, report: Report) -> Result<(Video, bool)> {
    let mut start = vec![];
    std::fs::File::open(from)?.take(12).read_to_end(&mut start)?;
    let kind = upload_kind(&start).ok_or_else(|| anyhow!("That isn't an MP4, MOV, WebM or MKV video."))?;
    step(report, "Preparing your video. This can take a few minutes", None);
    // Beside `to`, so that the old video stays until the new one is whole.
    let part = to.with_extension("uploading");
    let done = reading(kind, from)
        .args(["-map", "0:V:0", "-an", "-sn", "-dn", "-map_metadata", "-1", "-map_chapters", "-1"])
        .args(["-vf", "scale='min(1280,iw)':'min(720,ih)':force_original_aspect_ratio=decrease:force_divisible_by=2"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "24", "-pix_fmt", "yuv420p"])
        .args(["-t", &crate::audio::MOST_SECONDS.to_string(), "-fs", MOST_SAVED, "-movflags", "+faststart", "-f", "mp4"])
        .arg(&part)
        .output()
        .context("Could not start ffmpeg. Install it and make sure it is on PATH.")?;
    if !done.status.success() {
        let _ = std::fs::remove_file(&part);
        say!("An uploaded video could not be read: {}", String::from_utf8_lossy(&done.stderr).trim());
        bail!("That video couldn't be read.");
    }
    step(report, "Comparing its sound with your song", None);
    let ours = heard(song)?;
    // A video with no sound, or too little of it, just starts with the song.
    let sound = reading(kind, from)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", "8000", "-t", &crate::audio::MOST_SECONDS.to_string(), "-f", "s16le", "-"])
        .output()?;
    let (offset, matched) = if sound.status.success() && sound.stdout.len() > HEARD * 2 {
        let samples: Vec<i16> = sound.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
        line_up(&ours, &rises(&samples))
    } else {
        (0.0, false)
    };
    std::fs::rename(&part, to)?;
    let video = Video { id: UPLOADED.into(), title: title.into(), offset: if matched { offset } else { 0.0 }, nudge: 0.0, by: None };
    Ok((video, matched))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_links() {
        for link in [
            "dQw4w9WgXcQ",
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ&t=2",
            "https://music.youtube.com/watch?si=x&v=dQw4w9WgXcQ",
            "youtu.be/dQw4w9WgXcQ?si=x",
        ] {
            assert_eq!(id_of(link).as_deref(), Some("dQw4w9WgXcQ"), "{link}");
        }
        assert_eq!(id_of("--exec=calc"), None);
        assert_eq!(id_of("https://example.com/watch?v=dQw4w9WgXcQ"), None);
    }

    #[test]
    fn keeps_uploads() {
        let scratch = Scratch::new("test-upload").unwrap();
        let at = |name: &str| scratch.0.join(name);
        let made = |args: &[&str], name: &str| {
            let done = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(at(name)).status().unwrap();
            assert!(done.success());
        };
        let noise = "anoisesrc=d=60:c=pink:seed=7,tremolo=f=3:d=0.9";
        made(&["-f", "lavfi", "-i", noise], "song.wav");
        // The same sound, two seconds into a video.
        made(&["-f", "lavfi", "-i", "testsrc=d=62:s=1920x1080:r=5", "-i", at("song.wav").to_str().unwrap(),
            "-af", "adelay=2000:all=1", "-c:v", "libx264", "-c:a", "aac"], "mv.mp4");
        made(&["-f", "lavfi", "-i", "testsrc=d=3:s=320x240:r=5"], "silent.mkv");
        let (video, matched) = keep_upload(&at("mv.mp4"), "mv", &at("song.wav"), &at("out.mp4"), &|_| {}).unwrap();
        assert!(matched && (video.offset - 2.0).abs() < 0.1, "{matched} {}", video.offset);
        assert!(id_of(&video.id).is_none());
        let (video, matched) = keep_upload(&at("silent.mkv"), "s", &at("song.wav"), &at("out.mp4"), &|_| {}).unwrap();
        assert!(!matched && video.offset == 0.0);
        std::fs::write(at("list.m3u8"), "#EXTM3U\nfile:///etc/passwd\n").unwrap();
        assert!(keep_upload(&at("list.m3u8"), "x", &at("song.wav"), &at("bad.mp4"), &|_| {}).is_err());
        assert!(!at("bad.mp4").exists());
    }

    #[test]
    fn reads_progress() {
        assert_eq!(percent("@ 512 1024 NA"), Some(50));
        assert_eq!(percent("@ 256 NA 1024.5"), Some(24));
        assert_eq!(percent("@ 256 NA NA"), None);
        assert_eq!(percent("@ 1024 NA 1024 1 4"), Some(25));
        assert_eq!(percent("@ 512 1024 NA NA NA"), Some(50));
        assert_eq!(percent("[download] 50%"), None);
        assert!(is_blocked(&refusal(b"ERROR: Sign in to confirm you're not a bot")));
    }

    #[test]
    fn ranks_results() {
        let name = "Rick Astley - Never Gonna Give You Up";
        let official = rank(name, "Rick Astley - Never Gonna Give You Up (Official Video)", "Rick Astley").unwrap();
        assert!(official > rank(name, "Rick Astley - Never Gonna Give You Up [HQ]", "Someone").unwrap());
        assert_eq!(rank(name, "Never Gonna Give You Up", "Rick Astley - Topic"), None);
        assert_eq!(rank(name, "Never Gonna Give You Up (Lyrics) - Rick Astley", "x"), None);
        assert_eq!(rank(name, "Another Song", "Rick Astley"), None);
        assert_eq!(rank(name, "Never Gonna Give You Up", "Someone Else"), None);
        assert!(rank("A - Live and Let Die", "A - Live and Let Die", "A").is_some());
    }

    #[test]
    fn drops_track_numbers() {
        assert_eq!(unnumbered("01 - Hyperpup - RAW MEAT"), "Hyperpup - RAW MEAT");
        assert_eq!(unnumbered("3. A - B"), "A - B");
        assert_eq!(unnumbered("311 - Amber"), "311 - Amber");
    }

    #[test]
    fn tells_film_from_a_still() {
        let size = WIDTH * HEIGHT;
        let still = vec![90u8; size * 10];
        assert!(motion(&still) < MOVING);
        let mut bars = still.clone();
        for (n, frame) in bars.chunks_mut(size).enumerate() {
            frame[n * WIDTH..(n + 1) * WIDTH].fill(250);
        }
        assert!(motion(&bars) < MOVING);
        let film: Vec<u8> = (0..10).flat_map(|n| vec![n * 25; size]).collect();
        assert!(motion(&film) > MOVING);
    }

    #[test]
    fn finds_where_the_song_starts() {
        let mut seed = 1u32;
        let mut noise = |seconds: usize| -> Vec<i16> {
            (0..seconds * HEARD)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    // Bursts, so that there is something to get louder.
                    let loud = if (i / 1100 * 7919) % 13 < 5 { 1 } else { 12 };
                    (seed >> 16) as i16 / loud
                })
                .collect()
        };
        let song = noise(60);
        let video: Vec<i16> = noise(7).into_iter().chain(song.iter().copied()).collect();
        let (offset, same) = line_up(&rises(&song), &rises(&video));
        assert!((offset - 7.0).abs() < 0.011 && same, "{offset}");
        assert!(!line_up(&rises(&song), &rises(&noise(70))).1);
    }
}
