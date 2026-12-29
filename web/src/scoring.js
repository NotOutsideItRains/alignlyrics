// The arithmetic of the karaoke score, apart from the page so it can be tried on its own.
// A note is a MIDI number; 0 is silence.

const RATE_SHRINK = 4, WINDOW = 512;

/** The note of a stretch of microphone sound, or 0 where there is no clear pitch. YIN, as the server does. */
export function noteOf(samples, sampleRate) {
  const rate = sampleRate / RATE_SHRINK;
  const shortest = Math.floor(rate / 1000), longest = Math.floor(rate / 65) + 1;
  const small = new Float32Array(WINDOW + longest);
  const from = Math.max(0, samples.length - small.length * RATE_SHRINK);
  for (let i = 0; i < small.length; i++) {
    let sum = 0;
    for (let j = 0; j < RATE_SHRINK; j++) sum += samples[from + i * RATE_SHRINK + j] ?? 0;
    small[i] = sum / RATE_SHRINK;
  }
  let power = 0;
  for (let i = 0; i < WINDOW; i++) power += small[i] * small[i];
  if (Math.sqrt(power / WINDOW) < 0.008) return 0;
  const normal = new Float32Array(longest).fill(1);
  for (let lag = 1, sum = 0; lag < longest; lag++) {
    let difference = 0;
    for (let i = 0; i < WINDOW; i++) difference += (small[i] - small[i + lag]) ** 2;
    sum += difference;
    if (sum > 0) normal[lag] = (difference * lag) / sum;
  }
  let lag = shortest;
  while (lag < longest && normal[lag] >= 0.15) lag++;
  if (lag === longest) {
    // No clear dip: the best one will do if it is still a fair pitch, as on the server.
    for (let l = shortest, best = 0.3; l < longest; l++) if (normal[l] < best) [best, lag] = [normal[l], l];
    if (lag === longest) return 0;
  }
  while (lag + 1 < longest && normal[lag + 1] < normal[lag]) lag++;
  let exact = lag;
  if (lag + 1 < longest) {
    const [a, b, c] = [normal[lag - 1], normal[lag], normal[lag + 1]];
    if (a - 2 * b + c > 0) exact += (0.5 * (a - c)) / (a - 2 * b + c);
  }
  return 69 + 12 * Math.log2(rate / exact / 440);
}

/** Semitones from one note to another, whatever octaves they are in: -6 to 6. */
export const off = (sung, wanted) => ((((sung - wanted + 6) % 12) + 12) % 12) - 6;

/** Full marks within 0.8 of a semitone, which the lane calls "On it", and none from 2.8 away. */
export const credit = (semitones) => Math.max(0, Math.min(1, (2.8 - Math.abs(semitones)) / 2));

// Coming in a little early or late is not singing the wrong note.
const SLACK = 3;

/** How far `sung` is from the song's nearest note around step `i`; null where there is none. */
export function nearest(notes, i, sung) {
  let best = null;
  for (let j = Math.max(0, i - SLACK); j <= Math.min(notes.length - 1, i + SLACK); j++) {
    if (!notes[j]) continue;
    const away = off(sung, notes[j]);
    if (best === null || Math.abs(away) < Math.abs(best)) best = away;
  }
  return best;
}

/**
 * The song's track without the tracker's slips: brief dropouts inside a note are filled, and
 * specks too short to sing, or short leaps far from the tune around them, are dropped.
 */
export function clean(notes) {
  const out = [...notes];
  for (let i = 1; i < out.length; i++) {
    if (out[i] || !out[i - 1]) continue;
    let end = i;
    while (end < out.length && !out[end] && end - i < 4) end++;
    if (end < out.length && out[end] && Math.abs(out[end] - out[i - 1]) < 1) out.fill(out[i - 1], i, end);
  }
  // Runs of one note.
  const runs = [];
  out.forEach((n, i) => {
    if (!n) return;
    const run = runs[runs.length - 1];
    if (run && run.end === i && Math.abs(n - out[i - 1]) < 1) run.end = i + 1;
    else runs.push({ from: i, end: i + 1 });
  });
  const solid = runs.filter((run) => run.end - run.from >= 5);
  const kept = new Array(out.length).fill(0);
  for (const run of solid) {
    if (run.end - run.from < 15) {
      const around = [];
      for (const other of solid) {
        if (other === run || other.end < run.from - 100 || other.from > run.end + 100) continue;
        for (let i = other.from; i < other.end; i++) around.push(out[i]);
      }
      around.sort((a, b) => a - b);
      if (around.length && Math.abs(out[run.from] - around[around.length >> 1]) >= 7) continue;
    }
    for (let i = run.from; i < run.end; i++) kept[i] = out[i];
  }
  return kept;
}

