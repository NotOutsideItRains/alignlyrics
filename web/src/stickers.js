// A picture of the person's own in place of the stars, stretched over each censored word. It is
// put inside the word's line, measured from where the renderer has the word, so it moves with the
// line in am-lyrics, braccato and plain text alike.

const KIND = 'alignlyrics-family-written';
/** 'stars' or 'image', for this device. */
export const writtenAs = () => localStorage.getItem(KIND) ?? 'stars';

/** A word as `mask` leaves it: its first letter, stars, its last; one or two letters are stars alone. */
export const STARRED = /\p{L}\*+\p{L}|(?<![\p{L}*])\*{1,2}(?![\p{L}*])/gu;

let picture = null, wanted = false, running = false;
const hosts = new Map();

/** The picture once it has loaded, or null when there is none or stars are wanted. */
export const sticker = () => (wanted ? picture : null);

/** Loads or drops the account's picture. `fresh` says a new one was uploaded. */
export async function useStickers(on = writtenAs() === 'image', fresh = false) {
  wanted = on;
  if (fresh) picture = null;
  if (on && !picture) {
    // With no picture saved, the stars stay.
    try { picture = await load(); } catch { picture = null; }
  }
  if (sticker() && !running) {
    running = true;
    requestAnimationFrame(frame);
  }
  if (fresh || !sticker()) clear();
}

/** The most a censored word is ever drawn at, a little over its size in a video. */
const WIDEST = 480, TALLEST = 320;

/**
 * The account's picture, made small. A large one is scaled down again for every word each time the
 * lyrics are painted, which makes them stutter. A GIF is left alone, so that it still moves.
 */
async function load() {
  const answer = await fetch(`/api/family/picture?v=${Date.now()}`);
  if (!answer.ok) throw new Error('No picture.');
  let blob = await answer.blob();
  const image = new Image();
  image.src = URL.createObjectURL(blob);
  await image.decode();
  if (blob.type === 'image/gif' || (image.naturalWidth <= WIDEST && image.naturalHeight <= TALLEST)) return image;
  // It is stretched over the word anyway, so each side is cut down on its own.
  const canvas = Object.assign(document.createElement('canvas'), { width: Math.min(WIDEST, image.naturalWidth), height: Math.min(TALLEST, image.naturalHeight) });
  canvas.getContext('2d').drawImage(image, 0, 0, canvas.width, canvas.height);
  blob = await new Promise((done) => canvas.toBlob(done, 'image/png'));
  const small = new Image();
  small.src = URL.createObjectURL(blob);
  await small.decode();
  URL.revokeObjectURL(image.src);
  return small;
}

export function saveWritten(kind, fresh) {
  localStorage.setItem(KIND, kind);
  return useStickers(kind === 'image', fresh);
}

function forget(host) {
  const state = hosts.get(host);
  state.watch.disconnect();
  for (const word of state.words) for (const image of word.images) image.remove();
  for (const el of state.hidden) el.removeAttribute(HIDDEN);
  state.style.remove();
  hosts.delete(host);
}

function clear() {
  for (const host of [...hosts.keys()]) forget(host);
  globalThis.CSS?.highlights?.delete('alignlyrics-starred');
}

/** The starred words under `root`, each as a range: a word may be split over several syllables. */
function find(root) {
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT, {
    acceptNode: (n) => (n.parentElement?.closest('style, script') ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT),
  });
  let whole = '';
  const nodes = [];
  for (let node; (node = walker.nextNode());) {
    nodes.push([whole.length, node]);
    whole += node.data;
  }
  const at = (index) => {
    let low = 0, high = nodes.length - 1;
    while (low < high) {
      const middle = (low + high + 1) >> 1;
      if (nodes[middle][0] <= index) low = middle;
      else high = middle - 1;
    }
    return [nodes[low][1], index - nodes[low][0]];
  };
  return [...whole.matchAll(STARRED)].map((match) => {
    const range = document.createRange();
    range.setStart(...at(match.index));
    const [node, offset] = at(match.index + match[0].length - 1);
    range.setEnd(node, offset + 1);
    return range;
  });
}

/** Marks a syllable that holds nothing but a starred word, or part of one. */
const HIDDEN = 'data-starred';

function follow(host) {
  const root = host.shadowRoot ?? host;
  // The stars are hidden, so they don't show through a faint or see-through picture. am-lyrics paints
  // its letters as a background, which only a rule on the syllable itself takes away.
  const style = document.createElement('style');
  const none = 'color: transparent !important; -webkit-text-fill-color: transparent !important; text-shadow: none !important;';
  style.textContent = `::highlight(alignlyrics-starred) { ${none} }
    [${HIDDEN}], [${HIDDEN}] * { ${none} background-image: none !important; background-color: transparent !important; }
    [${HIDDEN}]::before, [${HIDDEN}]::after, [${HIDDEN}] *::before, [${HIDDEN}] *::after { content: none !important; }`;
  (host.shadowRoot ?? document.head).append(style);
  const state = { root, style, words: [], hidden: [], ranges: [], bare: [], dirty: true };
  const ours = (node) => node.classList?.contains('censor-picture');
  // Our own pictures coming and going change nothing about where the words are.
  state.watch = new MutationObserver((changes) => {
    state.dirty ||= changes.some((c) => c.type !== 'childList' || ![...c.addedNodes, ...c.removedNodes].every(ours));
  });
  state.watch.observe(root, { childList: true, subtree: true, characterData: true });
  hosts.set(host, state);
  return state;
}

