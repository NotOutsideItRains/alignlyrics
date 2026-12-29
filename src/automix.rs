//! Where a song's beats are, for blending one song into the next.
//!
//! The model is Beat This! (CPJKU, MIT weights) as BitChord exported it. The log-mel front end,
//! the chunking and the peak picking are ported from BitChord's `automix/analysis/models.ts`
//! (https://github.com/TeamBitChord/BitChord-PC, GPL-3.0), which ports its phone app's code.
use anyhow::{anyhow, bail, Context, Result};
use ort::{session::Session, value::Tensor};
use realfft::RealFftPlanner;
use sha1::{Digest, Sha1};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::Mutex;

pub const MODEL_NAME: &str = "beat_this_final0_q8.onnx";
pub const MODEL_URL: &str =
    "https://github.com/TeamBitChord/BitChord-PC/releases/download/v1.12/model_beat_this_final0_q8.onnx";
/// Its size, so that a half or a different download is never loaded.
const MODEL_SIZE: u64 = 23_138_816;
/// And its SHA-1, so that another file of that size isn't either.
const MODEL_SHA1: &str = "6642d2710f53e4f6af0e1edcd850dd1678a824a7";

const RATE: usize = 22_050;
const FFT: usize = 1024;
const HOP: usize = 441;
const MELS: usize = 128;
const FPS: f64 = RATE as f64 / HOP as f64;
const CHUNK: usize = 1500;
const BORDER: usize = 6;
/// How much of a song's start and end is listened to, in seconds.
const HEAD: f64 = 60.0;
const TAIL: f64 = 90.0;

/// The beats of one end of a song, in seconds from its start.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Grid {
    pub bpm: f64,
    pub beats: Vec<f64>,
    pub downbeats: Vec<f64>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Analysis {
    /// Where the sound starts and stops, leaving out silence.
    pub start: f64,
    pub end: f64,
    pub head: Grid,
    pub tail: Grid,
}

/// Fetches the model into `to` unless it is there.
pub fn fetch_model(to: &Path) -> Result<()> {
    if to.metadata().is_ok_and(|m| m.len() == MODEL_SIZE) {
        return Ok(());
    }
    let response = crate::sources::agent().get(MODEL_URL).call().context("Could not reach GitHub.")?;
    if !response.status().is_success() {
        bail!("GitHub answered {}.", response.status());
    }
    let mut data = Vec::new();
    response.into_body().with_config().limit(MODEL_SIZE + 1).reader().read_to_end(&mut data)?;
    if data.len() as u64 != MODEL_SIZE {
        bail!("The beat model arrived incomplete.");
    }
    if Sha1::digest(&data).iter().map(|b| format!("{b:02x}")).collect::<String>() != MODEL_SHA1 {
        bail!("The beat model that arrived is a different file.");
    }
    std::fs::create_dir_all(to.parent().unwrap_or(Path::new(".")))?;
    let part = to.with_extension("part");
    std::fs::write(&part, data)?;
    Ok(std::fs::rename(part, to)?)
}

fn decode(path: &Path) -> Result<Vec<f32>> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-ac", "1", "-ar", "22050", "-t"])
        .arg((crate::audio::MOST_SECONDS + 1).to_string())
        .args(["-f", "f32le", "-"])
        .output()
        .context("Could not start ffmpeg.")?;
    if !output.status.success() || output.stdout.len() < 4 * RATE {
        bail!("ffmpeg could not read the song.");
    }
    if output.stdout.len() > 4 * RATE * crate::audio::MOST_SECONDS {
        bail!("The song is too long to mix.");
    }
    Ok(output.stdout.chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}

/// Where the sound starts and ends: the outer tenths of a second louder than -50 dB.
fn loud_part(samples: &[f32]) -> (f64, f64) {
    let step = RATE / 10;
    let loud = |piece: &[f32]| (piece.iter().map(|s| s * s).sum::<f32>() / piece.len() as f32).sqrt() > 0.003;
    let pieces: Vec<bool> = samples.chunks(step).map(loud).collect();
    let first = pieces.iter().position(|&l| l).unwrap_or(0);
    let last = pieces.iter().rposition(|&l| l).map_or(pieces.len(), |i| i + 1);
    (first as f64 / 10.0, (last as f64 / 10.0).min(samples.len() as f64 / RATE as f64))
}

