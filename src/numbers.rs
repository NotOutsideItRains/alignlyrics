//! Written numbers as the English words sung for them.

const SMALL: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["-", "-", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];
const MAX_SPELLED_DIGITS: usize = 6;

enum Piece {
    Digits(String),
    Letters(String),
}

fn below_hundred(n: usize) -> Vec<String> {
    if n < 20 {
        return vec![SMALL[n].into()];
    }
    let mut out = vec![TENS[n / 10].to_string()];
    if n % 10 != 0 {
        out.push(SMALL[n % 10].into());
    }
    out
}

fn below_thousand(n: usize) -> Vec<String> {
    let (hundreds, rest) = (n / 100, n % 100);
    let mut out = vec![];
    if hundreds > 0 {
        out.extend([SMALL[hundreds].to_string(), "hundred".into()]);
    }
    if rest > 0 || hundreds == 0 {
        out.extend(below_hundred(rest));
    }
    out
}

fn cardinal(n: usize) -> Vec<String> {
    let (thousands, rest) = (n / 1000, n % 1000);
    let mut out = vec![];
    if thousands > 0 {
        out.extend(below_thousand(thousands));
        out.push("thousand".into());
    }
    if rest > 0 || thousands == 0 {
        out.extend(below_thousand(rest));
    }
    out
}

/// A year said in pairs; 2000 to 2009 are "two thousand five".
fn year(n: usize) -> Option<Vec<String>> {
    if !(1100..=2099).contains(&n) || (2000..2010).contains(&n) {
        return None;
    }
    let mut out = below_hundred(n / 100);
    match n % 100 {
        0 => out.push("hundred".into()),
        rest => {
            if rest < 10 {
                out.push("oh".into());
            }
            out.extend(below_hundred(rest));
        }
    }
    Some(out)
}

fn change_last(mut words: Vec<String>, change: impl Fn(&str) -> String) -> Vec<String> {
    if let Some(last) = words.last_mut() {
        *last = change(last);
    }
    words
}

fn ordinal(word: &str) -> String {
    match word {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        w => match w.strip_suffix('y') {
            Some(stem) => format!("{stem}ieth"),
            None => format!("{w}th"),
        },
    }
}

fn plural(word: &str) -> String {
    if let Some(stem) = word.strip_suffix('y') {
        format!("{stem}ies")
    } else if word.ends_with('x') {
        format!("{word}es")
    } else {
        format!("{word}s")
    }
}

fn pieces(text: &str) -> Vec<Piece> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: usize| chars.get(i).is_some_and(|c| c.is_ascii_digit());
    let mut out = vec![];
    let mut i = 0;
    while i < chars.len() {
        if digit(i) {
            let start = i;
            while digit(i) {
                i += 1;
            }
            let mut digits: String = chars[start..i].iter().collect();
            // Thousands groups: "1,000", "10.000".
            if digits.len() <= 3 {
                while matches!(chars.get(i), Some(',' | '.'))
                    && (1..=3).all(|k| digit(i + k))
                    && !digit(i + 4)
                {
                    digits.extend(&chars[i + 1..i + 4]);
                    i += 4;
                }
            }
            out.push(Piece::Digits(digits));
        } else if chars[i].is_alphabetic() || chars[i] == '\'' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphabetic() || chars[i] == '\'') {
                i += 1;
            }
            let letters: String = chars[start..i].iter().collect();
            if letters.chars().any(char::is_alphabetic) {
                out.push(Piece::Letters(letters));
            }
        } else {
            i += 1;
        }
    }
    out
}

/// The words sung for `text`, or None when it holds no digits.
pub fn spoken(text: &str) -> Option<Vec<String>> {
    let found = pieces(text);
    if !found.iter().any(|p| matches!(p, Piece::Digits(_))) {
        return None;
    }
    let mut out = vec![];
    let mut i = 0;
    while i < found.len() {
        match &found[i] {
            Piece::Letters(letters) => out.push(letters.clone()),
            Piece::Digits(digits) => {
                let ending = match found.get(i + 1) {
                    Some(Piece::Letters(l)) => l.to_lowercase(),
                    _ => String::new(),
                };
                if (digits.len() > 1 && digits.starts_with('0')) || digits.len() > MAX_SPELLED_DIGITS {
                    out.extend(digits.bytes().map(|d| match d {
                        b'0' => "oh".to_string(),
                        d => SMALL[(d - b'0') as usize].to_string(),
                    }));
                } else {
                    let n: usize = digits.parse().unwrap_or(0);
                    if matches!(ending.as_str(), "st" | "nd" | "rd" | "th") {
                        out.extend(change_last(cardinal(n), ordinal));
                        i += 1;
                    } else {
                        let words = if digits.len() == 4 { year(n) } else { None }.unwrap_or_else(|| cardinal(n));
                        if matches!(ending.as_str(), "s" | "'s") && n % 10 == 0 {
                            out.extend(change_last(words, plural));
                            i += 1;
                        } else {
                            out.extend(words);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    Some(out)
}
