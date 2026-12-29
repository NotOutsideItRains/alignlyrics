/* The sync editor: times, words and translations fixed by hand, saved as the user's own TTML. */

const ITUNES = 'http://music.apple.com/lyric-ttml-internal';
const TTM = 'http://www.w3.org/ns/ttml#metadata';

export const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[c]);
const seconds = (s) => (s == null ? null : s.trim().replace(/s$/, '').split(':').reduce((t, part) => t * 60 + Number(part), 0));
const stamp = (t) => {
  const ms = Math.round(Math.max(0, t) * 1000);
  return `${Math.floor(ms / 60000)}:${String(Math.floor(ms / 1000) % 60).padStart(2, '0')}.${String(ms % 1000).padStart(3, '0')}`;
};
const timed = (w) => w.begin != null && w.end != null;
export const allWords = (line) => [...line.words, ...line.back];
const attributes = (node, skip = []) => Object.fromEntries([...(node?.attributes ?? [])].filter((a) => !skip.includes(a.name)).map((a) => [a.name, a.value]));
const written = (attrs) => Object.entries(attrs).map(([k, v]) => ` ${k}="${esc(v)}"`).join('');

/* ---------- TTML in and out ---------- */

/** Reads the timed spans under `node`. `space` says whether a space follows a syllable. */
function gather(node, words, back, extra) {
  for (const child of node.childNodes) {
    if (child.nodeType === Node.TEXT_NODE) {
      if (/\s/.test(child.textContent) && words.length) words.at(-1).space = true;
    } else if (child.localName === 'span' && child.getAttribute('ttm:role') === 'x-bg') {
      gather(child, back, back, extra);
      if (words.length) words.at(-1).space = true;
    } else if (child.localName === 'span' && child.hasAttribute('begin')) {
      const raw = child.textContent;
      if (/^\s/.test(raw) && words.length) words.at(-1).space = true;
      if (raw.trim()) words.push({ text: raw.trim(), begin: seconds(child.getAttribute('begin')), end: seconds(child.getAttribute('end')), space: /\s$/.test(raw) });
    } else if (child.nodeType === Node.ELEMENT_NODE) {
      // Inline translations and the like are carried through as they were.
      extra.push(new XMLSerializer().serializeToString(child));
    }
  }
}

/** Drops the namespace declarations the serializer repeats from the root. */
function undeclare(xml, root) {
  for (const a of root.attributes)
    if (a.name === 'xmlns' || a.name.startsWith('xmlns:')) xml = xml.replaceAll(` ${a.name}="${a.value}"`, '');
  return xml;
}

export function fromTtml(text) {
  const doc = new DOMParser().parseFromString(text, 'text/xml');
  const body = doc.getElementsByTagNameNS('*', 'body')[0];
  if (doc.querySelector('parsererror') || !body) return null;
  const head = doc.getElementsByTagNameNS('*', 'head')[0];
  const divs = [], lines = [];
  for (const p of body.getElementsByTagNameNS('*', 'p')) {
    const div = p.parentNode === body ? null : p.parentNode;
    let at = divs.findIndex((d) => d.node === div);
    if (at < 0) at = divs.push({ node: div, attrs: attributes(div, ['begin', 'end']) }) - 1;
    const line = { attrs: attributes(p, ['begin', 'end', 'ttm:agent']), agent: p.getAttribute('ttm:agent') ?? '', div: at, words: [], back: [], extra: [], translation: '' };
    gather(p, line.words, line.back, line.extra);
    if (!allWords(line).length) {
      // Line-timed: share the line's time among its words.
      const [begin, end] = [seconds(p.getAttribute('begin')), seconds(p.getAttribute('end'))];
      const texts = p.textContent.split(/\s+/).filter(Boolean);
      const each = (end - begin) / texts.length;
      line.words = texts.map((t, i) => ({ text: t, begin: begin + i * each, end: begin + (i + 1) * each, space: true }));
      line.extra = [];
    }
    if (allWords(line).length) lines.push(line);
  }
  return {
    root: attributes(doc.documentElement),
    head: head ? undeclare(new XMLSerializer().serializeToString(head), doc.documentElement) : null,
    agents: [...doc.getElementsByTagNameNS(TTM, 'agent')].map((a) => ({ id: a.getAttribute('xml:id'), name: a.getElementsByTagNameNS(TTM, 'name')[0]?.textContent.trim() ?? '' })),
    divs: divs.map((d) => d.attrs),
    lines,
  };
}