fn hz_to_mel(hz: f64) -> f64 {
    let step = 200.0 / 3.0;
    if hz >= 1000.0 {
        1000.0 / step + (hz / 1000.0).ln() / (6.4f64.ln() / 27.0)
    } else {
        hz / step
    }
}

fn mel_to_hz(mel: f64) -> f64 {
    let step = 200.0 / 3.0;
    let knee = 1000.0 / step;
    if mel >= knee {
        1000.0 * ((6.4f64.ln() / 27.0) * (mel - knee)).exp()
    } else {
        step * mel
    }
}

/// [frames][128] log-mel, as the model was trained on: triangular Slaney-scale filters from 30 Hz
/// to 11 kHz over a centred, reflect-padded STFT.
fn spectrogram(samples: &[f32]) -> (Vec<f32>, usize) {
    let pad = FFT / 2;
    if samples.len() <= pad + 1 {
        return (vec![], 0);
    }
    let mut padded = Vec::with_capacity(samples.len() + 2 * pad);
    padded.extend((0..pad).map(|i| samples[pad - i]));
    padded.extend_from_slice(samples);
    padded.extend((1..=pad).map(|i| samples[samples.len() - 1 - i]));
    let frames = (padded.len() - FFT) / HOP + 1;
    let window: Vec<f32> = (0..FFT).map(|i| (0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / FFT as f64).cos()) as f32).collect();

    let (low, high) = (hz_to_mel(30.0), hz_to_mel(11_000.0));
    let edges: Vec<f64> = (0..MELS + 2).map(|i| mel_to_hz(low + (high - low) * i as f64 / (MELS + 1) as f64)).collect();
    let filters: Vec<(usize, Vec<f32>)> = (0..MELS)
        .map(|m| {
            let [left, centre, right] = [edges[m], edges[m + 1], edges[m + 2]];
            let bin = |hz: f64| hz * FFT as f64 / RATE as f64;
            let first = bin(left).floor().max(0.0) as usize;
            let last = (bin(right).ceil() as usize).min(FFT / 2);
            let weights = (first..=last)
                .map(|b| {
                    let hz = (b * RATE) as f64 / FFT as f64;
                    ((hz - left) / (centre - left)).min((right - hz) / (right - centre)).max(0.0) as f32
                })
                .collect();
            (first, weights)
        })
        .collect();

    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FFT);
    let mut input = fft.make_input_vec();
    let mut output = fft.make_output_vec();
    let norm = (FFT as f32).sqrt();
    let mut values = Vec::with_capacity(frames * MELS);
    for f in 0..frames {
        for (i, x) in input.iter_mut().enumerate() {
            *x = padded[f * HOP + i] * window[i];
        }
        // Both buffers are the sizes the plan asked for.
        let _ = fft.process(&mut input, &mut output);
        let magnitude: Vec<f32> = output.iter().map(|c| c.norm() / norm).collect();
        for (first, weights) in &filters {
            let energy: f32 = weights.iter().zip(&magnitude[*first..]).map(|(w, m)| w * m).sum();
            values.push((1000.0 * energy.max(1e-10)).ln_1p());
        }
    }
    (values, frames)
}

/// Local maxima over seven frames with a positive logit, neighbours merged.
fn peaks(logits: &[f32]) -> Vec<f64> {
    let found = (0..logits.len()).filter(|&i| {
        logits[i] > 0.0 && logits[i.saturating_sub(3)..(i + 4).min(logits.len())].iter().all(|&n| n <= logits[i])
    });
    let mut merged: Vec<(f64, f64)> = vec![];
    for i in found {
        match merged.last_mut() {
            Some((mean, count)) if i as f64 - *mean <= 1.0 => {
                *count += 1.0;
                *mean += (i as f64 - *mean) / *count;
            }
            _ => merged.push((i as f64, 1.0)),
        }
    }
    merged.into_iter().map(|p| p.0).collect()
}

