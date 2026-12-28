//! Vocal separation with Mel-Band RoFormer (Kimberley Jensen), in 8 s pieces of spectrogram.
use anyhow::{bail, Result};
use ort::value::Tensor;
use realfft::{num_complex::Complex32, ComplexToReal, RealFftPlanner, RealToComplex};
use std::path::Path;
use std::sync::Arc;

const FFT: usize = 2048;
const HOP: usize = 441;
const BINS: usize = FFT / 2 + 1;
const FRAMES: usize = 801;
const SEGMENT: usize = HOP * (FRAMES - 1);
const STRIDE: usize = SEGMENT / 2;
/// Neighbouring pieces fade into each other over 0.8 s; the rest of a piece's outer parts is dropped.
const FADE: usize = 35_280;
/// Where a piece's kept part begins.
const KEPT: usize = (SEGMENT - STRIDE - FADE) / 2;
/// Left real, left imaginary, right real, right imaginary.
const ROWS: usize = 4;

/// The vocals of a 44.1 kHz stereo song. `progress` gets (pieces done, pieces).
pub fn vocals(model: &Path, song: &[Vec<f32>; 2], progress: impl Fn(usize, usize) -> bool) -> Result<[Vec<f32>; 2]> {
    let mut model = crate::gpu::Model::new(model);
    let (pieces, mut piece) = (song[0].len().div_ceil(STRIDE), 0);
    run(song, progress, |mix| {
        let started = std::time::Instant::now();
        let stems = model.run(|session| {
            let input = Tensor::from_array(([1usize, ROWS, BINS, FRAMES], mix.clone()))?;
            let outputs = session.run(ort::inputs!["mix_spec" => input])?;
            Ok(outputs["stems_spec"].try_extract_tensor::<f32>()?.1.to_vec())
        })?;
        // Shows whether a slow job was slow from the start or became so.
        piece += 1;
        crate::say!("Separating: piece {piece} of {pieces} took {:.1} s", started.elapsed().as_secs_f64());
        Ok(stems)
    })
}

fn run(
    song: &[Vec<f32>; 2],
    progress: impl Fn(usize, usize) -> bool,
    mut network: impl FnMut(Vec<f32>) -> Result<Vec<f32>>,
) -> Result<[Vec<f32>; 2]> {
    let total = song[0].len();
    // The first piece starts early enough that the song's begin is past its fade.
    let lead = KEPT + FADE;
    let pieces = total.div_ceil(STRIDE);
    let stft = Stft::new();
    let mut out = [vec![0f32; total], vec![0f32; total]];
    // Each channel's joins get the same weights, so one count serves both.
    let mut weights = vec![0f32; total];
    for piece in 0..pieces {
        if !progress(piece, pieces) {
            bail!("Stopped.");
        }
        let start = (piece * STRIDE) as isize - lead as isize;
        let mut mix = vec![0f32; ROWS * BINS * FRAMES];
        for (channel, rows) in song.iter().zip(mix.chunks_exact_mut(2 * BINS * FRAMES)) {
            let samples: Vec<f32> = (0..SEGMENT as isize).map(|i| channel[reflect(start + i, total)]).collect();
            stft.forward(&samples, rows)?;
        }
        let stems = network(mix)?;
        for (c, rows) in stems.chunks_exact(2 * BINS * FRAMES).enumerate() {
            let samples = stft.inverse(rows)?;
            for (i, sample) in samples.iter().enumerate().take(SEGMENT - KEPT).skip(KEPT) {
                let Some(at) = (start + i as isize).try_into().ok().filter(|&at: &usize| at < total) else { continue };
                let edge = (i - KEPT + 1).min(SEGMENT - KEPT - i).min(FADE);
                let weight = edge as f32 / FADE as f32;
                out[c][at] += weight * sample;
                if c == 0 {
                    weights[at] += weight;
                }
            }
        }
    }
    progress(pieces, pieces);
    for channel in &mut out {
        for (o, w) in channel.iter_mut().zip(&weights) {
            *o /= w;
        }
    }
    Ok(out)
}

/// The index of a signal of `length` mirrored at both ends.
fn reflect(i: isize, length: usize) -> usize {
    if length == 1 {
        return 0;
    }
    let period = 2 * (length as isize - 1);
    let i = i.rem_euclid(period);
    i.min(period - i) as usize
}

