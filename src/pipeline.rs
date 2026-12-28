//! A song and its lyrics in, enhanced LRC out.
use crate::{align::Aligner, audio, gpu, lexicon::Dictionary, library::{INSTRUMENTAL, STEREO}, lrc, roformer, separate};
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};

const ALIGN_MODEL: &str = "hubertfa_pt_mm_s12000_line1_bg1_fp32_webgpu_v2.onnx";
/// The better vocal model, used when it is there.
const ROFORMER: &str = "mel-roformer.fp16.onnx";
const DEMUCS: &str = "htdemucs_ft_vocals.onnx";
const DICTIONARY: &str = "hubertfa_v007_cmudict.txt";

/// Every file of the models folder that a sync can use.
pub const MODELS: [&str; 4] = [ALIGN_MODEL, DICTIONARY, ROFORMER, DEMUCS];

pub enum Progress {
    /// (pieces done, pieces)
    Separating(usize, usize),
    /// (pieces done, pieces), for lyrics without times
    FindingLines(usize, usize),
    /// (lines done, lines)
    Aligning(usize, usize),
    /// Something about one line worth a look.
    Note(String),
}

pub struct Summary {
    pub lines: usize,
    pub aligned: usize,
}

/// Which vocal model a sync from this folder would use, to say so.
pub fn vocal_model(models: &Path) -> String {
    match models.join(ROFORMER).is_file() {
        true => "Mel-RoFormer".into(),
        false => format!("HT-Demucs, as {ROFORMER} is not in {}", models.display()),
    }
}

/// Where the models are unless told otherwise: Downloads\hubertfa-model.
pub fn default_models() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(Path::new(&home).join("Downloads").join("hubertfa-model"))
}

/// `name` with `suffix` in place of the song's extension, in `folder`.
pub fn beside(song: &Path, suffix: &str) -> PathBuf {
    let mut name = song.file_stem().unwrap_or_default().to_os_string();
    name.push(suffix);
    song.with_file_name(name)
}

fn modified(p: &Path) -> Option<std::time::SystemTime> {
    p.metadata().and_then(|m| m.modified()).ok()
}

/// The song's vocals, from the file an earlier run kept when it is newer than the song and the model.
/// Separating them also saves the song without them.
fn vocals(song: &Path, kept: &Path, models: &Path, progress: &dyn Fn(Progress)) -> Result<Vec<f32>> {
    let roformer = models.join(ROFORMER);
    let demucs = models.join(DEMUCS);
    let better = roformer.is_file();
    let model = if better { &roformer } else { &demucs };
    if modified(kept) > modified(song).max(modified(model)) {
        return audio::read_mono(kept);
    }
    progress(Progress::Separating(0, 1));
    separate_again(song, kept, models, &|done, all| {
        progress(Progress::Separating(done, all));
        true
    })
}

/// Whether the song's vocals and instrumental already come from a stereo separation of this audio.
pub fn in_stereo(song: &Path) -> bool {
    let marker = modified(&beside(song, STEREO));
    marker.is_some() && marker >= modified(song) && beside(song, INSTRUMENTAL).is_file()
}

/// Separates the song whether or not vocals are kept. The old files stay until the new ones are whole.
/// `progress` returning false stops it, leaving everything as it was.
pub fn separate_again(song: &Path, kept: &Path, models: &Path, progress: &dyn Fn(usize, usize) -> bool) -> Result<Vec<f32>> {
    let roformer = models.join(ROFORMER);
    let better = roformer.is_file();
    let model = if better { roformer } else { models.join(DEMUCS) };
    let channels = audio::decode_stereo(song)?;
    let [left, right] = if better {
        roformer::vocals(&model, &channels, progress)?
    } else {
        separate::vocals(&model, &channels, progress)?
    };
    let mono: Vec<f32> = left.iter().zip(&right).map(|(l, r)| 0.5 * (l + r)).collect();
    audio::write_mono(kept, &mono)?;
    audio::write_instrumental(&beside(song, INSTRUMENTAL), &channels, [&left, &right])?;
    std::fs::write(beside(song, STEREO), "")?;
    Ok(mono)
}

