//! The karaoke track in another key, for a singer the song is too high or low for. ffmpeg moves
//! the pitch and leaves the tempo, so lyrics and timing still fit.
use crate::player;
use anyhow::{bail, ensure, Context, Result};
use sha1::{Digest, Sha1};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The furthest a song moves either way, in semitones. Past this it stops sounding like music.
pub(crate) const MOST: i8 = 6;
/// A few songs' worth: each is made again in seconds.
const KEPT: u64 = 500 * 1024 * 1024;

/// `track`, a karaoke WAV, moved `key` semitones. Kept in the cache for the next time.
pub(crate) fn shifted(track: &Path, key: i8) -> Result<PathBuf> {
    ensure!((-MOST..=MOST).contains(&key), "The key can move {MOST} semitones at most.");
    if key == 0 {
        return Ok(track.into());
    }
    let changed = track.metadata().and_then(|m| m.modified()).context("This song has no karaoke track.")?;
    // Named by the track as it is now, so a new one is never confused with the old.
    let name: String = Sha1::digest(format!("{}\n{changed:?}", track.display())).iter().map(|b| format!("{b:02x}")).collect();
    let folder = player::cache().join("keys");
    let out = folder.join(format!("{name}{key:+}.wav"));
    // One at a time: it keeps a core busy, and two requests must not write the same file.
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    if out.is_file() {
        return Ok(out);
    }
    std::fs::create_dir_all(&folder)?;
    let ratio = 2f64.powf(f64::from(key) / 12.0);
    let rate = hound::WavReader::open(track).context("Could not read the karaoke track.")?.spec().sample_rate;
    let part = out.with_extension("part.wav");
    let run = |filter: &str| {
        Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-y", "-i"])
            .arg(track)
            .args(["-af", filter, "-c:a", "pcm_s16le"])
            .arg(&part)
            .output()
            .context("Could not start ffmpeg. Is it installed?")
    };
    let mut done = run(&format!("rubberband=pitch={ratio:.6}:pitchq=quality"))?;
    // Not every ffmpeg is built with Rubber Band. This sounds a little rougher and works in all.
    if !done.status.success() {
        done = run(&format!("asetrate={:.0},aresample={rate},atempo={:.6}", f64::from(rate) * ratio, 1.0 / ratio))?;
    }
    if !done.status.success() {
        let _ = std::fs::remove_file(&part);
        bail!("ffmpeg could not change the key: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    std::fs::rename(&part, &out)?;
    player::trim(&folder, KEPT, &out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_moves_by_semitones_and_keeps_its_length() {
        let home = crate::video::Scratch::new("key-test").unwrap();
        std::env::set_var("XDG_CACHE_HOME", &home.0);
        let track = home.0.join("song.instrumental.wav");
        let spec = hound::WavSpec { channels: 1, sample_rate: 44_100, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut writer = hound::WavWriter::create(&track, spec).unwrap();
        for i in 0..44_100 * 4 {
            let at = i as f64 / 44_100.0;
            writer.write_sample((8000.0 * (std::f64::consts::TAU * 440.0 * at).sin()) as i16).unwrap();
        }
        writer.finalize().unwrap();
        for key in [-5, 3] {
            let mut made = hound::WavReader::open(shifted(&track, key).unwrap()).unwrap();
            let sound: Vec<i16> = made.samples().map(Result::unwrap).collect();
            assert!((sound.len() as f64 / 44_100.0 - 4.0).abs() < 0.15, "{} samples", sound.len());
            let middle = &sound[44_100..44_100 * 3];
            let pitch = middle.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count() as f64 / 2.0;
            let wanted = 440.0 * 2f64.powf(f64::from(key) / 12.0);
            assert!((pitch / wanted - 1.0).abs() < 0.01, "{pitch} Hz, wanted {wanted}");
        }
        assert!(shifted(&track, 7).is_err());
    }
}
