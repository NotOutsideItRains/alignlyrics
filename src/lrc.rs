//! Line-synced LRC in, enhanced (word-timed) LRC out.

/* Far beyond any song. Without them one small file can ask for more memory or time than the computer has. */

/// The most bytes a lyrics file may be.
pub const MOST_TEXT: usize = 2 * 1024 * 1024;
pub const MOST_LINES: usize = 3_000;
pub const MOST_WORDS: usize = 20_000;
/// Characters in one word. Lyrics written without spaces make a whole line one word.
const LONGEST_WORD: usize = 200;
/// How far to look for the `>` of a `<mm:ss.xx>` word time.
const LONGEST_MARK: usize = 24;

/// The words of one line, no longer than the limit and no more than are still `left`.
fn words_of(text: &str, left: usize) -> Vec<String> {
    text.split_whitespace().take(left).map(|word| word.chars().take(LONGEST_WORD).collect()).collect()
}

/// What is inside a `<...>` at the start of `text`, and what follows it.
fn mark(text: &str) -> Option<(&str, &str)> {
    let close = text.bytes().take(LONGEST_MARK).position(|b| b == b'>')?;
    Some((text.strip_prefix('<')?.get(..close - 1)?, &text[close + 1..]))
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub begin: f64,
    /// When the next timestamp comes, or None for the last line.
    pub end: Option<f64>,
    /// True when a blank timed line ends this one, rather than the next lyric.
    pub own_end: bool,
    pub words: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Word {
    pub text: String,
    pub begin: f64,
    pub end: f64,
}

#[derive(Debug, Default)]
pub struct Lrc {
    /// `[ar:...]` and similar, as written.
    pub tags: Vec<String>,
    pub lines: Vec<Line>,
}

fn timestamp(s: &str) -> Option<f64> {
    let (minutes, seconds) = s.split_once(':')?;
    if !minutes.bytes().all(|b| b.is_ascii_digit()) || !seconds.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    Some(minutes.parse::<f64>().ok()? * 60.0 + seconds.replace(':', ".").parse::<f64>().ok()?)
}

/// Drops `<mm:ss.xx>` word times a file may already have.
fn strip_word_times(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        match mark(&rest[open..]) {
            Some((time, after)) if timestamp(time).is_some() => rest = after,
            _ => {
                out.push('<');
                rest = &rest[open + 1..];
            }
        }
    }
    out + rest
}

pub fn parse(text: &str) -> Lrc {
    let mut tags = vec![];
    let mut timed: Vec<(f64, Vec<String>)> = vec![];
    let mut offset = 0.0;
    let text = if text.len() > MOST_TEXT { "" } else { text };
    let mut count = 0;
    for raw in text.trim_start_matches('\u{feff}').lines() {
        let mut rest = raw.trim();
        let mut times = vec![];
        while let Some((inside, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            let Some(time) = timestamp(inside) else { break };
            times.push(time);
            rest = after.trim_start();
        }
        if times.is_empty() {
            if let Some(ms) = rest.strip_prefix("[offset:").and_then(|r| r.strip_suffix(']')) {
                offset = ms.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            } else if rest.starts_with('[') && rest.ends_with(']') && rest.contains(':') {
                tags.push(rest.to_string());
            }
            continue;
        }
        let words = words_of(&strip_word_times(rest), MOST_WORDS);
        // A line sung at several times is written once with all of them, and counts for each.
        for time in times {
            count += words.len();
            if timed.len() == MOST_LINES || count > MOST_WORDS {
                break;
            }
            timed.push((time, words.clone()));
        }
    }
    // A positive offset shows lyrics sooner.
    for (time, _) in &mut timed {
        *time = (*time - offset).max(0.0);
    }
    timed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let sung = |words: &[String]| words.iter().any(|w| w.chars().any(char::is_alphanumeric));
    // For each line, the first one after it at a later time.
    let mut later = vec![None; timed.len()];
    for i in (0..timed.len().saturating_sub(1)).rev() {
        later[i] = if timed[i + 1].0 > timed[i].0 { Some(i + 1) } else { later[i + 1] };
    }
    let mut lines = vec![];
    for (i, (begin, words)) in timed.iter().enumerate() {
        if !sung(words) {
            continue;
        }
        // Two lines at one time (a translation, say) both run to the next later time.
        let next = later[i].map(|at| &timed[at]);
        lines.push(Line {
            begin: *begin,
            end: next.map(|(t, _)| *t),
            own_end: next.is_some_and(|(_, w)| !sung(w)),
            words: words.clone(),
        });
    }
    Lrc { tags, lines }
}

/// The lines of lyrics with no times, without section names like "[Chorus]".
pub fn parse_plain(text: &str) -> Vec<Vec<String>> {
    let sung = |line: &&str| {
        !(line.starts_with('[') && line.ends_with(']')) && line.chars().any(char::is_alphanumeric)
    };
    let text = if text.len() > MOST_TEXT { "" } else { text };
    let lines = text.trim_start_matches('\u{feff}').lines().map(str::trim).filter(sung);
    let mut left = MOST_WORDS;
    lines
        .take(MOST_LINES)
        .map(|line| {
            let words = words_of(line, left);
            left -= words.len();
            words
        })
        .filter(|words| !words.is_empty())
        .collect()
}

fn stamp(seconds: f64) -> String {
    let cs = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{:02}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100)
}

