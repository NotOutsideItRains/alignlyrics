//! Audio decoding through ffmpeg, which reads Opus, MP3, FLAC, M4A and the rest.
use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;

pub const SAMPLE_RATE: usize = 44_100;

/// The file as 44.1 kHz stereo, one vector per channel.
pub fn decode_stereo(path: &Path) -> Result<[Vec<f32>; 2]> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-ac", "2", "-ar", "44100", "-f", "f32le", "-"])
        .output()
        .context("Could not start ffmpeg. Install it and make sure it is on PATH.")?;
    if !output.status.success() {
        bail!("ffmpeg could not read {}: {}", path.display(), String::from_utf8_lossy(&output.stderr).trim());
    }
    let mut channels = [Vec::new(), Vec::new()];
    for frame in output.stdout.chunks_exact(8) {
        for (c, sample) in frame.chunks_exact(4).enumerate() {
            channels[c].push(f32::from_le_bytes(sample.try_into()?));
        }
    }
    if channels[0].is_empty() {
        bail!("{} holds no audio.", path.display());
    }
    Ok(channels)
}

pub fn write_mono(path: &Path, samples: &[f32]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: SAMPLE_RATE as u32,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    // Written under another name first, so a run that is cut short leaves no half file to be reused.
    let part = path.with_extension("part");
    let mut writer = hound::WavWriter::create(&part, spec)?;
    for &s in samples {
        writer.write_sample(s)?;
    }
    writer.finalize()?;
    Ok(std::fs::rename(part, path)?)
}

/// The song with the vocals taken out, as 16-bit stereo for karaoke.
pub fn write_instrumental(path: &Path, song: &[Vec<f32>; 2], vocals: [&[f32]; 2]) -> Result<()> {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: SAMPLE_RATE as u32,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    // One at a time, so two writers don't share the part file.
    static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let part = path.with_extension("part");
    let mut writer = hound::WavWriter::create(&part, spec)?;
    for i in 0..song[0].len() {
        for (channel, voice) in song.iter().zip(vocals) {
            let left = channel[i] - voice.get(i).copied().unwrap_or(0.0);
            // A cast from float holds at the ends of the range, so a loud peak clips instead of wrapping.
            writer.write_sample((left * 32767.0).round() as i16)?;
        }
    }
    writer.finalize()?;
    Ok(std::fs::rename(part, path)?)
}

pub fn read_mono(path: &Path) -> Result<Vec<f32>> {
    let mut reader = hound::WavReader::open(path)?;
    let spec = reader.spec();
    if spec.sample_rate as usize != SAMPLE_RATE || spec.channels != 1 || spec.sample_format != hound::SampleFormat::Float {
        bail!("{} is not a vocals file this program wrote.", path.display());
    }
    Ok(reader.samples::<f32>().collect::<Result<_, _>>()?)
}
