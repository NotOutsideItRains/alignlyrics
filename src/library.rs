//! Where songs are kept, and what is kept beside each: its marks, its translations and its lyrics
//! in every form.
//!
//! Every song has a folder of its own in the songs folder, holding all of its files.
use crate::aimade;
use crate::{lrc, pipeline::beside, ttml};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

/// The user's own word-timed lyrics. Nothing here generates this file.
pub const OWN: &str = ".ttml";
/// Who added the TTML. A TTML without one is from before there were accounts: the owner's.
pub const AUTHOR: &str = ".ttml.by";
/// Word timings made here.
pub const ENHANCED: &str = ".enhanced.lrc";
pub const TAGS: &str = ".tags.json";
pub const TRANSLATIONS: &str = ".lang.json";

pub const VOCALS: &str = ".vocals.wav";
/// The song without its vocals, for karaoke.
pub const INSTRUMENTAL: &str = ".instrumental.wav";
/// An empty file saying the instrumental was made from stereo vocals.
pub const STEREO: &str = ".stereo-vocals";
/// The music video saved beside a song, and what is known about it.
pub const VIDEO: &str = ".video.mp4";
pub const VIDEO_INFO: &str = ".video.json";
/// Moving covers for lyrics videos.
pub const APPLE: &str = ".apple.mp4";
pub const CANVAS: &str = ".canvas.mp4";
/// Where the music server has the cover.
pub const COVER: &str = ".cover";
/// A cover taken out of the song's own file.
pub const PICTURE: &str = ".cover.jpg";
/// Removed songs are moved here, not deleted.
pub const REMOVED: &str = "_removed";
const AUDIO: [&str; 9] = ["opus", "ogg", "webm", "m4a", "mp3", "flac", "wav", "aac", "mka"];
/// Keeps paths, which hold the name twice, within what Windows allows.
const LONGEST_FOLDER: usize = 80;

pub fn has_extension(path: &Path, wanted: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(wanted))
}

/// Writes a file holding a key or cookie, which only this user may read.
pub(crate) fn write_secret(path: &Path, text: impl AsRef<[u8]>) -> std::io::Result<()> {
    let mut how = std::fs::OpenOptions::new();
    how.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut how, 0o600);
    let mut file = how.open(path)?;
    // One that was already there keeps its old permissions otherwise.
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    std::io::Write::write_all(&mut file, text.as_ref())
}

pub fn is_audio(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or_default().to_lowercase();
    AUDIO.contains(&extension.as_str())
}

/// Audio, or a TTML that may have none: the files that make a song.
fn is_song(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    (is_audio(path) && !name.ends_with(VOCALS) && !name.ends_with(INSTRUMENTAL)) || has_extension(path, "ttml")
}

/// Every file that can be kept for a song, besides the song itself.
pub fn suffixes() -> impl Iterator<Item = String> {
    let kept = [".lrc", ".txt", crate::details::SOURCE, OWN, AUTHOR, ENHANCED, VOCALS, INSTRUMENTAL, STEREO, COVER, PICTURE, TAGS, TRANSLATIONS, VIDEO, VIDEO_INFO, APPLE, CANVAS];
    kept.into_iter().map(String::from).chain((1..100).map(|n| format!("{OWN}.old{n}")))
}

/// The name of a song's folder. Windows allows no dot or space at the end of one.
pub fn folder_name(name: &str) -> String {
    let short: String = name.chars().take(LONGEST_FOLDER).collect();
    let short = short.trim_end_matches(['.', ' ']);
    if short.is_empty() || short.eq_ignore_ascii_case(REMOVED) {
        "Untitled".into()
    } else {
        short.into()
    }
}

fn entries(folder: &Path) -> impl Iterator<Item = PathBuf> {
    let mut all: Vec<PathBuf> = folder.read_dir().into_iter().flatten().flatten().map(|e| e.path()).collect();
    all.sort();
    all.into_iter()
}

/// The song files in the songs folder: each in its own folder, or loose if it couldn't be moved.
pub fn songs_in(library: &Path) -> Vec<PathBuf> {
    let mut found = vec![];
    for path in entries(library) {
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n != REMOVED) {
                found.extend(entries(&path).filter(|p| p.is_file() && is_song(p)));
            }
        } else if is_song(&path) {
            found.push(path);
        }
    }
    found
}