/** Untimed words from plain lyrics or a line-synced LRC. */
export function fromText(text) {
  const lines = [];
  for (const raw of text.replace(/^\uFEFF/, '').split(/\r?\n/)) {
    const time = raw.match(/^\s*\[(\d+):(\d+(?:\.\d+)?)\]/);
    const words = raw.replace(/\[[^\]]*\]|<\d+:[\d.]+>/g, ' ').split(/\s+/).filter(Boolean);
    if (!words.some((w) => /[\p{L}\p{N}]/u.test(w))) continue;
    lines.push({
      attrs: {}, agent: 'v1', div: 0, extra: [], translation: '', back: [],
      hint: time ? Number(time[1]) * 60 + Number(time[2]) : null,
      words: words.map((t) => ({ text: t, begin: null, end: null, space: true })),
    });
  }
  return { root: {}, head: null, agents: [], divs: [{}], lines };
}

export function toTtml(model, title) {
  const root = { xmlns: 'http://www.w3.org/ns/ttml', 'xmlns:ttm': TTM, 'xmlns:itunes': ITUNES, ...model.root, 'itunes:timing': 'Word' };
  const lines = model.lines.filter((l) => allWords(l).length);
  const taken = new Set(lines.map((l) => l.attrs['itunes:key']).filter(Boolean));
  const used = new Set();
  let next = 1;
  const key = (line) => {
    let k = line.attrs['itunes:key'];
    if (!k || used.has(k)) {
      while (taken.has(`L${next}`) || used.has(`L${next}`)) next++;
      k = `L${next}`;
    }
    used.add(k);
    return k;
  };
  const span = (w) => `<span begin="${stamp(w.begin)}" end="${stamp(w.end)}">${esc(w.text)}</span>`;
  const run = (words) => words.map((w, i) => span(w) + (w.space && i < words.length - 1 ? ' ' : '')).join('');
  const paragraph = (line) => {
    const words = allWords(line);
    const begin = Math.min(...words.map((w) => w.begin)), end = Math.max(...words.map((w) => w.end));
    const attrs = { begin: stamp(begin), end: stamp(end), ...line.attrs, 'itunes:key': key(line), ...(line.agent && { 'ttm:agent': line.agent }) };
    const back = line.back.length ? `<span ttm:role="x-bg">${run(line.back)}</span>` : '';
    return `      <p${written(attrs)}>${run(line.words)}${back}${line.extra.join('')}</p>`;
  };
  // Lines that follow each other in the same part share its <div>.
  const parts = [];
  for (const line of lines) {
    if (parts.at(-1)?.div !== line.div) parts.push({ div: line.div, lines: [] });
    parts.at(-1).lines.push(line);
  }
  const head = model.head ?? `<head><metadata><ttm:title>${esc(title)}</ttm:title>` +
    ['v1', 'v2'].map((id) => `<ttm:agent xml:id="${id}" type="person"/>`).join('') + '</metadata></head>';
  return `<tt${written(root)}>\n  ${head}\n  <body>\n` +
    parts.map((part) => `    <div${written(model.divs[part.div] ?? {})}>\n${part.lines.map(paragraph).join('\n')}\n    </div>`).join('\n') +
    '\n  </body>\n</tt>\n';
}

/* ---------- Editing words as text ---------- */

/** "drool|ing now": spaces part words, | parts syllables. */
export const asText = (words) => words.map((w, i) => w.text + (i === words.length - 1 ? '' : w.space ? ' ' : '|')).join('');

/** The words typed, keeping the times of those that were already there. */
export function retext(old, text) {
  const next = text.trim().split(/\s+/).filter(Boolean).flatMap((word) => {
    const parts = word.split('|').filter(Boolean);
    return parts.map((t, i) => ({ text: t, begin: null, end: null, space: i === parts.length - 1 }));
  });
  if (next.length === old.length) return next.map((w, i) => ({ ...w, begin: old[i].begin, end: old[i].end }));
  // Longest run of unchanged words, in order. Not worked out for a line too long to be sung, whose
  // table would freeze the page.
  if (old.length * next.length > 250000) return next;
  const best = Array.from({ length: old.length + 1 }, () => Array(next.length + 1).fill(0));
  for (let i = old.length - 1; i >= 0; i--)
    for (let j = next.length - 1; j >= 0; j--)
      best[i][j] = old[i].text === next[j].text ? best[i + 1][j + 1] + 1 : Math.max(best[i + 1][j], best[i][j + 1]);
  for (let i = 0, j = 0; i < old.length && j < next.length;) {
    if (old[i].text === next[j].text) Object.assign(next[j++], { begin: old[i].begin, end: old[i++].end });
    else if (best[i + 1][j] >= best[i][j + 1]) i++;
    else j++;
  }
  // New words share the time the replaced ones had.
  const from = old[0]?.begin, to = old.at(-1)?.end;
  for (let i = 0; i < next.length; i++) {
    if (timed(next[i])) continue;
    let j = i;
    while (j < next.length && !timed(next[j])) j++;
    const a = i ? next[i - 1].end : from, b = j < next.length ? next[j].begin : to;
    if (a != null && b != null && b - a > 0.05 * (j - i))
      for (let k = i; k < j; k++) Object.assign(next[k], { begin: a + ((b - a) * (k - i)) / (j - i), end: a + ((b - a) * (k - i + 1)) / (j - i) });
    i = j - 1;
  }
  return next;
}

