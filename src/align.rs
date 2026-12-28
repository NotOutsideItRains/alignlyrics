//! Word timing with the HubertFA model: each line is aligned once, among its
//! neighbours' words, in a window that starts well before its rough begin.
use crate::audio::SAMPLE_RATE;
use crate::ctc;
use crate::decoder::{decode, Gate, Hint, Input, Own};
use crate::lexicon::{Dictionary, Lookup};
use crate::lrc::{Line, Word};
use crate::romanian;
use anyhow::{anyhow, Context, Result};
use crate::gpu::Card;
use ort::{environment::Environment, session::{Session, SessionOutputs}, value::Tensor};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::OnceLock;

const HOP: usize = 441;
const VOCAB_SIZE: usize = 144;
const TEXT_SEP: i64 = VOCAB_SIZE as i64 + 2;
const TEXT_MAX: usize = 128;
const CONTEXT_MAX: usize = 48;
const LEAD_IN: f64 = 0.6;
const SEARCH_LEAD_IN: f64 = 2.5;
const SEARCH_TAIL: f64 = 0.3;
/// Past the next line's begin, which may be early too.
const NEXT_LINE_TAIL: f64 = 2.0;
const MAX_WINDOW: f64 = 15.0;
/// Finding lines in a whole song: 15 s pieces, whose edges are left to the pieces beside them.
const PIECE_FRAMES: usize = 1500;
const PIECE_EDGE: usize = 250;
const NO_TAP: f32 = -1000.0;
/// A longer pause than this after a line ends it before the next one begins.
const LINE_PAUSE: f64 = 1.0;
const MIN_WORD: f64 = 0.01;
/// Shorter gaps between words are a flicker, not a pause.
const MAX_CLOSED_GAP: f64 = 0.1;
/// Graphics cards with this much memory or less run models the frugal way.
#[cfg(windows)]
const SMALL_CARD_GB: u64 = 6;

/// Opens a model to run on the processor.
pub fn open(model: &Path) -> Result<Session> {
    open_on(model, None)
}

/// Opens a model to run on `card`, or on the processor without one.
pub fn open_on(model: &Path, #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))] card: Option<&Card>) -> Result<Session> {
    // ONNX Runtime allows one environment per process.
    static ENVIRONMENT: OnceLock<Environment> = OnceLock::new();
    let build = || -> ort::Result<Session> {
        let environment = match ENVIRONMENT.get() {
            Some(environment) => environment,
            None => {
                let made = ort::init().build()?;
                ENVIRONMENT.get_or_init(|| made)
            }
        };
        #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_mut))]
        let mut builder = Session::builder(environment)?;
        #[cfg(windows)]
        if let Some(card) = card {
            // DirectML needs both of these off.
            builder = builder
                .with_execution_providers([ort::ep::DirectML::default().with_device_id(card.index).build().error_on_failure()])?
                .with_memory_pattern(false)?
                .with_parallel_execution(false)?;
            // A small card runs out of memory with the model fused into one piece and what it freed
            // held on to. Running it step by step is slower, and fits in much less.
            if card.memory_gb <= SMALL_CARD_GB {
                builder = builder
                    .with_config_entry("ep.dml.disable_graph_fusion", "1")?
                    .with_config_entry("ep.dml.disable_memory_arena", "1")?;
                crate::say!("Using less graphics memory, as this card has {} GB", card.memory_gb);
            }
        }
        #[cfg(target_os = "linux")]
        if card.is_some() {
            use ort::ep::webgpu::DawnBackendType;
            builder = builder.with_execution_providers([ort::ep::WebGPU::default().with_dawn_backend_type(DawnBackendType::Vulkan).build().error_on_failure()])?;
        }
        builder.commit_from_file(model)
    };
    build().with_context(|| format!("Could not open the model {}", model.display()))
}

/// One word's phone ids; empty for punctuation.
type Unit = Vec<usize>;

pub struct Aligned {
    pub words: Vec<Word>,
    /// Words read from their spelling, whose timing is worth a check.
    pub guessed: Vec<String>,
    /// Why the line was split evenly instead of aligned.
    pub fallback: Option<String>,
}

struct Reading {
    units: Vec<Unit>,
    guessed: Vec<String>,
    unknown: Vec<String>,
}

