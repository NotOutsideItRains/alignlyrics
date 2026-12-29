//! Karaoke videos: the song without its vocals and the words filling as they are sung, with the
//! singer's own take over it if they recorded one. ffmpeg does all of it, so no browser draws
//! anything and a whole song is no trouble.
use crate::library::PICTURE;
use crate::pipeline::beside;
use crate::video::Scratch;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Longest video, in seconds.
const LONGEST: f64 = 900.0;
/// The biggest recording taken: over half an hour of what browsers record.
pub(crate) const BIGGEST: usize = 32 * 1024 * 1024;

#[derive(Deserialize)]
pub(crate) struct Head {
    pub(crate) song: String,
    /// "wide" for a screen, "tall" for a phone.
    pub(crate) shape: String,
    pub(crate) title: String,
    #[serde(default)]
    artist: String,
    lines: Vec<Line>,
    #[serde(default)]
    take: Option<Sung>,
}

#[derive(Deserialize)]
struct Line {
    begin: f64,
    end: f64,
    words: Vec<Word>,
    #[serde(default)]
    back: Vec<Word>,
}

/// Its text, with the space after it if it ends a word, and when it starts and ends.
#[derive(Deserialize)]
struct Word(String, f64, f64);

/// How the recording sits against the song.
#[derive(Deserialize)]
struct Sung {
    /// The second of the song at which the recording began.
    at: f64,
    /// How long it is.
    length: f64,
    /// Seconds the voice is moved; earlier is negative.
    #[serde(default)]
    nudge: f64,
    /// How loud the voice and the music are.
    voice: f64,
    music: f64,
    /// Semitones the karaoke track was moved while singing.
    #[serde(default)]
    key: i8,
}

/// A karaoke video waiting to be made.
pub(crate) struct Job {
    head: Head,
    /// The recording and what kind of file it is, in a folder that goes when the job does.
    take: Option<(Scratch, &'static str)>,
}

/// What a recording is, by how it starts. ffmpeg is told, so it never guesses at an upload: a
/// playlist passed off as a recording could name other files.
fn kind(sound: &[u8]) -> Option<&'static str> {
    match sound {
        [0x1a, 0x45, 0xdf, 0xa3, ..] => Some("matroska"),
        [b'O', b'g', b'g', b'S', ..] => Some("ogg"),
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => Some("mov"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'A', b'V', b'E', ..] => Some("wav"),
        _ => None,
    }
}

/// Splits what the page sends: the length of a JSON header, the header, then the recording.
pub(crate) fn read(body: &[u8]) -> Result<(Head, &[u8])> {
    let (size, rest) = body.split_at_checked(4).context("Nothing was sent.")?;
    let size = u32::from_le_bytes(size.try_into()?) as usize;
    let (head, sound) = rest.split_at_checked(size).context("The request is cut short.")?;
    let mut head: Head = serde_json::from_slice(head)?;
    let time = |t: f64| t.is_finite() && (0.0..=36_000.0).contains(&t);
    ensure!(["wide", "tall"].contains(&head.shape.as_str()) && head.song.len() <= 1024, "That isn't a video that can be made.");
    let words: usize = head.lines.iter().map(|l| l.words.len() + l.back.len()).sum();
    ensure!(!head.lines.is_empty() && head.lines.len() <= 2000 && words <= 20_000, "There are no timed lines, or too many.");
    let fine = |w: &Word| w.0.len() <= 200 && time(w.1) && time(w.2);
    ensure!(head.lines.iter().all(|l| time(l.begin) && time(l.end) && l.words.iter().chain(&l.back).all(fine)), "The lyrics have times that make no sense.");
    head.lines.sort_by(|a, b| a.begin.total_cmp(&b.begin));
    for text in [&mut head.title, &mut head.artist] {
        *text = text.chars().filter(|c| !c.is_control()).take(120).collect();
    }
    match &head.take {
        None => ensure!(sound.is_empty(), "A recording came without saying where it goes."),
        Some(s) => {
            ensure!(sound.len() <= BIGGEST, "That recording is too big.");
            ensure!(kind(sound).is_some(), "That isn't a recording this can read.");
            let level = |v: f64| (0.0..=4.0).contains(&v);
            ensure!(time(s.at) && (0.1..=LONGEST).contains(&s.length) && (-2.0..=2.0).contains(&s.nudge) && level(s.voice) && level(s.music) && s.key.unsigned_abs() <= crate::key::MOST as u8, "Bad recording settings.");
        }
    }
    Ok((head, sound))
}

impl Job {
    pub(crate) fn new(head: Head, sound: &[u8]) -> Result<Job> {
        let take = match kind(sound) {
            Some(kind) if head.take.is_some() => {
                let folder = Scratch::new("take")?;
                std::fs::write(folder.0.join("take"), sound)?;
                Some((folder, kind))
            }
            _ => None,
        };
        Ok(Job { head, take })
    }
}

