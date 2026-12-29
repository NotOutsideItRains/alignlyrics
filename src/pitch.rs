//! The tune of a song's separated vocals, for scoring karaoke. Light enough for a small server:
//! YIN over the vocals at a quarter of their rate, well under a second or so per song.
use crate::audio::SAMPLE_RATE;

/// Seconds between two notes of the track.
pub const STEP: f64 = 0.02;

const SHRINK: usize = 4;
const RATE: f64 = (SAMPLE_RATE / SHRINK) as f64;
const WINDOW: usize = 512;
/// 65 Hz to 1000 Hz, from a low voice to a high one.
const SHORTEST: usize = (RATE / 1000.0) as usize;
const LONGEST: usize = (RATE / 65.0) as usize + 1;

/// One entry per step: the MIDI note sung there, in tenths, or 0 where nothing is.
pub fn track(vocals: &[f32]) -> Vec<u16> {
    let small: Vec<f32> = vocals.chunks(SHRINK).map(|c| c.iter().sum::<f32>() / c.len() as f32).collect();
    let steps = (small.len() as f64 / (RATE * STEP)) as usize;
    let mut window = vec![0f32; WINDOW + LONGEST];
    let loudness: Vec<f32> = (0..steps)
        .map(|i| {
            let from = ((i as f64 * RATE * STEP) as usize).min(small.len());
            let part = &small[from..(from + WINDOW).min(small.len())];
            (part.iter().map(|s| s * s).sum::<f32>() / WINDOW as f32).sqrt()
        })
        .collect();
    // Separation leaves a faint trace of the music, so what is far quieter than the singing is silence.
    let mut sorted = loudness.clone();
    sorted.sort_by(f32::total_cmp);
    let quiet = sorted.get(sorted.len() * 9 / 10).map_or(0.01, |loud| (loud * 0.1).max(0.005));
    (0..steps)
        .map(|i| {
            if loudness[i] < quiet {
                return 0;
            }
            let from = (i as f64 * RATE * STEP) as usize;
            window.fill(0.0);
            let have = small.len().saturating_sub(from).min(window.len());
            window[..have].copy_from_slice(&small[from..from + have]);
            note(&window).map_or(0, |n| (n * 10.0).round() as u16)
        })
        .collect()
}

/// The MIDI note of a window of sound, if it has a clear pitch.
fn note(window: &[f32]) -> Option<f64> {
    let mut normal = [1f32; LONGEST];
    let mut sum = 0f32;
    for lag in 1..LONGEST {
        let difference: f32 = window[..WINDOW].iter().zip(&window[lag..lag + WINDOW]).map(|(a, b)| (a - b) * (a - b)).sum();
        sum += difference;
        normal[lag] = if sum > 0.0 { difference * lag as f32 / sum } else { 1.0 };
    }
    // The first clear dip, or failing that the best one if it is still a fair pitch: rough and
    // processed voices seldom give a clear one.
    let mut lag = (SHORTEST..LONGEST).find(|&l| normal[l] < 0.15).or_else(|| {
        (SHORTEST..LONGEST).min_by(|&a, &b| normal[a].total_cmp(&normal[b])).filter(|&l| normal[l] < 0.3)
    })?;
    while lag + 1 < LONGEST && normal[lag + 1] < normal[lag] {
        lag += 1;
    }
    let mut exact = lag as f64;
    if lag + 1 < LONGEST {
        let (a, b, c) = (normal[lag - 1] as f64, normal[lag] as f64, normal[lag + 1] as f64);
        let curve = a - 2.0 * b + c;
        if curve > 0.0 {
            exact += 0.5 * (a - c) / curve;
        }
    }
    Some(69.0 + 12.0 * (RATE / exact / 440.0).log2())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f64, seconds: f64) -> Vec<f32> {
        (0..(seconds * SAMPLE_RATE as f64) as usize).map(|i| (std::f64::consts::TAU * hz * i as f64 / SAMPLE_RATE as f64).sin() as f32 * 0.4).collect()
    }

    #[test]
    fn names_the_notes_of_tones_and_leaves_silence_out() {
        let mut song = tone(220.0, 1.0);
        song.extend(vec![0.0; SAMPLE_RATE]);
        song.extend(tone(440.0, 1.0));
        let notes = track(&song);
        assert_eq!(notes.len(), 150);
        assert!(notes[5..45].iter().all(|&n| n.abs_diff(570) <= 2), "{:?}", &notes[5..45]);
        assert!(notes[55..95].iter().all(|&n| n == 0));
        assert!(notes[105..145].iter().all(|&n| n.abs_diff(690) <= 2), "{:?}", &notes[105..145]);
    }

    #[test]
    fn takes_an_empty_song() {
        assert!(track(&[]).is_empty());
    }
}
