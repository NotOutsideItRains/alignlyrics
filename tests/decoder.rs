//! Composer's reference cases, whose expected times come from HubertFA's Python decoder.
use alignlyrics::decoder::{decode, Gate, Hint, Input, Own};
use serde_json::Value;

const VOCAB: usize = 8;
const FRAMES: usize = 240;

fn lists(v: &Value) -> Vec<Vec<usize>> {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn matches_the_reference_decoder() {
    let cases: Vec<Value> = serde_json::from_str(include_str!("decoder_cases.json")).unwrap();
    assert_eq!(cases.len(), 13);
    for (n, c) in cases.iter().enumerate() {
        let (amp, seed) = (c["amp"].as_f64().unwrap(), c["seed"].as_f64().unwrap());
        let mut frame_logits = vec![0f32; VOCAB * FRAMES];
        for v in 0..VOCAB {
            for t in 0..FRAMES {
                frame_logits[v * FRAMES + t] =
                    (amp * (v as f64 * 12.9898 + t as f64 * 78.233 + seed * 3.7).sin()) as f32;
            }
        }
        let mut edge_logits = vec![-4f32; FRAMES];
        let mut free = [true; FRAMES];
        for seg in lists(&c["segs"]) {
            let (phone, a, b) = (seg[0], seg[1], seg[2]);
            for t in a..b {
                frame_logits[phone * FRAMES + t] += 6.0;
                free[t] = false;
            }
            edge_logits[a] += 8.0;
            if b < FRAMES {
                edge_logits[b] += 8.0;
            }
        }
        for t in (0..FRAMES).filter(|&t| free[t]) {
            frame_logits[t] += 4.0;
        }
        let (mut phones, mut mine) = (vec![0], vec![]);
        for part in ["before", "own", "after"] {
            for word in lists(&c[part]) {
                for phone in word {
                    if part == "own" {
                        mine.push(phones.len());
                    }
                    phones.push(phone);
                }
                phones.push(0);
            }
        }
        let gate: Option<Vec<f64>> = serde_json::from_value(c["gate"].clone()).unwrap();
        let line: Vec<f32> = gate.iter().flat_map(|g| {
            let (from, to) = (g[0], g[1]);
            (0..FRAMES).map(move |t| {
                let t = t as f64;
                ((if t >= from && t < to { 4.0 } else { -4.0 }) + (0.37 * t + from).sin()) as f32
            })
        }).collect();
        let own = Own {
            first: mine[0],
            last: *mine.last().unwrap(),
            hint: c["tap"].as_f64().map(|t| Hint { from: t - 45.0, to: t + 15.0, cost: 0.5 }),
            gate: gate.as_ref().map(|g| Gate { logits: &line, weight: g[2], clip: g[3] }),
        };
        let found = decode(&Input {
            frame_logits: &frame_logits,
            edge_logits: &edge_logits,
            vocab: VOCAB,
            frames: FRAMES,
            samples: FRAMES * 441,
            sample_rate: 44100.0,
            hop: 441,
            phones: &phones,
            own: Some(own),
        })
        .unwrap();
        let round = |x: f64| (x * 1e4).round() / 1e4;
        let spans: Vec<[f64; 2]> =
            found.iter().filter(|p| mine.contains(&p.index)).map(|p| [round(p.begin), round(p.end)]).collect();
        let expected: Vec<[f64; 2]> = serde_json::from_value(c["spans"].clone()).unwrap();
        assert_eq!(spans, expected, "case {n}");
    }
}