pub struct Aligner {
    session: Session,
    dictionary: Dictionary,
    vocab: HashMap<String, usize>,
}

#[derive(Clone, Copy)]
struct Window {
    begin: f64,
    end: f64,
}

/// SP, word 1's phones, SP, word 2's phones, ... SP, and the word each position belongs to.
fn sequence(units: &[&Unit]) -> (Vec<usize>, Vec<Option<usize>>) {
    let (mut ids, mut unit_of) = (vec![0], vec![None]);
    for (u, unit) in units.iter().enumerate().filter(|(_, unit)| !unit.is_empty()) {
        for &id in unit.iter() {
            ids.push(id);
            unit_of.push(Some(u));
        }
        ids.push(0);
        unit_of.push(None);
    }
    (ids, unit_of)
}

/// The whole words nearest the line that hold at most CONTEXT_MAX phones.
fn nearest<'a>(units: impl Iterator<Item = &'a Unit>) -> Vec<&'a Unit> {
    let mut total = 0;
    units
        .filter(|u| !u.is_empty())
        .take_while(|u| {
            total += u.len();
            total <= CONTEXT_MAX
        })
        .collect()
}

fn window(line: &Line, end: f64, duration: f64) -> Window {
    let next_line = line.end.is_some() && !line.own_end;
    let tail = if next_line { NEXT_LINE_TAIL } else { SEARCH_TAIL };
    let begin = (line.begin - SEARCH_LEAD_IN).max(0.0);
    let wide = Window { begin, end: duration.min(end + tail).min(begin + MAX_WINDOW).max(begin) };
    // A long line gives lead-in back to keep its end in view.
    let needed = duration.min(end + if next_line { 0.0 } else { SEARCH_TAIL });
    if needed <= wide.end || needed - (line.begin - LEAD_IN).max(0.0) > MAX_WINDOW {
        return wide;
    }
    Window { begin: needed - MAX_WINDOW, end: needed }
}

/// Ordered, non-overlapping times inside the window, with short gaps closed.
fn tidy(times: &[(f64, f64)], bounds: Window) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = vec![];
    let minimum = MIN_WORD.min((bounds.end - bounds.begin).max(0.0) / times.len().max(1) as f64);
    let mut cursor = bounds.begin;
    for (i, &(b, e)) in times.iter().enumerate() {
        let latest = bounds.end - (times.len() - i) as f64 * minimum;
        let begin = cursor.max(b.max(cursor).min(latest));
        let next = times.get(i + 1).map_or(bounds.end, |t| t.0);
        let end = bounds.end.min((begin + minimum).max(e.min(next).min(bounds.end)));
        out.push((begin, end));
        cursor = end;
    }
    for i in 1..out.len() {
        let gap = out[i].0 - out[i - 1].1;
        if gap > 0.0 && gap < MAX_CLOSED_GAP {
            out[i - 1].1 = out[i].0;
        }
    }
    out
}

fn split_by_characters(words: &[String], begin: f64, end: f64) -> Vec<(f64, f64)> {
    let lengths: Vec<usize> = words.iter().map(|w| w.chars().count()).collect();
    let per = (end - begin).max(0.0) / lengths.iter().sum::<usize>().max(1) as f64;
    let mut at = begin;
    lengths
        .iter()
        .map(|&n| {
            let from = at;
            at += per * n as f64;
            (from, at)
        })
        .collect()
}

impl Aligner {
    pub fn new(model: &Path, dictionary: Dictionary) -> Result<Self> {
        Self::new_on(model, dictionary, None)
    }

    pub fn new_on(model: &Path, dictionary: Dictionary, card: Option<&Card>) -> Result<Self> {
        let json: serde_json::Value = serde_json::from_str(include_str!("../data/vocab.json"))?;
        let entries = json["vocab"].as_object().context("vocab.json has no vocab")?;
        let vocab = entries.iter().filter_map(|(k, v)| Some((k.clone(), v.as_u64()? as usize))).collect();
        Ok(Self { session: open_on(model, card)?, dictionary, vocab })
    }