/// Nothing in a word may be read as one of the subtitle format's own instructions.
fn plain(text: &str) -> String {
    text.chars().map(|c| match c {
        '{' => '(',
        '}' => ')',
        '\\' => '/',
        c if c.is_control() => ' ',
        c => c,
    }).collect()
}

fn stamp(seconds: f64) -> String {
    let c = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", c / 360_000, c / 6000 % 60, c / 100 % 60, c % 100)
}

/// The words with a fill for each, for a line that comes up at `shown`.
fn filled(words: &[Word], shown: f64) -> String {
    let mut out = String::new();
    // Counted in whole hundredths from when the line comes up, so rounding never adds up.
    let at = |t: f64| ((t - shown).max(0.0) * 100.0).round() as i64;
    let mut done = 0;
    for Word(text, begin, end) in words {
        let from = at(*begin).max(done);
        let to = at(*end).max(from);
        if from > done {
            out.push_str(&format!("{{\\k{}}}", from - done));
        }
        out.push_str(&format!("{{\\kf{}}}{}", to - from, plain(text)));
        done = to;
    }
    out
}

/// The subtitles of a video showing the song from `start` to `end`.
fn words(head: &Head, start: f64, end: f64) -> String {
    let wide = head.shape == "wide";
    let (w, h) = if wide { (1920, 1080) } else { (1080, 1920) };
    let (big, small, side) = if wide { (84, 52, 140) } else { (80, 50, 70) };
    // Colours are blue, green, red: sung in pink, still to come in white.
    let style = |name: &str, size: u32, sung: &str, unsung: &str, align: u32| {
        format!("Style: {name},Noto Sans,{size},{sung},{unsung},&H00140E12,&H80000000,-1,0,0,0,100,100,0,0,1,3,2,{align},{side},{side},40,1\n")
    };
    let mut out = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {w}\nPlayResY: {h}\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n"
    );
    out.push_str(&style("Now", big, "&H00D8A8FF", "&H00FFFFFF", 2));
    out.push_str(&style("Back", small, "&H00D8A8FF", "&H00D0D0D0", 8));
    out.push_str(&style("Next", small, "&H70FFFFFF", "&H70FFFFFF", 8));
    out.push_str(&style("Song", small, "&H00FFFFFF", "&H00FFFFFF", 8));
    out.push_str("\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n");
    let mut say = |from: f64, to: f64, style: &str, x: u32, y: u32, extra: &str, text: &str| {
        let (from, to) = (from.max(start) - start, to.min(end) - start);
        if to - from >= 0.05 && !text.is_empty() {
            out.push_str(&format!("Dialogue: 0,{},{},{style},,0,0,0,,{{\\pos({x},{y}){extra}}}{text}\n", stamp(from), stamp(to)));
        }
    };
    let (x, top) = (w / 2, if wide { 60 } else { 200 });
    let name = if head.artist.is_empty() { plain(&head.title) } else { format!("{} \u{2022} {}", plain(&head.title), plain(&head.artist)) };
    say(start, end, "Song", x, top, "", &name);
    say(start, end, "Next", x, h - 70, "\\fs30", "AlignLyrics");
    // When each line takes the middle: three seconds early, or as the one before ends.
    let mut shown = Vec::with_capacity(head.lines.len());
    let mut before = 0.0f64;
    for line in &head.lines {
        let from = line.begin.min(before.max(line.begin - 3.0)).max(shown.last().copied().unwrap_or(0.0));
        shown.push(from);
        before = line.end;
    }
    let (now_y, back_y, next_y) = (h * 52 / 100, h * 545 / 1000, h * 69 / 100);
    for (i, line) in head.lines.iter().enumerate() {
        // A line the take starts in the middle of fills from where it has got to.
        let from = shown[i].max(start);
        let to = shown.get(i + 1).copied().unwrap_or((line.end + 3.0).min(end));
        say(from, to, "Now", x, now_y, "", &filled(&line.words, from));
        say(from, to, "Back", x, back_y, "", &filled(&line.back, from));
        if let Some(next) = head.lines.get(i + 1) {
            say(from, to, "Next", x, next_y, "", &next.words.iter().map(|w| plain(&w.0)).collect::<String>());
        }
        // Dots count the singer in after a break.
        let quiet = line.begin - if i == 0 { start } else { head.lines[i - 1].end };
        if quiet >= 5.0 {
            for dot in 0..3 {
                let at = line.begin - 3.0 + f64::from(dot);
                say(at, at + 1.0, "Song", x, h * 36 / 100, "", &"\u{25cf} ".repeat(3 - dot as usize));
            }
        }
    }
    out
}

