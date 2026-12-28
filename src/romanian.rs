//! Romanian words to phones. The model knows only English, Japanese and Chinese
//! phones, so each Romanian sound takes the nearest one of those. Romanian is
//! spelled much as it sounds, so this goes by rules and needs no dictionary.

/// Words that make a line Romanian, written without diacritics since lyrics often are.
/// None of them is an everyday English word.
const MARKERS: &[&str] = &[
    "acum", "aici", "ai", "ani", "apa", "asa", "asta", "ca", "cand", "care", "ce", "cine", "cu", "cum", "daca", "dar",
    "de", "din", "doar", "dragoste", "eu", "esti", "este", "fara", "fata", "imi", "inima", "inca", "intr", "isi",
    "iti", "iubire", "iubit", "la", "mai", "mea", "mei", "mele", "meu", "mereu", "mult", "foarte", "repede", "mi", "nimic", "noi", "nostru", "nu",
    "pe", "pentru", "poti", "sa", "sai", "si", "stiu", "sunt", "tau", "ta", "tine", "toata", "tot", "tu", "unde",
    "vei", "vezi", "vrea", "vreau", "vrei",
];

/// Markers that Spanish, Italian, French and others don't share: a song needs a few to count.
const TELLING: &[&str] = &[
    "acum", "aici", "asta", "cand", "cine", "daca", "doar", "dragoste", "esti", "fara", "imi", "inca", "intr", "isi",
    "iti", "iubire", "iubit", "mai", "meu", "mereu", "mult", "foarte", "repede", "nimic", "nostru", "nu", "pentru", "poti", "stiu", "sunt", "tau",
    "toata", "unde", "vezi", "vreau", "vrei",
];
/// How many different telling words a song without diacritics needs.
const ENOUGH: usize = 3;

/// Words that make a line English when they outnumber its Romanian ones.
const ENGLISH: &[&str] = &[
    "the", "and", "you", "i", "is", "it", "my", "to", "of", "we", "your", "that", "this", "be", "for", "with", "what",
    "don't", "i'm", "it's", "love", "yeah", "baby", "oh", "so", "all", "not", "but", "like", "know",
];

/// Spellings that lost their diacritics and can only have meant one word worth singing.
const RESTORED: &[(&str, &str)] = &[
    ("si", "și"), ("sa", "să"), ("ma", "mă"), ("ti", "ți"), ("isi", "își"), ("esti", "ești"), ("stiu", "știu"),
    ("fara", "fără"), ("pana", "până"), ("cand", "când"), ("in", "în"), ("imi", "îmi"), ("iti", "îți"),
    ("daca", "dacă"), ("inca", "încă"), ("asa", "așa"), ("tau", "tău"), ("cat", "cât"), ("intr", "într"),
    ("sai", "săi"), ("vad", "văd"), ("dupa", "după"), ("cateva", "câteva"), ("maine", "mâine"), ("paine", "pâine"),
];

/// Lower case, the old cedilla letters made comma letters, only letters left.
fn clean(word: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    word.nfc()
        .collect::<String>()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphabetic())
        .map(|c| match c {
            'ş' => 'ș',
            'ţ' => 'ț',
            c => c,
        })
        .collect()
}

fn bare(word: &str) -> String {
    word.chars()
        .map(|c| match c {
            'ă' | 'â' => 'a',
            'î' => 'i',
            'ș' => 's',
            'ț' => 't',
            c => c,
        })
        .collect()
}

/// The words of a line, hyphenated ones ("mi-a", "pula-n") split for counting.
fn parts(line: &[String]) -> impl Iterator<Item = String> + '_ {
    line.iter().flat_map(|w| w.split(['-', '‐', '–'])).map(clean).filter(|w| !w.is_empty())
}

/// ă, ș and ț are in no other language the model or the dictionary reads.
fn has_own_letters(word: &str) -> bool {
    word.contains(['ă', 'ș', 'ț'])
}

