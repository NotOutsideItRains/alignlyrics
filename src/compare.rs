//! `alignlyrics compare-gpu`: one song timed on the processor and on the graphics card, to see that
//! the times agree and which is faster.
use crate::{gpu, pipeline};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::time::Instant;

const AUDIO: [&str; 6] = ["flac", "mp3", "opus", "m4a", "ogg", "wav"];

/// The smallest song of the library that has lyrics beside it, to keep the test short.
fn pick(library: &Path) -> Option<(PathBuf, PathBuf)> {
    let entries = |folder: &Path| std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    entries(library)
        .iter()
        .filter(|p| p.is_dir())
        .flat_map(|folder| entries(folder))
        .filter(|p| {
            let audio = p.extension().is_some_and(|x| AUDIO.iter().any(|a| x.eq_ignore_ascii_case(a)));
            // The vocals and instrumental kept by a sync are not songs.
            let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            audio && !name.contains(".vocals.") && !name.contains(".instrumental.")
        })
        .filter_map(|song| Some((song.metadata().ok()?.len(), pipeline::lyrics_of(&song)?, song)))
        .min_by_key(|(size, ..)| *size)
        .map(|(_, lyrics, song)| (song, lyrics))
}

/// Every word's start and end time, in seconds, from enhanced LRC.
fn times(text: &str) -> Vec<f64> {
    text.split('<')
        .skip(1)
        .filter_map(|part| {
            let (minutes, seconds) = part.split_once('>')?.0.split_once(':')?;
            Some(minutes.parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?)
        })
        .collect()
}

/// Times a copy of the song in a folder of its own, so nothing kept from before is reused.
fn once(song: &Path, lyrics: &Path, models: &Path, folder: &Path) -> Result<(f64, Vec<f64>)> {
    let _ = std::fs::remove_dir_all(folder);
    std::fs::create_dir_all(folder)?;
    let copy = folder.join(song.file_name().context("That isn't a song.")?);
    std::fs::copy(song, &copy).with_context(|| format!("Could not copy {}", song.display()))?;
    let out = folder.join("out.enhanced.lrc");
    let started = Instant::now();
    pipeline::run(&copy, lyrics, models, &out, false, &|_| {})?;
    let seconds = started.elapsed().as_secs_f64();
    let found = times(&std::fs::read_to_string(&out)?);
    let _ = std::fs::remove_dir_all(folder);
    Ok((seconds, found))
}

pub fn run(files: Option<(PathBuf, PathBuf)>, models: &Path) -> Result<()> {
    gpu::set_off(false);
    let Some(card) = gpu::card() else {
        bail!("No graphics card to compare: it takes Windows and a card with at least 2 GB of its own memory.");
    };
    let (song, lyrics) = files
        .or_else(|| pick(Path::new("library")))
        .context("No song with lyrics in the library folder. Name one: alignlyrics compare-gpu <song> <lyrics>")?;
    println!("Timing \"{}\" twice. This takes a while.", song.file_name().unwrap_or_default().to_string_lossy());
    println!("Vocal model: {}", pipeline::vocal_model(models));
    let folder = std::env::temp_dir().join(format!("alignlyrics-compare-{}", std::process::id()));

    println!("On the processor...");
    gpu::set_off(true);
    let (slow, processor) = once(&song, &lyrics, models, &folder)?;
    println!("  {slow:.0} s");

    println!("On {} ({} GB)...", card.name, card.memory_gb);
    gpu::set_off(false);
    let before = gpu::gave_up();
    let (fast, graphics) = once(&song, &lyrics, models, &folder)?;
    println!("  {fast:.0} s");
    if gpu::gave_up() > before {
        println!("The card couldn't do part of it (see above), so the processor did that part.");
    }

    if processor.len() != graphics.len() || processor.is_empty() {
        println!("The results differ: {} times from the processor, {} from the card.", processor.len(), graphics.len());
        return Ok(());
    }
    let apart: Vec<f64> = processor.iter().zip(&graphics).map(|(a, b)| (a - b).abs()).collect();
    let most = apart.iter().copied().fold(0.0, f64::max);
    let off = apart.iter().filter(|&&d| d > 0.05).count();
    println!("{} word times compared: the furthest apart differ by {most:.2} s, and {off} by more than 0.05 s.", apart.len());
    println!("To keep this computer on its processor, put an empty file named no-gpu.txt in the AlignLyrics folder.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::times;

    #[test]
    fn reads_word_times() {
        assert_eq!(times("[00:01.00]<00:01.00> a <01:02.50>"), [1.0, 62.5]);
    }
}