/** The share of sung steps within 0.7 of a semitone of whichever single note covers the most. */
function held(sung) {
  let most = 0;
  for (let note = 0; note < 12; note += 0.25) {
    most = Math.max(most, sung.filter((n) => Math.abs(off(n, note)) <= 0.7).length);
  }
  return sung.length ? most / sung.length : 0;
}

/** What `heard` earns against `notes`, the singer taken to be `late` steps behind. */
function compare(notes, heard, late, from = 0, to = notes.length) {
  let wanted = 0, sang = 0, earned = 0;
  const away = [], met = [];
  for (let i = from; i < to; i++) {
    const sung = heard.get(i + late);
    if (!notes[i] || sung === undefined) continue;
    wanted++;
    if (!sung) continue;
    sang++;
    const d = nearest(notes, i, sung);
    earned += credit(d);
    away.push(d);
    met.push(i);
  }
  return { wanted, sang, earned, away, met };
}

/**
 * The score for a run. `notes` is the song's track and `step` the seconds between its entries;
 * `heard` maps a step of the song to the note the singer had then, 0 for silence. Only steps in
 * it count. `lines` are [{ start, end, text }], for naming the best and worst.
 */
export function judge(notes, step, heard, lines = []) {
  // Microphones and speakers each delay by their own amount, so the best fit up to half a second counts.
  let best = null, late = 0;
  for (let k = 0; k <= Math.round(0.5 / step); k += 1) {
    const found = compare(notes, heard, k);
    const worth = found.earned / Math.max(1, found.wanted);
    if (!best || worth > best.worth) [best, late] = [{ ...found, worth }, k];
  }
  const { wanted, sang, earned, away, met } = best;
  const seconds = wanted * step;
  if (seconds < 8) return { enough: false, seconds };
  const coverage = sang / wanted;
  const raw = sang ? earned / sang : 0;
  // Notes picked at random, or another song's, earn about CHANCE; a person who is this close
  // to the tune all the way through has sung it.
  const CHANCE = 0.35, TOP = 0.9;
  // One note held all the way through is not singing it, unless the song does much the same.
  const own = held(met.map((i) => heard.get(i + late)));
  const flat = Math.max(0, Math.min(1, (own - Math.max(0.75, held(met.map((i) => notes[i])) + 0.15)) / 0.15));
  const pitch = Math.max(0, Math.min(1, (raw - CHANCE) / (TOP - CHANCE))) * (1 - flat);
  const sorted = away.filter((d) => Math.abs(d) < 2).sort((a, b) => a - b);
  const lean = sorted.length ? sorted[sorted.length >> 1] : 0;
  const rated = lines.map((line) => {
    const found = compare(notes, heard, late, Math.floor(line.start / step), Math.min(notes.length, Math.ceil(line.end / step)));
    return { text: line.text, seconds: found.wanted * step, worth: found.earned / Math.max(1, found.wanted) };
  }).filter((line) => line.seconds >= 1 && line.text).sort((a, b) => b.worth - a.worth);
  return {
    enough: true,
    seconds,
    score: Math.round(100 * pitch * Math.sqrt(coverage)),
    pitch: Math.round(100 * pitch),
    coverage: Math.round(100 * coverage),
    lean,
    best: rated.length > 1 ? rated[0] : null,
    worst: rated.length > 1 ? rated[rated.length - 1] : null,
  };
}

const VERDICTS = [
  [95, 'Suspiciously good', 'Either that was excellent or you held the mic up to the speaker.'],
  [85, 'Actually great', 'Annoyingly, there is nothing to roast here.'],
  [70, 'Good', 'People in the next room would not complain. High praise.'],
  [55, 'Decent', 'The song is recognisable. You may keep the mic.'],
  [40, 'Brave', 'Some of those notes were in the song. Others were new.'],
  [25, 'Rough', 'You and the melody have met, but you are not close.'],
  [10, 'Criminal', 'The original artist felt that, wherever they are.'],
  [0, 'Evidence', 'Whatever that was, it was not this song.'],
];

/** The headline and the comment for a result. */
export function verdict(result) {
  if (result.coverage < 8) return ['Silent treatment', 'You did not so much sing this as watch it happen.'];
  const [, title, line] = VERDICTS.find(([least]) => result.score >= least);
  return [title, line];
}

/** Plain remarks about what went wrong, or right. */
export function remarks(result) {
  const said = [];
  if (result.coverage < 60) said.push(`You sang for ${result.coverage}% of the singing parts. The rest was a committed silence.`);
  if (result.lean > 0.4) said.push('You were mostly sharp. Aim a little lower.');
  if (result.lean < -0.4) said.push('You were mostly flat. Aim a little higher.');
  return said;
}
