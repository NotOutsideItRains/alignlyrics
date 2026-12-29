// The page anyone can see. Text from the library is never parsed as HTML.
import logoSvg from './logo.svg';
import darkSvg from '@material-symbols/svg-400/rounded/dark_mode.svg';
import lightSvg from '@material-symbols/svg-400/rounded/light_mode.svg';
import { colorFrom } from './colors.js';

colorFrom('');
const root = document.documentElement;
root.dataset.themeMode = root.dataset.themeMode;

const $ = (id) => document.getElementById(id);
const icon = (svg) => svg.replace('<svg ', '<svg fill="currentColor" aria-hidden="true" ');

document.querySelector('.logo').innerHTML = logoSvg;
const modeButton = $('mode');
const drawMode = () => { modeButton.innerHTML = icon(root.dataset.themeMode === 'dark' ? lightSvg : darkSvg); };
modeButton.addEventListener('click', () => {
  const mode = root.dataset.themeMode === 'dark' ? 'light' : 'dark';
  root.dataset.themeMode = mode;
  try { localStorage.setItem('alignlyrics-mode', mode); } catch { /* private browsing */ }
  drawMode();
});
drawMode();

// The API examples say the address the visitor came by.
for (const node of document.querySelectorAll('#api code')) {
  const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) walker.currentNode.data = walker.currentNode.data.replace('{base}/api', `${location.origin}/api`);
}

// A line of our own, lit the way the lyrics are.
const demo = document.querySelector('.demo');
'Every word finds its moment and sings along'.split(' ').forEach((word, i) => {
  const span = document.createElement('span');
  span.textContent = word;
  span.style.setProperty('--at', i);
  demo.append(span, ' ');
});

async function ask(path) {
  const response = await fetch(`/api/public/${path}`);
  // An HTML page here is an error page from something in between, such as Cloudflare.
  const page = response.headers.get('content-type')?.includes('text/html');
  if (!response.ok) throw new Error((!page && await response.text()) || `Request failed (${response.status})`);
  return response.json();
}

function el(tag, className, text) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}

ask('stats').then((s) => {
  $('s-songs').textContent = s.songs;
  $('s-synced').textContent = s.synced;
  $('s-ai').textContent = s.ai;
  $('s-lent').textContent = s.lent_hours;
}).catch(() => {});

ask('leaderboard').then((lenders) => {
  if (!lenders.length) return;
  $('lenders').hidden = false;
  $('ranks').replaceChildren(...lenders.map((l, i) => {
    const item = el('li');
    const who = el('div', 'who');
    who.append(el('b', '', l.name), el('small', '', `${l.lent_hours} h lent · ${l.used_hours} h used`));
    item.append(el('span', 'rank', String(i + 1)), who, el('span', 'ratio', l.ratio === null ? '∞' : l.ratio.toFixed(2)));
    return item;
  }));
}).catch(() => {});

const PAGE = 30;
let filter = '';
let shown = 0;
let turn = 0;

function row(song) {
  const item = el('li');
  const who = el('div', 'who');
  who.append(el('b', '', song.title), el('small', '', song.artist || 'Unknown artist'));
  const marks = el('div', 'marks');
  if (song.ai) marks.append(el('span', 'mark ai', 'AI-made'));
  if (song.explicit) marks.append(el('span', 'mark', 'Explicit'));
  if (song.language) marks.append(el('span', 'mark quiet-mark', song.language.toUpperCase()));
  item.append(who, marks);
  return item;
}

/** Fills the list from the start, or adds the next page to it. */
async function load(more = false) {
  const mine = ++turn;
  const query = new URLSearchParams({ q: $('search').value.trim(), limit: PAGE, offset: more ? shown : 0 });
  if (filter) query.set(filter, 'true');
  try {
    const page = await ask(`songs?${query}`);
    if (mine !== turn) return;
    if (!more) {
      shown = 0;
      $('songs').replaceChildren();
    }
    shown += page.songs.length;
    $('songs').append(...page.songs.map(row));
    $('found').textContent = page.total ? `${page.total} ${page.total === 1 ? 'song' : 'songs'}` : 'Nothing found.';
    $('more').hidden = shown >= page.total;
  } catch (e) {
    if (mine === turn) $('found').textContent = e.message;
  }
}

let typing;
$('search').addEventListener('input', () => {
  clearTimeout(typing);
  typing = setTimeout(load, 350);
});
$('more').addEventListener('click', () => load(true));
for (const chip of document.querySelectorAll('.chips button')) {
  chip.addEventListener('click', () => {
    filter = chip.dataset.filter;
    for (const other of document.querySelectorAll('.chips button')) other.setAttribute('aria-pressed', String(other === chip));
    load();
  });
}
load();