/// Moves songs lying loose in `from`, with their files, into a folder each in `library`.
///
/// Files that belong to no song stay where they are, and nothing is ever written over. A file that
/// can't be moved now, such as one open in a player, is moved another time.
pub fn tidy(from: &Path, library: &Path) {
    let loose: Vec<PathBuf> = entries(from).filter(|p| p.is_file()).collect();
    if loose.is_empty() {
        return;
    }
    let stem = |path: &Path| path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    // Songs already filed, so files left behind can follow them.
    let mut homes: BTreeMap<String, PathBuf> = songs_in(library)
        .iter()
        .filter_map(|p| Some((stem(p), p.parent().filter(|dir| *dir != library)?.to_path_buf())))
        .collect();
    for path in loose.iter().filter(|p| is_song(p)) {
        let name = stem(path);
        homes.entry(name.clone()).or_insert_with(|| library.join(folder_name(&name)));
    }
    for path in loose {
        let Some(file) = path.file_name().and_then(|f| f.to_str()) else { continue };
        let own = |name: &String| {
            (is_song(&path) && stem(&path) == *name)
                || file.strip_prefix(name.as_str()).is_some_and(|rest| suffixes().any(|s| s == rest))
        };
        let Some((_, home)) = homes.iter().find(|(name, _)| own(name)) else { continue };
        let to = home.join(file);
        if to.exists() {
            continue;
        }
        if let Err(e) = std::fs::create_dir_all(home).and_then(|()| std::fs::rename(&path, &to)) {
            crate::say!("Could not move {file} into its folder: {e}");
        }
    }
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tags {
    pub explicit: bool,
    /// The music itself was made by AI.
    pub ai: bool,
    /// The AI mark was set or removed by hand, so no service changes it.
    pub ai_hand: bool,
    /// Who said it was AI-made.
    pub ai_from: Option<aimade::From>,
    /// When the services were last all asked, in seconds since 1970.
    pub ai_asked: u64,
    /// YouTube's label was among what was asked.
    pub youtube_asked: bool,
    /// The music server hasn't answered yet, so `explicit` may still be added.
    pub unanswered: bool,
}

/// Labels arrive on songs after they are out, so an unmarked song is asked about again this often.
const ASK_AGAIN: u64 = 7 * 24 * 60 * 60;

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs())
}

impl Tags {
    /// Whether the services should be asked (again). `youtube` is whether its label is wanted,
    /// `server` whether there is a music server to ask.
    pub fn due(&self, youtube: bool, server: bool) -> bool {
        if self.unanswered && server {
            return true;
        }
        !self.ai && !self.ai_hand && (now().saturating_sub(self.ai_asked) > ASK_AGAIN || (youtube && !self.youtube_asked))
    }
}

/// Language code to (line as sung, translated line).
pub type Translations = BTreeMap<String, HashMap<String, String>>;

pub fn tags(song: &Path) -> Option<Tags> {
    serde_json::from_str(&std::fs::read_to_string(beside(song, TAGS)).ok()?).ok()
}

pub fn save_tags(song: &Path, tags: Tags) -> Result<()> {
    let path = beside(song, TAGS);
    std::fs::write(&path, serde_json::to_string(&tags)?).with_context(|| format!("Could not write {}", path.display()))
}

/// Whether the audio file itself says it is explicit (`ITUNESADVISORY`).
pub fn file_says_explicit(song: &Path) -> bool {
    let run = std::process::Command::new("ffmpeg").args(["-hide_banner", "-nostdin", "-i"]).arg(song).output();
    run.is_ok_and(|out| {
        String::from_utf8_lossy(&out.stderr).lines().any(|line| {
            line.split_once(':').is_some_and(|(key, value)| {
                key.trim().eq_ignore_ascii_case("itunesadvisory") && matches!(value.trim(), "1" | "4")
            })
        })
    })
}

