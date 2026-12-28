//! English words to phones: the dictionary, common lyric spellings, inflected
//! forms, and a guess from the spelling for anything else.
use crate::numbers;
use std::collections::HashMap;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

type Phones = Vec<String>;

pub struct Dictionary(HashMap<String, Phones>);

#[derive(Debug, PartialEq)]
pub enum Lookup {
    Phones(Phones),
    Guessed(Phones),
    /// Punctuation and symbols.
    Silent,
    Unknown,
}

fn split(phones: &str) -> Phones {
    phones.split_whitespace().map(String::from).collect()
}

fn lyric_spelling(word: &str) -> Option<Phones> {
    Some(split(match word {
        "woah" => "w ow",
        "tryna" => "t r ay n ax",
        "imma" => "ay m ax",
        "finna" => "f ih n ax",
        "cuz" | "coz" => "k ax z",
        "aight" => "ay t",
        "homie" => "hh ow m iy",
        "homies" => "hh ow m iy z",
        "ahem" => "ax hh eh m",
        _ => return None,
    }))
}

/// Cyrillic and Greek letters drawn like Latin ones, which copied lyrics sometimes carry.
fn fold_lookalike(c: char) -> char {
    const PAIRS: [(&str, &str); 3] = [
        ("\u{410}\u{412}\u{415}\u{41a}\u{41c}\u{41d}\u{41e}\u{420}\u{421}\u{422}\u{425}", "ABEKMHOPCTX"),
        ("\u{430}\u{435}\u{43e}\u{440}\u{441}\u{443}\u{445}\u{455}\u{456}\u{458}", "aeopcyxsij"),
        ("\u{391}\u{392}\u{395}\u{397}\u{399}\u{39a}\u{39c}\u{39d}\u{39f}\u{3a1}\u{3a4}\u{3a7}\u{3bf}", "ABEHIKMNOPTXo"),
    ];
    for (from, to) in PAIRS {
        if let Some(i) = from.chars().position(|f| f == c) {
            return to.chars().nth(i).unwrap_or(c);
        }
    }
    c
}

fn normalize(word: &str) -> String {
    let nfkc: String = word.nfkc().collect();
    let plain: String = nfkc.nfd().filter(|c| !is_combining_mark(*c)).collect();
    let latin = plain.chars().any(|c| c.is_ascii_alphabetic());
    let folded: String = plain.chars().map(|c| if latin { fold_lookalike(c) } else { c }).collect();
    let kept: String = folded
        .to_lowercase()
        .chars()
        .map(|c| if matches!(c, '‘' | '’' | 'ʼ' | '`' | '´') { '\'' } else { c })
        .filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '\'' | '-' | ' '))
        .collect();
    kept.trim_matches('-').to_string()
}

fn spelling_variants(word: &str) -> Vec<String> {
    let bare = word.trim_matches('\'');
    let plain = bare.replace('\'', "");
    let mut out = vec![word.to_string(), bare.to_string()];
    if word.ends_with("in'") {
        out.push(format!("{}g", &word[..word.len() - 1]));
    }
    out.push(plain.clone());
    for (letters, suffix) in
        [("nt", "n't"), ("re", "'re"), ("ll", "'ll"), ("ve", "'ve"), ("s", "'s"), ("d", "'d"), ("m", "'m")]
    {
        if let Some(stem) = plain.strip_suffix(letters).filter(|s| !s.is_empty()) {
            out.push(format!("{stem}{suffix}"));
        }
    }
    out.retain(|v| !v.is_empty());
    out
}

fn voiceless(phone: &str) -> bool {
    matches!(phone, "p" | "t" | "k" | "f" | "th")
}

fn sibilant(phone: &str) -> bool {
    matches!(phone, "s" | "z" | "sh" | "zh" | "ch" | "jh")
}

fn plural_ending(last: &str) -> &'static str {
    match last {
        l if sibilant(l) => "ih z",
        l if voiceless(l) => "s",
        _ => "z",
    }
}

