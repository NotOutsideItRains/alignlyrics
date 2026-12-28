//! How far apart the line and word times of two enhanced LRC files are: `compare <a> <b>`
use alignlyrics::lrc::parse_enhanced;

fn main() {
    let read = |n| parse_enhanced(&std::fs::read_to_string(std::env::args().nth(n).expect("pass two files")).unwrap());
    let (a, b) = (read(1), read(2));
    assert_eq!(a.len(), b.len(), "the files have different numbers of lines");
    let report = |name: &str, mut off: Vec<f64>| {
        off.sort_by(f64::total_cmp);
        let within = |s: f64| 100 * off.iter().filter(|&&x| x <= s + 1e-6).count() / off.len();
        println!(
            "{name}: {} compared, median {:.2} s, within 0.1 s {}%, 0.3 s {}%, 1 s {}%, largest {:.2} s",
            off.len(), off[off.len() / 2], within(0.1), within(0.3), within(1.0), off[off.len() - 1]
        );
    };
    report("Line starts", a.iter().zip(&b).map(|(a, b)| (a[0].begin - b[0].begin).abs()).collect());
    let words = a.iter().zip(&b).flat_map(|(a, b)| a.iter().zip(b));
    report("Word starts", words.map(|(a, b)| (a.begin - b.begin).abs()).collect());
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        if (a[0].begin - b[0].begin).abs() > 0.5 {
            println!("  line {}: {:.2} and {:.2}", i + 1, a[0].begin, b[0].begin);
        }
    }
}