/** Finds the starred words again, and the syllables that can be hidden whole. */
function search(state) {
  const ranges = find(state.root);
  state.dirty = false;
  for (const el of state.hidden) el.removeAttribute(HIDDEN);
  state.hidden = [];
  const letters = (text) => text.replace(/[^\p{L}*]/gu, '');
  // A highlight has braccato painting the lyrics again on every frame, which makes them stutter,
  // so it is only for stars that can't be hidden by marking what holds them.
  state.bare = [];
  for (const range of ranges) {
    const around = range.commonAncestorContainer.nodeType === 1 ? range.commonAncestorContainer : range.commonAncestorContainer.parentElement;
    const inside = around.closest('.lyrics-syllable, .blyrics--word') ? [around.closest('.lyrics-syllable, .blyrics--word')]
      : [...around.querySelectorAll('.lyrics-syllable, .blyrics--word')].filter((el) => range.intersectsNode(el));
    let marked = '';
    for (const el of inside) {
      if (!letters(range.toString()).includes(letters(el.textContent))) continue;
      el.setAttribute(HIDDEN, '');
      state.hidden.push(el);
      marked += letters(el.textContent);
    }
    if (marked !== letters(range.toString())) state.bare.push(range);
  }
  // braccato draws each line twice, the copy on top for its sweep. One picture does for both.
  const before = state.words;
  state.words = ranges.filter((r) => !r.startContainer.parentElement?.closest('.blyrics-highlight-run')).map((range) => {
    // A word that hasn't moved in the page keeps its pictures, so they aren't made again.
    const same = before.findIndex((w) => w.node === range.startContainer && w.offset === range.startOffset);
    const images = same < 0 ? [] : before.splice(same, 1)[0].images;
    return { range, node: range.startContainer, offset: range.startOffset, line: lineOf(range.startContainer), images, rows: null, measured: 0 };
  });
  for (const word of before) for (const image of word.images) image.remove();
  return ranges;
}

/** The line a word is in. A picture put inside it slides, scales and blurs with it. */
const lineOf = (node) => node.parentElement?.closest('.lyrics-line, .blyrics--line, p') ?? node.parentElement;

const playing = (line) => line.matches('.active, .pre-active, .blyrics--active');

/** Whether a line that has been sung has gone faint again without its opacity saying so. */
const looked = new WeakMap();
function passed(line, host, now) {
  if (!line.matches('.lyrics-line, .blyrics--line') || playing(line)) return false;
  // Asking for styles is slow, so each line is asked about only now and then.
  let last = looked.get(line);
  if (!last || now - last.at > 500) {
    let opacity = 1;
    for (let el = line; el && el !== host; el = el.parentElement) opacity *= Number(getComputedStyle(el).opacity);
    looked.set(line, last = { at: now, faded: opacity > 0.9 });
  }
  return last.faded;
}

/** A word not yet sung is this faint, as the text around it is. */
const UNSUNG = 0.38;

/** The second of the song a renderer is showing. */
const clock = (host) => (host.localName === 'am-lyrics' ? host.currentTime / 1000 : host.clock?.() ?? host.currentTime);

/** When the syllable or word holding `node` is sung, or null where the renderer doesn't say. */
function when(node) {
  const am = node.parentElement?.closest('[data-start-time][data-end-time]:not(.lyrics-line)');
  if (am) {
    // Line timing puts the whole line in one piece, which lights at once rather than word by word.
    const line = /\s\S/.test(am.textContent.trim());
    return { begin: am.dataset.startTime / 1000, end: line ? am.dataset.startTime / 1000 : am.dataset.endTime / 1000 };
  }
  const word = node.parentElement?.closest('.blyrics--word[data-time]');
  if (!word) return null;
  const begin = Number(word.dataset.time);
  return { begin, end: word.classList.contains('blyrics-line-synced-word') ? begin : begin + Number(word.dataset.duration) };
}

/** How much of the word has been sung, from 0 to 1, so the picture fills as the text does. */
function sung(word, now) {
  if (word.first === undefined) {
    word.first = when(word.range.startContainer);
    word.last = when(word.range.endContainer);
  }
  const { first, last } = word;
  if (!first || !last || !Number.isFinite(now)) return 1;
  if (now < first.begin) return 0;
  return last.end > first.begin ? Math.min(1, (now - first.begin) / (last.end - first.begin)) : 1;
}