/// `[line]<word>text <word>text <end>` per line. An end time inside a line is written only before a pause.
pub fn write_enhanced(tags: &[String], lines: &[Vec<Word>]) -> String {
    let mut out: String = tags.iter().map(|t| format!("{t}\n")).collect();
    for words in lines.iter().filter(|w| !w.is_empty()) {
        out += &format!("[{}]", stamp(words[0].begin));
        for (i, word) in words.iter().enumerate() {
            out += &format!("<{}>{}", stamp(word.begin), word.text);
            match words.get(i + 1) {
                None => out += &format!("<{}>", stamp(word.end)),
                Some(next) if stamp(next.begin) != stamp(word.end) => out += &format!("<{}> ", stamp(word.end)),
                Some(_) => out.push(' '),
            }
        }
        out.push('\n');
    }
    out
}

fn xml(text: &str) -> String {
    let allowed = |c: &char| !c.is_control() || matches!(c, '\t' | '\n');
    let text: String = text.chars().filter(allowed).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn clock(seconds: f64) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

/// Word-timed TTML, the form lyric players and editors read.
pub fn write_ttml(title: &str, lines: &[Vec<Word>]) -> String {
    let mut out = String::from(
        "<tt xmlns=\"http://www.w3.org/ns/ttml\" xmlns:ttm=\"http://www.w3.org/ns/ttml#metadata\" \
         xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\" itunes:timing=\"Word\">\n",
    );
    out += &format!("<head><metadata><ttm:title>{}</ttm:title></metadata></head>\n<body><div>\n", xml(title));
    for (i, words) in lines.iter().filter(|w| !w.is_empty()).enumerate() {
        let end = words.iter().map(|w| w.end).fold(0.0, f64::max);
        out += &format!("<p begin=\"{}\" end=\"{}\" itunes:key=\"L{}\">", clock(words[0].begin), clock(end), i + 1);
        let spans: Vec<String> = words
            .iter()
            .map(|w| format!("<span begin=\"{}\" end=\"{}\">{}</span>", clock(w.begin), clock(w.end), xml(&w.text)))
            .collect();
        out += &spans.join(" ");
        out += "</p>\n";
    }
    out + "</div></body>\n</tt>\n"
}

/// The word times of a file `write_enhanced` wrote, one list per line.
pub fn parse_enhanced(text: &str) -> Vec<Vec<Word>> {
    let mut lines = vec![];
    let text = if text.len() > MOST_TEXT { "" } else { text };
    for raw in text.lines().take(MOST_LINES) {
        let Some((stamp, mut rest)) = raw.strip_prefix('[').and_then(|r| r.split_once(']')) else { continue };
        if timestamp(stamp).is_none() {
            continue;
        }
        // Each time with the text up to the next one; a time with no text only ends the word before it.
        let mut marks: Vec<(f64, String)> = vec![];
        while !rest.is_empty() {
            if let Some((time, after)) = mark(rest).and_then(|(t, after)| Some((timestamp(t)?, after))) {
                marks.push((time, String::new()));
                rest = after;
            } else if let Some(c) = rest.chars().next() {
                if let Some((_, word)) = marks.last_mut() {
                    word.push(c);
                }
                rest = &rest[c.len_utf8()..];
            }
        }
        let mut words = vec![];
        for (i, (begin, word)) in marks.iter().enumerate() {
            if !word.trim().is_empty() {
                let end = marks.get(i + 1).map_or(*begin, |m| m.0);
                words.push(Word { text: word.trim().to_string(), begin: *begin, end });
            }
        }
        if !words.is_empty() {
            lines.push(words);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines_tags_offset_and_blanks() {
        let lrc = parse("\u{feff}[ar:Someone]\n[offset:500]\n[00:12.50]Hello there\n[00:15.50]\n[00:20.5][01:00.00]Again <3\n");
        assert_eq!(lrc.tags, ["[ar:Someone]"]);
        let found: Vec<_> = lrc.lines.iter().map(|l| (l.begin, l.end, l.own_end, l.words.join(" "))).collect();
        assert_eq!(
            found,
            [
                (12.0, Some(15.0), true, "Hello there".into()),
                (20.0, Some(59.5), false, "Again <3".into()),
                (59.5, None, false, "Again <3".into()),
            ]
        );
    }

    /// Files made to use up memory or time are cut off.
    #[test]
    fn limits_what_a_file_can_ask_for() {
        let words = "a ".repeat(100_000);
        let many = format!("{}{words}", "[00:01.00]".repeat(10_000));
        let found = parse(&many);
        assert!(found.lines.iter().map(|l| l.words.len()).sum::<usize>() <= MOST_WORDS);
        assert_eq!(parse_plain(&format!("{words}\n{words}")).concat().len(), MOST_WORDS);
        assert_eq!(parse_plain(&"a".repeat(10_000))[0][0].len(), 200);
        assert!(parse(&"<".repeat(1_000_000)).lines.is_empty());
        parse_enhanced(&format!("[00:01.00]<00:01.00>{}", "<".repeat(1_000_000)));
        assert!(parse(&"[00:01.00]a\n".repeat(200_000)).lines.is_empty());
    }

    #[test]
    fn writes_ttml() {
        let w = Word { text: "R&B <3".into(), begin: 61.5, end: 62.0 };
        let out = write_ttml("A \"song\"", &[vec![w]]);
        assert!(out.contains("<ttm:title>A &quot;song&quot;</ttm:title>"), "{out}");
        assert!(out.contains(r#"<span begin="1:01.500" end="1:02.000">R&amp;B &lt;3</span>"#), "{out}");
    }

    #[test]
    fn reads_plain_lyrics() {
        let lines = parse_plain("[Chorus]\r\nHello  there\r\n\r\n(Oh) [yeah]\n---\n");
        assert_eq!(lines, [vec!["Hello", "there"], vec!["(Oh)", "[yeah]"]]);
    }

    #[test]
    fn drops_existing_word_times() {
        assert_eq!(parse("[00:01.00]<00:01.00>Hi <00:01.50>you<00:02.00>").lines[0].words, ["Hi", "you"]);
    }

    #[test]
    fn writes_word_times() {
        let w = |text: &str, begin, end| Word { text: text.into(), begin, end };
        let out = write_enhanced(&[], &[vec![w("Hi", 59.996, 60.5), w("you", 60.5, 61.0), w("there", 61.5, 62.0)]]);
        assert_eq!(out, "[01:00.00]<01:00.00>Hi <01:00.50>you<01:01.00> <01:01.50>there<01:02.00>\n");
    }

    #[test]
    fn reads_back_what_it_writes() {
        let w = |text: &str, begin, end| Word { text: text.into(), begin, end };
        let lines = [vec![w("I", 1.0, 1.5), w("<3", 1.5, 2.0), w("you", 2.5, 3.0)], vec![w("Oh", 4.0, 4.25)]];
        let read = parse_enhanced(&write_enhanced(&["[ar:Someone]".into()], &lines));
        let flat = |lines: &[Vec<Word>]| -> Vec<Vec<(String, f64, f64)>> {
            lines.iter().map(|l| l.iter().map(|w| (w.text.clone(), w.begin, w.end)).collect()).collect()
        };
        assert_eq!(flat(&read), flat(&lines));
    }
}