fn past_ending(last: &str) -> &'static str {
    match last {
        "t" | "d" => "ih d",
        l if voiceless(l) || sibilant(l) => "t",
        _ => "d",
    }
}

fn is_vowel(c: Option<&u8>) -> bool {
    matches!(c, Some(b'a' | b'e' | b'i' | b'o' | b'u'))
}

fn group(letters: &[u8]) -> Option<&'static str> {
    Some(match letters {
        b"tion" => "sh ax n",
        b"igh" => "ay",
        b"tch" | b"ch" => "ch",
        b"dge" => "jh",
        b"sh" => "sh",
        b"th" => "th",
        b"ph" => "f",
        b"wh" => "w",
        b"ck" => "k",
        b"ng" => "ng",
        b"qu" => "k w",
        b"ee" | b"ea" => "iy",
        b"oo" => "uw",
        b"ou" => "aw",
        b"ow" | b"oa" => "ow",
        b"ai" | b"ay" => "ey",
        b"oi" | b"oy" => "oy",
        b"au" | b"aw" => "ao",
        b"er" | b"ir" | b"ur" => "er",
        b"ar" => "aa r",
        b"or" => "ao r",
        _ => return None,
    })
}

fn letter(c: u8) -> &'static str {
    match c {
        b'a' => "ae",
        b'b' => "b",
        b'c' | b'k' | b'q' => "k",
        b'd' => "d",
        b'e' => "eh",
        b'f' => "f",
        b'g' => "g",
        b'h' => "hh",
        b'i' => "ih",
        b'j' => "jh",
        b'l' => "l",
        b'm' => "m",
        b'n' => "n",
        b'o' => "aa",
        b'p' => "p",
        b'r' => "r",
        b's' => "s",
        b't' => "t",
        b'u' => "ah",
        b'v' => "v",
        b'w' => "w",
        b'x' => "k s",
        b'y' => "y",
        _ => "z",
    }
}

/// Index of a vowel lengthened by a silent final e ("mine" gives 1).
fn magic_e_vowel(w: &[u8]) -> Option<usize> {
    let n = w.len();
    let long = n >= 3
        && w[n - 1] == b'e'
        && !is_vowel(w.get(n - 2))
        && is_vowel(w.get(n - 3))
        && !(n >= 4 && is_vowel(w.get(n - 4)));
    long.then(|| n - 3)
}

fn guess(word: &str) -> Option<Phones> {
    let spelled: Vec<u8> = word.bytes().filter(u8::is_ascii_lowercase).collect();
    let long = magic_e_vowel(&spelled);
    let mut w = &spelled[..];
    if w.len() > 2 && w.ends_with(b"e") && w[..w.len() - 1].iter().any(|c| is_vowel(Some(c)) || *c == b'y') {
        w = &w[..w.len() - 1];
    }
    let mut out = vec![];
    let mut i = 0;
    while i < w.len() {
        if i > 0 && w[i] == w[i - 1] && !is_vowel(w.get(i)) {
            i += 1;
            continue;
        }
        if long == Some(i) {
            out.push(match w[i] {
                b'a' => "ey",
                b'e' => "iy",
                b'i' => "ay",
                b'o' => "ow",
                _ => "uw",
            });
            i += 1;
            continue;
        }
        let found = [4, 3, 2].into_iter().find_map(|n| Some((n, group(w.get(i..i + n)?)?)));
        if let Some((n, phones)) = found {
            out.extend(phones.split(' '));
            i += n;
            continue;
        }
        let next = spelled.get(i + 1);
        match w[i] {
            b'c' if matches!(next, Some(b'e' | b'i' | b'y')) => out.push("s"),
            // "h" is only heard before a vowel: "yuh", "ohh".
            b'h' if !is_vowel(next) && next != Some(&b'y') => {}
            b'y' if i > 0 => out.push(if i == w.len() - 1 { "iy" } else { "ih" }),
            c => out.extend(letter(c).split(' ')),
        }
        i += 1;
    }
    (!out.is_empty()).then(|| out.into_iter().map(String::from).collect())
}