/** Where the word is within its line, one box for each row it is on. */
function measure(word) {
  const { range, line } = word;
  const rows = [];
  for (const r of range.getClientRects()) {
    if (!r.width) continue;
    const row = rows.find((o) => r.top < o.bottom - r.height / 2 && r.bottom > o.top + r.height / 2);
    if (!row) rows.push({ left: r.left, right: r.right, top: r.top, bottom: r.bottom });
    else Object.assign(row, { left: Math.min(row.left, r.left), right: Math.max(row.right, r.right), top: Math.min(row.top, r.top), bottom: Math.max(row.bottom, r.bottom) });
  }
  if (!rows.length) return null;
  // Measured within the line, so that however the line moves, the picture is already there.
  const box = line.getBoundingClientRect();
  const scale = box.width / line.offsetWidth || 1;
  return rows.map((row) => ({
    left: (row.left - box.left) / scale, top: (row.top - box.top) / scale,
    width: (row.right - row.left) / scale, height: (row.bottom - row.top) / scale,
  }));
}

/** Changes only what is different, as every change to a picture has it painted again. */
function set(image, key, value) {
  image.was ??= {};
  if (image.was[key] === value) return;
  image.was[key] = value;
  image.style[key] = value;
}

function draw(word, done) {
  const rows = word.rows;
  while (word.images.length > rows.length) word.images.pop().remove();
  // The sung part of a word split over rows fills the first row first.
  let lit = done.part * rows.reduce((sum, row) => sum + row.width, 0);
  rows.forEach((row, i) => {
    let image = word.images[i];
    if (!image) {
      image = word.images[i] = document.createElement('img');
      image.className = 'censor-picture';
      image.alt = '';
      image.setAttribute('aria-hidden', 'true');
      Object.assign(image.style, { position: 'absolute', objectFit: 'fill', maxWidth: 'none', margin: 0, pointerEvents: 'none', zIndex: 2 });
    }
    if (image.parentElement !== word.line) word.line.append(image);
    if (image.getAttribute('src') !== picture.src) image.src = picture.src;
    const part = done.faded ? 0 : Math.round(Math.max(0, Math.min(1, lit / row.width)) * 100);
    lit -= row.width;
    // A mask is costly to paint, so only the word being sung has one.
    const mask = part > 0 && part < 100 ? `linear-gradient(90deg, #000 ${part}%, rgba(0,0,0,${UNSUNG}) ${part}%)` : 'none';
    set(image, 'maskImage', mask);
    set(image, 'opacity', part > 0 ? '1' : String(UNSUNG));
    for (const key of ['left', 'top', 'width', 'height']) set(image, key, `${row[key].toFixed(1)}px`);
  });
}

/** Puts the pictures where the words are now. */
export function placeStickers() {
  if (!sticker()) return;
  for (const host of document.querySelectorAll('am-lyrics, braccato-lyrics, .tp-plain')) {
    if (!hosts.has(host)) follow(host);
  }
  let changed = false;
  const stars = [], todo = [], time = performance.now();
  // Everything is read first and written after, or the browser lays the page out again in between.
  for (const [host, state] of hosts) {
    if (!host.isConnected) {
      forget(host);
      changed = true;
      continue;
    }
    if (state.dirty || state.words.some((w) => !w.node.isConnected)) {
      state.ranges = search(state);
      changed = true;
    }
    stars.push(...state.bare);
    const view = host.getBoundingClientRect(), spare = view.height / 2;
    const near = new Map(), now = clock(host);
    for (const word of state.words) {
      const { line } = word;
      if (!line) continue;
      // A line far out of sight is left as it is: measuring in it makes the browser lay it out.
      if (!near.has(line)) {
        const box = line.getBoundingClientRect();
        near.set(line, box.bottom > view.top - spare && box.top < view.bottom + spare);
      }
      if (!near.get(line)) continue;
      // The words of the line being sung move a little; the others stay where they were.
      if (!word.rows || playing(line) || time - word.measured > 500) {
        word.rows = measure(word);
        word.measured = time;
      }
      if (!word.rows) continue;
      const part = sung(word, now);
      todo.push([word, { part, faded: part >= 1 && passed(line, host, time) }]);
    }
  }
  for (const [word, done] of todo) {
    // The pictures are placed from the line's corner.
    if (!word.line.dataset.censored) {
      word.line.dataset.censored = getComputedStyle(word.line).position;
      if (word.line.dataset.censored === 'static') word.line.style.position = 'relative';
    }
    draw(word, done);
  }
  if (changed && globalThis.Highlight) {
    if (stars.length) CSS.highlights.set('alignlyrics-starred', new Highlight(...stars));
    else CSS.highlights.delete('alignlyrics-starred');
  }
}

function frame() {
  if (!sticker()) {
    running = false;
    return;
  }
  placeStickers();
  requestAnimationFrame(frame);
}
