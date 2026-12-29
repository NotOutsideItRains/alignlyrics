//! Lyrics for the player from several places, word-timed ones first: Better Lyrics, Unison, LRCLIB's
//! Lyricsfile, NetEase and Kugou, then the line-timed and plain ones the library side also uses,
//! and lrc.red, whose timings a machine made.
//! Each is asked by title and artist, and an answer that is for another song is dropped.
use crate::sources::{self, Sources, Track};
use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use std::fmt::Write as _;
use std::io::Read;
use std::time::Duration;
use yaml_rust2::parser::{Event, Parser};
use yaml_rust2::{Yaml, YamlLoader};

/// How far another service's copy may differ in length, in seconds.
const SLACK: f64 = 4.0;

#[derive(Clone)]
pub struct Song {
    pub title: String,
    pub artists: String,
    pub album: String,
    pub duration: Option<u32>,
}

impl Song {
    fn first_artist(&self) -> &str {
        self.artists.split([',', '&']).next().unwrap_or_default().trim()
    }
}

#[derive(Serialize, Debug, Clone)]
pub struct Found {
    /// "ttml", "lrc" or "plain".
    kind: &'static str,
    /// Timed word by word.
    words: bool,
    text: String,
    from: &'static str,
}

/// A timed line and its words, each in milliseconds.
struct Line {
    begin: u64,
    end: u64,
    words: Vec<(u64, u64, String)>,
}