/// Which lines of a song to read as Romanian. A song with too little of it has none.
pub fn lines<'a>(lyrics: impl Iterator<Item = &'a [String]> + Clone) -> Vec<bool> {
    let mut telling = std::collections::HashSet::new();
    let mut own_letters = 0;
    for word in lyrics.clone().flat_map(parts) {
        if has_own_letters(&word) {
            own_letters += 1;
        }
        let word = bare(&word);
        if TELLING.contains(&word.as_str()) {
            telling.insert(word);
        }
    }
    if own_letters < 2 && telling.len() < ENOUGH {
        return lyrics.map(|_| false).collect();
    }
    // Lines that say neither way ("Ah ah", a name) go with the rest of the song.
    let verdicts: Vec<Option<bool>> = lyrics
        .map(|line| {
            let (mut romanian, mut english) = (0, 0);
            for word in line.iter().flat_map(|w| w.split(['-', '‐', '–'])) {
                let plain = word.to_lowercase().replace('’', "'");
                if ENGLISH.contains(&plain.trim_matches(|c: char| !c.is_alphabetic())) {
                    english += 1;
                    continue;
                }
                let word = clean(word);
                if has_own_letters(&word) || MARKERS.contains(&bare(&word).as_str()) || word.contains(['â', 'î']) {
                    romanian += 1;
                }
            }
            (romanian != english).then_some(romanian > english)
        })
        .collect();
    let yes = verdicts.iter().filter(|v| **v == Some(true)).count();
    let no = verdicts.iter().filter(|v| **v == Some(false)).count();
    verdicts.into_iter().map(|v| v.unwrap_or(yes >= no)).collect()
}

/// Whether a word inside a Romanian line is plainly an English one.
fn borrowed(word: &str) -> bool {
    if has_own_letters(word) || word.contains(['â', 'î']) {
        return false;
    }
    ENGLISH.contains(&word) && word != "i"
        || ["w", "th", "sh", "ee", "oo", "ck"].iter().any(|s| word.contains(s))
        || word.len() > 4 && word.ends_with("ing")
}

fn vowel(c: char) -> bool {
    matches!(c, 'a' | 'ă' | 'â' | 'î' | 'e' | 'i' | 'o' | 'u')
}

/// One word without hyphens, as phones named the way the model's list names them.
fn word_phones(word: &str, out: &mut Vec<&'static str>) {
    // Pronouns and forms of "a fi" start with a y sound that isn't written.
    let y_first = matches!(word, "eu" | "el" | "ea" | "ei" | "ele" | "este" | "e" | "eram" | "erai" | "era" | "erau");
    let restored = RESTORED.iter().find(|(from, _)| *from == word).map_or(word, |(_, to)| *to);
    let w: Vec<char> = restored.chars().collect();
    let at = |i: usize| w.get(i).copied().unwrap_or(' ');
    let other_vowel = |i: usize| w[..i].iter().any(|&c| vowel(c));
    if y_first {
        out.push("en/y");
    }
    let mut i = 0;
    while i < w.len() {
        let (c, next, after) = (w[i], at(i + 1), at(i + 2));
        let mut used = 1;
        match c {
            'a' => out.push("ja/a"),
            'ă' => out.push("en/ax"),
            // The central vowel none of the three languages has.
            'â' | 'î' => out.push("en/ih"),
            'e' => out.push("ja/e"),
            'o' => out.push("ja/o"),
            // "copii" ends in one long i.
            'i' if next == 'i' && i + 2 == w.len() => {
                out.push("ja/i");
                used = 2;
            }
            // Beside another vowel, or barely said at the end of a word: a glide.
            'i' if i > 0 && vowel(at(i - 1)) || vowel(next) && !matches!(at(i.wrapping_sub(1)), 'r' | 'l') && i > 0 => {
                out.push("en/y")
            }
            'i' if i == 0 && vowel(next) => out.push("en/y"),
            'i' if i + 1 == w.len() && other_vowel(i) => out.push("en/y"),
            'i' => out.push("ja/i"),
            // After a glide the u is the full vowel: "iubire".
            'u' if i > 0 && vowel(at(i - 1)) && out.last() != Some(&"en/y") || vowel(next) && i == 0 => out.push("en/w"),
            'u' => out.push("ja/u"),
            'c' | 'g' => {
                let (soft, hard) = if c == 'c' { ("en/ch", "en/k") } else { ("en/jh", "en/g") };
                match next {
                    // "che", "ghi": the h only keeps the letter hard.
                    'h' if matches!(after, 'e' | 'i') => {
                        out.push(hard);
                        used = 2;
                    }
                    'e' | 'i' => {
                        out.push(soft);
                        // "cea", "ciu", and a final "-ci": the e or i only softens.
                        let silent = vowel(after) && matches!(after, 'a' | 'o' | 'u')
                            || next == 'i' && i + 2 == w.len() && other_vowel(i);
                        if silent {
                            used = 2;
                        }
                    }
                    _ => out.push(hard),
                }
            }
            'b' => out.push("en/b"),
            'd' => out.push("en/d"),
            'f' => out.push("en/f"),
            'h' => out.push("en/hh"),
            'j' => out.push("en/zh"),
            'k' | 'q' => out.push("en/k"),
            'l' => out.push("en/l"),
            'm' => out.push("en/m"),
            'n' => out.push("en/n"),
            'p' => out.push("en/p"),
            'r' => out.push("ja/r"),
            's' => out.push("en/s"),
            'ș' => out.push("en/sh"),
            't' => out.push("en/t"),
            'ț' => out.push("ja/ts"),
            'v' => out.push("en/v"),
            'w' => out.push("en/w"),
            'x' => out.extend(["en/k", "en/s"]),
            'y' => out.push("en/y"),
            'z' => out.push("en/z"),
            _ => {}
        }
        // Doubled consonants are said once.
        if !vowel(c) && used == 1 && next == c && !matches!(c, 'c') {
            used = 2;
        }
        i += used;
    }
}