/// Makes sure the song has its instrumental beside it. Vocals kept from earlier are taken out of the song,
/// which needs no model; only a song that was never separated is separated now.
pub fn instrumental(song: &Path, kept: &Path, models: &Path, progress: &dyn Fn(Progress)) -> Result<()> {
    // One at a time, so two requests don't write the same file.
    static MAKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _held = MAKING.lock().unwrap_or_else(|e| e.into_inner());
    let out = beside(song, INSTRUMENTAL);
    let newest = modified(song).max(modified(kept));
    if modified(&out).is_some() && modified(&out) >= newest {
        return Ok(());
    }
    if modified(kept) <= modified(song) {
        vocals(song, kept, models, progress)?;
        return Ok(());
    }
    let mono = audio::read_mono(kept)?;
    audio::write_instrumental(&out, &audio::decode_stereo(song)?, [&mono, &mono])
}

/// Lyrics files, best first: line-synced, then plain.
pub const LYRICS: [&str; 2] = [".lrc", ".txt"];

/// The song's lyrics, if it has any beside it.
pub fn lyrics_of(song: &Path) -> Option<PathBuf> {
    LYRICS.iter().map(|suffix| beside(song, suffix)).find(|path| path.is_file())
}

/// Writes `out`, and keeps the separated vocals beside it.
///
/// Lyrics without times get their lines found first; `ignore_times` treats any lyrics that way.
pub fn run(
    song: &Path,
    lyrics: &Path,
    models: &Path,
    out: &Path,
    ignore_times: bool,
    progress: &dyn Fn(Progress),
) -> Result<Summary> {
    let read = |p: &Path| std::fs::read_to_string(p).with_context(|| format!("Could not read {}", p.display()));
    let text = read(lyrics)?;
    let parsed = lrc::parse(&text);
    let plain: Vec<Vec<String>> = if parsed.lines.is_empty() {
        lrc::parse_plain(&text)
    } else if ignore_times {
        parsed.lines.iter().map(|line| line.words.clone()).collect()
    } else {
        vec![]
    };
    if parsed.lines.is_empty() && plain.is_empty() {
        bail!("{} has no lyrics.", lyrics.display());
    }
    let dictionary = read(&models.join(DICTIONARY))?;
    // The vocals go where the output goes, which the command line can point elsewhere.
    let kept = beside(&out.with_file_name(song.file_name().unwrap_or_default()), ".vocals.wav");
    let vocals = vocals(song, &kept, models, progress)?;

    let model = models.join(ALIGN_MODEL);
    let (timed, total, aligned) = gpu::with(&model, |card| {
        let mut aligner = Aligner::new_on(&model, Dictionary::parse(&dictionary), card)?;
        let mut lines = parsed.lines.clone();
        if !plain.is_empty() {
            lines = aligner.find_lines(&plain, &vocals, |done, all| progress(Progress::FindingLines(done, all)))?;
        }
        let total = lines.len();
        progress(Progress::Aligning(0, total));
        let mut timed = vec![];
        let mut aligned = 0;
        for (i, line) in lines.iter().enumerate() {
            let result = aligner.align(&lines, i, &vocals)?;
            let text = line.words.join(" ");
            match &result.fallback {
                Some(why) => progress(Progress::Note(format!("Not aligned, split evenly: \"{text}\" ({why})"))),
                None => aligned += 1,
            }
            if !result.guessed.is_empty() {
                progress(Progress::Note(format!("Guessed how to say {}: \"{text}\"", result.guessed.join(", "))));
            }
            timed.push(result.words);
            progress(Progress::Aligning(i + 1, total));
        }
        Ok((timed, total, aligned))
    })?;
    std::fs::write(out, lrc::write_enhanced(&parsed.tags, &timed))
        .with_context(|| format!("Could not write {}", out.display()))?;
    Ok(Summary { lines: total, aligned })
}
