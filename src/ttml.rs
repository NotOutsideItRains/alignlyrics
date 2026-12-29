//! Reading TTML lyrics, and adding translated lines to it.
use crate::lrc::Word;
use anyhow::{Context, Result};
use roxmltree::{Document, Node};
use std::collections::HashMap;

/// One `<p>`.
#[derive(Debug, Default)]
pub struct Line {
    pub key: Option<String>,
    /// Sung words, syllables joined.
    pub words: Vec<Word>,
    /// Backing vocals.
    pub back: Vec<Word>,
    /// Where `<p` starts in the file.
    at: usize,
}

impl Line {
    /// What a translation of this line is filed under.
    pub fn text(&self) -> String {
        let words = if self.words.is_empty() { &self.back } else { &self.words };
        words.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// `1:02.500`, `62.5` or `62.5s`, in seconds.
fn seconds(s: &str) -> Option<f64> {
    let s = s.trim().trim_end_matches('s');
    s.split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok()?))
}

/// The most elements inside one another. Lyrics go about six deep; far more runs the program out of stack.
const DEEPEST: usize = 32;
/// The most bytes in one line's translation. It is copied to every line that says the same.
pub const LONGEST_TRANSLATION: usize = 2_000;

/// The file as a tree, unless it is bigger or deeper than any lyrics.
fn open(text: &str) -> Result<Document<'_>> {
    anyhow::ensure!(text.len() <= crate::lrc::MOST_TEXT, "That TTML is too big.");
    let doc = Document::parse(text).context("That file isn't valid TTML.")?;
    anyhow::ensure!(doc.descendants().all(|n| n.ancestors().nth(DEEPEST).is_none()), "That TTML is nested too deeply.");
    Ok(doc)
}

fn times(node: Node) -> Option<(f64, f64)> {
    Some((seconds(node.attribute("begin")?)?, seconds(node.attribute("end")?)?))
}

fn is_back(node: Node) -> bool {
    node.attributes().any(|a| a.name() == "role" && a.value() == "x-bg")
}

fn inner_text(node: Node) -> String {
    node.descendants().filter(|n| n.is_text()).filter_map(|n| n.text()).collect()
}

/// Gathers the timed spans under `node`. Spans with no space between them are one word.
fn gather(node: Node, words: &mut Vec<Word>, back: &mut Vec<Word>) {
    let mut joined = false;
    for child in node.children() {
        if child.is_text() {
            if child.text().is_some_and(|t| t.contains(char::is_whitespace)) {
                joined = false;
            }
        } else if is_back(child) {
            let (mut inside, mut deeper) = (vec![], vec![]);
            gather(child, &mut inside, &mut deeper);
            back.extend(inside);
            joined = false;
        } else if child.has_tag_name_local("span") {
            // Translations written inline carry a role and no times.
            let Some((begin, end)) = times(child) else { continue };
            let raw = inner_text(child);
            let text = raw.trim();
            if !text.is_empty() {
                match words.last_mut().filter(|_| joined && !raw.starts_with(char::is_whitespace)) {
                    Some(last) => {
                        last.text.push_str(text);
                        last.end = end;
                    }
                    None => words.push(Word { text: text.to_string(), begin, end }),
                }
            }
            joined = !raw.ends_with(char::is_whitespace);
        }
    }
}

trait LocalName {
    fn has_tag_name_local(&self, name: &str) -> bool;
}

impl LocalName for Node<'_, '_> {
    fn has_tag_name_local(&self, name: &str) -> bool {
        self.is_element() && self.tag_name().name() == name
    }
}

pub fn parse(text: &str) -> Result<Vec<Line>> {
    let doc = open(text)?;
    let body = doc.descendants().find(|n| n.has_tag_name_local("body")).context("The TTML has no body.")?;
    let mut lines = vec![];
    for p in body.descendants().filter(|n| n.has_tag_name_local("p")).take(crate::lrc::MOST_LINES) {
        let mut line = Line { at: p.range().start, ..Line::default() };
        line.key = p.attributes().find(|a| a.name() == "key").map(|a| a.value().to_string());
        gather(p, &mut line.words, &mut line.back);
        // Line-timed lyrics have the words straight in the <p>.
        if line.words.is_empty() && line.back.is_empty() {
            if let (Some((begin, end)), text) = (times(p), inner_text(p)) {
                let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                if !text.is_empty() {
                    line.words.push(Word { text, begin, end });
                }
            }
        }
        if !line.words.is_empty() || !line.back.is_empty() {
            lines.push(line);
        }
    }
    Ok(lines)
}

/// Translations the file already carries for `lang`, by line key.
fn carried(doc: &Document, lang: &str) -> HashMap<String, String> {
    let is_lang = |n: &Node| n.attributes().any(|a| a.name() == "lang" && a.value().eq_ignore_ascii_case(lang));
    doc.descendants()
        .filter(|n| n.has_tag_name_local("translation") && is_lang(n))
        .flat_map(|n| n.children().filter(|c| c.has_tag_name_local("text")))
        .filter_map(|c| Some((c.attribute("for")?.to_string(), inner_text(c).trim().to_string())))
        .collect()
}

