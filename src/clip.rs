//! Lyrics videos: the page draws the pictures, and ffmpeg puts them together with the song's audio.
use crate::family::Overlay;
use crate::library::VIDEO;
use crate::motion::Kind;
use crate::pipeline::beside;
use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;

/// Longest video, in seconds. The page stops at 90; this allows for the margins around the lines.
const LONGEST: usize = 95;

#[derive(Deserialize)]
struct Head {
    /// Where in the song the video starts, in seconds.
    start: f64,
    fps: usize,
    /// For each JPEG that follows: its size in bytes, and how many frames it is held for.
    frames: Vec<(usize, usize)>,
    /// Where a moving cover goes under the pictures, which are then see-through PNGs.
    motion: Option<Motion>,
    /// Leave the song out.
    #[serde(default)]
    silent: bool,
    /// Moments of the song to silence, for a censored video.
    #[serde(default)]
    mute: Vec<[f64; 2]>,
}

#[derive(Deserialize)]
struct Motion {
    /// "apple", "canvas" or "video", the song's own music video
    kind: String,
    /// x, y, width and height.
    at: [u32; 4],
    /// The size of the whole video.
    size: [u32; 2],
    /// Seconds to add to a time in the song to get the same moment in its music video.
    #[serde(default)]
    offset: f64,
}

/// Splits what the page sends: the length of a JSON header, the header, then the JPEGs.
fn read(body: &[u8]) -> Result<(Head, Vec<(&[u8], usize)>)> {
    let (size, rest) = body.split_at_checked(4).context("Nothing was sent.")?;
    let size = u32::from_le_bytes(size.try_into()?) as usize;
    let (head, mut rest) = rest.split_at_checked(size).context("The video data is cut short.")?;
    let head: Head = serde_json::from_slice(head)?;
    ensure!(head.start.is_finite() && head.start >= 0.0 && (1..=60).contains(&head.fps), "Bad video settings.");
    let mut frames = Vec::with_capacity(head.frames.len());
    let mut total = 0usize;
    for &(size, count) in &head.frames {
        let (jpeg, after) = rest.split_at_checked(size).context("The video data is cut short.")?;
        let magic: &[u8] = if head.motion.is_some() { b"\x89PNG" } else { &[0xff, 0xd8] };
        ensure!(jpeg.starts_with(magic), "A frame isn't the right kind of picture.");
        total = total.saturating_add(count);
        frames.push((jpeg, count));
        rest = after;
    }
    ensure!(total > 0 && total <= LONGEST * head.fps, "That video is too long, or empty.");
    Ok((head, frames))
}

/// One video is encoded at a time, on half the processor at most, so the computer stays usable.
pub(crate) static BUSY: Mutex<()> = Mutex::new(());