struct Stft {
    window: Vec<f32>,
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
}

impl Stft {
    fn new() -> Self {
        let mut planner = RealFftPlanner::new();
        let step = std::f32::consts::TAU / FFT as f32;
        Self {
            window: (0..FFT).map(|i| 0.5 - 0.5 * (step * i as f32).cos()).collect(),
            forward: planner.plan_fft_forward(FFT),
            inverse: planner.plan_fft_inverse(FFT),
        }
    }

    /// One piece of one channel into its real and imaginary rows, [BINS, FRAMES] each.
    fn forward(&self, samples: &[f32], rows: &mut [f32]) -> Result<()> {
        let (real, imaginary) = rows.split_at_mut(BINS * FRAMES);
        let mut frame = self.forward.make_input_vec();
        let mut spectrum = self.forward.make_output_vec();
        for t in 0..FRAMES {
            let start = (t * HOP) as isize - (FFT / 2) as isize;
            for (i, (sample, w)) in frame.iter_mut().zip(&self.window).enumerate() {
                *sample = w * samples[reflect(start + i as isize, samples.len())];
            }
            self.forward.process(&mut frame, &mut spectrum)?;
            for (bin, value) in spectrum.iter().enumerate() {
                real[bin * FRAMES + t] = value.re;
                imaginary[bin * FRAMES + t] = value.im;
            }
        }
        Ok(())
    }

    fn inverse(&self, rows: &[f32]) -> Result<Vec<f32>> {
        let (real, imaginary) = rows.split_at(BINS * FRAMES);
        let mut out = vec![0f32; SEGMENT + FFT];
        let mut weights = vec![0f32; SEGMENT + FFT];
        let mut frame = self.inverse.make_output_vec();
        for t in 0..FRAMES {
            let mut spectrum: Vec<Complex32> =
                (0..BINS).map(|bin| Complex32::new(real[bin * FRAMES + t], imaginary[bin * FRAMES + t])).collect();
            // A real signal has no imaginary part here, and the transform refuses one.
            spectrum[0].im = 0.0;
            spectrum[BINS - 1].im = 0.0;
            self.inverse.process(&mut spectrum, &mut frame)?;
            for (i, (sample, w)) in frame.iter().zip(&self.window).enumerate() {
                out[t * HOP + i] += w * sample / FFT as f32;
                weights[t * HOP + i] += w * w;
            }
        }
        Ok((FFT / 2..FFT / 2 + SEGMENT).map(|i| out[i] / weights[i].max(1e-8)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(length: usize, seed: u32) -> Vec<f32> {
        let mut state = seed;
        (0..length)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                state as f32 / u32::MAX as f32 - 0.5
            })
            .collect()
    }

    /// With a network that changes nothing, the song comes back whole, joins and ends included.
    #[test]
    fn pieces_join_into_the_same_song() {
        for length in [1, 1000, STRIDE, STRIDE + 1, 3 * STRIDE + 777] {
            let song = [noise(length, 1), noise(length, 2)];
            let out = run(&song, |_, _| true, Ok).unwrap();
            assert_eq!(out[0].len(), length);
            for (channel, want) in out.iter().zip(&song) {
                for (i, (got, want)) in channel.iter().zip(want).enumerate() {
                    assert!((got - want).abs() < 1e-3, "sample {i} of {length}: {got}, not {want}");
                }
            }
        }
    }

    /// A 1 kHz cosine at amplitude 1 peaks at half the window's sum, in the real row of its bin.
    #[test]
    fn spectrogram_is_not_normalised() {
        let bin = 46;
        let tone: Vec<f32> =
            (0..SEGMENT).map(|i| (std::f32::consts::TAU * bin as f32 * i as f32 / FFT as f32).cos()).collect();
        let mut rows = vec![0f32; 2 * BINS * FRAMES];
        Stft::new().forward(&tone, &mut rows).unwrap();
        let (re, im) = (rows[bin * FRAMES + 400], rows[(BINS + bin) * FRAMES + 400]);
        assert!((re.hypot(im) - 512.0).abs() < 1.0, "{re} {im}");
    }
}