/// The part of the song in the video, and where it is when that isn't the whole of it.
fn part(head: &Head, song: f64) -> (f64, f64) {
    match &head.take {
        None => (0.0, song),
        Some(s) => {
            let start = (s.at - 2.0).max(0.0);
            (start, (s.at + s.length + 1.0).min(song).max(start + 0.5))
        }
    }
}

/// How the voice and the music are put together, for a video that starts at `start`.
fn mixed(s: &Sung, start: f64) -> String {
    // Where in the video the recording begins.
    let late = s.at + s.nudge - start;
    let placed = if late >= 0.0 {
        format!("adelay={}:all=1", (late * 1000.0).round())
    } else {
        format!("atrim=start={:.3},asetpts=PTS-STARTPTS", -late)
    };
    format!(
        "[1:a:0]volume={:.2}[m];[2:a:0]aresample=48000,aformat=channel_layouts=stereo,volume={:.2},{placed}[s];\
         [m][s]amix=inputs=2:duration=first:normalize=0,alimiter=limit=0.95:level=false[a]",
        s.music, s.voice
    )
}

/// Makes the MP4 and returns its bytes. `cover` is the picture chosen for the song, if there is one.
/// `progress` hears how far it is and says whether to carry on; None means it was told to stop.
pub(crate) fn render(song: &Path, job: &Job, cover: Option<PathBuf>, mut progress: impl FnMut(u8) -> bool) -> Result<Option<Vec<u8>>> {
    let head = &job.head;
    let music = crate::family::karaoke_track(song).context("This song has no karaoke track. Turn Karaoke on for it once, then try again.")?;
    // The music the singer heard.
    let music = crate::key::shifted(&music, head.take.as_ref().map_or(0, |t| t.key))?;
    let wav = hound::WavReader::open(&music).context("Could not read the karaoke track.")?;
    let length = f64::from(wav.duration()) / f64::from(wav.spec().sample_rate);
    drop(wav);
    let (start, end) = part(head, length);
    let seconds = end - start;
    ensure!(seconds > 0.1 && seconds <= LONGEST, "Karaoke videos can be 15 minutes at most.");

    let work = Scratch::new("karaoke")?;
    // Named by itself and run from its folder: a Windows path would need escaping inside the filter.
    std::fs::write(work.0.join("words.ass"), words(head, start, end))?;
    let (w, h) = if head.shape == "wide" { (1920, 1080) } else { (1080, 1920) };

    // One at a time with the other videos' encoding, on half the processor at most.
    let _held = crate::clip::BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8)).to_string();

    // The background is made once, as blurring every frame of a whole song would take far longer.
    let back = work.0.join("back.png");
    let cover = cover.or_else(|| Some(beside(song, PICTURE)).filter(|p| p.is_file()));
    let pictured = cover.is_some_and(|cover| {
        let soft = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},boxblur=60:3,eq=brightness=-0.25:saturation=1.2");
        let made = Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-protocol_whitelist", "file", "-f", "image2", "-pattern_type", "none", "-i"])
            .arg(cover)
            .args(["-frames:v", "1", "-vf", &soft])
            .arg(&back)
            .status();
        made.is_ok_and(|s| s.success())
    });

    let mut command = Command::new("ffmpeg");
    command.current_dir(&work.0).args(["-nostdin", "-v", "error", "-y", "-progress", "pipe:1", "-nostats"]);
    if pictured {
        command.args(["-loop", "1", "-framerate", "30", "-i", "back.png"]);
    } else {
        command.args(["-f", "lavfi", "-i", &format!("color=c=0x3c2a40:s={w}x{h}:r=30")]);
    }
    command.arg("-ss").arg(format!("{start:.3}")).arg("-i").arg(std::path::absolute(&music)?);
    let mut sound = "1:a:0";
    let mut filter = "[0:v]ass=words.ass,format=yuv420p[v]".to_string();
    if let (Some(sung), Some((folder, kind))) = (&head.take, &job.take) {
        command.args(["-protocol_whitelist", "file", "-f", kind, "-i"]).arg(folder.0.join("take"));
        filter = format!("{filter};{}", mixed(sung, start));
        sound = "[a]";
    }
    let out = work.0.join("out.mp4");
    let mut ffmpeg = command
        .args(["-filter_complex", &filter, "-map", "[v]", "-map", sound])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-threads", &threads])
        .args(["-c:a", "aac", "-b:a", "192k", "-t", &format!("{seconds:.3}"), "-movflags", "+faststart"])
        .arg("out.mp4")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start ffmpeg. Is it installed?")?;
    let mut said = ffmpeg.stderr.take().context("ffmpeg has no output.")?;
    let said = std::thread::spawn(move || {
        let (mut kept, mut some) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = said.read(&mut some) {
            kept.extend_from_slice(&some[..n]);
            kept.drain(..kept.len().saturating_sub(4096));
        }
        kept
    });
    let told = BufReader::new(ffmpeg.stdout.take().context("ffmpeg has no output.")?);
    for line in told.lines().map_while(Result::ok) {
        let Some(done) = line.strip_prefix("out_time_us=").and_then(|v| v.parse::<f64>().ok()) else { continue };
        if !progress((done / 1e4 / seconds).clamp(0.0, 99.0) as u8) {
            let _ = ffmpeg.kill();
            let _ = ffmpeg.wait();
            return Ok(None);
        }
    }
    let status = ffmpeg.wait()?;
    let said = said.join().unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg could not make the video: {}", String::from_utf8_lossy(&said).trim());
    }
    Ok(Some(std::fs::read(out)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(head: &str, sound: &[u8]) -> Vec<u8> {
        let mut all = (head.len() as u32).to_le_bytes().to_vec();
        all.extend_from_slice(head.as_bytes());
        all.extend_from_slice(sound);
        all
    }

    const LINES: &str = r#""lines":[{"begin":1,"end":2,"words":[["he{l",1,1.4],["lo} ",1.4,1.5],["there",1.7,2]]},{"begin":3,"end":4,"words":[["again",3,4]],"back":[["(oh)",3.2,3.6]]}]"#;

    fn head(rest: &str) -> String {
        format!(r#"{{"song":"song.flac","shape":"wide","title":"A \\ {{b}}",{LINES}{rest}}}"#)
    }

    #[test]
    fn takes_only_recordings_and_times_it_can_trust() {
        let take = r#","take":{"at":0,"length":3,"voice":1,"music":1}"#;
        assert!(read(&body(&head(""), b"")).is_ok());
        assert!(read(&body(&head(take), b"OggS....")).is_ok());
        assert!(read(&body(&head(take), b"#EXTM3U\nfile:///etc/passwd")).is_err());
        assert!(read(&body(&head(""), b"OggS....")).is_err());
        assert!(read(&body(&head(r#","take":{"at":0,"length":3,"voice":99,"music":1}"#), b"OggS")).is_err());
        assert!(read(&body(&head("").replace("\"wide\"", "\"round\""), b"")).is_err());
    }

    #[test]
    fn words_fill_in_step_and_cannot_give_instructions() {
        let all = body(&head(""), b"");
        let ass = words(&read(&all).unwrap().0, 0.0, 6.0);
        // The first line is up from the start, so it waits a second before filling.
        assert!(ass.contains(r"{\k100}{\kf40}he(l{\kf10}lo) {\k20}{\kf30}there"), "{ass}");
        // The second takes the middle as the first ends.
        assert!(ass.contains("Dialogue: 0,0:00:02.00,0:00:06.00,Now"), "{ass}");
        assert!(ass.contains("A / (b)"));
    }

    #[test]
    fn makes_a_video_with_the_voice_where_it_was_sung() {
        let dir = Scratch::new("sing-test").unwrap();
        let ffmpeg = |args: &[&str]| Command::new("ffmpeg").current_dir(&dir.0).args(["-nostdin", "-y"]).args(args).output().unwrap();
        assert!(ffmpeg(&["-f", "lavfi", "-i", "sine=duration=8", "song.flac"]).status.success());
        // A silent karaoke track, so anything heard is the voice.
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(ffmpeg(&["-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo", "-t", "8", "song.instrumental.wav"]).status.success());
        assert!(ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=300:duration=2", "voice.webm"]).status.success());
        let voice = std::fs::read(dir.0.join("voice.webm")).unwrap();
        // Recorded from the fourth second, so the video starts at the second one.
        let all = body(&head(r#","take":{"at":4,"length":2,"voice":1,"music":1}"#), &voice);
        let (head, sound) = read(&all).unwrap();
        let job = Job::new(head, sound).unwrap();
        let mp4 = render(&dir.0.join("song.flac"), &job, None, |_| true).unwrap().unwrap();
        std::fs::write(dir.0.join("made.mp4"), mp4).unwrap();
        let loudness = |part: &str| {
            let out = ffmpeg(&["-i", "made.mp4", "-vn", "-af", &format!("atrim={part},volumedetect"), "-f", "null", "-"]);
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            said.split("mean_volume: ").nth(1).unwrap().split(' ').next().unwrap().parse::<f64>().unwrap()
        };
        assert!(loudness("0.2:1.8") < -60.0);
        assert!(loudness("2.2:3.8") > -35.0);
        assert!(loudness("4.3:4.9") < -60.0);
    }
}