/* ---------- The screen ---------- */

/**
 * Builds the editor. `ctx`: el, player, model, peaks (a promise), lang, title, draftKey,
 * save(ttml, translations), leave().
 */
export function editor(ctx) {
  const { el, player, model } = ctx;
  let at = 0, tapping = false, held = null, dirty = false, zoom = 6, peaks = null, drag = null, frame = 0;
  const past = [];
  const flat = () => model.lines.flatMap((line, l) => allWords(line).map((word) => ({ word, line, l })));
  const chips = new Map();

  const status = el('span', { class: 'ed-status', role: 'status' });
  const canvas = el('canvas', { class: 'ed-wave', 'aria-label': 'Waveform with word blocks. Drag a block to move it, or its edges to resize it.' });
  const chosen = el('span', { class: 'ed-chosen' });
  const list = el('div', { class: 'ed-lines' });

  const snapshot = () => JSON.stringify(model.lines);
  function remember() {
    past.push(snapshot());
    if (past.length > 100) past.shift();
  }
  function changed() {
    dirty = true;
    localStorage.setItem(ctx.draftKey, snapshot());
    const missing = flat().filter((f) => !timed(f.word)).length;
    status.textContent = missing ? `${missing} ${missing === 1 ? 'word needs' : 'words need'} a time` : 'Not saved yet';
  }
  function undo() {
    if (!past.length) return;
    model.lines = JSON.parse(past.pop());
    changed();
    draw();
  }

  function select(i, seek) {
    const all = flat();
    if (!all.length) return;
    chips.get(all[at]?.word)?.classList.remove('on');
    at = Math.min(Math.max(i, 0), all.length - 1);
    const { word } = all[at];
    const chip = chips.get(word);
    chip?.classList.add('on');
    chip?.scrollIntoView({ block: 'nearest' });
    describe();
    if (seek && timed(word)) player.currentTime = Math.max(0, word.begin - 0.05);
    paint();
  }
  function describe() {
    const word = flat()[at]?.word;
    chosen.textContent = !word ? '' : timed(word) ? `${word.text}  ${stamp(word.begin)} → ${stamp(word.end)}` : `${word.text}  not timed`;
  }
  function refresh(word) {
    const chip = chips.get(word);
    chip?.classList.toggle('untimed', !timed(word));
    describe();
    paint();
  }

  /** Moves the chosen word's start or end. */
  function set(side, time) {
    const all = flat(), word = all[at]?.word;
    if (!word) return;
    remember();
    if (side === 'begin') {
      const length = timed(word) ? word.end - word.begin : 0.3;
      word.begin = time;
      if (word.end == null || word.end <= time) word.end = time + length;
    } else {
      word.end = time;
      if (word.begin == null || word.begin >= time) word.begin = Math.max(0, time - 0.3);
    }
    changed();
    refresh(word);
  }
  const nudge = (side, by) => {
    const word = flat()[at]?.word;
    if (word && timed(word)) set(side, Math.max(0, word[side] + by));
  };

  // Holding the key or button for as long as a word is sung gives its start and end.
  function press() {
    const all = flat(), word = all[at]?.word;
    if (!word || held) return;
    remember();
    const now = player.currentTime;
    const before = all[at - 1]?.word;
    if (before && timed(before) && before.end > now && before.begin < now) before.end = now;
    held = { word, now };
    Object.assign(word, { begin: now, end: now + 0.3 });
    chips.get(word)?.classList.add('held');
  }
  function release() {
    if (!held) return;
    const { word, now } = held;
    held = null;
    // A quick tap keeps a short length until the next word starts.
    if (player.currentTime - now > 0.12) word.end = player.currentTime;
    chips.get(word)?.classList.remove('held');
    changed();
    refresh(word);
    select(at + 1);
  }

  /* ----- lines ----- */

  function row(line, l) {
    const words = (group, back) => group.map((word) => {
      const chip = el('button', { class: `ed-word${back ? ' back' : ''}${timed(word) ? '' : ' untimed'}`, type: 'button' }, word.text);
      chip.addEventListener('click', () => select(flat().findIndex((f) => f.word === word), true));
      chips.set(word, chip);
      return chip;
    });
    const field = (label, value, commit) => {
      const input = el('input', { 'aria-label': `${label}, line ${l + 1}`, placeholder: label });
      input.value = value;
      input.addEventListener('change', () => { remember(); commit(input.value); changed(); draw(); });
      return input;
    };
    const voice = el('select', { 'aria-label': `Voice, line ${l + 1}` },
      [...new Set(['v1', 'v2', ...model.agents.map((a) => a.id), line.agent].filter(Boolean))]
        .map((id) => el('option', { value: id }, model.agents.find((a) => a.id === id)?.name || (id === 'v1' ? 'Voice 1' : id === 'v2' ? 'Voice 2' : id))));
    voice.value = line.agent || 'v1';
    voice.addEventListener('change', () => { remember(); line.agent = voice.value; changed(); });
    const small = (label, onclick) => el('button', { class: 'ed-small', type: 'button', onclick }, label);
    const start = Math.min(...allWords(line).filter(timed).map((w) => w.begin), Infinity);
    return el('div', { class: 'ed-line' },
      el('div', { class: 'ed-head' },
        small(start === Infinity ? '▶ --' : `▶ ${stamp(start).slice(0, -4)}`, () => {
          const t = start === Infinity ? line.hint : start;
          if (t != null) player.currentTime = Math.max(0, t - 0.3);
          player.play();
        }),
        el('div', { class: 'ed-words' }, words(line.words), words(line.back, true)),
        voice,
        small('+ Line', () => {
          remember();
          model.lines.splice(l + 1, 0, { attrs: {}, agent: line.agent, div: line.div, extra: [], translation: '', back: [], words: [{ text: 'new', begin: null, end: null, space: true }] });
          changed();
          draw();
        }),
        small('Delete', () => { remember(); model.lines.splice(l, 1); changed(); draw(); })),
      el('div', { class: 'ed-fields' },
        field('Words (| splits syllables)', asText(line.words), (v) => { line.words = retext(line.words, v); }),
        field('Backing vocals', asText(line.back), (v) => { line.back = retext(line.back, v); }),
        ctx.lang && field(`Translation (${ctx.lang})`, line.translation, (v) => { line.translation = v.trim(); })));
  }

  function draw() {
    chips.clear();
    const top = list.scrollTop;
    list.replaceChildren(...model.lines.map(row));
    list.scrollTop = top;
    select(at);
    paint();
  }

  /* ----- waveform ----- */

  const view = () => {
    const width = canvas.clientWidth;
    // The playhead stays a third of the way in; while dragging the picture holds still.
    const from = drag ? drag.from : Math.max(0, player.currentTime - zoom / 3);
    return { width, from, x: (t) => ((t - from) / zoom) * width, t: (x) => from + (x / width) * zoom };
  };
  function paint() {
    const { width, from, x } = view();
    const height = canvas.clientHeight;
    if (!width) return;
    const ratio = devicePixelRatio || 1;
    if (canvas.width !== Math.round(width * ratio)) [canvas.width, canvas.height] = [Math.round(width * ratio), Math.round(height * ratio)];
    const g = canvas.getContext('2d');
    g.setTransform(ratio, 0, 0, ratio, 0, 0);
    g.clearRect(0, 0, width, height);
    const css = getComputedStyle(canvas);
    const color = (name) => css.getPropertyValue(name).trim();
    const ink = color('--mtrl-sys-color-on-surface');
    if (peaks) {
      g.fillStyle = color('--mtrl-sys-color-outline');
      for (let px = 0; px < width; px++) {
        const i = Math.floor((from + (px / width) * zoom) * peaks.rate);
        const j = Math.max(i + 1, Math.floor((from + ((px + 1) / width) * zoom) * peaks.rate));
        let loud = 0;
        for (let k = i; k < j; k++) loud = Math.max(loud, peaks.values[k] ?? 0);
        g.fillRect(px, 34 - loud * 30, 1, Math.max(1, loud * 60));
      }
    }
    const picked = flat()[at]?.word;
    g.font = `600 13px ${color('--font') || 'sans-serif'}`;
    g.textBaseline = 'middle';
    for (const { word, line } of flat()) {
      if (!timed(word) || word.end < from || word.begin > from + zoom) continue;
      const back = line.back.includes(word);
      const [a, b, y] = [x(word.begin), x(word.end), back ? height - 30 : height - 62];
      g.fillStyle = color(word === picked ? '--mtrl-sys-color-primary' : back ? '--mtrl-sys-color-tertiary-container' : '--mtrl-sys-color-secondary-container');
      g.beginPath();
      g.roundRect(a + 0.5, y, Math.max(2, b - a - 1), 28, 8);
      g.fill();
      g.save();
      g.clip();
      g.fillStyle = word === picked ? color('--mtrl-sys-color-on-primary') : ink;
      g.fillText(word.text, a + 6, y + 14);
      g.restore();
    }
    g.fillStyle = color('--mtrl-sys-color-error');
    g.fillRect(x(player.currentTime) - 1, 0, 2, height);
  }
  /** The word block under the pointer, and which part of it. */
  function hit(e) {
    const box = canvas.getBoundingClientRect(), px = e.clientX - box.left, py = e.clientY - box.top;
    const { x } = view();
    const low = py > box.height - 32;
    if (py < box.height - 66) return null;
    const all = flat();
    const i = all.findIndex(({ word, line }) => timed(word) && line.back.includes(word) === low && px >= x(word.begin) - 3 && px <= x(word.end) + 3);
    if (i < 0) return null;
    const { word } = all[i];
    const edge = Math.min(10, (x(word.end) - x(word.begin)) / 3);
    return { i, word, part: px < x(word.begin) + edge ? 'begin' : px > x(word.end) - edge ? 'end' : 'both' };
  }
  canvas.addEventListener('pointerdown', (e) => {
    const found = hit(e), { t, from } = view();
    const where = t(e.clientX - canvas.getBoundingClientRect().left);
    if (!found) { player.currentTime = Math.max(0, where); return paint(); }
    select(found.i);
    drag = { ...found, from, where, begin: found.word.begin, end: found.word.end, before: snapshot(), moved: false };
    canvas.setPointerCapture(e.pointerId);
  });
  canvas.addEventListener('pointermove', (e) => {
    if (!drag) {
      const part = hit(e)?.part;
      canvas.style.cursor = !part ? 'text' : part === 'both' ? 'grab' : 'ew-resize';
      return;
    }
    const { t } = view();
    const by = t(e.clientX - canvas.getBoundingClientRect().left) - drag.where;
    if (!drag.moved && Math.abs(by) < 0.01) return;
    drag.moved = true;
    const { word, part } = drag;
    if (part === 'begin') word.begin = Math.max(0, Math.min(drag.begin + by, drag.end - 0.02));
    else if (part === 'end') word.end = Math.max(drag.end + by, drag.begin + 0.02);
    else {
      word.begin = Math.max(0, drag.begin + by);
      word.end = word.begin + drag.end - drag.begin;
    }
    describe();
    paint();
  });
  const drop = () => {
    if (drag?.moved) {
      past.push(drag.before);
      changed();
    }
    drag = null;
    paint();
  };
  canvas.addEventListener('pointerup', drop);
  canvas.addEventListener('pointercancel', drop);
  canvas.addEventListener('wheel', (e) => {
    e.preventDefault();
    if (e.ctrlKey || e.shiftKey) zoom = Math.min(30, Math.max(2, zoom * (e.deltaY > 0 || e.deltaX > 0 ? 1.2 : 1 / 1.2)));
    else player.currentTime = Math.max(0, player.currentTime + (e.deltaY + e.deltaX) / 400);
    paint();
  }, { passive: false });

  /* ----- keys and buttons ----- */

  const typing = (e) => e.composedPath()[0].closest?.('input, textarea, select, dialog, m-dialog');
  function keydown(e) {
    if (typing(e)) return;
    const k = e.key.toLowerCase();
    let used = true;
    if ((e.ctrlKey || e.metaKey) && k === 'z') undo();
    else if ((e.ctrlKey || e.metaKey) && k === 's') save();
    else if (e.ctrlKey || e.metaKey || e.altKey) used = false;
    else if (k === ' ' && tapping) { if (!e.repeat) press(); }
    else if (k === ' ') player.paused ? player.play() : player.pause();
    else if (k === 's') set('begin', player.currentTime);
    else if (k === 'e') set('end', player.currentTime);
    else if (k === 'arrowup') select(at - 1, true);
    else if (k === 'arrowdown') select(at + 1, true);
    else if (k === 'arrowleft') player.currentTime = Math.max(0, player.currentTime - (e.shiftKey ? 0.2 : 2));
    else if (k === 'arrowright') player.currentTime += e.shiftKey ? 0.2 : 2;
    else used = false;
    if (used) { e.preventDefault(); e.stopImmediatePropagation(); }
  }
  function keyup(e) {
    if (e.key === ' ' && !typing(e)) { e.preventDefault(); e.stopImmediatePropagation(); release(); }
  }
  addEventListener('keydown', keydown, true);
  addEventListener('keyup', keyup, true);

  async function save() {
    document.activeElement?.blur();
    const missing = flat().findIndex((f) => !timed(f.word));
    if (missing >= 0) { select(missing); throw new Error('Some words have no time yet. The first one is selected.'); }
    model.lines = model.lines.filter((l) => allWords(l).length);
    if (!model.lines.length) throw new Error('There are no lines to save.');
    if (!(await ctx.save(toTtml(model, ctx.title), model.lines.map((l) => l.translation)))) return;
    dirty = false;
    localStorage.removeItem(ctx.draftKey);
    status.textContent = 'Saved';
  }

  const action = (label, onclick, variant = 'tonal') => el('m-button', { variant, onclick: ctx.guard(onclick) }, label);
  const tap = el('m-button', { variant: 'outlined' }, 'Tap timing: off');
  const hold = el('button', { class: 'ed-hold', type: 'button', hidden: true }, 'Hold while the word is sung');
  tap.addEventListener('click', () => {
    tapping = !tapping;
    tap.textContent = `Tap timing: ${tapping ? 'on' : 'off'}`;
    hold.hidden = !tapping;
  });
  hold.addEventListener('pointerdown', (e) => { hold.setPointerCapture(e.pointerId); press(); });
  hold.addEventListener('pointerup', release);
  hold.addEventListener('pointercancel', release);

  const root = el('div', { class: 'editor' },
    el('div', { class: 'ed-bar' },
      action('Save as your TTML', save, 'filled'), action('Undo', undo), tap, action('Close', () => ctx.leave(dirty)), status),
    canvas,
    el('div', { class: 'ed-bar' },
      chosen,
      action('Start here (S)', () => set('begin', player.currentTime)),
      action('End here (E)', () => set('end', player.currentTime)),
      action('Start −50 ms', () => nudge('begin', -0.05)), action('Start +50 ms', () => nudge('begin', 0.05)),
      action('End −50 ms', () => nudge('end', -0.05)), action('End +50 ms', () => nudge('end', 0.05)),
      action('Zoom in', () => { zoom = Math.max(2, zoom / 1.5); paint(); }),
      action('Zoom out', () => { zoom = Math.min(30, zoom * 1.5); paint(); }),
      hold),
    list);

  // Follows the song: the waveform scrolls and the word being sung lights up.
  let singing = null, last = -1;
  function loop() {
    frame = requestAnimationFrame(loop);
    if (player.paused && player.currentTime === last) return;
    last = player.currentTime;
    const now = flat().find((f) => timed(f.word) && f.word.begin <= last && last < f.word.end)?.word;
    if (now !== singing) {
      chips.get(singing)?.classList.remove('sung');
      chips.get(now)?.classList.add('sung');
      singing = now;
      if (now && !player.paused && !tapping) chips.get(now)?.scrollIntoView({ block: 'nearest' });
    }
    paint();
  }

  ctx.peaks.then((p) => { peaks = p; paint(); }, () => ctx.toast("The waveform couldn't be drawn for this audio."));
  const resize = new ResizeObserver(paint);
  resize.observe(canvas);
  loop();
  draw();
  // Open where the singing starts, so there is something on the waveform.
  const first = flat().find((f) => timed(f.word))?.word;
  if (first && player.currentTime < first.begin - 2) player.currentTime = first.begin - 1;
  status.textContent = '';

  return {
    root,
    close() {
      cancelAnimationFrame(frame);
      resize.disconnect();
      removeEventListener('keydown', keydown, true);
      removeEventListener('keyup', keyup, true);
    },
    restore(lines) {
      remember();
      model.lines = lines;
      changed();
      draw();
    },
  };
}
