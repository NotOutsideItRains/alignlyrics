//! Prints how each word on stdin is read: `phones <dictionary> < words.txt`
use alignlyrics::lexicon::{Dictionary, Lookup};

fn main() {
    let path = std::env::args().nth(1).expect("pass the dictionary");
    let dictionary = Dictionary::parse(&std::fs::read_to_string(path).unwrap());
    for word in std::io::stdin().lines().map(Result::unwrap) {
        let (kind, phones) = match dictionary.lookup(&word) {
            Lookup::Phones(p) => ("phones", p),
            Lookup::Guessed(p) => ("guessed", p),
            Lookup::Silent => ("silent", vec![]),
            Lookup::Unknown => ("unknown", vec![]),
        };
        println!("{word}\t{kind}\t{}", phones.join(" "));
    }
}