pub fn translations(song: &Path) -> Translations {
    let text = std::fs::read_to_string(beside(song, TRANSLATIONS)).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_translations(song: &Path, all: &Translations) -> Result<()> {
    let path = beside(song, TRANSLATIONS);
    std::fs::write(&path, serde_json::to_string_pretty(all)?)
        .with_context(|| format!("Could not write {}", path.display()))
}

/// A language code as DeepL writes them, such as `RO` or `PT-BR`.
pub fn is_language(code: &str) -> bool {
    (2..=12).contains(&code.len()) && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Own,
    Made,
}

impl Source {
    /// The one asked for, or else the user's own when there is one.
    pub fn pick(song: &Path, wanted: Option<&str>) -> Source {
        match wanted {
            Some("own") => Source::Own,
            Some("made" | "generated") => Source::Made,
            _ if beside(song, OWN).is_file() => Source::Own,
            _ => Source::Made,
        }
    }
}

/// The song's timed lyrics as TTML, or None when it has none.
pub fn timed(song: &Path, source: Source) -> Option<String> {
    match source {
        Source::Own => std::fs::read_to_string(beside(song, OWN)).ok(),
        Source::Made => {
            let text = std::fs::read_to_string(beside(song, ENHANCED)).ok()?;
            let title = song.file_stem().unwrap_or_default().to_string_lossy();
            Some(lrc::write_ttml(&title, &lrc::parse_enhanced(&text)))
        }
    }
}

/// Lyrics in one of the forms other apps ask for: `ttml`, `elrc`, `lrc` or `txt`.
///
/// `lang` adds translated lines: inside the TTML, or in place of the sung ones for `lrc` and `txt`.
pub fn export(song: &Path, format: &str, lang: Option<&str>) -> Result<Option<String>> {
    let source = Source::pick(song, None);
    let saved = lang.and_then(|l| translations(song).remove(l)).unwrap_or_default();
    let Some(text) = timed(song, source) else {
        // Lyrics that were never timed can still be read.
        let raw = |suffix| std::fs::read_to_string(beside(song, suffix)).ok();
        return Ok(match format {
            "lrc" => raw(".lrc"),
            "txt" => raw(".txt").or_else(|| {
                let lines = lrc::parse(&raw(".lrc")?).lines;
                Some(lines.iter().map(|l| l.words.join(" ") + "\n").collect())
            }),
            _ => None,
        });
    };
    if format == "ttml" {
        return Ok(Some(match lang {
            Some(lang) => ttml::translated(&text, lang, &saved)?,
            None => text,
        }));
    }
    let lines = ttml::parse(&text)?;
    let translated = match lang {
        Some(lang) => ttml::translations(&text, lang, &saved)?,
        None => vec![None; lines.len()],
    };
    let words = |l: &ttml::Line| l.words.iter().chain(&l.back).cloned().collect::<Vec<_>>();
    let sung = |l: &ttml::Line| words(l).iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
    let out = match format {
        "elrc" => lrc::write_enhanced(&[], &lines.iter().map(words).collect::<Vec<_>>()),
        "lrc" => lines
            .iter()
            .zip(&translated)
            .filter_map(|(l, t)| {
                let begin = words(l).first()?.begin;
                let cs = (begin.max(0.0) * 100.0).round() as u64;
                let text = t.clone().unwrap_or_else(|| sung(l));
                Some(format!("[{:02}:{:02}.{:02}]{text}\n", cs / 6000, cs / 100 % 60, cs % 100))
            })
            .collect(),
        "txt" => lines.iter().zip(&translated).map(|(l, t)| t.clone().unwrap_or_else(|| sung(l)) + "\n").collect(),
        _ => return Ok(None),
    };
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_loose_songs_in_folders() {
        let root = std::env::temp_dir().join(format!("alignlyrics-tidy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let library = root.join("library");
        std::fs::create_dir_all(&library).unwrap();
        let songs = ["a - ash..opus", "a - ash..lrc", "a - ash..vocals.wav", "a - ash..ttml.old1", "b.TTML"];
        let others = ["Cargo.toml", "notes.txt", "ash.lrc", "stray.vocals.wav"];
        for file in songs.iter().chain(&others) {
            std::fs::write(root.join(file), file).unwrap();
        }
        tidy(&root, &library);
        // A folder can't end with a dot on Windows, and the files keep their names.
        for file in &songs[..4] {
            assert_eq!(std::fs::read_to_string(library.join("a - ash").join(file)).unwrap(), *file);
            assert!(!root.join(file).exists());
        }
        assert!(library.join("b/b.TTML").is_file());
        for file in others {
            assert!(root.join(file).is_file(), "{file}");
        }
        assert_eq!(songs_in(&library).len(), 2);
        // A file left behind follows its song, and never takes the place of one already there.
        std::fs::write(root.join("a - ash..cover"), "late").unwrap();
        std::fs::write(root.join("a - ash..lrc"), "newer").unwrap();
        tidy(&root, &library);
        assert!(library.join("a - ash/a - ash..cover").is_file());
        assert_eq!(std::fs::read_to_string(library.join("a - ash/a - ash..lrc")).unwrap(), "a - ash..lrc");
        assert!(root.join("a - ash..lrc").is_file());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