    /// The phones of each word, as the model numbers them.
    fn read(&self, words: &[String], in_romanian: bool) -> Reading {
        let mut reading = Reading { units: vec![], guessed: vec![], unknown: vec![] };
        for word in words {
            if let Some(phones) = in_romanian.then(|| romanian::phones(word)).flatten() {
                reading.units.push(phones.iter().filter_map(|&p| self.vocab.get(p).copied()).collect());
                continue;
            }
            let phones = match self.dictionary.lookup(word) {
                Lookup::Phones(p) => p,
                Lookup::Guessed(p) => {
                    reading.guessed.push(word.clone());
                    p
                }
                Lookup::Silent => vec![],
                Lookup::Unknown => {
                    reading.unknown.push(word.clone());
                    vec![]
                }
            };
            let ids: Option<Unit> =
                phones.iter().map(|p| self.vocab.get(&format!("en/{p}")).copied()).collect();
            reading.units.push(ids.unwrap_or_else(|| {
                reading.unknown.push(word.clone());
                vec![]
            }));
        }
        reading
    }

    /// Runs the model on `samples`, told the phones in `ids` and their part in the lyrics.
    fn run(&mut self, samples: &[f32], ids: Vec<i64>, roles: Vec<i64>, tap: f32) -> Result<SessionOutputs<'_>> {
        let n = ids.len();
        Ok(self.session.run(ort::inputs![
            "waveform" => Tensor::from_array(([1usize, samples.len()], samples.to_vec()))?,
            "ph_ids" => Tensor::from_array(([1usize, n], ids))?,
            "ph_len" => Tensor::from_array(([1usize], vec![n as i64]))?,
            "ph_role" => Tensor::from_array(([1usize, n], roles))?,
            "tap" => Tensor::from_array(([1usize], vec![tap]))?,
        ])?)
    }

    /// Rough times for lyrics that have none, from the whole song's vocals. `progress` gets (pieces done, pieces).
    pub fn find_lines(
        &mut self,
        lyrics: &[Vec<String>],
        vocals: &[f32],
        progress: impl Fn(usize, usize),
    ) -> Result<Vec<Line>> {
        let mut phones = vec![];
        let mut line_of = vec![];
        let in_romanian = romanian::lines(lyrics.iter().map(Vec::as_slice));
        for (i, words) in lyrics.iter().enumerate() {
            for id in self.read(words, in_romanian[i]).units.into_iter().flatten().filter(|&id| id != 0) {
                phones.push(id);
                line_of.push(i);
            }
        }
        // The blank, then each phone the lyrics use. Scores are weighed among these only.
        let mut classes = vec![0];
        classes.extend(phones.iter().copied().collect::<BTreeSet<_>>());
        let tokens: Vec<usize> = phones.iter().filter_map(|id| classes.binary_search(id).ok()).collect();

        let frames = vocals.len() / HOP;
        let step = PIECE_FRAMES - 2 * PIECE_EDGE;
        let pieces = 1 + frames.saturating_sub(PIECE_FRAMES).div_ceil(step);
        let mut log_probs = Vec::with_capacity(frames * classes.len());
        for piece in 0..pieces {
            progress(piece, pieces);
            let start = piece * step;
            let end = (start + PIECE_FRAMES).min(frames);
            let kept = if piece == 0 { 0 } else { start + PIECE_EDGE }..if end == frames { end } else { end - PIECE_EDGE };
            // No lyrics and no begin: only the audio speaks here.
            let samples = &vocals[start * HOP..end * HOP];
            let outputs = self.run(samples, vec![TEXT_SEP, TEXT_SEP], vec![1, 2], NO_TAP)?;
            let (shape, logits) = outputs["ctc_logits"].try_extract_tensor::<f32>()?;
            let given = shape[2] as usize;
            for t in kept {
                let at = (t - start).min(given - 1);
                let row: Vec<f64> = classes.iter().map(|&id| logits[id * given + at] as f64).collect();
                let max = row.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                let log_sum = max + row.iter().map(|x| (x - max).exp()).sum::<f64>().ln();
                log_probs.extend(row.iter().map(|x| (x - log_sum) as f32));
            }
        }
        progress(pieces, pieces);
        let spans = ctc::align(&ctc::Emissions { log_probs, classes: classes.len() }, &tokens)
            .context("These lyrics don't fit the song. Check that they belong to it.")?;

        let mut found: Vec<Option<(f64, f64)>> = vec![None; lyrics.len()];
        let seconds = |frame: usize| (frame * HOP) as f64 / SAMPLE_RATE as f64;
        for (&line, &(first, end)) in line_of.iter().zip(&spans) {
            found[line].get_or_insert((seconds(first), 0.0)).1 = seconds(end);
        }
        // A line with nothing to say takes the place where the one before it ended.
        let mut last_end = 0.0;
        let times: Vec<(f64, f64)> = found
            .into_iter()
            .map(|time| {
                let time = time.unwrap_or((last_end, last_end));
                last_end = time.1;
                time
            })
            .collect();
        let line = |(i, words): (usize, &Vec<String>)| {
            let (begin, end) = times[i];
            let next = times.get(i + 1).map(|t| t.0);
            let paused = next.is_none_or(|next| next - end > LINE_PAUSE);
            let end = if paused { end + LINE_PAUSE / 2.0 } else { next.unwrap_or(end) };
            Line { begin, end: Some(end), own_end: paused, words: words.clone() }
        };
        Ok(lyrics.iter().enumerate().map(line).collect())
    }

    /// Aligns `lines[index]` in the song's vocals (44.1 kHz mono).
    pub fn align(&mut self, lines: &[Line], index: usize, vocals: &[f32]) -> Result<Aligned> {
        let line = &lines[index];
        let duration = vocals.len() as f64 / SAMPLE_RATE as f64;
        let end = line.end.unwrap_or(duration).min(duration);
        let in_romanian = romanian::lines(lines.iter().map(|l| l.words.as_slice()));
        let reading = self.read(&line.words, in_romanian[index]);
        let finish = |times: Vec<(f64, f64)>, guessed, fallback| Aligned {
            words: line
                .words
                .iter()
                .zip(times)
                .map(|(text, (begin, end))| Word { text: text.clone(), begin, end })
                .collect(),
            guessed,
            fallback,
        };
        // With no better end, an unaligned line gets about 0.4 s a word.
        let guess_end = end.min(line.begin + 0.4 * line.words.len() as f64);
        let even = |why: String| finish(split_by_characters(&line.words, line.begin, guess_end), vec![], Some(why));

        if !reading.unknown.is_empty() {
            return Ok(even(format!("can't pronounce {}", reading.unknown.join(", "))));
        }
        // A neighbour that can't be read is left out.
        let neighbour = |i: Option<usize>| -> Vec<Unit> {
            let read = i.and_then(|i| Some(self.read(&lines.get(i)?.words, in_romanian[i])));
            read.filter(|r| r.unknown.is_empty()).map(|r| r.units).unwrap_or_default()
        };
        let previous = neighbour(index.checked_sub(1));
        let next = neighbour(Some(index + 1));
        let bounds = window(line, end, duration);
        match self.place(&reading.units, &previous, &next, bounds, line.begin, vocals)? {
            Some(times) => Ok(finish(tidy(&times, bounds), reading.guessed, None)),
            None => Ok(even("the model found no place for it".into())),
        }
    }

    /// Song times of each word, or None when the line can't be placed.
    fn place(
        &mut self,
        units: &[Unit],
        previous: &[Unit],
        next: &[Unit],
        bounds: Window,
        tap: f64,
        vocals: &[f32],
    ) -> Result<Option<Vec<(f64, f64)>>> {
        let from = (bounds.begin * SAMPLE_RATE as f64).floor() as usize;
        let to = ((bounds.end * SAMPLE_RATE as f64).ceil() as usize).min(vocals.len());
        if from + HOP >= to {
            return Ok(None);
        }
        let samples = &vocals[from..to];
        let tap = tap - bounds.begin;

        // What the model is told: the phones around the line, each side cut to the ones nearest it.
        let flat = |units: &[Unit]| -> Vec<i64> { units.iter().flatten().map(|&id| id as i64).collect() };
        let (before, mut own, mut after) = (flat(previous), flat(units), flat(next));
        let before = &before[before.len().saturating_sub(CONTEXT_MAX)..];
        own.truncate(TEXT_MAX);
        after.truncate(CONTEXT_MAX);
        let ids = [before, &[TEXT_SEP], &own, &[TEXT_SEP], &after].concat();
        let roles = [vec![0i64; before.len()], vec![1; own.len() + 1], vec![2; after.len() + 1]].concat();
        let outputs = self.run(samples, ids, roles, tap as f32)?;
        let (shape, frame_logits) = outputs["ph_frame_logits"].try_extract_tensor::<f32>()?;
        let (vocab, frames) = match shape[..] {
            [_, vocab, frames] => (vocab as usize, frames as usize),
            _ => return Err(anyhow!("Unexpected model output shape {shape:?}")),
        };
        let (_, edge_logits) = outputs["ph_edge_logits"].try_extract_tensor::<f32>()?;
        let (_, line_logits) = outputs["line_logits"].try_extract_tensor::<f32>()?;

        // The path runs over the neighbours' nearest words too, so their singing isn't given to this line.
        let mut before = nearest(previous.iter().rev());
        before.reverse();
        let skipped = before.len();
        let all: Vec<&Unit> = before.into_iter().chain(units).chain(nearest(next.iter())).collect();
        let (phones, unit_of) = sequence(&all);
        let word_of = |position: usize| {
            unit_of[position].and_then(|u| u.checked_sub(skipped)).filter(|&u| u < units.len())
        };
        let mine: Vec<usize> = (0..phones.len()).filter(|&p| word_of(p).is_some()).collect();
        let (Some(&first), Some(&last)) = (mine.first(), mine.last()) else { return Ok(None) };
        let frame = HOP as f64 / SAMPLE_RATE as f64;
        let placed = decode(&Input {
            frame_logits,
            edge_logits,
            vocab,
            frames,
            samples: samples.len(),
            sample_rate: SAMPLE_RATE as f64,
            hop: HOP,
            phones: &phones,
            own: Some(Own {
                first,
                last,
                hint: Some(Hint { from: (tap - 0.45) / frame, to: (tap + 0.15) / frame, cost: 0.5 }),
                gate: Some(Gate { logits: line_logits, weight: 0.5, clip: 6.0 }),
            }),
        });

        let mut times: Vec<Option<(f64, f64)>> = vec![None; units.len()];
        for phone in placed.unwrap_or_default() {
            if let Some(word) = word_of(phone.index) {
                times[word].get_or_insert((phone.begin, phone.end)).1 = phone.end;
            }
        }
        let Some(start) = times.iter().flatten().next().map(|t| t.0) else { return Ok(None) };
        // Punctuation on its own sits where the word before it ended.
        let mut last_end = start;
        let song = times.into_iter().map(|time| {
            let (begin, end) = time.unwrap_or((last_end, last_end));
            last_end = end;
            (bounds.begin + begin, bounds.begin + end)
        });
        Ok(Some(song.collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(begin: f64, end: Option<f64>, own_end: bool) -> Line {
        Line { begin, end, own_end, words: vec![] }
    }

    #[test]
    fn windows_start_early_and_stay_under_fifteen_seconds() {
        let w = window(&line(10.0, Some(14.0), false), 14.0, 200.0);
        assert_eq!((w.begin, w.end), (7.5, 16.0));
        let w = window(&line(10.0, Some(14.0), true), 14.0, 200.0);
        assert_eq!((w.begin, w.end), (7.5, 14.3));
        // 13.5 s long: keeps its end and gives up lead-in.
        let w = window(&line(10.0, Some(23.5), false), 23.5, 200.0);
        assert_eq!((w.begin, w.end), (8.5, 23.5));
        let w = window(&line(10.0, Some(90.0), false), 90.0, 200.0);
        assert_eq!((w.begin, w.end), (7.5, 22.5));
    }

    #[test]
    fn tidied_times_are_ordered_and_close_short_gaps() {
        let bounds = Window { begin: 1.0, end: 5.0 };
        let out = tidy(&[(1.2, 1.5), (1.55, 2.0), (1.9, 1.9), (3.0, 9.0)], bounds);
        assert!(out.windows(2).all(|w| w[0].1 <= w[1].0), "{out:?}");
        assert_eq!(out[0], (1.2, 1.55));
        assert_eq!(out[3], (3.0, 5.0));
    }
}