/// Makes the MP4 and returns its bytes.
pub(crate) fn render(song: &Path, body: &[u8], over: Option<&Overlay>) -> Result<Vec<u8>> {
    let (head, frames) = read(body)?;
    let _held = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 8)).to_string();

    let mut name = [0u8; 8];
    getrandom::fill(&mut name).map_err(|e| anyhow::anyhow!("No random numbers: {e}"))?;
    let out = std::env::temp_dir().join(format!("alignlyrics-{:016x}.mp4", u64::from_le_bytes(name)));

    let total: usize = frames.iter().map(|f| f.1).sum();
    let seconds = format!("{:.3}", total as f64 / head.fps as f64);
    let codec = if head.motion.is_some() { "png" } else { "mjpeg" };
    let (moving, filter) = match &head.motion {
        None => (None, "[0:v]scale=in_range=pc:out_range=tv,format=yuv420p[v]".to_string()),
        Some(m) => {
            let video = m.kind == "video";
            let suffix = if video { VIDEO } else { Kind::parse(&m.kind).context("Unknown moving cover.")?.suffix() };
            let file = beside(song, suffix);
            ensure!(file.is_file(), "That moving picture isn't saved yet.");
            ensure!(m.offset.is_finite() && m.offset.abs() < 36_000.0, "Bad video timing.");
            let [x, y, w, h] = m.at;
            let [width, height] = m.size;
            ensure!(
                width <= 2000 && height <= 2000 && w > 0 && h > 0 && w <= width && x <= width - w && h <= height && y <= height - h,
                "Bad video size."
            );
            // A moving cover loops. A music video starts at the same moment as the song, and holds its first
            // or last picture where it doesn't reach.
            let from = if video { head.start + m.offset } else { 0.0 };
            let held = if video {
                format!(",tpad=start_duration={:.3}:start_mode=clone:stop_duration={LONGEST}:stop_mode=clone", (-from).max(0.0))
            } else {
                String::new()
            };
            // Cut to shape before scaling, so a wide video isn't first blown up to three times the width.
            let filter = format!(
                "[2:v]fps={},crop='min(iw,ih*{w}/{h})':'min(ih,iw*{h}/{w})',scale={w}:{h},setsar=1{held},\
                 pad={width}:{height}:{x}:{y}[m];[m][0:v]overlay=format=rgb,format=yuv420p[v]",
                head.fps
            );
            (Some((file, video.then_some(from.max(0.0)))), filter)
        }
    };
    // The song is read from `start`, so its moments are counted from there too.
    let mute: Vec<[f64; 2]> = crate::family::tidy(head.mute.clone())?
        .into_iter()
        .filter(|&[_, to]| to > head.start)
        .map(|[from, to]| [(from - head.start).max(0.0), to - head.start])
        .collect();
    let mute = crate::family::within(mute, total as f64 / head.fps as f64);
    let censor = if mute.is_empty() || head.silent { None } else { Some(crate::family::silence(&mute)) };
    let mut command = Command::new("ffmpeg");
    command
        // Frames are at most 2000 by 2000; a larger one is not opened.
        .args(["-v", "error", "-y", "-max_pixels", "4100000", "-f", "image2pipe", "-c:v", codec, "-framerate"])
        .arg(head.fps.to_string())
        .args(["-i", "pipe:0", "-ss"])
        .arg(format!("{:.3}", head.start))
        .arg("-i")
        .arg(song);
    if let Some((file, from)) = &moving {
        match from {
            Some(from) => command.arg("-ss").arg(format!("{from:.3}")),
            None => command.args(["-stream_loop", "-1"]),
        };
        command.arg("-i").arg(file);
    }
    // The silenced moments are filled from the karaoke track, so the music carries on, and a beep or
    // the person's sound is heard over them. Each is one more input, mixed in.
    let track = out.with_extension("over.wav");
    let (mut filter, mut sound) = (filter, "1:a:0");
    if let Some(chain) = &censor {
        let mut at = if moving.is_some() { 3 } else { 2 };
        filter.push_str(&format!(";[1:a:0]{chain}[s]"));
        let mut mixed = "[s]".to_string();
        let mut count = 1;
        if let Some(music) = crate::family::karaoke_track(song) {
            command.arg("-ss").arg(format!("{:.3}", head.start)).arg("-i").arg(music);
            filter.push_str(&format!(";[{at}:a:0]{}[k]", crate::family::silence(&crate::family::outside(&mute))));
            mixed.push_str("[k]");
            (at, count) = (at + 1, count + 1);
        }
        if let Some(over) = over {
            over.track(&mute, &track)?;
            command.arg("-i").arg(&track);
            mixed.push_str(&format!("[{at}:a:0]"));
            count += 1;
        }
        filter.push_str(&format!(";{mixed}amix=inputs={count}:duration=first:normalize=0[a]"));
        sound = "[a]";
    }
    let mut ffmpeg = command
        .args(["-filter_complex", &filter, "-map", "[v]"])
        .args(if head.silent { vec!["-an"] } else { vec!["-map", sound] })
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-threads", &threads])
        .args(["-c:a", "aac", "-b:a", "192k", "-t", &seconds, "-movflags", "+faststart"])
        .arg(&out)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("Could not start ffmpeg. Is it installed?")?;

    // Read as it comes: ffmpeg stops taking frames once nobody reads what it has to say.
    let mut said = ffmpeg.stderr.take().context("ffmpeg has no output.")?;
    let said = std::thread::spawn(move || {
        let (mut kept, mut some) = (Vec::new(), [0u8; 4096]);
        while let Ok(n @ 1..) = said.read(&mut some) {
            kept.extend_from_slice(&some[..n]);
            kept.drain(..kept.len().saturating_sub(4096));
        }
        kept
    });
    let mut pipe = ffmpeg.stdin.take().context("ffmpeg has no input.")?;
    // A failed write means ffmpeg stopped early; its own message says why.
    let _ = frames.iter().try_for_each(|&(jpeg, count)| (0..count).try_for_each(|_| pipe.write_all(jpeg)));
    drop(pipe);
    let status = ffmpeg.wait()?;
    let said = said.join().unwrap_or_default();
    let video = if status.success() { std::fs::read(&out).map_err(Into::into) } else { Ok(vec![]) };
    let _ = std::fs::remove_file(&out);
    let _ = std::fs::remove_file(&track);
    if !status.success() {
        bail!("ffmpeg could not make the video: {}", String::from_utf8_lossy(&said).trim());
    }
    video
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(head: &str, frames: &[u8]) -> Vec<u8> {
        let mut all = (head.len() as u32).to_le_bytes().to_vec();
        all.extend_from_slice(head.as_bytes());
        all.extend_from_slice(frames);
        all
    }

    #[test]
    fn reads_only_whole_and_short_enough_videos() {
        let jpeg = [0xff, 0xd8, 0xff, 0xd9];
        let good = body(r#"{"start":1.5,"fps":30,"frames":[[4,60]]}"#, &jpeg);
        assert_eq!(read(&good).unwrap().1[0].1, 60);
        assert!(read(&body(r#"{"start":0,"fps":30,"frames":[[9,1]]}"#, &jpeg)).is_err());
        assert!(read(&body(r#"{"start":0,"fps":30,"frames":[[4,999999]]}"#, &jpeg)).is_err());
        assert!(read(&[1, 2]).is_err());
    }

    #[test]
    fn a_censored_video_is_silent_at_those_moments() {
        let dir = std::env::temp_dir().join(format!("alignlyrics-clip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ffmpeg = |args: &[&str]| Command::new("ffmpeg").current_dir(&dir).args(["-nostdin", "-y"]).args(args).output().unwrap();
        assert!(ffmpeg(&["-f", "lavfi", "-i", "sine=duration=8", "song.flac"]).status.success());
        assert!(ffmpeg(&["-f", "lavfi", "-i", "color=s=64x64:d=1", "-frames:v", "1", "a.jpg"]).status.success());
        let jpeg = std::fs::read(dir.join("a.jpg")).unwrap();
        // Three seconds from the song's second second, with its fourth taken out.
        let head = format!(r#"{{"start":2,"fps":30,"mute":[[3,4]],"frames":[[{},90]]}}"#, jpeg.len());
        std::fs::write(dir.join("out.mp4"), render(&dir.join("song.flac"), &body(&head, &jpeg), None).unwrap()).unwrap();
        let loudness = |from: &str| {
            let out = ffmpeg(&["-i", "out.mp4", "-vn", "-af", &format!("atrim={from},volumedetect"), "-f", "null", "-"]);
            let said = String::from_utf8_lossy(&out.stderr).into_owned();
            said.split("mean_volume: ").nth(1).unwrap().split(' ').next().unwrap().parse::<f64>().unwrap()
        };
        assert!(loudness("1.1:1.9") < -60.0);
        assert!(loudness("0.1:0.9") > -30.0);
        assert!(loudness("2.1:2.9") > -30.0);
        let beeped = render(&dir.join("song.flac"), &body(&head, &jpeg), Some(&Overlay::Beep)).unwrap();
        std::fs::write(dir.join("out.mp4"), beeped).unwrap();
        assert!(loudness("1.1:1.9") > -30.0);
        // With a karaoke track beside the song, the music carries on through the moment.
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert!(ffmpeg(&["-f", "lavfi", "-i", "sine=frequency=220:duration=8", "song.instrumental.wav"]).status.success());
        let kept = render(&dir.join("song.flac"), &body(&head, &jpeg), None).unwrap();
        std::fs::write(dir.join("out.mp4"), kept).unwrap();
        assert!(loudness("1.1:1.9") > -30.0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