/// Beats per minute from the usual gap between beats, or 0 when there is no steady one.
fn tempo(beats: &[f64]) -> f64 {
    if beats.len() < 8 {
        return 0.0;
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or(0.0)
    };
    let gaps: Vec<f64> = beats.windows(2).map(|w| w[1] - w[0]).collect();
    let rough = median(gaps.clone());
    let kept: Vec<f64> = gaps.iter().copied().filter(|g| (g - rough).abs() <= rough * 0.2).collect();
    let steady = kept.len() * 2 >= gaps.len();
    let gap = median(if kept.len() >= 4 { kept } else { gaps });
    let bpm = if gap > 0.0 { 60.0 / gap } else { 0.0 };
    if steady && (40.0..=220.0).contains(&bpm) { bpm } else { 0.0 }
}

fn grid(session: &mut Session, samples: &[f32], offset: f64) -> Result<Grid> {
    let (values, frames) = spectrogram(samples);
    let mut beat = vec![0f32; frames];
    let mut down = vec![0f32; frames];
    let mut start = 0;
    while start < frames {
        let length = CHUNK.min(frames - start);
        if length <= 2 * BORDER && start > 0 {
            break;
        }
        let chunk = values[start * MELS..][..length * MELS].to_vec();
        let input = Tensor::from_array(([1usize, length, MELS], chunk))?;
        let name = session.inputs()[0].name().to_string();
        let outputs = session.run(ort::inputs![name.as_str() => input])?;
        let (_, beats) = outputs[0].try_extract_tensor::<f32>()?;
        let (_, downs) = outputs[1].try_extract_tensor::<f32>()?;
        if beats.len() < length || downs.len() < length {
            return Err(anyhow!("The beat model gave a short answer."));
        }
        let from = if start == 0 { 0 } else { BORDER };
        let to = if start + length >= frames { length } else { length - BORDER };
        beat[start + from..start + to].copy_from_slice(&beats[from..to]);
        down[start + from..start + to].copy_from_slice(&downs[from..to]);
        if start + length >= frames {
            break;
        }
        start += CHUNK - 2 * BORDER;
    }
    let seconds = |frame: f64| frame / FPS + offset;
    let beats: Vec<f64> = peaks(&beat).into_iter().map(seconds).collect();
    // A downbeat is one of the beats: the nearest.
    let mut downbeats: Vec<f64> = peaks(&down)
        .into_iter()
        .map(seconds)
        .filter_map(|t| beats.iter().copied().min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())))
        .collect();
    downbeats.dedup();
    Ok(Grid { bpm: tempo(&beats), beats, downbeats })
}

/// The beats at the start and the end of the song at `path`.
pub fn analyse(model: &Path, path: &Path) -> Result<Analysis> {
    // One at a time: it is a few seconds of every core.
    static SESSION: Mutex<Option<Session>> = Mutex::new(None);
    let samples = decode(path)?;
    let (start, end) = loud_part(&samples);
    let mut held = SESSION.lock().unwrap_or_else(|e| e.into_inner());
    if held.is_none() {
        *held = Some(crate::align::open(model)?);
    }
    let session = held.as_mut().context("No beat model.")?;
    let at = |seconds: f64| ((seconds * RATE as f64) as usize).min(samples.len());
    let head = grid(session, &samples[at(start)..at(start + HEAD)], start)?;
    let from = (end - TAIL).max(start);
    let tail = grid(session, &samples[at(from)..at(end)], from)?;
    Ok(Analysis { start, end, head, tail })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_peaks_and_tempo() {
        let mut logits = vec![-1.0; 40];
        (logits[5], logits[6], logits[20], logits[30]) = (2.0, 2.0, 1.0, -0.5);
        assert_eq!(peaks(&logits), [5.5, 20.0]);
        let beats: Vec<f64> = (0..16).map(|i| f64::from(i) * 0.5).collect();
        assert!((tempo(&beats) - 120.0).abs() < 1e-9);
        assert_eq!(tempo(&beats[..4]), 0.0);
    }

    #[test]
    fn finds_where_the_sound_is() {
        let mut samples = vec![0.0; RATE * 4];
        samples[RATE..RATE * 3].fill(0.5);
        assert_eq!(loud_part(&samples), (1.0, 3.0));
    }
}
