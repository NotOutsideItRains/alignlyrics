//! HubertFA's forced-alignment decoder: the best path of a known phone sequence
//! through the model's per-frame scores. Follows Composer's port step for step,
//! including where it rounds to f32.

const SILENCE: usize = 0;
const EPS: f64 = 1e-6;

/// A soft hint that the line starts between two frames; each frame outside costs `cost`.
#[derive(Clone, Copy)]
pub struct Hint {
    pub from: f64,
    pub to: f64,
    pub cost: f64,
}

/// The model's per-frame "this is the line" scores, as a soft gate.
pub struct Gate<'a> {
    pub logits: &'a [f32],
    pub weight: f64,
    pub clip: f64,
}

/// The line's own part of a sequence that also holds its neighbours' words.
pub struct Own<'a> {
    pub first: usize,
    pub last: usize,
    pub hint: Option<Hint>,
    pub gate: Option<Gate<'a>>,
}

pub struct Input<'a> {
    /// Laid out [vocab, frames].
    pub frame_logits: &'a [f32],
    pub edge_logits: &'a [f32],
    pub vocab: usize,
    pub frames: usize,
    pub samples: usize,
    pub sample_rate: f64,
    pub hop: usize,
    pub phones: &'a [usize],
    pub own: Option<Own<'a>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhoneInterval {
    /// Index into `Input::phones`.
    pub index: usize,
    pub begin: f64,
    pub end: f64,
}

fn log_sigmoid(x: f64) -> f64 {
    -((-x).max(0.0) + (-x.abs()).exp().ln_1p())
}

/// Log-probability of each sequence phone per frame, [sequence, t], hiding phones not in the sequence.
fn sequence_log_probs(input: &Input, t_len: usize) -> Vec<f32> {
    let mut allowed: Vec<usize> = input.phones.to_vec();
    allowed.push(SILENCE);
    allowed.sort_unstable();
    allowed.dedup();
    let mut out = vec![0f32; input.phones.len() * t_len];
    for t in 0..t_len {
        let at = |v: usize| input.frame_logits[v * input.frames + t] as f64;
        let max = allowed.iter().map(|&v| at(v)).fold(f64::NEG_INFINITY, f64::max);
        let sum: f64 = allowed.iter().map(|&v| (at(v) - max).exp()).sum();
        let log_sum = max + sum.ln();
        for (s, &id) in input.phones.iter().enumerate() {
            out[s * t_len + t] = (at(id) - log_sum) as f32;
        }
    }
    if let Some(own) = &input.own {
        add_bias(&mut out, own, input.phones.len(), t_len);
    }
    out
}

fn add_bias(log_probs: &mut [f32], own: &Own, s_len: usize, t_len: usize) {
    let frame = |x: f64| x.trunc().clamp(0.0, t_len as f64) as usize;
    let hint = own.hint.map(|h| (frame(h.from), frame(h.to), h.cost));
    for t in 0..t_len {
        let (inside, outside) = own.gate.as_ref().map_or((0f32, 0f32), |g| {
            let z = (g.logits[t] as f64).clamp(-g.clip, g.clip);
            ((g.weight * log_sigmoid(z)) as f32, (g.weight * log_sigmoid(-z)) as f32)
        });
        for s in 0..s_len {
            let mut bias = if (own.first..=own.last).contains(&s) { inside } else { outside };
            if let Some((from, to, cost)) = hint {
                // Started before the hint's first frame, or not started from its last on.
                if if s >= own.first { t < from } else { t >= to } {
                    bias = (bias as f64 - cost) as f32;
                }
            }
            log_probs[s * t_len + t] += bias;
        }
    }
}