fn escape(text: &str) -> String {
    let allowed = |c: &char| !c.is_control() || matches!(c, '\t' | '\n');
    let text: String = text.chars().filter(allowed).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The translation of each line into `lang`: the saved one, or else the file's own.
pub fn translations(text: &str, lang: &str, saved: &HashMap<String, String>) -> Result<Vec<Option<String>>> {
    let lines = parse(text)?;
    let own = carried(&open(text)?, lang);
    let find = |l: &Line| saved.get(&l.text()).or_else(|| own.get(l.key.as_ref()?)).filter(|t| !t.is_empty() && t.len() <= LONGEST_TRANSLATION).cloned();
    Ok(lines.iter().map(find).collect())
}

/// The same TTML with its translations replaced by the ones into `lang`. Unchanged when there are none.
/// The languages the file itself carries translations in.
pub fn languages(text: &str) -> Vec<String> {
    let Ok(doc) = open(text) else { return vec![] };
    doc.descendants()
        .filter(|n| n.tag_name().name() == "translation")
        .filter_map(|n| n.attributes().find(|a| a.name() == "lang").map(|a| a.value().to_string()))
        .collect()
}

pub fn translated(text: &str, lang: &str, saved: &HashMap<String, String>) -> Result<String> {
    let found = translations(text, lang, saved)?;
    if found.iter().all(Option::is_none) {
        return Ok(text.to_string());
    }
    let lines = parse(text)?;
    let doc = open(text)?;
    // Edits to the text, as (from, to, new), applied from the end so the places stay right.
    let mut edits: Vec<(usize, usize, String)> = doc
        .descendants()
        .filter(|n| n.has_tag_name_local("translations"))
        .map(|n| (n.range().start, n.range().end, String::new()))
        .collect();
    let mut list = String::new();
    let mut added_key = false;
    for (i, (line, translation)) in lines.iter().zip(&found).enumerate() {
        let Some(translation) = translation else { continue };
        let key = match &line.key {
            Some(key) => key.clone(),
            None => {
                let key = format!("AL{}", i + 1);
                let after = line.at + 1 + text[line.at + 1..].find([' ', '>', '/']).context("Broken <p>.")?;
                edits.push((after, after, format!(" itunes:key=\"{key}\"")));
                added_key = true;
                key
            }
        };
        list += &format!("<text for=\"{}\">{}</text>", escape(&key), escape(translation));
    }
    let block = format!(
        "<iTunesMetadata xmlns=\"http://music.apple.com/lyric-ttml-internal\"><translations>\
         <translation type=\"subtitle\" xml:lang=\"{}\">{list}</translation></translations></iTunesMetadata>",
        escape(lang)
    );
    let root = doc.root_element();
    if added_key && root.lookup_namespace_uri(Some("itunes")).is_none() {
        let after = root.range().start + 1 + root.tag_name().name().len();
        edits.push((after, after, " xmlns:itunes=\"http://music.apple.com/lyric-ttml-internal\"".into()));
    }
    let closing = |name: &str| {
        let node = doc.descendants().find(|n| n.has_tag_name_local(name))?;
        let range = node.range();
        // `<metadata/>` has no closing tag to write before.
        let at = text[range.clone()].rfind("</")?;
        Some(range.start + at)
    };
    match (closing("metadata"), closing("head")) {
        (Some(at), _) => edits.push((at, at, block)),
        (None, Some(at)) => edits.push((at, at, format!("<metadata>{block}</metadata>"))),
        (None, None) => {
            let body = doc.descendants().find(|n| n.has_tag_name_local("body")).context("The TTML has no body.")?;
            let at = body.range().start;
            edits.push((at, at, format!("<head><metadata>{block}</metadata></head>")));
        }
    }
    // Written out in one pass: moving the rest of the file up for every edit takes far too long.
    edits.sort_by_key(|e| (e.0, e.1));
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (from, to, new) in edits {
        if from > done {
            out += &text[done..from];
        }
        out += &new;
        done = done.max(to);
    }
    out += &text[done..];
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = r#"<tt xmlns="http://www.w3.org/ns/ttml" xmlns:ttm="http://www.w3.org/ns/ttml#metadata"><head><metadata/></head><body><div>
<p begin="1.0" end="3.0"><span begin="1.0" end="1.5">drool</span><span begin="1.5" end="2.0">ing</span> <span begin="2.0" end="3.0">now</span><span ttm:role="x-bg"><span begin="2.5" end="3.0">(yeah)</span></span></p>
</div></body></tt>"#;

    #[test]
    fn joins_syllables_and_keeps_backing_apart() {
        let lines = parse(FILE).unwrap();
        assert_eq!(lines[0].text(), "drooling now");
        assert_eq!(lines[0].words[0].end, 2.0);
        assert_eq!(lines[0].back[0].text, "(yeah)");
    }

    #[test]
    fn refuses_files_nested_too_deeply() {
        let n = 100_000;
        let deep = format!("<tt><body><p>{}{}</p></body></tt>", "<span role=\"x-bg\">".repeat(n), "</span>".repeat(n));
        assert!(parse(&deep).is_err());
        assert!(languages(&deep).is_empty());
    }

    #[test]
    fn adds_translations_and_reads_them_back() {
        let saved = HashMap::from([("drooling now".to_string(), "<salivând> acum".to_string())]);
        // The head has an empty <metadata/>, which has no closing tag to write before.
        let out = translated(FILE, "ro", &saved).unwrap();
        assert_eq!(translations(&out, "ro", &HashMap::new()).unwrap(), [Some("<salivând> acum".to_string())]);
        assert_eq!(translated(FILE, "de", &HashMap::new()).unwrap(), FILE);
    }

    #[test]
    fn replaces_translations_it_added_before() {
        let one = HashMap::from([("drooling now".to_string(), "one".to_string())]);
        let two = HashMap::from([("drooling now".to_string(), "two".to_string())]);
        let out = translated(&translated(FILE, "ro", &one).unwrap(), "de", &two).unwrap();
        assert!(out.contains(">two<") && !out.contains(">one<"), "{out}");
    }
}
