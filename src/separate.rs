//! Vocal separation with HT-Demucs FT (vocals), in overlapping 7.8 s pieces.
use anyhow::{bail, Result};
use ort::value::Tensor;
use std::path::Path;

const SEGMENT: usize = 343_980;
const OVERLAP: usize = SEGMENT / 4;
const STRIDE: usize = SEGMENT - OVERLAP;
/// drums, bass, other, vocals
const VOCALS: usize = 3;

/// The vocals of a 44.1 kHz stereo song. `progress` gets (pieces done, pieces).
pub fn vocals(model: &Path, song: &[Vec<f32>; 2], progress: impl Fn(usize, usize) -> bool) -> Result<[Vec<f32>; 2]> {
    run(&mut crate::gpu::Model::new(model), song, progress)
}

fn run(model: &mut crate::gpu::Model, song: &[Vec<f32>; 2], progress: impl Fn(usize, usize) -> bool) -> Result<[Vec<f32>; 2]> {
    let total = song[0].len();
    let pieces = 1 + total.saturating_sub(SEGMENT).div_ceil(STRIDE);
    let mut out = [vec![0f32; total], vec![0f32; total]];
    let mut weights = vec![0f32; total];
    for piece in 0..pieces {
        if !progress(piece, pieces) {
            bail!("Stopped.");
        }
        let start = piece * STRIDE;
        let length = SEGMENT.min(total - start);
        let mut mix = vec![0f32; 2 * SEGMENT];
        for (c, channel) in song.iter().enumerate() {
            mix[c * SEGMENT..][..length].copy_from_slice(&channel[start..start + length]);
        }
        let vocals = model.run(|session| {
            let input = Tensor::from_array(([1usize, 2, SEGMENT], mix.clone()))?;
            let outputs = session.run(ort::inputs!["mix" => input])?;
            let (_, stems) = outputs["stems"].try_extract_tensor::<f32>()?;
            Ok(stems[VOCALS * 2 * SEGMENT..][..2 * SEGMENT].to_vec())
        })?;
        for i in 0..length {
            let edge = (i + 1).min(SEGMENT - i).min(OVERLAP);
            let weight = edge as f32 / OVERLAP as f32;
            out[0][start + i] += weight * vocals[i];
            out[1][start + i] += weight * vocals[SEGMENT + i];
            weights[start + i] += weight;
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
