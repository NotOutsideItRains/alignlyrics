//! Separates one song's vocals with one model: `vocals <song> <model.onnx> <out.wav>`.
use alignlyrics::{audio, roformer, separate};
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [song, model, out] = &args[..] else { anyhow::bail!("Usage: vocals <song> <model.onnx> <out.wav>") };
    let channels = audio::decode_stereo(Path::new(song))?;
    let started = std::time::Instant::now();
    let [left, right] = if model.contains("roformer") {
        roformer::vocals(Path::new(model), &channels, |_, _| true)?
    } else {
        separate::vocals(Path::new(model), &channels, |_, _| true)?
    };
    let vocals: Vec<f32> = left.iter().zip(&right).map(|(l, r)| 0.5 * (l + r)).collect();
    println!("{:.1} s for {:.1} s of audio", started.elapsed().as_secs_f32(), vocals.len() as f32 / 44100.0);
    audio::write_mono(Path::new(out), &vocals)
}