/// The states visited and the frame each starts on. Each frame stays, advances one phone, or skips one silence.
fn viterbi(lp: &[f32], edge: &[f32], phones: &[usize], t_len: usize, own: Option<&Own>) -> Option<Vec<(usize, usize)>> {
    let s_len = phones.len();
    let at = |s: usize, t: usize| s * t_len + t;
    let mut dp = vec![f32::NEG_INFINITY; s_len * t_len];
    let mut back = vec![-1i8; s_len * t_len];
    let mut curr = vec![f64::NEG_INFINITY; s_len];
    let mut next = vec![0f64; s_len];

    let start_to = own.map_or(usize::from(phones[0] == SILENCE && s_len > 1), |o| o.first);
    for s in 0..=start_to.min(s_len - 1) {
        dp[at(s, 0)] = lp[at(s, 0)];
        curr[s] = lp[at(s, 0)] as f64;
    }
    let skip = if s_len >= 2 { 2 } else { 1 };
    let can_skip = |s: usize| {
        let over = (s + 1 - skip).min(s_len - 1);
        over >= s_len - 1 || phones[over] == SILENCE
    };
    let weight = t_len as f64 / s_len as f64;

    for t in 1..t_len {
        let edge_log = ((edge[t] as f64 + EPS) as f32 as f64).ln() as f32;
        let stay_log = (((1.0 - edge[t]) as f64 + EPS) as f32 as f64).ln() as f32;
        for s in 0..s_len {
            let p = lp[at(s, t)];
            let mut best = dp[at(s, t - 1)] + p + stay_log;
            let mut step = 0i8;
            let from = |f: usize| ((dp[at(f, t - 1)] + lp[at(f, t)] + edge_log) as f64 + curr[f] * weight) as f32;
            if s >= 1 {
                let advance = from(s - 1);
                if advance > best {
                    (best, step) = (advance, 1);
                }
            }
            if s >= skip && can_skip(s) {
                let jump = from(s - skip);
                if jump > best {
                    (best, step) = (jump, 2);
                }
            }
            dp[at(s, t)] = best;
            back[at(s, t)] = step;
            next[s] = match (phones[s] == SILENCE, step) {
                (true, _) => 0.0,
                (_, 0) => curr[s].max(p as f64),
                _ => p as f64,
            };
        }
        curr.copy_from_slice(&next);
    }

    let end = |s: usize| dp[at(s, t_len - 1)];
    let mut s = s_len - 1;
    if s_len > 1 && end(s_len - 2) > end(s_len - 1) && phones[s_len - 1] == SILENCE {
        s = s_len - 2;
    }
    if let Some(o) = own.filter(|o| o.last + 2 < s_len) {
        s = o.last;
        for k in o.last + 1..s_len {
            if end(k) > end(s) {
                s = k;
            }
        }
    }
    if !end(s).is_finite() {
        return None;
    }
    let mut path = vec![];
    for t in (0..t_len).rev() {
        let step = back[at(s, t)];
        if step < 0 && t != 0 {
            return None;
        }
        if step != 0 {
            path.push((s, t));
            if step > 0 {
                s -= step as usize;
            }
        }
    }
    path.reverse();
    Some(path)
}

/// Phone intervals in seconds from the window's start, or None when no path fits.
pub fn decode(input: &Input) -> Option<Vec<PhoneInterval>> {
    let t_len = (input.samples / input.hop).min(input.frames);
    if input.phones.is_empty() || t_len == 0 {
        return None;
    }
    let lp = sequence_log_probs(input, t_len);
    let pred: Vec<f32> =
        input.edge_logits[..t_len].iter().map(|&x| (1.0 / (1.0 + (-x as f64).exp())) as f32).collect();
    let edge: Vec<f32> = (0..t_len)
        .map(|t| (pred[t] as f64 + if t > 0 { pred[t - 1] as f64 } else { 0.0 }).clamp(0.0, 1.0) as f32)
        .collect();
    let path = viterbi(&lp, &edge, input.phones, t_len, input.own.as_ref())?;

    let frame = input.hop as f64 / input.sample_rate;
    // Each boundary moves up to half a frame toward where the edge score changes fastest.
    let mut times: Vec<f64> = path
        .iter()
        .map(|&(_, t)| {
            let diff = if t + 1 < t_len { (pred[t + 1] - pred[t]) as f64 } else { 0.0 };
            (frame * (t as f64 + (diff / 2.0).clamp(-0.5, 0.5))).max(0.0)
        })
        .collect();
    times.push(frame * t_len as f64);
    Some(
        path.iter()
            .enumerate()
            .map(|(i, &(index, _))| PhoneInterval { index, begin: times[i], end: times[i + 1] })
            .collect(),
    )
}