fn stamp(ms: u64) -> String {
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn ttml(lines: &[Line]) -> Option<String> {
    let mut body = String::new();
    for line in lines {
        let mut spans = String::new();
        for (begin, end, text) in &line.words {
            let word = text.trim();
            if !word.is_empty() {
                let _ = write!(spans, r#"<span begin="{}" end="{}">{}</span>"#, stamp(*begin), stamp(*end), xml(word));
            }
            // Parts of one word arrive without a space between them, and stay together.
            if text.ends_with(char::is_whitespace) {
                spans.push(' ');
            }
        }
        if !spans.trim().is_empty() {
            let _ = write!(body, r#"<p begin="{}" end="{}">{}</p>"#, stamp(line.begin), stamp(line.end), spans.trim_end());
        }
    }
    (!body.is_empty()).then(|| {
        format!(r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:itunes="http://music.apple.com/lyric-ttml-internal" itunes:timing="Word"><body><div>{body}</div></body></tt>"#)
    })
}

fn word_timed(from: &'static str, lines: &[Line]) -> Option<Found> {
    ttml(lines).map(|text| Found { kind: "ttml", words: true, text, from })
}

/// Letters and digits only, without bracketed notes such as "(Remastered)".
fn simple(text: &str) -> String {
    let mut depth = 0;
    let bare: String = text
        .chars()
        .filter(|c| {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' => {
                    depth -= 1;
                    return false;
                }
                _ => {}
            }
            depth <= 0
        })
        .collect();
    let spaced: String = bare.chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    spaced.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether another service's entry is this song.
pub(crate) fn same(song: &Song, title: &str, artists: &str, seconds: Option<f64>) -> bool {
    let close = match (seconds, song.duration) {
        (Some(theirs), Some(ours)) if theirs > 0.0 && ours > 0 => (theirs - f64::from(ours)).abs() <= SLACK,
        _ => true,
    };
    let artist = simple(song.first_artist());
    close && simple(title) == simple(&song.title) && !artist.is_empty() && simple(artists).contains(&artist)
}

fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

/// One answer, or nothing: a source that is down or slow leaves the others to answer.
fn get(url: &str) -> Option<Value> {
    serde_json::from_str(&get_text(url)?).ok()
}

fn get_text(url: &str) -> Option<String> {
    let response = sources::agent()
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .header("Referer", "https://music.163.com")
        .call()
        .ok()?;
    if response.status() != 200 {
        return None;
    }
    response.into_body().with_config().limit(5 * 1024 * 1024).read_to_string().ok()
}

pub(crate) fn about(song: &Song, names: [&str; 4]) -> String {
    let [title, artist, album, duration] = names;
    let mut query = format!("{title}={}&{artist}={}", encode(&song.title), encode(song.first_artist()));
    if !song.album.is_empty() {
        let _ = write!(query, "&{album}={}", encode(&song.album));
    }
    if let Some(seconds) = song.duration {
        let _ = write!(query, "&{duration}={seconds}");
    }
    query
}

fn better_lyrics(song: &Song) -> Option<Found> {
    let got = get(&format!("https://lyrics-api.boidu.dev/getLyrics?{}", about(song, ["s", "a", "al", "d"])))?;
    let text = got["ttml"].as_str().filter(|t| t.contains("<p "))?.to_string();
    let words = text.contains("<span ");
    Some(Found { kind: "ttml", words, text, from: "Better Lyrics" })
}

fn unison(song: &Song) -> Option<Found> {
    let got = get(&format!("https://unison.boidu.dev/lyrics?{}", about(song, ["song", "artist", "album", "duration"])))?;
    let data = &got["data"];
    let field = |name: &str| data[name].as_str().unwrap_or_default();
    if !same(song, field("song"), field("artist"), data["duration"].as_f64()) {
        return None;
    }
    let text = data["lyrics"].as_str().filter(|t| !t.trim().is_empty())?.to_string();
    let kind = match field("format") {
        "ttml" => "ttml",
        "lrc" => "lrc",
        _ => "plain",
    };
    let words = kind == "ttml" && text.contains("<span ");
    Some(Found { kind, words, text, from: "Unison" })
}

/// lrc.red files a lyric under the recording's ISRC, so the song is searched for first. Its timings
/// are machine-made, and the name it is listed under says so.
const MACHINE: &str = "lrc.red (machine-made)";

fn lrcred(song: &Song) -> Option<Found> {
    let query = format!("{} {}", song.title, song.first_artist());
    let got = get(&format!("https://lrc.red/search.json?q={}", encode(&query)))?;
    let hits = got["hits"].as_array()?.iter().filter(|h| {
        let field = |name: &str| h[name].as_str().unwrap_or_default();
        same(song, field("title"), field("artist"), h["duration"].as_f64())
    });
    // A recording can be listed more than once, and not every listing is timed.
    let text = hits.take(3).filter_map(|h| h["isrc"].as_str()).find_map(|isrc| {
        let text = get_text(&format!("https://lrc.red/s/{}.ttml", encode(isrc)))?;
        lrcred_timed(&text).then_some(text)
    })?;
    Some(Found { kind: "ttml", words: false, text, from: MACHINE })
}

/// lrc.red says on a TTML's root how it is timed: `Word`, `Line` or `None`.
fn lrcred_timed(ttml: &str) -> bool {
    ttml.contains("<p ") && !ttml.contains(r#"lrc:timing="None""#)
}

/// Whether YAML from a stranger can be built into a tree. An alias repeats everything it points
/// at, so a few hundred bytes of them fill all memory. A Lyricsfile needs none, and is shallow.
fn harmless(yaml: &str) -> bool {
    if yaml.len() > crate::lrc::MOST_TEXT {
        return false;
    }
    let mut parser = Parser::new_from_str(yaml);
    let mut depth = 0u32;
    loop {
        match parser.next_token().map(|(event, _)| event) {
            Ok(Event::StreamEnd) => return true,
            Ok(Event::Alias(_)) | Err(_) => return false,
            Ok(Event::SequenceStart(..) | Event::MappingStart(..)) if depth == 8 => return false,
            Ok(Event::SequenceStart(..) | Event::MappingStart(..)) => depth += 1,
            Ok(Event::SequenceEnd | Event::MappingEnd) => depth = depth.saturating_sub(1),
            Ok(_) => {}
        }
    }
}

/// The word timings of a Lyricsfile, LRCLIB's own format.
fn lyricsfile(yaml: &str) -> Vec<Line> {
    if !harmless(yaml) {
        return vec![];
    }
    let Some(document) = YamlLoader::load_from_str(yaml).ok().and_then(|d| d.into_iter().next()) else { return vec![] };
    let ms = |v: &Yaml| v.as_i64().and_then(|n| u64::try_from(n).ok());
    document["lines"]
        .as_vec()
        .into_iter()
        .flatten()
        .filter_map(|line| {
            // A word may give only its start: it then lasts until the next one, or the line's end.
            let given: Vec<(u64, Option<u64>, String)> = line["words"]
                .as_vec()?
                .iter()
                .filter_map(|w| Some((ms(&w["start_ms"])?, ms(&w["end_ms"]), w["text"].as_str()?.to_string())))
                .collect();
            let begin = ms(&line["start_ms"]).or_else(|| given.first().map(|w| w.0))?;
            let end = ms(&line["end_ms"]).or_else(|| given.last().map(|w| w.1.unwrap_or(w.0 + 500)))?;
            let words = given
                .iter()
                .enumerate()
                .map(|(i, (at, until, text))| {
                    let next = given.get(i + 1).map_or(end, |n| n.0);
                    (*at, until.unwrap_or(next).max(*at), text.clone())
                })
                .collect();
            Some(Line { begin, end, words })
        })
        .collect()
}

fn lrclib(sources: &Sources, song: &Song) -> Option<Found> {
    let base = &sources.lrclib;
    let query = format!("track_name={}&artist_name={}", encode(&song.title), encode(song.first_artist()));
    let entries = get(&format!("{base}/search?{query}"))?;
    let entry = entries.as_array()?.iter().find(|e| {
        let field = |name: &str| e[name].as_str().unwrap_or_default();
        e["hasWordSync"] == true && same(song, field("trackName"), field("artistName"), e["duration"].as_f64())
    })?;
    let yaml = match entry["lyricsfile"].as_str() {
        Some(yaml) => yaml.to_string(),
        None => get(&format!("{base}/get/{}", entry["id"].as_u64()?))?["lyricsfile"].as_str()?.to_string(),
    };
    word_timed("LRCLIB", &lyricsfile(&yaml))
}

/// NetEase's word timings: `[start,length](start,length,0)word(...)...`.
fn yrc(text: &str) -> Vec<Line> {
    text.lines()
        .filter_map(|row| {
            let (head, rest) = row.strip_prefix('[')?.split_once(']')?;
            let (begin, length) = head.split_once(',')?;
            let (begin, length): (u64, u64) = (begin.parse().ok()?, length.parse().ok()?);
            let mut words = vec![];
            let mut rest = rest;
            // How far before the end of the row the last `,0)` starts, found once.
            let tail = rest.rfind(",0)").map_or(usize::MAX, |i| rest.len() - i);
            while let Some((times, after)) = rest.strip_prefix('(').and_then(|r| r.split_once(')')) {
                let mut numbers = times.split(',').map(|n| n.parse::<u64>().ok());
                let (at, long) = (numbers.next()??, numbers.next()??);
                // The word runs up to the next group of numbers, not merely the next bracket.
                let end = after
                    .match_indices('(')
                    .map(|(i, _)| i)
                    .find(|i| after[i + 1..].starts_with(|c: char| c.is_ascii_digit()) && after.len() - i >= tail)
                    .unwrap_or(after.len());
                words.push((at, at + long, after[..end].to_string()));
                rest = &after[end..];
            }
            Some(Line { begin, end: begin + length, words })
        })
        .collect()
}

/// Kugou's word timings, the same idea with each word's start counted from its line's.
fn krc(text: &str) -> Vec<Line> {
    text.lines()
        .filter_map(|row| {
            let (head, rest) = row.trim_end().strip_prefix('[')?.split_once(']')?;
            let (begin, length) = head.split_once(',')?;
            let (begin, length): (u64, u64) = (begin.parse().ok()?, length.parse().ok()?);
            let words = rest
                .split('<')
                .filter_map(|part| {
                    let (times, word) = part.split_once('>')?;
                    let mut numbers = times.split(',').map(|n| n.parse::<u64>().ok());
                    let (at, long) = (numbers.next()??, numbers.next()??);
                    Some((begin + at, begin + at + long, word.to_string()))
                })
                .collect();
            Some(Line { begin, end: begin + length, words })
        })
        .collect()
}

/// Chinese services put who wrote and made the song among the lines.
fn credit(line: &str) -> bool {
    ["作词", "作曲", "编曲", "制作人", "作詞", "混音", "母带", "录音"].iter().any(|w| line.contains(w))
}

fn without_credits(lines: Vec<Line>) -> Vec<Line> {
    lines.into_iter().filter(|l| !credit(&l.words.iter().map(|w| w.2.as_str()).collect::<String>())).collect()
}

fn netease(song: &Song) -> Option<Found> {
    let query = encode(&format!("{} {}", song.title, song.first_artist()));
    let found = get(&format!("https://music.163.com/api/search/get?type=1&limit=10&s={query}"))?;
    let entry = found["result"]["songs"].as_array()?.iter().find(|s| {
        let artists: Vec<&str> = s["artists"].as_array().into_iter().flatten().filter_map(|a| a["name"].as_str()).collect();
        same(song, s["name"].as_str().unwrap_or_default(), &artists.join(", "), s["duration"].as_f64().map(|d| d / 1000.0))
    })?;
    let id = entry["id"].as_u64()?;
    let got = get(&format!("https://music.163.com/api/song/lyric/v1?id={id}&lv=0&yv=0&cp=false"))?;
    let timed = got["yrc"]["lyric"].as_str().map(|t| without_credits(yrc(t)));
    if let Some(found) = timed.and_then(|lines| word_timed("NetEase", &lines)) {
        return Some(found);
    }
    let lrc: String = got["lrc"]["lyric"]
        .as_str()?
        .lines()
        .filter(|l| l.starts_with('[') && !credit(l))
        .map(|l| format!("{l}\n"))
        .collect();
    (lrc.lines().count() > 3).then_some(Found { kind: "lrc", words: false, text: lrc, from: "NetEase" })
}

/// Undoes Kugou's wrapping of a KRC file: a four-letter mark, then compressed text XORed with a
/// fixed key.
fn unwrap_krc(data: &[u8]) -> Option<String> {
    const KEY: [u8; 16] = [64, 71, 97, 119, 94, 50, 116, 71, 81, 54, 49, 45, 206, 210, 110, 105];
    let body: Vec<u8> = data.strip_prefix(b"krc1")?.iter().enumerate().map(|(i, b)| b ^ KEY[i % KEY.len()]).collect();
    let mut text = String::new();
    flate2::read::ZlibDecoder::new(&body[..]).take(2 * 1024 * 1024).read_to_string(&mut text).ok()?;
    Some(text)
}

fn kugou(song: &Song) -> Option<Found> {
    let duration = u64::from(song.duration?) * 1000;
    let query = encode(&format!("{} - {}", song.first_artist(), song.title));
    let found = get(&format!("https://krcs.kugou.com/search?ver=1&man=yes&client=mobi&duration={duration}&keyword={query}"))?;
    let entry = found["candidates"].as_array()?.iter().find(|c| {
        let field = |name: &str| c[name].as_str().unwrap_or_default();
        same(song, field("song"), field("singer"), c["duration"].as_f64().map(|d| d / 1000.0))
    })?;
    let id = entry["id"].as_str().map(String::from).or_else(|| entry["id"].as_u64().map(|n| n.to_string()))?;
    let key = entry["accesskey"].as_str()?;
    let got = get(&format!("https://lyrics.kugou.com/download?ver=1&client=pc&fmt=krc&charset=utf8&id={}&accesskey={}", encode(&id), encode(key)))?;
    let data = base64::engine::general_purpose::STANDARD.decode(got["content"].as_str()?).ok()?;
    word_timed("Kugou", &without_credits(krc(&unwrap_krc(&data)?)))
}

/// Whether a TTML really times its words. A line-timed one can still hold a span or two, for a
/// backing vocal, whatever its source says about it.
fn timed_by_word(ttml: &str) -> bool {
    let lines = ttml.matches("<p ").count();
    let words = ttml.matches("<span begin=").count() + ttml.matches("<span end=").count();
    lines > 0 && words * 2 >= lines * 3
}

/// Everything found for a song, best first.
pub fn find(sources: &Sources, song: &Song, track: &Track) -> Vec<Found> {
    let (mut found, usual) = std::thread::scope(|scope| {
        let asked = [
            scope.spawn(|| better_lyrics(song)),
            scope.spawn(|| unison(song)),
            scope.spawn(|| lrclib(sources, song)),
            scope.spawn(|| netease(song)),
            scope.spawn(|| kugou(song)),
            scope.spawn(|| lrcred(song)),
        ];
        let server = scope.spawn(|| {
            let lines = sources.timed_words(track)?.into_iter().map(|(begin, end, words)| Line { begin, end, words }).collect::<Vec<_>>();
            word_timed("Undertow", &lines)
        });
        let usual = scope.spawn(|| sources.lyrics(track).0);
        let mut found: Vec<Found> = asked.into_iter().filter_map(|a| a.join().ok().flatten()).collect();
        found.extend(server.join().ok().flatten());
        (found, usual.join().ok().flatten())
    });
    let have_words = found.iter().any(|f| f.from == "Undertow");
    if let Some(l) = usual.filter(|l| !(have_words && l.from == "Undertow")) {
        let kind = if l.synced { "lrc" } else { "plain" };
        found.push(Found { kind, words: false, text: l.text, from: l.from });
    }
    for f in &mut found {
        f.words = f.kind == "ttml" && timed_by_word(&f.text);
    }
    // Stable, so equals keep the order they were asked in. A machine's timings come after people's.
    let doubt = |f: &Found| match f.from {
        MACHINE => 2,
        "NetEase" => 1,
        _ => 0,
    };
    found.sort_by_key(|f| (!f.words, f.kind == "plain", doubt(f)));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song { title: "Blinding Lights".into(), artists: "The Weeknd".into(), album: String::new(), duration: Some(200) }
    }

    #[test]
    fn tells_word_timing_from_line_timing() {
        let words = r#"<p begin="1"><span begin="1" end="2">a</span> <span begin="2" end="3">b</span></p>"#;
        let lines = r#"<p begin="1">a b</p><p begin="3">c <span ttm:role="x-bg"><span begin="3" end="4">d</span></span></p>"#;
        assert!(timed_by_word(words) && !timed_by_word(lines));
    }

    #[test]
    fn leaves_out_untimed_lrcred_lyrics() {
        assert!(lrcred_timed(r#"<tt lrc:timing="Word"><p begin="1">a</p></tt>"#));
        assert!(!lrcred_timed(r#"<tt lrc:timing="None"><p >a</p></tt>"#));
    }

    #[test]
    fn knows_the_same_song() {
        assert!(same(&song(), "Blinding Lights (Remastered)", "The Weeknd, Other", Some(201.5)));
        assert!(!same(&song(), "Blinding Lights", "A Cover Band", Some(200.0)));
        assert!(!same(&song(), "Blinding Lights", "The Weeknd", Some(260.0)));
        assert!(!same(&song(), "Blinding Lights Remix", "The Weeknd", None));
    }

    #[test]
    fn reads_netease_and_kugou_words() {
        let lines = yrc("{\"t\":0}\n[1000,900](1000,300,0)(Oh) (1300,600,0)yeah");
        assert_eq!(lines[0].words, [(1000, 1300, "(Oh) ".to_string()), (1300, 1900, "yeah".to_string())]);
        let lines = krc("[ar:x]\n[1000,900]<0,300,0>Sun<300,200,0>light <500,400,0>now\r");
        assert_eq!(lines[0].words[1], (1300, 1500, "light ".to_string()));
        let out = ttml(&lines).unwrap();
        assert!(out.contains(r#">Sun</span><span begin="0:01.300" end="0:01.500">light</span> <span"#), "{out}");
    }

    #[test]
    fn reads_a_lyricsfile() {
        let yaml = "version: '1.0'\nlines:\n- text: \"A <b\"\n  start_ms: 5\n  end_ms: 900\n  words:\n  - text: \"A \"\n    start_ms: 5\n    end_ms: 400\n  - text: <b\n    start_ms: 400\n    end_ms: 900\n";
        let out = ttml(&lyricsfile(yaml)).unwrap();
        assert!(out.contains("&lt;b</span></p>"), "{out}");
        let starts = lyricsfile("lines:\n- text: a b\n  start_ms: 1\n  end_ms: 9\n  words:\n  - {text: 'a ', start_ms: 1}\n  - {text: b, start_ms: 4}\n");
        assert_eq!(starts[0].words, [(1, 4, "a ".to_string()), (4, 9, "b".to_string())]);
        assert!(lyricsfile("lines:\n- text: no words\n  start_ms: 1\n").is_empty());
    }
}

#[cfg(test)]
mod untrusted {
    #[test]
    fn refuses_yaml_that_grows() {
        assert!(!super::harmless("a: &a [x, x]\nb: [*a, *a]\n"));
        assert!(!super::harmless(&"[".repeat(1000)));
        assert!(super::harmless("lines:\n- start_ms: 1\n  words:\n  - text: '*a & b'\n    start_ms: 1\n"));
    }
}
