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
    if (run && run.end === i && Math.abs(n - out[i - 1]) < 2) run.end = i + 1;
    else runs.push({ from: i, end: i + 1 });
  });
  const solid = runs.filter((run) => run.end - run.from >= 3);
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
export function judge(notes, step, heard, lines = [], least = 8) {
  // Microphones and speakers each delay by their own amount, so the best fit up to half a second counts.
  let best = null, late = 0;
  for (let k = 0; k <= Math.round(0.5 / step); k += 1) {
    const found = compare(notes, heard, k);
    const worth = found.earned / Math.max(1, found.wanted);
    if (!best || worth > best.worth) [best, late] = [{ ...found, worth }, k];
  }
  const { wanted, sang, earned, away, met } = best;
  const seconds = wanted * step;
  if (seconds < least) return { enough: false, seconds };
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

/** 1 at each step a word is being said, a step short of its end so that words stay apart. */
function wordMask(words, step, length) {
  const mask = new Uint8Array(length);
  for (const word of words) {
    const from = Math.round(word.start / step);
    mask.fill(1, from, Math.min(length, Math.max(from + 1, Math.round(word.end / step) - 1)));
  }
  return mask;
}

/**
 * Which lines are rapped: ones where little of the time words are being said holds a note for a
 * quarter of a second. Decided line by line, as plenty of songs rap a verse and sing the hook.
 * `notes` is the track as the server gives it, `lines` [{ start, end, words }].
 */
export function rappedLines(notes, step, lines) {
  const long = Math.round(0.24 / step);
  const held = new Uint8Array(notes.length);
  for (let i = 0; i + long <= notes.length; i++) {
    const run = notes.slice(i, i + long);
    if (run.every(Boolean) && Math.max(...run) - Math.min(...run) <= 1) held.fill(1, i, i + long);
  }
  const rapped = lines.map((line) => {
    const mask = wordMask(line.words, step, notes.length);
    let said = 0, sung = 0;
    for (let i = Math.round(line.start / step); i < notes.length && i <= line.end / step; i++) if (mask[i]) [said, sung] = [said + 1, sung + held[i]];
    return said > 0 && sung / said < 0.12;
  });
  // One line unlike both its neighbours is more likely misjudged than a change of style.
  return rapped.map((rap, i) => (i && i + 1 < rapped.length && rapped[i - 1] === rapped[i + 1] ? rapped[i - 1] : rap));
}

/**
 * The score for a whole run: pitch over the sung lines and rhythm over the rapped ones, each
 * counted by how much of the song it was. `rapped` is rappedLines() of `lines`.
 */
export function judgeSong({ notes, step, heard, levels, lines, rapped }) {
  const rap = lines.filter((_, i) => rapped[i]), sung = lines.filter((_, i) => !rapped[i]);
  if (!rap.length) return judge(notes, step, heard, sung);
  const words = rap.flatMap((line) => line.words);
  if (!sung.length) return judgeRhythm(words, step, levels, rap);
  const tune = [...notes];
  for (const line of rap) tune.fill(0, Math.floor(line.start / step), Math.ceil(line.end / step));
  const pitch = judge(tune, step, heard, sung, 3), rhythm = judgeRhythm(words, step, levels, rap, { skip: sung, least: 3 });
  const parts = [pitch, rhythm].filter((part) => part.enough);
  const seconds = parts.reduce((sum, part) => sum + part.seconds, 0);
  if (seconds < 8) return { enough: false, seconds };
  if (parts.length === 1) return parts[0];
  const mix = (name) => Math.round(parts.reduce((sum, part) => sum + part[name] * part.seconds, 0) / seconds);
  const rated = parts.flatMap((part) => [part.best, part.worst]).filter(Boolean).sort((a, b) => b.worth - a.worth);
  return {
    enough: true,
    seconds,
    mixed: true,
    rap: rhythm.seconds > pitch.seconds,
    score: mix('score'),
    coverage: mix('coverage'),
    pitch: pitch.pitch,
    rhythm: rhythm.rhythm,
    nonstop: false,
    lean: 0,
    best: rated[0] ?? null,
    worst: rated.length > 1 ? rated[rated.length - 1] : null,
  };
}

/** How loud each step was, as 0 (nothing) to 1 (the singer's ordinary voice), whatever their mic's gain. */
export function voiceOf(levels) {
  const sorted = [...levels.values()].sort((a, b) => a - b);
  const loud = sorted[Math.floor(sorted.length * 0.9)] ?? 0;
  const least = Math.max(0.012, loud * 0.12);
  return (level) => (level > least ? Math.min(1, (level - least) / Math.max(1e-6, loud * 0.6 - least)) : 0);
}

const smooth = (list, reach = 3) => list.map((_, i) => {
  let sum = 0;
  for (let j = i - reach; j <= i + reach; j++) sum += list[j] ?? 0;
  return sum / (2 * reach + 1);
});

/** How closely two lists rise and fall together: 1 exactly, 0 not at all, as for a steady noise. */
function together(a, b) {
  const mean = (list) => list.reduce((sum, v) => sum + v, 0) / list.length;
  const ma = mean(a), mb = mean(b);
  let both = 0, aa = 0, bb = 0;
  for (let i = 0; i < a.length; i++) {
    both += (a[i] - ma) * (b[i] - mb);
    aa += (a[i] - ma) ** 2;
    bb += (b[i] - mb) ** 2;
  }
  return aa > 1e-9 && bb > 1e-9 ? both / Math.sqrt(aa * bb) : 0;
}

/** How much a voice's loudness moves within a second of words: syllables move it, hum and hiss don't. */
function liveliness(at, mask, levels) {
  const level = smooth(at.map((i) => levels.get(i) ?? 0), 2);
  const moved = [];
  for (let from = 0; from + 50 <= at.length; from += 50) {
    const second = level.slice(from, from + 50);
    const mean = second.reduce((sum, v) => sum + v, 0) / 50;
    if (mean < 0.012 || at.slice(from, from + 50).filter((i) => mask[i]).length < 25) continue;
    moved.push(Math.sqrt(second.reduce((sum, v) => sum + (v - mean) ** 2, 0) / 50) / mean);
  }
  moved.sort((a, b) => a - b);
  return moved[moved.length >> 1] ?? 0;
}

/**
 * The score for a rapped song: whether the singer's voice starts and stops where the words do.
 * `levels` maps a step of the song to how loud the mic was then.
 */
export function judgeRhythm(words, step, levels, lines = [], { skip = [], least = 8 } = {}) {
  const length = Math.ceil(words.reduce((end, w) => Math.max(end, w.end), 0) / step) + 100;
  const mask = wordMask(words, step, length);
  // The stretches around words: an instrumental break says nothing about anyone's timing.
  const near = wordMask(words.map((w) => ({ start: Math.max(0, w.start - 1.5), end: w.end + 1.5 })), step, length);
  const voice = voiceOf(levels);
  // Nor do the sung lines, where a voice is wanted for other reasons.
  for (const line of skip) near.fill(0, Math.floor(line.start / step), Math.ceil(line.end / step));
  const at = [...levels.keys()].filter((i) => i >= 0 && i < length && near[i]).sort((a, b) => a - b);
  const seconds = at.filter((i) => mask[i]).length * step;
  if (seconds < least) return { enough: false, seconds };
  const wanted = smooth(at.map((i) => mask[i]));
  // The mic is behind the music by its own delay; the lane allows for 7 steps of it.
  let best = -Infinity, late = 0;
  for (let k = -5; k <= 30; k++) {
    const r = together(smooth(at.map((i) => voice(levels.get(i + k) ?? 0))), wanted);
    if (r > best) [best, late] = [r, k];
  }
  const on = (i) => voice(levels.get(i + late) ?? 0) > 0;
  let said = 0, got = 0;
  for (const word of words) {
    const from = Math.round(word.start / step), to = Math.max(from + 1, Math.round(word.end / step));
    let heard = 0, voiced = 0;
    for (let i = from; i < to; i++) {
      if (!levels.has(i + late)) continue;
      heard++;
      if (on(i)) voiced++;
    }
    if (!heard) continue;
    said++;
    if (voiced / heard > 0.3) got++;
  }
  const coverage = got / Math.max(1, said);
  // Words from another part of the song would rise and fall with a voice by about 0.15; the song's
  // own singer manages 0.75 or so.
  const timed = Math.max(0, Math.min(1, (best - 0.15) / 0.55));
  // Words that run into each other leave nothing to be early or late against. The fewer pauses, the
  // more it counts just to keep a voice going, one that moves as speech does.
  const pauses = wanted.filter((v) => v < 0.5).length / Math.max(1, wanted.length);
  const clear = Math.max(0, Math.min(1, (pauses - 0.03) / 0.1));
  const alive = Math.max(0, Math.min(1, (liveliness(at, mask, levels) - 0.07) / 0.08));
  const rhythm = clear * timed + (1 - clear) * alive;
  const rated = lines.map((line) => {
    const inside = at.filter((i) => i * step >= line.start && i * step < line.end);
    const right = inside.filter((i) => on(i) === Boolean(mask[i])).length;
    return { text: line.text, seconds: inside.length * step, worth: right / Math.max(1, inside.length) };
  }).filter((line) => line.seconds >= 1 && line.text).sort((a, b) => b.worth - a.worth);
  return {
    enough: true,
    seconds,
    rap: true,
    score: Math.round(100 * rhythm * Math.sqrt(coverage)),
    rhythm: Math.round(100 * rhythm),
    coverage: Math.round(100 * coverage),
    // Only where there was enough of a rhythm to be early or late with.
    nonstop: clear < 0.5,
    lean: clear < 0.5 || rhythm < 0.3 ? 0 : late >= 18 ? 1 : late <= 0 ? -1 : 0,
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

const BARS = [
  [95, 'Suspiciously good', 'Either that was excellent or you held the mic up to the speaker.'],
  [85, 'Actually great', 'Every bar landed. Annoying.'],
  [70, 'Good', 'On beat often enough that people might nod along.'],
  [55, 'Decent', 'The flow survived, mostly.'],
  [40, 'Brave', 'You and the beat took turns.'],
  [25, 'Rough', 'Some of those words arrived by post.'],
  [10, 'Criminal', 'The beat went one way and you went another.'],
  [0, 'Evidence', 'Whatever that was, it was not this flow.'],
];

/** The headline and the comment for a result. */
export function verdict(result) {
  if (result.coverage < 8) return ['Silent treatment', 'You did not so much sing this as watch it happen.'];
  const [, title, line] = (result.rap ? BARS : VERDICTS).find(([least]) => result.score >= least);
  return [title, line];
}

/** Plain remarks about what went wrong, or right. */
export function remarks(result) {
  const said = [];
  if (result.coverage < 60) {
    said.push(result.rap ? `You got in on ${result.coverage}% of the words. The rest went by without you.`
      : `You sang for ${result.coverage}% of the singing parts. The rest was a committed silence.`);
  }
  if (result.rap) {
    if (result.nonstop) said.push('This one hardly stops for breath, so it mostly scores keeping up, not timing.');
    if (result.lean > 0) said.push('You were dragging behind the beat.');
    if (result.lean < 0) said.push('You were rushing ahead of the beat.');
    return said;
  }
  if (result.lean > 0.4) said.push('You were mostly sharp. Aim a little lower.');
  if (result.lean < -0.4) said.push('You were mostly flat. Aim a little higher.');
  return said;
}