impl Dictionary {
    /// `word<TAB>phones` lines; the first entry for a word wins.
    pub fn parse(text: &str) -> Self {
        let mut entries = HashMap::new();
        for line in text.lines() {
            if let Some((word, phones)) = line.split_once('\t') {
                let (word, phones) = (word.trim(), split(phones));
                if !word.is_empty() && !phones.is_empty() {
                    entries.entry(word.to_string()).or_insert(phones);
                }
            }
        }
        Self(entries)
    }

    fn get(&self, word: &str) -> Option<Phones> {
        self.0.get(word).cloned()
    }

    fn stem(&self, stem: &str) -> Option<Phones> {
        let b = stem.as_bytes();
        let doubled = b.len() > 2 && b[b.len() - 1] == b[b.len() - 2];
        self.get(stem)
            .or_else(|| self.get(&format!("{stem}e")))
            .or_else(|| doubled.then(|| self.get(&stem[..stem.len() - 1])).flatten())
    }

    fn inflected(&self, word: &str) -> Option<Phones> {
        let endings: [(&str, fn(&str) -> &'static str); 6] = [
            ("ing", |_| "ih ng"),
            ("in", |_| "ih n"),
            ("es", plural_ending),
            ("s", plural_ending),
            ("ed", past_ending),
            ("d", past_ending),
        ];
        endings.into_iter().find_map(|(suffix, ending)| {
            let stem = word.strip_suffix(suffix).filter(|s| s.len() > 1)?;
            let mut phones = self.stem(stem)?;
            let end = ending(phones.last()?);
            phones.extend(split(end));
            Some(phones)
        })
    }

    fn find(&self, word: &str) -> Option<Phones> {
        if let Some(phones) = self.get(word).or_else(|| lyric_spelling(word)) {
            return Some(phones);
        }
        // "lovin'" sounds like "loving" with the final ng sung as n.
        let stem = word.trim_end_matches('\'');
        if stem.ends_with("in") {
            if let Some(mut phones) = self.get(&format!("{stem}g")) {
                if let Some(last) = phones.last_mut().filter(|p| *p == "ng") {
                    *last = "n".into();
                }
                return Some(phones);
            }
        }
        if let Some(phones) = spelling_variants(word).iter().find_map(|v| self.get(v)) {
            return Some(phones);
        }
        if let Some(phones) = self.inflected(stem) {
            return Some(phones);
        }
        if word.contains(['-', ' ']) {
            let pieces = word.split(['-', ' ']).filter(|p| !p.is_empty());
            return pieces.map(|p| self.find(p)).collect::<Option<Vec<_>>>().map(|p| p.concat());
        }
        None
    }

    fn lookup_text(&self, word: &str) -> Lookup {
        let key = normalize(word);
        if !key.contains(|c: char| c.is_ascii_alphanumeric()) {
            return Lookup::Unknown;
        }
        if let Some(phones) = self.find(&key) {
            return Lookup::Phones(phones);
        }
        if key.contains(|c: char| c.is_ascii_digit()) {
            return Lookup::Unknown;
        }
        guess(&key).map_or(Lookup::Unknown, Lookup::Guessed)
    }

    pub fn lookup(&self, word: &str) -> Lookup {
        if !word.chars().any(char::is_alphanumeric) {
            return Lookup::Silent;
        }
        match numbers::spoken(&word.nfkc().collect::<String>()) {
            Some(words) => self.lookup_text(&words.join(" ")),
            None => self.lookup_text(word),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_lyric_spellings_the_dictionary_lacks() {
        let dictionary = Dictionary::parse("");
        for (word, phones) in [("aight\"", "ay t"), ("Homies", "hh ow m iy z"), ("homie", "hh ow m iy")] {
            assert_eq!(dictionary.lookup(word), Lookup::Phones(split(phones)), "{word}");
        }
    }
}