const NUMBERS: [&str; 11] = ["zero", "unu", "doi", "trei", "patru", "cinci", "șase", "șapte", "opt", "nouă", "zece"];

/// The phones of a word in a Romanian line, or None to read it as English:
/// borrowed words, larger numbers and punctuation.
pub fn phones(word: &str) -> Option<Vec<&'static str>> {
    // "mi-a" and "într-un" are each said in one breath.
    let mut joined = clean(word);
    if word.chars().any(|c| c.is_ascii_digit()) {
        let digits = word.trim_matches(|c: char| !c.is_alphanumeric());
        joined = digits.parse::<usize>().ok().and_then(|n| NUMBERS.get(n))?.to_string();
    }
    if joined.is_empty() || borrowed(&joined) || joined.chars().any(|c| !c.is_ascii_lowercase() && !"ăâîșț".contains(c)) {
        return None;
    }
    let mut out = vec![];
    word_phones(&joined, &mut out);
    (!out.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(word: &str) -> String {
        phones(word).unwrap().iter().map(|p| p.split_once('/').unwrap().1).collect::<Vec<_>>().join(" ")
    }

    fn song(lines_of: &[&str]) -> Vec<bool> {
        let split: Vec<Vec<String>> = lines_of.iter().map(|l| l.split_whitespace().map(String::from).collect()).collect();
        lines(split.iter().map(Vec::as_slice))
    }

    #[test]
    fn says_words_by_their_spelling() {
        for (word, phones) in [
            ("și", "sh i"),
            ("Si", "sh i"),
            ("ţară", "ts a r ax"),
            ("cer", "ch e r"),
            ("chiar", "k y a r"),
            ("gheață", "g e a ts ax"),
            ("ceai", "ch a y"),
            ("faci", "f a ch"),
            ("mori", "m o r y"),
            ("zi", "z i"),
            ("copii", "k o p i"),
            ("eu", "y e w"),
            ("mi-a", "m y a"),
            ("Ce-am", "ch a m"),
            ("iubire", "y u b i r e"),
            ("înainte", "ih n a y n t e"),
            ("2", "d o y"),
        ] {
            assert_eq!(said(word), phones, "{word}");
        }
    }

    #[test]
    fn leaves_english_words_and_numbers_to_the_dictionary() {
        for word in ["weekend", "the", "shot", "1999", "..."] {
            assert_eq!(phones(word), None, "{word}");
        }
    }

    #[test]
    fn finds_romanian_lines_with_and_without_diacritics() {
        assert_eq!(song(&["Ah ah apa de izvor", "Mai repede ca mor", "Mai repede ca nu mai pot"]), [true; 3]);
        assert_eq!(song(&["O dulce melancolie", "Ce ne-a rămas acum", "Și timpul a trecut"]), [true; 3]);
        assert_eq!(
            song(&["Nu mai vreau să știu", "I love you baby and you know it", "Sunt doar al tău"]),
            [true, false, true]
        );
    }

    #[test]
    fn leaves_other_songs_alone() {
        assert_eq!(song(&["I want to know what love is", "Ma baby, so la la"]), [false; 2]);
        assert_eq!(song(&["Que si, que no, la vida es de tu mano", "Como la luna sobre el mar"]), [false; 2]);
        assert_eq!(song(&["Nie jestes nim", "Ja nie wiem co to jest"]), [false; 2]);
    }
}
