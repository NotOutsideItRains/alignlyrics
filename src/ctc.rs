//! CTC Viterbi: where each of a long run of phones is sung, from audio alone.
//! Ported from Composer. Ties go to staying, then advancing, then skipping.

/// Log-probabilities laid out [frames, classes]; class 0 is the blank.
pub struct Emissions {
    pub log_probs: Vec<f32>,
    pub classes: usize,
}

const MOST_CELLS: usize = 1 << 31;

/// Each token's first frame and the frame after its last, or None when they can't fit.
pub fn align(emissions: &Emissions, tokens: &[usize]) -> Option<Vec<(usize, usize)>> {
    const UNREACHED: f64 = -1e30;
    let classes = emissions.classes;
    let frames = emissions.log_probs.len() / classes;
    if tokens.is_empty() || frames == 0 {
        return None;
    }
    // A blank before, between and after the tokens; the one between two different tokens may be skipped.
    let states = 2 * tokens.len() + 1;
    // The table below takes a quarter of this many bytes. A long, wordy song needs well under half.
    if frames.saturating_mul(states) > MOST_CELLS {
        return None;
    }
    let class = |s: usize| if s % 2 == 1 { tokens[s / 2] } else { 0 };
    let can_skip = |s: usize| s % 2 == 1 && s > 1 && tokens[s / 2] != tokens[s / 2 - 1];
    // Two bits a state and frame.
    let mut back = vec![0u8; (frames * states).div_ceil(4)];
    let mut score = vec![UNREACHED; states];
    score[0] = emissions.log_probs[0] as f64;
    score[1] = emissions.log_probs[class(1)] as f64;
    for t in 1..frames {
        let row = &emissions.log_probs[t * classes..][..classes];
        // Descending keeps the states below at their old values.
        for s in (0..=(states - 1).min(2 * t + 1)).rev() {
            let (mut best, mut step) = (score[s], 0u8);
            if s > 0 && score[s - 1] > best {
                (best, step) = (score[s - 1], 1);
            }
            if can_skip(s) && score[s - 2] > best {
                (best, step) = (score[s - 2], 2);
            }
            score[s] = best + row[class(s)] as f64;
            let i = t * states + s;
            back[i / 4] |= step << (i % 4 * 2);
        }
    }
    let mut s = if score[states - 1] >= score[states - 2] { states - 1 } else { states - 2 };
    if score[s] <= UNREACHED / 2.0 {
        return None;
    }
    let mut spans = vec![(0, 0); tokens.len()];
    for t in (0..frames).rev() {
        if s % 2 == 1 {
            let span = &mut spans[s / 2];
            if span.1 == 0 {
                span.1 = t + 1;
            }
            span.0 = t;
        }
        let i = t * states + s;
        s -= (back[i / 4] >> (i % 4 * 2) & 3) as usize;
    }
    Some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn emissions(sung: &[usize]) -> Emissions {
        let log_probs = sung.iter().flat_map(|&c| (0..3).map(move |k| if k == c { -0.1 } else { -5.0 })).collect();
        Emissions { log_probs, classes: 3 }
    }

    #[test]
    fn finds_tokens_between_blanks() {
        let e = emissions(&[0, 0, 1, 1, 0, 1, 2, 2, 0]);
        assert_eq!(align(&e, &[1, 1, 2]), Some(vec![(2, 4), (5, 6), (6, 8)]));
    }

    #[test]
    fn refuses_more_tokens_than_fit() {
        // Two of the same token need a blank between them.
        assert_eq!(align(&emissions(&[1, 1]), &[1, 1]), None);
        assert_eq!(align(&emissions(&[1, 2]), &[1, 2]), Some(vec![(0, 1), (1, 2)]));
    }
}
