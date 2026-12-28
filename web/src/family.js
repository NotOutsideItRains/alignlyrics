// Family friendly mode: swear words are starred out in the lyrics, and the server is asked for a
// copy of the song with the moments they are sung taken out. Set per device.
import { listsFor, mask, maskTtml, swears } from './censor.js';

const KEY = 'alignlyrics-family';
export const familyOn = () => localStorage.getItem(KEY) === 'on';
export function setFamily(on) {
  if (on === familyOn()) return;
  localStorage.setItem(KEY, on ? 'on' : 'off');
  dispatchEvent(new Event('familychange'));
}

/** What is heard over a taken out word on this device: 'silence', 'beep' or 'own', the account's sound. */
const OVER = 'alignlyrics-bleep';
export const overSound = () => localStorage.getItem(OVER) ?? 'silence';
export const soundChoice = () => (overSound() === 'silence' ? null : overSound());

/** Saves both settings. `fresh` says a new sound was uploaded. */
export function saveFamily(on, over, fresh) {
  const changed = fresh || over !== overSound();
  localStorage.setItem(OVER, over);
  if (on !== familyOn()) setFamily(on);
  else if (on && changed) dispatchEvent(new Event('familychange'));
}

/** A little before and after each word, as timing is never exact and a clipped start still reads. */
const BEFORE = 0.1, AFTER = 0.12;

const seconds = (s) => (s == null ? NaN : s.trim().replace(/s$/, '').split(':').reduce((t, part) => t * 60 + Number(part), 0));
const WORD = /[\p{L}\p{M}]+(?:['’][\p{L}\p{M}]+)*/gu;
const lower = (word) => word.normalize('NFC').toLowerCase();

/** The swear words in `texts`, by the lists that fit them. */
export const wordsIn = (texts, more = '') => new Set(swears(texts, listsFor(more || texts.join('\n'))));

/** Whether a sung word is one of them. Lyrics that arrive already starred, as f**k, count too. */
const bad = (text, words) => /\p{L}\*+\p{L}?/u.test(text) || (text.match(WORD) ?? []).some((w) => words.has(lower(w)));

/** The sung words of one line: syllables with no space between them are one word. */
function sung(node, out) {
  let joined = false;
  for (const child of node.childNodes) {
    if (child.nodeType === 3) {
      if (/\s/.test(child.data)) joined = false;
    } else if (child.nodeType === 1) {
      const role = [...child.attributes].find((a) => a.localName === 'role')?.value;
      if (role === 'x-translation' || role === 'x-roman') continue;
      if (role === 'x-bg' || child.localName !== 'span' || !child.hasAttribute('begin')) {
        sung(child, out);
        joined = false;
        continue;
      }
      const raw = child.textContent, [begin, end] = [seconds(child.getAttribute('begin')), seconds(child.getAttribute('end'))];
      if (raw.trim()) {
        if (joined && !/^\s/.test(raw)) {
          const last = out.at(-1);
          last.text += raw.trim();
          last.end = end;
        } else out.push({ text: raw.trim(), begin, end });
      }
      joined = !/\s$/.test(raw);
    }
  }
}

function read(ttml) {
  const doc = new DOMParser().parseFromString(ttml, 'application/xml');
  return [...doc.getElementsByTagNameNS('*', 'p')].map((p) => {
    const words = [];
    sung(p, words);
    return { words, text: p.textContent, begin: seconds(p.getAttribute('begin')), end: seconds(p.getAttribute('end')) };
  });
}

/** Whether the words have times of their own, so that only they need silencing. */
export const byWord = (ttml) => {
  const lines = read(ttml);
  return lines.filter((l) => l.words.length > 1).length * 2 >= lines.length;
};

// A song marked explicit plays only with word-by-word timing. False lets line timing do as well,
// which silences whole lines.
const EXPLICIT_NEEDS_WORDS = true;
export const HELD_BACK = "Family friendly mode held this song back. It's marked explicit and has no word-by-word timing to censor it by.";
/** Whether a song is too loosely timed to be played, given the timed lyrics there are for it. */
export const holdsBack = (explicit, timed) => Boolean(explicit) && !(EXPLICIT_NEEDS_WORDS ? timed.some(byWord) : timed.length);

/** When the chosen words are sung. A line with no word times is silenced whole. */
export function spansOf(ttml, words = shownWords(ttml)) {
  const spans = [];
  for (const line of read(ttml)) {
    const found = line.words.length ? line.words.filter((w) => bad(w.text, words)) : bad(line.text, words) ? [line] : [];
    for (const { begin, end } of found) {
      if (Number.isFinite(begin) && end >= begin) spans.push([Math.max(0, begin - BEFORE), end + AFTER]);
    }
  }
  return spans;
}

/** Every word a TTML shows, translations too, that should be starred. */
function shownWords(ttml) {
  const doc = new DOMParser().parseFromString(ttml, 'application/xml');
  return wordsIn([...doc.querySelectorAll('p, translation > text, transliteration > text')].map((n) => n.textContent), ttml);
}

/** A TTML as it may be shown now. */
export const cleanTtml = (ttml) => (familyOn() ? maskTtml(ttml, shownWords(ttml)) : ttml);
/** Plain text as it may be shown now. */
export const cleanText = (text) => (familyOn() ? mask(text, wordsIn([text])) : text);

/** The address of the sound with those moments taken out. `wanted` is {file, vocals} or {id}. */
export async function cleanSound(call, wanted, spans) {
  const response = await call('/api/clean', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ ...wanted, spans, sound: soundChoice() }) });
  return (await response.json()).url;
}
