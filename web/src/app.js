// Only the parts of the library the page uses; all of them together were most of its weight.
import 'material/elements/css/button';
import 'material/elements/css/button-group';
import 'material/elements/css/chips';
import 'material/elements/css/dialog';
import 'material/elements/css/extended-fab';
import 'material/elements/css/icon-button';
import 'material/elements/css/loading-indicator';
import 'material/elements/css/menu';
import 'material/elements/css/navigation-bar';
import 'material/elements/css/navigation-rail';
import 'material/elements/css/progress';
import 'material/elements/css/slider';
import 'material/elements/css/snackbar';
import 'material/elements/css/divider';
import 'material/elements/css/ripple';
import { defineButton, defineButtonGroup, defineChips, defineDialog, defineExtendedFab, defineIconButton, defineLoadingIndicator, defineMenu, defineNavigationBar, defineNavigationRail, defineProgress, defineSlider, defineSnackbar } from 'material/elements';
import '@uimaxbai/am-lyrics/am-lyrics.js';
import { braccato } from './braccato.js';

import { editDetails } from './details.js';
import { offerScore } from './score.js';
import { saveWritten, useStickers, writtenAs } from './stickers.js';
import { HELD_BACK, byWord, cleanSound, cleanTtml, familyOn, holdsBack, overSound, saveFamily, spansOf } from './family.js';
import libraryIconSvg from '@material-symbols/svg-400/rounded/library_music.svg';
import libraryFillSvg from '@material-symbols/svg-400/rounded/library_music-fill.svg';
import searchIconSvg from '@material-symbols/svg-400/rounded/search.svg';
import addIconSvg from '@material-symbols/svg-400/rounded/add.svg';
import backIconSvg from '@material-symbols/svg-400/rounded/arrow_back.svg';
import moreIconSvg from '@material-symbols/svg-400/rounded/more_vert.svg';
import unfeatureIcon from '@material-symbols/svg-400/rounded/close.svg';
import playIconSvg from '@material-symbols/svg-400/rounded/play_arrow-fill.svg';
import pauseIconSvg from '@material-symbols/svg-400/rounded/pause-fill.svg';
import rewindIconSvg from '@material-symbols/svg-400/rounded/replay_5.svg';
import forwardIconSvg from '@material-symbols/svg-400/rounded/forward_5.svg';
import videoIconSvg from '@material-symbols/svg-400/rounded/videocam.svg';
import noVideoIconSvg from '@material-symbols/svg-400/rounded/videocam_off.svg';
import logoSvg from './logo.svg';
import settingsIconSvg from '@material-symbols/svg-400/rounded/settings.svg';
import devicesIconSvg from '@material-symbols/svg-400/rounded/devices.svg';
import darkIconSvg from '@material-symbols/svg-400/rounded/dark_mode.svg';
import lightIconSvg from '@material-symbols/svg-400/rounded/light_mode.svg';
import { editor, fromText, fromTtml } from './editor.js';
import { maker, renderJob } from './maker.js';
import { videos } from './videos.js';
import { feed, profile } from './feed.js';
import forYouIconSvg from '@material-symbols/svg-400/rounded/smart_display.svg';
import forYouFillSvg from '@material-symbols/svg-400/rounded/smart_display-fill.svg';
import videosIconSvg from '@material-symbols/svg-400/rounded/video_library.svg';
import videosFillSvg from '@material-symbols/svg-400/rounded/video_library-fill.svg';
import makerIconSvg from '@material-symbols/svg-400/rounded/movie.svg';
import makerFillSvg from '@material-symbols/svg-400/rounded/movie-fill.svg';

import { colorFrom } from './colors.js';
import { tunePlayer } from './tune.js';
import { credits, featured, isFeatured, namesIn, setFeatured, starred } from './featured.js';
import { morph } from './morph.js';
import { avatar, balance, keepSettingsApart, thanks, waiting } from './me.js';
import { waitCard } from './waitcard.js';
import { figures, shownSwitch } from './sharing.js';
import tuneSvg from './tune-logo.svg';
for (const define of [defineButton, defineButtonGroup, defineChips, defineDialog, defineExtendedFab, defineIconButton, defineLoadingIndicator, defineMenu, defineNavigationBar, defineNavigationRail, defineProgress, defineSlider, defineSnackbar]) define();
// The icon files have no colour of their own; this makes each take its button's.
const [libraryIcon, libraryFill, searchIcon, addIcon, backIcon, moreIcon, playIcon, pauseIcon, rewindIcon, forwardIcon, darkIcon, lightIcon, videoIcon, noVideoIcon, settingsIcon, devicesIcon] =
  [libraryIconSvg, libraryFillSvg, searchIconSvg, addIconSvg, backIconSvg, moreIconSvg, playIconSvg, pauseIconSvg, rewindIconSvg, forwardIconSvg, darkIconSvg, lightIconSvg, videoIconSvg, noVideoIconSvg, settingsIconSvg, devicesIconSvg]
    .map((svg) => svg.replace('<svg ', '<svg fill="currentColor" '));

const [makerIcon, makerFill, videosIcon, videosFill] = [makerIconSvg, makerFillSvg, videosIconSvg, videosFillSvg].map((svg) => svg.replace('<svg ', '<svg fill="currentColor" '));

const [forYouIcon, forYouFill] = [forYouIconSvg, forYouFillSvg].map((svg) => svg.replace('<svg ', '<svg fill="currentColor" '));

const $ = (selector) => document.querySelector(selector);
const player = $('#player');
const BUSY = ['waiting', 'downloading', 'separating', 'finding', 'aligning'];
// Shorter than this is more likely a mistake than a word.
const SHORT_WORD = 0.06, LONG_OVERLAP = 0.4;

let songs = [], filter = 'all', query = '';
// The open song. `view` counts screen changes, so a slow answer doesn't pull the reader back.
let current = null, source = 'own', view = 0;
let lyrics = null, odd = [], oddAt = -1, seeking = false, speed = 1, sound = 'audio';
let editing = null, making = null;
// The feed or profile on screen.
let social = null;
// The language lyrics are translated into, or '' for none.
let lang = localStorage.getItem('alignlyrics-lang') ?? '';

/** An element with attributes, listeners (on...) and children. Text is never parsed as HTML. */
function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value);
    else node.setAttribute(name, value === true ? '' : value);
  }
  node.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

const url = (song, what) => `/api/songs/${encodeURIComponent(song.file)}${what ? `/${what}` : ''}`;
const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

async function call(path, options) {
  let response;
  try { response = await fetch(path, options); }
  catch { throw new Error("AlignLyrics isn't running. Start it again, then reload this page."); }
  // Signed out, here or from somewhere else.
  if (response.status === 401 && response.headers.has('x-sign-in')) location.replace('/accounts');
  // Starting work may have taken credits.
  if (response.ok && options?.method === 'POST') refreshMe();
  if (!response.ok) {
    // An HTML page here is an error page from something in between, such as Cloudflare.
    const page = response.headers.get('content-type')?.includes('text/html');
    const error = new Error((!page && await response.text()) || `Request failed (${response.status})`);
    error.status = response.status;
    throw error;
  }
  return response;
}
const json = async (path) => (await call(path)).json();

/* ---------- Who is signed in ---------- */

// Nobody while the hidden browser draws a video.
let me = null;
const badges = () => document.querySelectorAll('.me');
function showMe() {
  for (const badge of badges()) {
    badge.replaceChildren(...(me.credits === null ? [] : [el('b', {}, String(me.credits))]), avatar(me));
    badge.setAttribute('aria-label', `Your account: ${me.name}, ${balance(me)}`);
    badge.title = `${me.name}, ${balance(me)}`;
  }
  showMine();
}

/** Who you are and your sharing ratio, above the library. */
function showMine() {
  const box = $('#mine');
  box.hidden = !me.sharing;
  if (!me.sharing) return;
  box.replaceChildren(
    el('button', { class: 'sh-who', title: 'Your profile', onclick: () => openProfile(me.id) },
      avatar(me), el('span', {}, el('b', {}, me.name), el('small', {}, `@${me.username}`))),
    figures(el, me.sharing, true),
    shownSwitch({ el, guard, call, toast, sharing: me.sharing }));
}
async function refreshMe() {
  if (!me) return;
  const found = await fetch('/api/account/session').then((r) => r.json()).catch(() => null);
  if (!found) return;
  // Signed out, or someone else signed in from another tab.
  if (found.me?.id !== me.id) return location.replace(found.me ? '/' : '/accounts');
  const next = { ...found.me, sharing: found.sharing };
  if (JSON.stringify(next) === JSON.stringify(me)) return;
  me = next;
  showMe();
}
// A job that fails gives its credits back without anything being asked.
setInterval(() => { if (!document.hidden) refreshMe(); }, 20000);
const send = (name, body, replace) =>
  call(`/api/files/${encodeURIComponent(name)}${replace ? '?replace=true' : ''}`, { method: 'PUT', body });

function toast(message) {
  document.querySelector('m-snackbar')?.remove();
  const bar = el('m-snackbar', { message });
  document.body.append(bar);
  requestAnimationFrame(() => bar.show());
}
const guard = (work) => (...args) => Promise.resolve(work(...args)).catch((e) => toast(e.message));

/** Resolves true when the person picks the action. */
function ask(headline, text, action) {
  return new Promise((resolve) => {
    let answer = false;
    const close = (value) => { answer = value; dialog.close(); };
    const dialog = el('m-dialog', { headline },
      el('p', {}, text),
      el('m-button', { slot: 'actions', variant: 'text', onclick: () => close(false) }, 'Cancel'),
      el('m-button', { slot: 'actions', variant: 'filled', onclick: () => close(true) }, action));
    dialog.addEventListener('close', () => { setTimeout(() => dialog.remove(), 400); resolve(answer); });
    document.body.append(dialog);
    requestAnimationFrame(() => dialog.show());
  });
}

/* ---------- Names and art ---------- */

/** Whose lyrics a song has, in a line: "Your TTML, generated by Sam". */
function whose(song) {
  const by = (mine, name) => (mine ? 'you' : name ?? 'someone else');
  const ttml = song.ttml && (song.ttml_mine ? 'Your TTML' : `TTML by ${by(false, song.ttml_by)}`);
  const made = song.aligned && `${ttml ? 'generated' : 'Generated'} by ${by(song.synced_mine || song.local, song.synced_by)}`;
  return [ttml, made].filter(Boolean).join(', ');
}

/** Asks before a TTML takes the place of one that is there. */
const replaceTtml = (song, subject = 'This song already has one.') =>
  ask(song.ttml_mine ? 'Replace your TTML?' : `Replace the TTML by ${song.ttml_by ?? 'someone else'}?`,
    `${subject} The old file is kept beside it as a backup.`, 'Replace');

/** "Artist - Title" file names split in two. */
function names(song) {
  if (song.fixed) return { title: song.fixed.title, artist: song.fixed.artists };
  const at = song.name.indexOf(' - ');
  return at < 0 ? { title: song.name, artist: '' } : { artist: song.name.slice(0, at), title: song.name.slice(at + 3) };
}

/** A scalloped Material shape with `bumps` sides. */
function shape(bumps) {
  const points = Array.from({ length: 120 }, (_, i) => {
    const a = (i / 120) * Math.PI * 2, r = 46 + 4 * Math.cos(a * bumps);
    return `${(50 + r * Math.cos(a)).toFixed(1)} ${(50 + r * Math.sin(a)).toFixed(1)}`;
  });
  return `M${points.join('L')}Z`;
}

function art(name, cover) {
  const hash = [...name].reduce((h, c) => (h * 31 + c.codePointAt(0)) >>> 0, 7);
  const box = el('div', { class: `art tone${hash % 3}` });
  box.innerHTML = `<svg viewBox="0 0 100 100" aria-hidden="true"><path d="${shape([4, 6, 8, 12][hash % 4])}"/></svg>`;
  box.append(el('span', { 'aria-hidden': 'true' }, [...name.replace(/^[^\p{L}\p{N}]+/u, '')][0]?.toUpperCase() ?? '♪'));
  // A cover the app holds is asked for at about the size it is shown.
  if (cover) box.append(el('img', { src: cover.startsWith('/api/') ? `${cover}?small` : cover, alt: '', loading: 'lazy', referrerpolicy: 'no-referrer', onerror: (e) => e.target.remove() }));
  return box;
}

/** A button there is no room for on a phone, where the menu has the same thing. */
const wide = (node) => (node.classList.add('wide'), node);
/** The explicit and AI marks beside a title. */
const marks = (song) => [
  song.explicit && el('span', { class: 'mark', title: 'Explicit' }, 'E'),
  song.ai && el('span', { class: 'mark ai', title: song.ai_from ? `AI-made music, says ${song.ai_from}` : 'AI-made music' }, 'AI'),
];

function empty(title, text, ...children) {
  return el('div', { class: 'empty' }, el('h2', {}, title), text && el('p', {}, text), ...children);
}
const button = (label, onclick, variant = 'filled') => el('m-button', { variant, size: 'm', onclick: guard(onclick) }, label);

/* ---------- Screens ---------- */

function screen(id) {
  view++;
  editing?.close();
  editing = null;
  making?.close();
  making = null;
  social?.close();
  social = null;
  // A profile has an address of its own; no other screen does.
  if (id !== 'profile' && location.hash.startsWith('#u=')) history.replaceState(null, '', location.pathname);
  player.pause();
  leaveKaraoke();
  if (id !== 'song') { colorFrom(null); current = null; lyrics = null; player.removeAttribute('src'); player.load(); $('#song').replaceChildren(); }
  for (const section of document.querySelectorAll('.view')) section.hidden = section.id !== id;
  for (const nav of [$('m-navigation-rail'), $('m-navigation-bar')]) nav.value = ['find', 'maker', 'videos', 'foryou'].includes(id) ? id : id === 'profile' ? 'foryou' : 'library';
  return view;
}

/* ---------- Library ---------- */

async function loadSongs() {
  const [list, names] = await Promise.all([json('/api/songs'), json('/api/featured').catch(() => featured())]);
  songs = list;
  setFeatured(names);
  if (current) current = songs.find((s) => s.name === current.name && s.audio === current.audio) ?? songs.find((s) => s.name === current.name) ?? null;
}

/** Adds or takes off a featured artist. Only the owner is offered this, and only the owner may. */
async function feature(name, on) {
  setFeatured(await (await call('/api/featured', { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ name, on }) })).json());
  toast(on ? `${name} is featured.` : `${name} is no longer featured.`);
}

/** The featured artists above the library. Pressing one shows their songs; pressing again, all of them. */
function drawFeatured() {
  const box = $('#featured');
  box.hidden = !featured().length;
  const picked = $('#filter').value.trim().toLowerCase();
  box.replaceChildren(el('h2', {}, 'Featured artists'), el('ul', {}, featured().map((name) => {
    const own = songs.find((s) => s.cover && credits(names(s).artist, name));
    const on = picked === name.toLowerCase();
    return el('li', {},
      el('button', { class: 'card', 'aria-pressed': String(on), onclick: () => { $('#filter').value = on ? '' : name; drawLibrary(); } },
        art(name, own?.cover), el('b', {}, name)),
      me?.owner && el('m-icon-button', { icon: unfeatureIcon, variant: 'tonal', 'aria-label': `Stop featuring ${name}`, title: 'Stop featuring', onclick: guard(async () => {
        await feature(name, false);
        if (on) $('#filter').value = '';
        drawLibrary();
      }) }));
  })));
}

function drawLibrary() {
  drawFeatured();
  const wanted = { all: () => true, mine: (s) => s.ttml_mine || s.synced_mine, own: (s) => s.ttml, made: (s) => s.aligned, todo: (s) => !s.ttml && !s.aligned }[filter];
  const q = $('#filter').value.trim().toLowerCase();
  const found = songs.filter((s) => wanted(s) && `${s.name} ${s.fixed?.artists ?? ''} ${s.fixed?.title ?? ''}`.toLowerCase().includes(q)).sort((a, b) => b.added - a.added);
  countSongs();
  $('#grid').replaceChildren(...found.map((song, i) => {
    const { title, artist } = names(song);
    // One quiet line saying where its lyrics stand.
    const state = song.ttml || song.aligned ? `${whose(song)}${song.audio ? '' : ', no audio'}`
      : song.lyrics ? 'Ready to time' : 'No lyrics';
    return el('li', { style: `--i: ${Math.min(i, 12)}` }, el('button', { class: 'card', onclick: guard(() => open(song)) },
      art(title, song.cover),
      el('b', {}, title, marks(song)),
      artist && el('small', {}, starred(artist)),
      el('span', { class: `state${song.ttml || song.aligned ? '' : ' waiting'}` }, state)));
  }));
  const none = $('#none');
  none.hidden = found.length > 0;
  none.replaceChildren(...(songs.length
    ? [empty('Nothing here', 'No song in the library matches that.')]
    : [empty('The library is empty', 'Drop TTML files and songs anywhere on this page, or find a song to get started.',
        el('div', { class: 'actions' },
          button('Import files', () => pick()),
          button('Find music', () => screen('find'), 'tonal')))]));
}

function countSongs() {
  const timed = songs.filter((s) => s.ttml || s.aligned).length;
  const here = songs.filter((s) => s.aligned).length;
  $('#count').textContent = !songs.length ? ''
    : [`${songs.length} ${songs.length === 1 ? 'song' : 'songs'}`, `${timed} with timed lyrics`, here && `${here} timed here`].filter(Boolean).join(', ');
}

// The cards arrive one after another the first time only, not on every change to the library.
let arrived = false;

async function library() {
  screen('library');
  // The ratio may have been switched on or off on the profile just left.
  refreshMe();
  try {
    await loadSongs();
  } catch (e) {
    // The stand-ins would otherwise shimmer for good.
    if (!arrived) {
      $('#grid').replaceChildren();
      $('#none').hidden = false;
      $('#none').replaceChildren(empty("Couldn't reach the library", 'Check that AlignLyrics is running and this device can reach it.',
        el('div', { class: 'actions' }, button('Try again', () => location.reload()))));
    }
    throw e;
  }
  $('#grid').removeAttribute('aria-busy');
  $('#grid').classList.toggle('arriving', !arrived);
  arrived = true;
  drawLibrary();
  guard(findCovers)();
}

// Songs already asked about, so a song with no cover is looked up once per visit to the page.
const looked = new Set();
let looking = false;
/** Fills in missing covers one song at a time, showing each as it arrives. */
async function findCovers() {
  if (looking) return;
  looking = true;
  let offline = false;
  try {
    let song;
    while ((song = songs.find((s) => (!s.cover || !s.tagged) && !looked.has(s.file)))) {
      looked.add(song.file);
      try {
        if (!song.tagged) await call(url(song, 'tags'), { method: 'POST' }).catch((e) => { if (song.cover) throw e; });
        if (!song.cover) await call(url(song, 'cover'), { method: 'POST' });
      }
      catch (e) {
        // Without a key or the server, only pictures inside the files can be found.
        if (e.status !== 404 && !offline) {
          offline = true;
          if (e.status !== 428) toast(`Could not look up covers. ${e.message}`);
        }
        continue;
      }
      await loadSongs();
      const got = songs.find((s) => s.file === song.file);
      if (!$('#library').hidden) drawLibrary();
      if (got?.cover && current?.file === got.file) {
        $('#song .head .art')?.replaceWith(art(names(got).title, got.cover));
        colorFrom(url(got, 'art'));
      }
    }
  } finally {
    looking = false;
  }
}

/* ---------- One song ---------- */

async function open(song) {
  const mine = screen('song');
  current = song;
  source = song.ttml ? 'own' : 'made';
  sound = 'audio';
  $('#song').replaceChildren(el('m-loading-indicator', { 'aria-label': 'Opening the song' }));
  await loadSongs();
  if (mine !== view || !current) return;
  build();
  const job = await json(jobOf(current));
  if (mine !== view) return;
  if (current.audio && !current.video_checked && showVideos && autoVideo()) guard(findVideo)(current);
  if (BUSY.includes(job.stage) && job.song === current.file) return watch();
  await showLyrics();
}

/** Where to ask how the work on a song stands. */
const jobOf = (song, karaoke) => `/api/job?song=${encodeURIComponent(song.file)}${karaoke ? '&karaoke=true' : ''}`;

/** A player button's words, in an element a phone can hide in favour of an icon or a number. */
const say = (button, text, short) => button.replaceChildren(el('span', { class: 'label' }, text), ...(short ? [el('span', { class: 'short' }, short)] : []));

const phone = matchMedia('(max-width: 700px)');
// Turning the phone over changes what the menu has to hold.
phone.addEventListener('change', () => { if (current && !editing && !$('#song').hidden) refresh(); });

/** Timed on this PC by the helper, which the server knows nothing of: nothing to edit or translate there. */
const localOnly = (song) => song.local && !song.ttml;

/** Lays out the song's header, lyrics stage and player. */
/** `keep` leaves the player alone; the caller puts the old one back. */
function build(keep) {
  const song = current;
  const { title, artist } = names(song);
  const items = [
    ['ttml', song.ttml ? 'Replace the TTML' : 'Add a TTML'],
    !song.audio && ['audio', 'Add the audio'],
    ['paste', song.lyrics ? null : 'Paste lyrics to time'],
    song.audio && song.lyrics && ['time', song.aligned ? 'Time the words again' : 'Time the words'],
    song.aligned && ['save-ttml', 'Export generated TTML'],
    song.aligned && ['save-lrc', 'Export enhanced LRC'],
    song.ttml && ['save-own', song.ttml_mine ? 'Export your TTML' : 'Export the TTML'],
    !localOnly(song) && (song.ttml || song.aligned || song.lyrics) && song.audio && ['edit', 'Edit timing and words'],
    !localOnly(song) && (song.ttml || song.aligned) && ['translate', 'Translate'],
    // A song only the helper knows has nothing on the server to correct.
    !song.local && ['details', 'Edit details'],
    ['explicit', song.explicit ? 'Remove explicit mark' : 'Mark as explicit'],
    ['ai', song.ai ? 'Remove AI mark' : 'Mark as AI-made'],
    song.audio && song.video === null && ['video-find', 'Find a music video'],
    song.audio && ['video-link', 'Use a YouTube link'],
    // A song only the helper knows has nowhere on the server to keep it.
    song.audio && !song.local && ['video-upload', 'Upload a video'],
    song.video !== null && ['video-drop', 'Remove the video'],
    song.video !== null && ['video-show', showVideos ? 'Hide music videos' : 'Show music videos'],
    song.video !== null && showVideos && ['video-glow', glow ? 'Turn off video glow' : 'Turn on video glow'],
    // A phone's player has no room for these, so they live here.
    phone.matches && song.audio && ['speed', `Speed: ${speed}×`],
    phone.matches && song.vocals && ['vocals', sound === 'vocals' ? 'Play the full song' : 'Play the vocals only'],
    ['renderer', `Show lyrics with ${otherRenderer()}`],
    // Every name in the line can be featured, and any featured one that has a comma of its own.
    ...(me?.owner ? [...new Set([...featured().filter((n) => credits(artist, n)), ...namesIn(artist)])]
      .map((name) => [`feature:${name}`, isFeatured(name) ? `Stop featuring ${name}` : `Feature ${name}`]) : []),
    helper && song.local && ['save-server', 'Save this sync to the server'],
    me?.owner && ['remove', 'Remove from library'],
  ].filter((item) => item && item[1]);
  const menu = el('m-menu', { anchor: 'more', position: 'bottom-end' }, items.map(([value, label]) => el('m-menu-item', { value }, label)));
  menu.addEventListener('select', guard((e) => act(e.detail.itemId ?? e.detail.item?.id ?? e.detail.value)));

  const sources = !(song.ttml && song.aligned) ? null : el('m-button-group',
    { kind: 'connected', selection: 'single', required: true, variant: 'tonal', 'aria-label': 'Which lyrics' },
    el('m-button-group-item', { value: 'own', selected: source === 'own' }, song.ttml_mine ? 'Yours' : song.ttml_by ?? 'TTML'),
    el('m-button-group-item', { value: 'made', selected: source === 'made' }, 'Generated'));
  sources?.addEventListener('change', guard((e) => { source = [e.detail.value].flat()[0]; return showLyrics(true); }));

  colorFrom(song.cover ? `${url(song, 'art')}?small` : null);
  $('#song').classList.remove('editing');
  $('#song').replaceChildren(
    el('header', { class: 'head' },
      el('m-icon-button', { icon: backIcon, variant: 'tonal', 'aria-label': 'Back to library', onclick: guard(library) }),
      art(title, song.cover),
      el('div', { class: 'names' }, el('h2', {}, title, marks(song)),
        (artist || song.fixed || song.ttml || song.aligned) && el('small', {}, [...starred(artist)].concat([song.fixed?.album, song.fixed?.year, whose(song)].filter(Boolean).flatMap((part, i) => (artist || i ? [' · ', part] : [part]))))),
      sources,
      !localOnly(song) && song.audio && (song.ttml || song.aligned || song.lyrics) && wide(button('Edit', () => edit(), 'text')),
      !localOnly(song) && (song.ttml || song.aligned) && wide(button(lang ? `Translation: ${lang}` : 'Translate', () => chooseLanguage(), 'text')),
      el('m-icon-button', { id: 'more', icon: moreIcon, 'aria-label': 'More actions' })),
    menu,
    el('div', { class: 'watch' }, clip(song), el('div', { class: 'stage', id: 'stage' }, el('m-loading-indicator', { 'aria-label': 'Loading the lyrics' }))),
    ...(song.audio && !keep ? [controls(song)] : []));
  if (song.audio && !keep) {
    guard(() => load(song, sound))();
  }
}

/** The song's own word timing, which says when to silence: what is shown if it times words, else what does. */
async function timedFor(song) {
  const kinds = [song.ttml && 'ttml', song.aligned && 'generated'].filter(Boolean);
  if (source !== 'own') kinds.reverse();
  let lines = '';
  for (const kind of kinds) {
    const text = await (await call(url(song, kind))).text();
    if (byWord(text)) return text;
    lines ||= text;
  }
  return lines;
}

/** Where a sound of the song is played from: a censored copy in family friendly mode. */
async function soundOf(song, which) {
  if (!familyOn() || which === 'instrumental') return url(song, which);
  const timed = await timedFor(song);
  if (holdsBack(song.explicit, timed ? [timed] : [])) throw new Error(HELD_BACK);
  if (!timed) {
    toast("Family friendly mode couldn't check this song, as it has no timed lyrics.");
    return url(song, which);
  }
  const spans = spansOf(timed);
  return spans.length ? cleanSound(call, { file: song.file, vocals: which === 'vocals' }, spans) : url(song, which);
}

let asking = 0;
/** Puts a sound in the player, unless another was asked for meanwhile. */
async function load(song, which) {
  const mine = ++asking;
  // Nothing uncensored may start while the copy is being made.
  if (familyOn()) {
    player.pause();
    player.removeAttribute('src');
    player.load();
  }
  const from = await soundOf(song, which);
  if (mine !== asking || current?.file !== song.file) return false;
  player.src = from;
  player.playbackRate = speed;
  return true;
}

addEventListener('familychange', guard(async () => {
  if (current && !editing && !$('#song').hidden) {
    build();
    await showLyrics();
  } else {
    asking++;
    player.pause();
    player.removeAttribute('src');
  }
}));

function controls(song) {
  const slider = el('m-slider', { min: 0, max: 1, step: 0.01, value: 0, 'aria-label': 'Position in the song' });
  slider.addEventListener('input', (e) => { seeking = true; if (e.detail) player.currentTime = e.detail.value; });
  slider.addEventListener('change', (e) => { seeking = false; if (e.detail) player.currentTime = e.detail.value; });
  const rate = el('m-button', { variant: 'text', 'aria-label': 'Speed', onclick: () => {
    speed = { 1: 0.75, 0.75: 0.5, 0.5: 1 }[speed];
    player.playbackRate = speed;
    rate.textContent = `${speed}×`;
  } }, `${speed}×`);
  rate.className = 'rate';
  const vocals = song.vocals && el('m-button', { variant: 'text', onclick: guard(async () => {
    await hear(sound === 'audio' ? 'vocals' : 'audio');
  }) }, sound === 'vocals' ? 'Vocals only' : 'Full song');
  if (vocals) vocals.className = 'vocals';
  const on = $('#shell').classList.contains('karaoke');
  const sing = el('m-button', { id: 'karaoke', variant: on ? 'filled' : 'tonal', title: 'Karaoke', 'aria-label': 'Karaoke', onclick: guard(toggleKaraoke) },
    el('span', { class: 'label' }, on ? 'Exit karaoke' : 'Karaoke'));
  const play = el('button', { id: 'play', 'aria-label': 'Play', onclick: guard(toggle) });
  play.innerHTML = playIcon;
  return el('footer', { class: 'player' },
    el('div', { class: 'seek' }, el('time', { id: 'now' }, '0:00'), slider, el('time', { id: 'length' }, '0:00')),
    el('div', { class: 'controls' },
      el('div', { class: 'side' }, rate, sing, vocals, el('m-button', { id: 'odd', variant: 'outlined', hidden: true, onclick: guard(nextOdd) })),
      el('div', { class: 'transport' },
        el('m-icon-button', { icon: rewindIcon, size: 'm', 'aria-label': 'Back 5 seconds', onclick: () => jump(-5) }),
        play,
        el('m-icon-button', { icon: forwardIcon, size: 'm', 'aria-label': 'Forward 5 seconds', onclick: () => jump(5) })),
      el('div', { class: 'side end' }, videoSwitch(), rendererSwitch())));
}

const toggle = () => (player.paused ? player.play() : player.pause());

/** Changes which sound of the song plays, carrying on from the same place. */
async function hear(which) {
  const at = player.currentTime, playing = !player.paused, mine = view;
  sound = which;
  const vocals = $('.player .vocals');
  if (vocals) vocals.textContent = which === 'vocals' ? 'Vocals only' : 'Full song';
  if (!(await load(current, which))) return;
  await new Promise((r) => player.addEventListener('loadedmetadata', r, { once: true }));
  if (mine !== view) return;
  player.currentTime = at;
  player.playbackRate = speed;
  if (playing) await player.play();
}

/* ---------- Karaoke ---------- */

/** Karaoke plays the song without its vocals and leaves the screen to the lyrics. */
async function toggleKaraoke() {
  const button = $('#karaoke'), song = current, mine = view;
  if ($('#shell').classList.contains('karaoke')) {
    leaveKaraoke();
    return hear('audio');
  }
  // Asked for during the tap itself, as a browser only allows full screen then.
  document.documentElement.requestFullscreen?.().catch(() => {});
  button.setAttribute('disabled', '');
  try {
    if (!(await readyKaraoke(song, button)) || mine !== view) return leaveScreen();
    await loadSongs();
    if (mine !== view) return leaveScreen();
    $('#shell').classList.add('karaoke');
    say(button, 'Exit karaoke');
    button.setAttribute('variant', 'filled');
    await hear('instrumental');
    const shell = $('#shell');
    if (mine === view) offerScore({ call, audio: player, file: song.file, alive: () => mine === view && shell.classList.contains('karaoke') });
  } catch (e) {
    leaveScreen();
    say(button, 'Karaoke');
    throw e;
  } finally {
    button.removeAttribute('disabled');
  }
}

/** Has the track without vocals made, saying how far it is when the vocals must be separated first. */
async function readyKaraoke(song, button) {
  const response = await call(url(song, 'karaoke'), { method: 'POST' });
  if (response.status !== 202) return true;
  // Separating takes minutes, so the page goes back to normal while it runs.
  leaveScreen();
  toast('Separating the vocals first. This takes a couple of minutes.');
  const mine = view, card = waitCard({ el, call, job: jobOf(song, true) });
  try {
    while (mine === view) {
      const job = await json(jobOf(song, true));
      if (job.song !== song.file) return false;
      if (job.stage === 'failed') throw new Error(job.error);
      if (job.stage === 'done') return true;
      card.show(job);
      say(button, job.stage === 'waiting' ? 'Waiting' : job.total ? `Separating ${Math.round((job.done / job.total) * 100)}%` : 'Separating');
      await new Promise((r) => setTimeout(r, 700));
    }
    return false;
  } finally {
    card.remove();
    if (mine === view) say(button, 'Karaoke');
  }
}

const leaveScreen = () => { if (document.fullscreenElement) document.exitFullscreen().catch(() => {}); };

/** Puts the page back to normal. The sound is left to the caller. */
function leaveKaraoke() {
  leaveScreen();
  $('#shell').classList.remove('karaoke');
  const button = $('#karaoke');
  if (button) {
    say(button, 'Karaoke');
    button.setAttribute('variant', 'tonal');
  }
}
// Escape leaves full screen by itself, so karaoke goes with it.
document.addEventListener('fullscreenchange', () => {
  if (!document.fullscreenElement && $('#shell').classList.contains('karaoke')) guard(toggleKaraoke)();
});
addEventListener('keydown', (e) => {
  if (e.key === 'Escape' && $('#shell').classList.contains('karaoke')) guard(toggleKaraoke)();
});
const jump = (by) => (player.currentTime = Math.max(0, player.currentTime + by));

async function showLyrics(keepPlaying) {
  const mine = view, song = current, which = source;
  const stage = $('#stage');
  lyrics = null;
  odd = [];
  $('#odd')?.setAttribute('hidden', '');
  if (!keepPlaying) player.pause();
  const has = which === 'own' ? song.ttml : song.aligned;
  if (!has) return stage.replaceChildren(nothingYet(song));
  const path = url(song, which === 'own' ? 'ttml' : 'generated');
  const text = cleanTtml(await (await call(lang ? `${path}?lang=${encodeURIComponent(lang)}` : path)).text());
  if (mine !== view || which !== source) return;
  if (!readTtml(text)) {
    return stage.replaceChildren(empty("This TTML can't be read", 'It has no timed lines. Replace it with another file.',
      button('Replace the TTML', () => act('ttml'))));
  }
  const label = `AlignLyrics · ${which === 'own' ? 'TTML' : 'Auto-generated'}`;
  if (renderer === 'braccato') {
    lyrics = braccato(text, { player: song.audio ? player : null, translation: lang, label, interlude });
    lyrics.addEventListener('braccato:line-click', () => { if (current.audio) guard(() => player.play())(); });
    stage.replaceChildren(lyrics);
    if (which === 'made') await findOdd(mine);
    return;
  }
  lyrics = el('am-lyrics', { autoscroll: true });
  // am-lyrics would otherwise send the lyrics to Google to translate or romanise them.
  lyrics.noAutoAlternates = true;
  lyrics.showTranslation = Boolean(lang);
  lyrics.ttml = text;
  lyrics.addEventListener('line-click', (e) => {
    if (!current.audio) return;
    player.currentTime = e.detail.timestamp / 1000;
    guard(() => player.play())();
  });
  stage.replaceChildren(lyrics);
  paint();
  await nameSource(lyrics, label);
  dress(lyrics);
  if (which === 'made') await findOdd(mine);
}

/** am-lyrics calls any text it was handed "Local" under the last line; this says where it really came from. */
async function nameSource(element, label) {
  await element.updateComplete;
  if (element.availableSources?.[0]) element.availableSources[0].source = label;
  element.lyricsSource = label;
}

/**
 * Takes away am-lyrics' own row of buttons, as the app has its own translation and export controls,
 * and writes the lyrics in the app's font instead of the system's.
 */
function dress(element) {
  element.shadowRoot?.append(el('style', {}, '.lyrics-header { display: none !important; } :host, * { font-family: var(--font) !important; }'));
}

/** What the stage says while there is nothing to show. */
function nothingYet(song) {
  if (song.audio && song.lyrics) {
    return empty('Ready to time', 'Finds when each word is sung. A 3-minute song takes about 2 to 3 minutes the first time.',
      el('div', { class: 'actions' }, button('Time the words', time), button('Add a TTML', () => act('ttml'), 'tonal')));
  }
  if (!song.audio) {
    return empty('No audio yet', 'Add the song to time or play it.', button('Add the audio', () => act('audio')));
  }
  const box = el('textarea', { 'aria-label': 'Lyrics', placeholder: 'Or paste plain lyrics here, one line per sung line' });
  return empty('No lyrics yet', 'Add your own TTML, or paste the words and have them timed.',
    el('div', { class: 'actions' }, button('Add a TTML', () => act('ttml'))),
    el('p', {}), box,
    button('Time these lyrics', async () => {
      if (!box.value.trim()) throw new Error('Paste the lyrics first.');
      await send(`${song.name}.txt`, box.value);
      await loadSongs();
      build();
      await time();
    }, 'tonal'));
}

/** The places in generated timing that look like guesses, each with its words and the reason in plain words. */
function guesses(lines) {
  const found = [];
  const sung = (word) => /[\p{L}\p{N}]/u.test(word.text);
  lines.forEach((words, i) => {
    if (evenlySpaced(words)) {
      return found.push({ words, why: 'This line could not be matched to the singing, so its words are only spaced evenly.' });
    }
    const early = i ? lines[i - 1].at(-1).end - words[0].begin : 0;
    if (early > LONG_OVERLAP) {
      found.push({ words: [words[0]], why: `This line starts ${early.toFixed(1)} s before the line above has finished.` });
    }
    for (const word of words) {
      const length = word.end - word.begin;
      if (length < SHORT_WORD && sung(word) && !found.at(-1)?.words.includes(word)) {
        found.push({ words: [word], why: `“${word.text.trim()}” gets only ${length.toFixed(2)} s, too short to have been sung.` });
      }
    }
  });
  return found;
}

/** A line the model gave up on: no pauses, and every letter gets the same time. */
function evenlySpaced(words) {
  if (words.length < 3) return false;
  const letters = (word) => [...word.text.trim()].length;
  const each = (words.at(-1).end - words[0].begin) / words.reduce((sum, word) => sum + letters(word), 0);
  return words.every((word, i) => Math.abs(word.end - word.begin - each * letters(word)) < 0.015
    && (!i || Math.abs(word.begin - words[i - 1].end) < 0.015));
}

async function findOdd(mine) {
  const lines = await json(url(current, 'timing'));
  if (mine !== view || source !== 'made') return;
  odd = guesses(lines);
  oddAt = -1;
  markOdd();
  const check = $('#odd');
  if (!check || !odd.length) return;
  countSpots(check);
  check.removeAttribute('hidden');
}

/**
 * Underlines the guessed words in whichever renderer is showing, and boxes the one being checked.
 * Done with a stylesheet that picks words by their start time, so it lasts when the lyrics redraw.
 */
function markOdd() {
  if (!lyrics) return;
  const own = lyrics.localName === 'am-lyrics';
  const root = own ? lyrics.shadowRoot : lyrics.parentElement;
  if (!root) return;
  const pick = (spots) => spots.flatMap((spot) => spot.words).map((word) => {
    const ms = Math.round(word.begin * 1000);
    return own ? `.lyrics-syllable[data-start-time="${ms}"]` : `braccato-lyrics .blyrics--word[data-time="${ms / 1000}"]`;
  }).join(',');
  let style = root.querySelector('style.guesses');
  if (!style) root.append(style = el('style', { class: 'guesses' }));
  style.textContent = !odd.length ? '' : `${pick(odd)} { box-shadow: 0 3px 0 var(--guess); }`
    + (oddAt < 0 ? '' : `${pick([odd[oddAt]])} { outline: 3px solid var(--guess); outline-offset: 2px; border-radius: 6px; }`);
}

/** Says which spot this is and what is wrong with it, over the foot of the lyrics. */
function showSpot() {
  const spot = odd[oddAt];
  $('#spot')?.remove();
  const step = (by) => guard(() => goToOdd(oddAt + by));
  $('#stage').append(el('div', { id: 'spot', class: 'spot', role: 'status' },
    el('div', {}, el('b', {}, `Spot ${oddAt + 1} of ${odd.length}`), el('p', {}, spot.why)),
    el('m-button', { variant: 'text', onclick: step(-1) }, 'Previous'),
    el('m-button', { variant: 'tonal', onclick: step(1) }, 'Next'),
    el('m-button', { variant: 'text', onclick: guard(() => edit()) }, 'Edit'),
    el('m-button', { variant: 'text', onclick: closeSpot }, 'Done')));
}

function closeSpot() {
  $('#spot')?.remove();
  oddAt = -1;
  markOdd();
  const check = $('#odd');
  if (check) countSpots(check);
}

function countSpots(check) {
  const text = `Check ${odd.length} ${odd.length === 1 ? 'spot' : 'spots'}`;
  say(check, text, odd.length);
  check.setAttribute('aria-label', text);
}

async function goToOdd(at) {
  oddAt = (at + odd.length) % odd.length;
  player.currentTime = Math.max(0, odd[oddAt].words[0].begin - 1.5);
  const check = $('#odd'), text = `Spot ${oddAt + 1} of ${odd.length}`;
  say(check, text, `${oddAt + 1}/${odd.length}`);
  check.setAttribute('aria-label', text);
  markOdd();
  showSpot();
  await player.play();
}
const nextOdd = () => goToOdd(oddAt + 1);

function paint() {
  const t = player.currentTime;
  // braccato follows the player by itself.
  if (lyrics?.localName === 'am-lyrics') {
    lyrics.paused = player.paused;
    // Sharp while stopped, so the whole text can be read.
    lyrics.noBlur = player.paused;
    lyrics.currentTime = t * 1000;
  }
  const now = $('#now'), slider = $('#song m-slider');
  const time = clock(t);
  if (now && now.textContent !== time) now.textContent = time;
  if (slider && !seeking && Math.abs(slider.value - t) >= 0.1) slider.value = t;
  follow();
}
function frame() { paint(); if (!player.paused) requestAnimationFrame(frame); }

async function act(what) {
  const song = current;
  if (what === 'ttml') return pick('.ttml', song);
  if (what === 'audio') return pick('audio/*,.opus,.mka', song);
  if (what === 'time') return time();
  if (what === 'save-server') {
    await call(`/api/helper/save/${encodeURIComponent(song.file)}`, { method: 'POST' });
    toast('Saved to the server.');
    await loadSongs();
    build();
    return showLyrics(true);
  }
  if (what === 'edit') return edit();
  if (what === 'translate') return chooseLanguage();
  if (what === 'renderer') return switchRenderer();
  if (what === 'speed') { $('.player .rate').click(); return refresh(); }
  if (what === 'vocals') { await hear(sound === 'audio' ? 'vocals' : 'audio'); return refresh(); }
  if (what?.startsWith('video-')) return videoAct(what);
  if (what === 'details') {
    const { title, artist } = names(song);
    const current_ = { title, artists: artist, explicit: song.explicit };
    if (!(await editDetails({ el, call, toast }, { file: song.file }, current_))) return;
    await loadSongs();
    build();
    return showLyrics(true);
  }
  if (what === 'explicit' || what === 'ai') {
    const tags = { explicit: song.explicit, ai: song.ai, [what]: !song[what] };
    await call(url(song, 'tags'), { method: 'PUT', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(tags) });
    await loadSongs();
    build();
    return showLyrics(true);
  }
  if (what === 'paste') { source = 'made'; return showLyrics(); }
  if (what.startsWith('save-')) {
    const [path, ending] = { 'save-ttml': ['generated', '.generated.ttml'], 'save-lrc': ['enhanced', '.enhanced.lrc'], 'save-own': ['ttml', '.ttml'] }[what];
    return el('a', { href: url(song, path), download: `${song.name}${ending}` }).click();
  }
  if (what.startsWith('feature:')) {
    const name = what.slice('feature:'.length);
    await feature(name, !isFeatured(name));
    build();
    return showLyrics(true);
  }
  if (what === 'remove') {
    if (!(await ask('Remove from library?', `"${song.name}" and its lyrics move to the _removed folder inside your songs folder.`, 'Remove'))) return;
    player.pause();
    player.removeAttribute('src');
    player.load();
    await call(url(song), { method: 'DELETE' });
    await library();
    toast('Removed.');
  }
}

/** Whether this page comes from a Member's helper, which can sync on their own PC. */
let helper = false;

/** 'local', 'server', or nothing when they changed their mind. */
async function whereToSync() {
  const { prices, server_ai: server } = await json('/api/account/session');
  const price = me.credits === null ? '' : ` (${prices.sync} credits)`;
  return new Promise((resolve) => {
    let answer;
    const pick = (value) => { answer = value; dialog.close(); };
    const dialog = el('m-dialog', { headline: 'Where should it sync?' },
      el('p', {}, `On this PC it is free, and the result stays on this PC unless you save it to the server. ${server ? 'On the server' : 'A lent PC can do it too, and then it'} is saved for everyone.`),
      el('m-button', { slot: 'actions', variant: 'text', onclick: () => pick() }, 'Cancel'),
      el('m-button', { slot: 'actions', variant: 'tonal', onclick: () => pick('server') }, `${server ? 'The server' : 'A lent PC'}${price}`),
      el('m-button', { slot: 'actions', variant: 'filled', onclick: () => pick('local') }, 'This PC'));
    dialog.addEventListener('close', () => { setTimeout(() => dialog.remove(), 400); resolve(answer); });
    document.body.append(dialog);
    requestAnimationFrame(() => dialog.show());
  });
}

/** 'use', 'sync', or nothing: what to do about another copy of this song that is already synced. */
function offer(found) {
  return new Promise((resolve) => {
    let answer;
    const pick = (value) => { answer = value; dialog.close(); };
    const dialog = el('m-dialog', { headline: 'Already synced' },
      el('p', {}, `${found.by ?? 'Someone'} has synced "${found.name}". Using those lyrics is free.`),
      el('div', {}, found.lines.map((line) => el('div', {}, line))),
      el('m-button', { slot: 'actions', variant: 'text', onclick: () => pick() }, 'Cancel'),
      el('m-button', { slot: 'actions', variant: 'tonal', onclick: () => pick('sync') }, 'Sync again'),
      el('m-button', { slot: 'actions', variant: 'filled', onclick: () => pick('use') }, 'Use these'));
    dialog.addEventListener('close', () => { setTimeout(() => dialog.remove(), 400); resolve(answer); });
    document.body.append(dialog);
    requestAnimationFrame(() => dialog.show());
  });
}

/** Before any syncing: whether it is wanted when lyrics are there already. */
async function syncAnyway(song) {
  if (song.aligned) {
    if (!song.synced_by || song.synced_mine) return true;
    return ask('Already synced', `${song.synced_by} synced this song, and those lyrics are the ones showing. Sync it again?`, 'Sync again');
  }
  if (song.ttml) return true;
  const found = await json(url(song, 'elsewhere'));
  if (!found) return true;
  const answer = await offer(found);
  if (answer !== 'use') return answer === 'sync';
  await call(url(song, 'elsewhere'), { method: 'POST' });
  await loadSongs();
  if (current?.file === song.file) {
    source = 'made';
    build();
    await showLyrics();
  }
  return false;
}

async function time() {
  const song = current;
  if (!(await syncAnyway(song)) || current?.file !== song.file) return;
  const where = helper ? await whereToSync() : 'server';
  if (!where || current?.file !== song.file) return;
  player.pause();
  await call(url(song, where === 'local' ? 'align?where=local' : 'align'), { method: 'POST' });
  source = 'made';
  return watch();
}

/** Follows the timing job while its song is open. */
async function watch() {
  const mine = view, song = current;
  const label = el('h2'), bar = el('m-progress', { shape: 'wavy', thickness: 'thick', 'aria-label': 'Timing progress' });
  const extra = el('div', {});
  let shown = '';
  $('#stage').replaceChildren(el('div', { class: 'empty following' }, el('m-loading-indicator', { 'aria-label': 'Timing' }), label, bar, extra));
  lyrics = null;
  while (mine === view) {
    const job = await json(jobOf(song));
    if (mine !== view) return;
    // Another song's job means this one's was called off.
    if (job.song !== song.file || !BUSY.includes(job.stage)) {
      await loadSongs();
      if (mine !== view || !current) return;
      const ours = job.song === song.file;
      if (ours && job.stage === 'failed') {
        return $('#stage').replaceChildren(empty('Could not time this song', job.error, button('Try again', time)));
      }
      // A karaoke track changes nothing about which lyrics are wanted.
      if (!job.karaoke) source = 'made';
      build();
      if (ours && job.notes?.length) toast(`${job.notes.length} ${job.notes.length === 1 ? 'line needs' : 'lines need'} a look. ${job.notes[0]}`);
      return showLyrics();
    }
    // Under the step: whose PC is at it, or a way out of the queue.
    const under = JSON.stringify([job.stage === 'waiting', job.by, job.why]);
    if (under !== shown) {
      shown = under;
      extra.replaceChildren(...(job.stage === 'waiting'
        ? [el('p', {}, job.server ? 'It starts when a computer is free.' : 'It starts when someone lending their PC is online. Nothing is charged until it is done.'),
          job.why ? el('p', { class: 'why' }, job.why) : '',
          button('Cancel', () => call(jobOf(song), { method: 'DELETE' }))]
        : job.by ? [thanks(job.by)] : []));
    }
    label.textContent = job.stage === 'waiting' ? waiting(job)
      : job.karaoke ? 'Making the karaoke track'
      : job.stage === 'downloading' && job.by ? 'Getting their PC ready'
      : job.stage === 'downloading' ? `Getting the models from the server, once (${job.done} of ${job.total} MB)`
      : job.stage === 'separating' ? 'Separating the vocals'
      : job.stage === 'finding' ? 'Finding where each line is sung'
      : `Timing line ${Math.min(job.done + 1, job.total)} of ${job.total}`;
    bar.toggleAttribute('indeterminate', !job.done);
    bar.setAttribute('value', job.total ? Math.round((job.done / job.total) * 100) : 0);
    await new Promise((r) => setTimeout(r, 700));
  }
}

/* ---------- Lyrics renderer ---------- */

let renderer = localStorage.getItem('alignlyrics-renderer') === 'braccato' ? 'braccato' : 'am-lyrics';
const otherRenderer = () => (renderer === 'braccato' ? 'am-lyrics' : 'braccato');

/** The footer button naming the lyrics renderer in use; pressing it changes to the other. */
function rendererSwitch() {
  const label = 'Change how the lyrics are drawn';
  return el('m-button', { id: 'renderer-switch', variant: 'text', 'aria-label': label, title: label, onclick: guard(switchRenderer) }, renderer);
}

async function switchRenderer() {
  renderer = otherRenderer();
  localStorage.setItem('alignlyrics-renderer', renderer);
  const button = $('#renderer-switch');
  if (button) button.textContent = renderer;
  // The menu names the other one, so it is rebuilt too.
  refresh();
  // Leaves the song playing; while it is being timed there are no lyrics to redraw.
  if (lyrics) await showLyrics(true);
}

// What braccato shows in an instrumental break: bugdroid or Material's loading shapes.
let interlude = localStorage.getItem('alignlyrics-interlude') === 'shapes' ? 'shapes' : 'bugdroid';

/* ---------- Music video ---------- */

let showVideos = localStorage.getItem('alignlyrics-videos') !== 'off';
/** Searching YouTube without being asked sends it the song's name, so it is off until turned on. */
const autoVideo = () => localStorage.getItem('alignlyrics-video-search') === 'on';
// Songs a video is being looked for, so opening one twice asks once.
const videoBusy = new Set();

/** The footer button that shows or hides the music video. */
function videoSwitch() {
  const button = el('m-icon-button', { id: 'video-switch', onclick: guard(() => videoAct('video-show')) });
  labelVideoSwitch(button);
  return button;
}

function labelVideoSwitch(button = $('#video-switch')) {
  if (!button) return;
  const label = showVideos ? 'Hide the music video' : 'Show the music video';
  button.setAttribute('icon', showVideos ? videoIcon : noVideoIcon);
  button.setAttribute('aria-label', label);
  button.title = label;
}

/** The song's music video, muted, beside or above its lyrics. */
function clip(song) {
  if (!showVideos || !song.audio) return null;
  if (videoState.has(song.file)) return videoStatus(song);
  if (song.video === null) return null;
  const video = el('video', { id: 'clip', src: url(song, 'video'), preload: 'auto', playsinline: true, 'aria-label': 'Music video',
    onloadedmetadata: () => paint(), onerror: (e) => e.target.parentElement.remove() });
  video.muted = true;
  video.dataset.offset = song.video + song.video_nudge;
  const light = glow && !matchMedia('(prefers-reduced-motion: reduce)').matches
    ? el('canvas', { class: 'glow', width: 48, height: 32, 'aria-hidden': 'true' }) : null;
  // A frame reached by seeking while paused is drawn at once.
  for (const event of ['loadeddata', 'seeked']) video.addEventListener(event, () => shine(video, light, 1));
  return el('div', { class: 'clip' }, light, video, timing(song));
}

// Whether the video throws its colours around itself.
let glow = localStorage.getItem('alignlyrics-glow') !== 'off';
let shone = 0;

/**
 * Paints the video's colours onto the small canvas behind it, moving `share` of the way from what
 * is there, so cuts fade rather than flash. The canvas is tiny and stretched, which costs next to
 * nothing and blurs it.
 */
function shine(video, light, share) {
  if (!light || video.readyState < 2) return;
  const paper = light.getContext('2d');
  paper.globalCompositeOperation = 'destination-out';
  paper.globalAlpha = share;
  paper.filter = 'none';
  paper.fillRect(0, 0, 48, 32);
  paper.globalCompositeOperation = 'lighter';
  paper.filter = 'blur(4px) saturate(1.6)';
  paper.drawImage(video, 8, 6, 32, 20);
}

// Whether the timing buttons are out.
let nudging = false;
// Saves one change after another, so the last one pressed is the one kept.
let nudgeSaved = Promise.resolve();

/** A button on the video that opens the controls for moving it earlier or later. */
function timing(song) {
  const plain = (label, onclick, title) => el('button', { type: 'button', title, 'aria-label': title, onclick }, label);
  const shown = () => `${song.video_nudge > 0 ? '+' : ''}${song.video_nudge.toFixed(1)} s`;
  const value = el('output', { title: 'How far you have moved the video' }, shown());
  const move = (to) => {
    // Whole tenths, so ten steps of 0.1 are exactly 1.
    song.video_nudge = Math.max(-600, Math.min(600, Math.round(to * 10) / 10));
    value.textContent = shown();
    const video = $('#clip');
    video.dataset.offset = song.video + song.video_nudge;
    // Jumps there at once, so the change can be seen.
    const at = player.currentTime + Number(video.dataset.offset);
    if (at >= 0 && at < video.duration) video.currentTime = at;
    paint();
    const seconds = String(song.video_nudge);
    nudgeSaved = nudgeSaved.then(() => call(url(song, 'video/nudge'), { method: 'PUT', body: seconds })).catch((e) => toast(e.message));
  };
  const bar = el('div', { class: 'nudge', role: 'group', 'aria-label': 'Video timing', hidden: !nudging },
    plain('−1', () => move(song.video_nudge - 1), 'Video 1 second later'),
    plain('−0.1', () => move(song.video_nudge - 0.1), 'Video 0.1 seconds later'),
    value,
    plain('+0.1', () => move(song.video_nudge + 0.1), 'Video 0.1 seconds earlier'),
    plain('+1', () => move(song.video_nudge + 1), 'Video 1 second earlier'),
    plain('Reset', () => move(0), 'Back to the automatic timing'),
    el('small', {}, 'Picture behind the music? Press +. Ahead of it? Press −.'));
  const toggleButton = el('button', { type: 'button', class: 'nudge-open', 'aria-expanded': String(nudging), onclick: () => {
    nudging = !nudging;
    bar.hidden = !nudging;
    toggleButton.setAttribute('aria-expanded', String(nudging));
  } }, 'Timing');
  return el('div', { class: 'nudge-box' }, toggleButton, bar);
}

/** Keeps the video with the song. Small differences are made up by speed, so the picture doesn't jump. */
function follow() {
  const video = $('#clip');
  if (!video || !video.duration) return;
  const at = player.currentTime + Number(video.dataset.offset);
  const inside = at >= 0 && at < video.duration;
  video.classList.toggle('away', !inside);
  // A few times a second is enough for light this soft.
  if (inside && !player.paused && performance.now() - shone > 120) {
    shone = performance.now();
    shine(video, video.parentElement.querySelector('.glow'), 0.35);
  }
  if (!inside) return video.pause();
  const drift = video.currentTime - at;
  if (!video.seeking && Math.abs(drift) > (player.paused ? 0.04 : 0.3)) video.currentTime = at;
  // Small gaps close by running a little fast or slow, which a muted picture doesn't show.
  video.playbackRate = player.playbackRate * (Math.abs(drift) > 0.02 && Math.abs(drift) <= 0.3 ? Math.min(1.15, Math.max(0.85, 1 - drift * 1.5)) : 1);
  if (player.paused) video.pause();
  else if (video.paused) video.play().catch(() => {});
}

// What the panel in the video's place says, by song file: a search under way or how it ended.
const videoState = new Map();
// Songs already looked for since the page loaded, so a failing search isn't repeated on every open.
const videoTried = new Set();

/** The panel where the video will be: what is being done and how far it is, or why it stopped. */
function videoStatus(song) {
  const state = videoState.get(song.file);
  const bar = state.busy && el('m-progress', { shape: 'wavy', thickness: 'thick', 'aria-label': 'Video progress' });
  const node = el('div', { class: 'clip status', role: 'status' },
    el('b', {}, state.title),
    el('p', {}, state.text),
    bar,
    !state.busy && el('div', { class: 'actions' },
      state.failed && button('Try again', () => { videoState.delete(song.file); return state.again ? state.again() : findVideo(song, state.link, true); }),
      button('Close', () => { videoState.delete(song.file); drawClip(); }, 'tonal')));
  if (bar) setBar(bar, state.percent);
  return node;
}

function setBar(bar, percent) {
  bar.toggleAttribute('indeterminate', percent === null);
  bar.setAttribute('value', percent ?? 0);
}

/** Puts the open song's video or its progress panel in place. */
function drawClip() {
  if (!current || editing) return;
  $('#song .watch .clip')?.remove();
  const node = clip(current);
  if (node) $('#song .watch')?.prepend(node);
  paint();
}

/** Keeps the panel up to date while the video is searched for and downloaded. */
async function followVideo(song) {
  while (videoBusy.has(song.file)) {
    await new Promise((r) => setTimeout(r, 600));
    const step = await json(url(song, 'video/progress')).catch(() => null);
    const state = videoState.get(song.file);
    if (!step || !state?.busy) continue;
    const text = step.percent === null ? step.text : `${step.text} (${step.percent}%)`;
    Object.assign(state, { text, percent: step.percent });
    const panel = current?.file === song.file && $('#song .clip.status');
    if (!panel) continue;
    panel.querySelector('p').textContent = text;
    setBar(panel.querySelector('m-progress'), step.percent);
  }
}

/** YouTube's refusals in plainer words, with what it said underneath. */
function why(message) {
  if (/not a bot|429|Too Many Requests|rate-limited/i.test(message)) return `YouTube is blocking downloads from this connection for now. Try again later.\n${message}`;
  if (/403/.test(message)) return `YouTube refused the download. Updating yt-dlp often fixes this.\n${message}`;
  return message;
}

/** `link` is a video the user chose; `asked` is true when they asked for the search. */
async function findVideo(song, link = '', asked = false) {
  if (videoBusy.has(song.file) || (!link && !asked && videoTried.has(song.file))) return;
  videoBusy.add(song.file);
  videoTried.add(song.file);
  videoState.set(song.file, { busy: true, title: 'Getting the music video', text: 'Starting', percent: null });
  if (current?.file === song.file) drawClip();
  followVideo(song);
  try {
    const answer = await (await call(url(song, 'video'), { method: 'POST', body: link })).json();
    if (answer.found) videoState.delete(song.file);
    else videoState.set(song.file, { title: 'No music video', text: 'None of the videos on YouTube fits this song. You can paste a link from the menu.' });
    if (answer.note) toast(answer.note);
  } catch (e) {
    videoState.set(song.file, { title: "The video didn't download", text: why(e.message), failed: true, link });
    if (current?.file !== song.file) toast(`The video for "${names(song).title}" didn't download.`);
  } finally {
    videoBusy.delete(song.file);
  }
  await loadSongs();
  if (current?.file !== song.file || editing) return;
  refresh();
}

/** Redraws the header, menu and video of the open song, leaving its lyrics and the music as they are. */
function refresh() {
  const stage = $('#stage'), footer = $('#song .player');
  build(true);
  $('#stage').replaceWith(stage);
  if (footer) $('#song').append(footer);
}

/** Asking for a video turns videos back on, so there is something to see. */
function showVideosAgain() {
  showVideos = true;
  localStorage.setItem('alignlyrics-videos', 'on');
  labelVideoSwitch();
}

async function videoAct(what) {
  const song = current;
  // The file picker only opens straight from the click, so nothing is waited for first.
  if (what === 'video-upload') return chooseVideo(song);
  if (what === 'video-glow') {
    glow = !glow;
    localStorage.setItem('alignlyrics-glow', glow ? 'on' : 'off');
    return refresh();
  }
  if (what === 'video-show') {
    showVideos = !showVideos;
    localStorage.setItem('alignlyrics-videos', showVideos ? 'on' : 'off');
    labelVideoSwitch();
    refresh();
    // A song opened with videos hidden has not been looked up yet.
    if (showVideos && autoVideo() && song.audio && !song.video_checked) await findVideo(song);
    return;
  }
  if (what === 'video-drop') {
    videoState.delete(song.file);
    await call(url(song, 'video'), { method: 'DELETE' });
    await loadSongs();
    return refresh();
  }
  if (what === 'video-find') {
    showVideosAgain();
    // Forgets the earlier answer, so it looks again.
    await call(url(song, 'video'), { method: 'DELETE' });
    await loadSongs();
    return findVideo(current, '', true);
  }
  const box = el('input', { class: 'field', type: 'url', 'aria-label': 'YouTube link', placeholder: 'https://www.youtube.com/watch?v=…' });
  if (!(await form('Use a YouTube video', 'Paste the link of the video to show with this song.', box, 'Use it'))) return;
  if (!box.value.trim()) return;
  showVideosAgain();
  await findVideo(song, box.value.trim(), true);
}

/** Asks for a video file on this device. */
function chooseVideo(song) {
  const input = el('input', { type: 'file', accept: 'video/mp4,video/quicktime,video/webm,.mkv' });
  input.addEventListener('change', () => { if (input.files[0]) guard(uploadVideo)(song, input.files[0]); });
  input.click();
}

// Sent in pieces, as a tunnel refuses one big request.
const PIECE = 8 * 1024 * 1024;

async function uploadVideo(song, file) {
  if (videoBusy.has(song.file)) return toast('A video is already being added to this song.');
  if (file.size > 1024 ** 3) return toast('Videos can be 1 GB at most.');
  showVideosAgain();
  videoBusy.add(song.file);
  const show = (text, percent) => {
    videoState.set(song.file, { busy: true, title: 'Adding your video', text, percent });
    if (current?.file === song.file) drawClip();
  };
  // Not crypto.randomUUID, which a phone on the home network's plain http doesn't have.
  const id = Array.from(crypto.getRandomValues(new Uint8Array(8)), (b) => b.toString(16).padStart(2, '0')).join('');
  const to = `${url(song, 'video/upload')}?id=${id}`;
  try {
    for (let at = 0; at < file.size; at += PIECE) {
      const percent = Math.round((at / file.size) * 100);
      show(`Uploading. Keep this page open (${percent}%)`, percent);
      await call(`${to}&at=${at}&of=${file.size}`, { method: 'PUT', body: file.slice(at, at + PIECE) });
    }
    show('Preparing your video', null);
    for (let missed = 0; ;) {
      await new Promise((r) => setTimeout(r, 1000));
      const answer = await json(to).catch((e) => { if (++missed > 30) throw e; return null; });
      if (!answer) continue;
      missed = 0;
      if (answer.state === 'failed') throw new Error(answer.why);
      if (answer.state === 'done') {
        if (!answer.matched) toast("Its sound doesn't match this song, so it starts with the song. Use the timing button on the video to move it.");
        break;
      }
      const step = await json(url(song, 'video/progress')).catch(() => null);
      if (step) show(step.text, step.percent);
    }
    videoState.delete(song.file);
  } catch (e) {
    videoState.set(song.file, { title: "The video wasn't added", text: e.message, failed: true, again: () => guard(uploadVideo)(song, file) });
    if (current?.file !== song.file) toast(`The video for "${names(song).title}" wasn't added.`);
  } finally {
    videoBusy.delete(song.file);
  }
  await loadSongs();
  if (current?.file !== song.file || editing) return;
  refresh();
}

/* ---------- Translation ---------- */

const sendJson = (path, method, body) => call(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

/** A dialog with one control. Resolves true when the person picks the action. */
function form(headline, text, control, action) {
  return new Promise((resolve) => {
    let answer = false;
    const close = (value) => { answer = value; dialog.close(); };
    const dialog = el('m-dialog', { headline },
      // Scrolls by itself, so the buttons stay on a short screen.
      el('div', { class: 'form-body' }, el('p', {}, text), control),
      el('m-button', { slot: 'actions', variant: 'text', onclick: () => close(false) }, action ? 'Cancel' : 'Close'),
      action && el('m-button', { slot: 'actions', variant: 'filled', onclick: () => close(true) }, action));
    dialog.addEventListener('close', () => { setTimeout(() => dialog.remove(), 400); resolve(answer); });
    document.body.append(dialog);
    requestAnimationFrame(() => dialog.show());
  });
}

async function askDeeplKey(why) {
  const box = el('input', { class: 'field', type: 'password', 'aria-label': 'DeepL API key', placeholder: 'DeepL API key', autocomplete: 'off' });
  if (!(await form('Connect DeepL', `${why} The key is kept on this computer. Lyrics you translate are sent to DeepL.`, box, 'Save key'))) return false;
  await call('/api/deepl-key', { method: 'PUT', body: box.value });
  return true;
}

let languages = null;
async function chooseLanguage() {
  const mine = view, song = current;
  while (!languages) {
    try { languages = await json('/api/languages'); }
    catch (e) {
      if (e.status !== 428 || !(await askDeeplKey(e.message))) throw e;
    }
  }
  const { service } = await json('/api/settings');
  const select = el('select', { class: 'field', 'aria-label': 'Language' }, el('option', { value: '' }, 'No translation'),
    languages.map((l) => el('option', { value: l.code }, l.name)));
  select.value = lang;
  const redo = el('input', { type: 'checkbox' });
  if (!(await form('Translate lyrics', `${SERVICES[service]} translates the lines that have no translation yet. Fix any of them in the editor.`,
    el('div', {}, select, el('label', { class: 'check' }, redo, 'Redo every line, replacing your fixes')), 'Show'))) return;
  if (mine !== view) return;
  if (select.value) {
    toast('Translating…');
    try { await call(`${url(song, `translations/${select.value}`)}?source=${source}&again=${redo.checked}`, { method: 'POST' }); }
    catch (e) {
      if (e.status === 428) languages = null;
      throw e;
    }
  }
  lang = select.value;
  localStorage.setItem('alignlyrics-lang', lang);
  if (mine !== view) return;
  build();
  await showLyrics(true);
}

/* ---------- Settings ---------- */

const SERVICES = { google: 'Google', ollama: 'Ollama', libretranslate: 'LibreTranslate', deepl: 'DeepL' };

/** The part of Settings that separates every song's vocals again, for cleaner karaoke. */
function redoVocals() {
  const status = el('p', { role: 'status' }, 'Looking at your songs…');
  let state = null;
  const action = el('m-button', { variant: 'tonal', disabled: true, onclick: guard(async () => {
    if (state.running) {
      await call('/api/redo-vocals', { method: 'DELETE' });
    } else {
      const count = `${state.old} ${state.old === 1 ? 'song' : 'songs'}`;
      if (!(await ask('Re-separate all vocals?', `${count}, one at a time, a couple of minutes each on this computer. You can stop partway. Lyrics and timing stay as they are.`, 'Start'))) return;
      await call('/api/redo-vocals', { method: 'POST' });
    }
    await draw();
  }) }, 'Re-separate all vocals');
  const box = el('div', {}, el('b', {}, 'Karaoke vocals'), status, action);
  const draw = async () => {
    state = await json('/api/redo-vocals');
    const { running, stopping, done, total, piece, pieces, failed, old, songs: all, file } = state;
    const problems = failed.length ? ` ${failed.length} failed. ${failed[0]}` : '';
    status.textContent = running
      ? stopping ? 'Stopping…' : `Song ${Math.min(done + 1, total)} of ${total}${pieces ? `, ${Math.round((piece / pieces) * 100)}%` : ''}: ${file}. It keeps going if you close this.`
      : !all ? 'No song has had its vocals separated yet.'
      : !old ? `All ${all} separated songs are up to date.`
      : `${old} of ${all} separated songs have older vocals, which can leave backing vocals in karaoke.${problems}`;
    action.textContent = running ? 'Stop' : 'Re-separate all vocals';
    action.toggleAttribute('disabled', running ? stopping : !old);
  };
  // Follows a run for as long as Settings is open.
  guard(async () => {
    do {
      await draw();
      await new Promise((r) => setTimeout(r, 1000));
    } while (box.isConnected);
  })();
  return box;
}

async function settings() {
  const [now, shared, linked] = await Promise.all([json('/api/settings'), json('/api/discord'), me.owner ? json('/api/eclipse') : null]);
  // Discord, the translators on this computer and its long jobs are the owner's.
  const owner = me.owner;
  const input = (label, value, props = {}) => {
    const box = el('input', { class: 'field', 'aria-label': label, autocomplete: 'off', ...props });
    box.value = value;
    return [el('label', {}, label, box), box];
  };
  const service = el('select', { class: 'field', 'aria-label': 'Translate with' },
    [['google', 'Google (free, no key; lyrics go to Google)'], ['ollama', 'Ollama (a model on this computer)'],
      ['libretranslate', 'LibreTranslate (on this computer)'], ['deepl', 'DeepL (needs a key)']]
      .map(([value, label]) => el('option', { value }, label)));
  service.value = now.service;
  const [ollamaUrl, ollamaUrlBox] = input('Ollama address', now.ollama_url);
  const [libreUrl, libreUrlBox] = input('LibreTranslate address', now.libre_url);
  const [key, keyBox] = input('DeepL API key', '', { type: 'password', placeholder: now.deepl_key ? 'Saved. Type to replace it.' : '' });
  const option = (m) => el('option', { value: m }, m);
  const model = el('select', { class: 'field', 'aria-label': 'Ollama model' }, el('option', { value: '' }, 'First one installed'),
    now.ollama_model && option(now.ollama_model));
  model.value = now.ollama_model;
  // Filled in once Ollama answers, which takes seconds when it isn't running.
  const none = el('p', { hidden: true }, 'No models found. Install Ollama, then run: ollama pull gemma3');
  json('/api/ollama-models').then((found) => {
    model.append(...found.filter((m) => m !== now.ollama_model).map(option));
    none.hidden = found.length > 0;
  }).catch(() => {});
  const groups = {
    google: [],
    ollama: [owner && ollamaUrl, el('label', {}, 'Ollama model', model), none],
    libretranslate: [owner && libreUrl, el('p', {}, 'Install with "pip install libretranslate", then start "libretranslate".')],
    deepl: [key],
  };
  const boxes = Object.entries(groups).map(([name, children]) => el('div', { 'data-for': name }, children));
  const show = () => boxes.forEach((box) => (box.hidden = box.dataset.for !== service.value));
  service.addEventListener('change', show);
  show();
  const breaks = el('select', { class: 'field', 'aria-label': 'Instrumental breaks' },
    el('option', { value: 'bugdroid' }, 'Bugdroid'), el('option', { value: 'shapes' }, 'Loading shapes'));
  breaks.value = interlude;
  const search = el('input', { type: 'checkbox' });
  search.checked = autoVideo();
  const discord = el('input', { type: 'checkbox' });
  discord.checked = shared.on;
  const [eclipse, eclipseBox] = input('Undertow addon link for music videos', '', { type: 'password', placeholder: linked?.set ? 'Saved. Type to replace it.' : 'Your Eclipse link' });
  const forget = el('input', { type: 'checkbox' });
  const redo = owner && redoVocals();
  const family = el('input', { type: 'checkbox' });
  family.checked = familyOn();
  const over = el('select', { class: 'field', 'aria-label': 'Over swear words' },
    [['silence', 'Silence'], ['beep', 'A beep'], ['own', 'My own sound']].map(([value, label]) => el('option', { value }, label)));
  over.value = overSound();
  const hasSound = (await fetch('/api/family/sound', { method: 'HEAD' })).ok;
  const soundFile = el('input', { type: 'file', accept: 'audio/*,video/mp4,video/webm' });
  soundFile.addEventListener('change', () => { if (soundFile.files.length) over.value = 'own'; });
  const ownRow = el('div', {}, el('label', { class: 'check' }, hasSound ? 'Replace your sound ' : 'Choose your sound ', soundFile),
    el('p', {}, `${hasSound ? 'A sound is saved. ' : ''}Up to 10 seconds is kept. A short one repeats to cover a longer word.`),
    hasSound && el('m-button', { variant: 'text', type: 'button', onclick: guard(() => new Audio(`/api/family/sound?at=${Date.now()}`).play()) }, 'Play it'));
  const showOwn = () => { ownRow.hidden = over.value !== 'own'; };
  over.addEventListener('change', showOwn);
  soundFile.addEventListener('change', showOwn);
  showOwn();
  const written = el('select', { class: 'field', 'aria-label': 'Over the written word' },
    [['stars', 'Stars'], ['image', 'My own image']].map(([value, label]) => el('option', { value }, label)));
  written.value = writtenAs();
  const hasPicture = (await fetch('/api/family/picture', { method: 'HEAD' })).ok;
  const pictureFile = el('input', { type: 'file', accept: 'image/png,image/jpeg,image/gif,image/webp' });
  const thumb = el('img', { alt: 'Your image', hidden: !hasPicture, style: 'max-width: 120px; max-height: 60px' });
  if (hasPicture) thumb.src = `/api/family/picture?v=${Date.now()}`;
  const pictureRow = el('div', {}, el('label', { class: 'check' }, hasPicture ? 'Replace your image ' : 'Choose your image ', pictureFile),
    el('p', {}, 'It is stretched to fit each word. PNG, JPEG, GIF or WebP, up to 3 MB.'), thumb);
  const showPicture = () => { pictureRow.hidden = written.value !== 'image'; };
  written.addEventListener('change', showPicture);
  pictureFile.addEventListener('change', () => {
    const [file] = pictureFile.files;
    if (!file) return;
    written.value = 'image';
    thumb.src = URL.createObjectURL(file);
    thumb.hidden = false;
    showPicture();
  });
  showPicture();
  if (!(await form('Settings', 'What translates your lyrics, what braccato shows in instrumental breaks, and what is looked up for you.',
    el('div', {}, el('label', { class: 'check' }, family, 'Family friendly mode'),
      el('p', {}, 'Stars out swear words in the lyrics and takes them out of the sound, on this device. It goes by the lyrics, so it can miss words.'),
      el('label', {}, 'Over swear words', over), ownRow,
      el('label', {}, 'Over the written word', written), pictureRow,
      el('label', {}, 'Translate with', service), boxes, el('label', {}, 'Instrumental breaks', breaks),
      el('label', { class: 'check' }, search, 'Look for a music video when I open a song'),
      el('p', {}, "Sends the song's artist and title to YouTube, and first to Undertow if its link is saved. Off, you can still find one from a song's ⋮ menu."),
      owner && eclipse,
      owner && el('p', {}, "Videos are asked for through this link before YouTube is searched, for everyone on this AlignLyrics. It stays on this computer."),
      owner && linked.set && el('label', { class: 'check' }, forget, 'Forget the saved link'),
      owner && el('label', { class: 'check' }, discord, 'Show my status on Discord'),
      owner && el('p', {}, "Anyone who can see your Discord activity sees the song's title, artist and album cover and your song counts. Off, nothing is sent to Discord."),
      redo), 'Save'))) return;
  const [sound] = soundFile.files;
  if (over.value === 'own' && sound) await call('/api/family/sound', { method: 'PUT', body: sound });
  else if (over.value === 'own' && !hasSound) toast('No sound chosen yet, so swear words are silent.');
  saveFamily(family.checked, over.value, Boolean(sound));
  const [image] = pictureFile.files;
  if (written.value === 'image' && image) await call('/api/family/picture', { method: 'PUT', body: image });
  else if (written.value === 'image' && !hasPicture) toast('No image chosen yet, so swear words show stars.');
  await saveWritten(written.value, Boolean(image));
  if (owner) await sendJson('/api/discord', 'PUT', { on: discord.checked });
  localStorage.setItem('alignlyrics-video-search', search.checked ? 'on' : 'off');
  interlude = breaks.value;
  localStorage.setItem('alignlyrics-interlude', interlude);
  if (owner && forget.checked) await call('/api/eclipse', { method: 'PUT', body: '' });
  else if (owner && eclipseBox.value.trim()) await call('/api/eclipse', { method: 'PUT', body: eclipseBox.value });
  if (keyBox.value.trim()) await call('/api/deepl-key', { method: 'PUT', body: keyBox.value });
  await sendJson('/api/settings', 'PUT', { service: service.value, ollama_url: ollamaUrlBox.value.trim(), ollama_model: model.value, libre_url: libreUrlBox.value.trim() });
  languages = null;
  toast('Settings saved.');
}

/* ---------- Editing ---------- */

/** The loudness of the song, 100 times a second, from the vocals when they are kept. */
async function peaksOf(song) {
  const data = await (await call(url(song, song.vocals ? 'vocals' : 'audio'))).arrayBuffer();
  const audio = await new OfflineAudioContext(1, 1, 22050).decodeAudioData(data);
  const channel = audio.getChannelData(0), rate = 100, each = audio.sampleRate / rate;
  const values = new Float32Array(Math.ceil(channel.length / each));
  let top = 0.01;
  for (let i = 0; i < channel.length; i++) {
    const at = Math.floor(i / each), loud = Math.abs(channel[i]);
    if (loud > values[at]) values[at] = loud;
    if (loud > top) top = loud;
  }
  return { rate, values: values.map((v) => v / top) };
}

/** Opens the editor on the lyrics being shown, or on untimed ones when there are none yet. */
async function edit() {
  const song = current, mine = view;
  const which = (source === 'own' ? song.ttml : song.aligned) ? source : song.ttml ? 'own' : song.aligned ? 'made' : null;
  const path = which ? (which === 'own' ? 'ttml' : 'generated') : 'lyrics';
  const text = await (await call(url(song, path))).text();
  const model = which ? fromTtml(text) : fromText(text);
  if (!model) throw new Error("This TTML can't be read.");
  if (which && lang) {
    const lines = await json(`${url(song, `translations/${lang}`)}?source=${which}`);
    if (lines.length === model.lines.length) lines.forEach((l, i) => (model.lines[i].translation = l.translation ?? ''));
  }
  if (mine !== view) return;
  player.pause();
  lyrics = null;
  editing?.close();
  const draftKey = `alignlyrics-draft:${song.name}`;
  const draft = localStorage.getItem(draftKey);
  editing = editor({
    el, player, model, guard, toast, draftKey, title: names(song).title, lang: which ? lang : '',
    peaks: peaksOf(song),
    async save(ttml, translations) {
      if (current?.name !== song.name) return false;
      if (current.ttml && (which !== 'own' || !current.ttml_mine) && !(await replaceTtml(current))) return false;
      await send(`${song.name}.ttml`, ttml, true);
      await loadSongs();
      if (which && lang) await sendJson(`${url(current, `translations/${lang}`)}?source=own`, 'PUT', translations);
      source = 'own';
      toast('Saved as your TTML.');
      return true;
    },
    async leave(dirty) {
      if (dirty && !(await ask('Close without saving?', 'Your changes are kept as a draft on this computer until you save or discard them.', 'Close'))) return;
      editing?.close();
      editing = null;
      await loadSongs();
      build();
      await showLyrics();
    },
  });
  const stage = $('#stage');
  $('#song').classList.add('editing');
  stage.replaceChildren(editing.root);
  const mineNow = editing;
  if (draft && (await ask('Restore your draft?', 'There are unsaved changes from last time.', 'Restore')) && editing === mineNow) editing.restore(JSON.parse(draft));
  else if (draft && editing === mineNow) localStorage.removeItem(draftKey);
}

/* ---------- Other apps ---------- */

async function share() {
  const { page, url: base, key } = await json('/api/share');
  if (!base) {
    return form('Use from other apps', 'Sharing with your network is off. Start AlignLyrics with start.bat, or add --lan to the command.', null);
  }
  const line = (label, value) => {
    const box = el('input', { class: 'field', readonly: true, 'aria-label': label });
    box.value = value;
    box.addEventListener('focus', () => box.select());
    return el('label', {}, label, box);
  };
  await form('Use from other apps', 'Open the first address on your phone for the whole app; anyone on your network can do the same. Other apps use the second with the key, and can only read.',
    el('div', {}, line('This app, on your phone', page), line('Lyrics API', base), line('Key', key),
      line('Example', `${base}/v1/lyrics?artist=…&title=…&format=ttml&key=${key}`)), null);
}

/* ---------- Find music ---------- */

async function search(q) {
  query = q;
  const mine = view;
  const out = $('#found');
  out.replaceChildren(el('div', { class: 'empty' }, el('m-loading-indicator', { 'aria-label': 'Searching' })));
  let found;
  try { found = await json(`/api/search?q=${encodeURIComponent(q)}`); }
  catch (e) {
    if (mine !== view || q !== query) return;
    if (e.status !== 428) return out.replaceChildren(empty('Search failed', e.message));
    const box = el('input', { type: 'password', 'aria-label': 'Undertow API key', placeholder: 'ut_...', autocomplete: 'off', required: true });
    const form = el('form', { id: 'key', onsubmit: guard(async (event) => {
      event.preventDefault();
      await call('/api/key', { method: 'PUT', body: box.value });
      looked.clear();
      await search(q);
    }) }, el('div', { class: 'pill' }, box, el('m-button', { type: 'submit' }, 'Save key')));
    return out.replaceChildren(empty('Connect your music server', `${e.message} The key stays on this computer.`, form));
  }
  if (mine !== view || q !== query) return;
  if (!found.length) return out.replaceChildren(empty('Nothing found', `No songs match "${q}".`));
  out.replaceChildren(el('ul', { class: 'results' }, found.map((song) => el('li', {},
    el('button', { onclick: guard(() => fetchSong(song)) },
      art(song.title, song.cover),
      el('div', {}, el('b', {}, song.title, marks(song)),
        el('small', {}, [song.artists, song.album, song.source === 'TIDAL' ? '' : song.source].filter(Boolean).join(' · '))),
      el('time', {}, song.duration == null ? '' : clock(song.duration)))))));
}

let fetching = false;
async function fetchSong(song) {
  if (fetching) return toast('Still getting the last song.');
  fetching = true;
  const results = [...$('#found').children];
  const wait = el('div', { class: 'empty' }, el('m-loading-indicator', { 'aria-label': 'Downloading' }),
    el('h2', {}, song.title), el('p', {}, 'Getting the audio and looking for lyrics'));
  $('#found').replaceChildren(wait);
  const mine = view;
  try {
    const got = await (await call('/api/import', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id: song.id }) })).json();
    await loadSongs();
    const added = songs.find((s) => s.file === got.file);
    if (added && mine === view) await open(added);
    toast(got.notes.join(' ') || 'Added to the library.');
  } finally {
    fetching = false;
    if (wait.isConnected) $('#found').replaceChildren(...results);
  }
}

/* ---------- Importing files ---------- */

/** A TTML file's title and artists, or null when it has no timed lines. */
function readTtml(text) {
  const doc = new DOMParser().parseFromString(text, 'text/xml');
  if (doc.querySelector('parsererror') || ![...doc.getElementsByTagName('p')].some((p) => p.hasAttribute('begin'))) return null;
  const tags = (name) => [...doc.getElementsByTagNameNS('*', name)];
  return {
    title: tags('title')[0]?.textContent.trim() ?? '',
    artists: tags('meta').filter((m) => m.getAttribute('key') === 'artists').map((m) => m.getAttribute('value') ?? '').filter(Boolean),
  };
}

const plain = (s) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
const stem = (name) => name.replace(/\.[^.]+$/, '');
const safeName = (s) => [...s.replace(/[<>:"/\\|?*\p{Cc}]/gu, '_')].slice(0, 80).join('').replace(/^[. ]+|[. ]+$/g, '');

/** Which song a TTML belongs to: by file name, then by the title and artist inside it. */
function ownerOf(file, meta, known) {
  const exact = known.find((n) => plain(n) === plain(stem(file.name)));
  if (exact) return exact;
  if (meta.title) {
    const has = (name, part) => ` ${plain(name)} `.includes(` ${plain(part)} `);
    const found = known.filter((n) => has(n, meta.title) && (!meta.artists.length || meta.artists.some((a) => has(n, a))));
    if (found.length === 1) return found[0];
    return safeName(meta.artists.length ? `${meta.artists.join(', ')} - ${meta.title}` : meta.title) || stem(file.name);
  }
  return stem(file.name);
}

/** Adds files to the library. `target` is the song they were picked for, if any. */
async function add(files, target) {
  const kind = (f) => (/\.ttml$/i.test(f.name) ? 'ttml' : /\.(lrc|txt)$/i.test(f.name) ? 'text' : 'audio');
  const sounds = files.filter((f) => kind(f) === 'audio');
  const rest = files.filter((f) => kind(f) !== 'audio');
  await loadSongs();
  const notes = [], touched = [];
  const known = songs.map((s) => s.name);
  for (const file of sounds) {
    // Audio picked for a song that has none takes that song's name.
    const name = target && !target.audio && sounds.length === 1 ? `${target.name}${file.name.slice(file.name.lastIndexOf('.'))}` : file.name;
    try { await send(name, file); known.push(stem(name)); touched.push(stem(name)); }
    catch (e) { notes.push(e.message); }
  }
  for (const file of rest) {
    try {
      const own = kind(file) === 'ttml';
      const meta = own ? readTtml(await file.text()) : { title: '', artists: [] };
      if (!meta) throw new Error(`${file.name} has no timed TTML lines.`);
      // One lyrics file picked for a song, or dropped with one song, is for that song.
      const forOne = rest.filter((f) => kind(f) === kind(file)).length === 1;
      const owner = forOne && target ? target.name : forOne && sounds.length === 1 ? stem(sounds[0].name) : ownerOf(file, meta, known);
      const replace = own && songs.find((s) => s.name === owner && s.ttml);
      if (replace && !(await replaceTtml(replace, `"${owner}" already has one.`))) continue;
      await send(`${owner}${own ? '.ttml' : file.name.slice(file.name.lastIndexOf('.')).toLowerCase()}`, file, Boolean(replace));
      if (!known.includes(owner)) known.push(owner);
      touched.push(owner);
    } catch (e) { notes.push(e.message); }
  }
  await loadSongs();
  const only = new Set(touched).size === 1 && songs.find((s) => s.name === touched[0]);
  if (only) await open(only);
  else await library();
  const count = new Set(touched).size;
  toast(notes.join(' ') || (count === 1 ? 'Added to the library.' : `Added ${count} songs.`));
}

let pickedFor = null;
function pick(accept = 'audio/*,.opus,.mka,.ttml,.lrc,.txt', target = null) {
  pickedFor = target;
  $('#files').accept = accept;
  $('#files').click();
}

/* ---------- Lyrics video ---------- */

async function video() {
  const mine = screen('maker');
  await loadSongs();
  if (mine !== view) return;
  making = maker({ root: $('#maker'), el, guard, toast, call, url, names, songs, ask, openVideos: videoLibrary });
}

async function videoLibrary() {
  screen('videos');
  making = videos({ root: $('#videos'), el, guard, call, ask, toast, owner: me?.owner });
}

/* ---------- For You and profiles ---------- */

function forYou(tab = 'foryou') {
  screen('foryou');
  const load = () => json(tab === 'following' ? '/api/feed?following=1' : '/api/feed');
  social = feed({ ...feedParts(), load, tab, openTab: forYou, openCreate: video });
}

const feedParts = () => ({ root: $('#foryou'), el, guard, call, toast, me, openProfile, openVideo, playTrack, hush: () => tune?.pause() });

/** Comes over from TunePlayer, which carries on playing. */
function fromTune() {
  if ($('#tune').hidden) return;
  side('align');
  if (tune?.playing()) chip({ title: navigator.mediaSession?.metadata?.title ?? 'A song' }, true);
}

/** One video on its own, from a notification about it. */
function openVideo(id) {
  fromTune();
  screen('foryou');
  social = feed({ ...feedParts(), load: () => json(`/api/feed?video=${encodeURIComponent(id)}`), at: id, onBack: () => forYou() });
}

/** A song someone liked, sent or is playing, played in TunePlayer. */
async function playTrack(track) {
  if ($('#tune').hidden) await openTune();
  tune.playTrack(track);
}

function openProfile(id) {
  fromTune();
  screen('profile');
  if (location.hash !== `#u=${id}`) history.pushState(null, '', `#u=${encodeURIComponent(id)}`);
  social = profile({ root: $('#profile'), el, guard, call, toast, id, playTrack, openProfile, onBack: () => forYou(), watch: (list, at) => {
    screen('foryou');
    social = feed({ ...feedParts(), load: async () => list, at, onBack: () => openProfile(id) });
  } });
}

const linked = () => /^#u=([\w-]+)$/.exec(location.hash)?.[1];
// Back and forward, and a profile link opened in this tab.
addEventListener('popstate', () => {
  if (!me) return;
  const id = linked();
  if (id) openProfile(id);
  else if (!$('#profile').hidden) forYou();
});

/* ---------- Wiring ---------- */

function theme(mode) {
  document.documentElement.dataset.themeMode = mode;
  const toggleButton = $('#mode');
  toggleButton.setAttribute('icon', mode === 'dark' ? lightIcon : darkIcon);
}
const saved = () => localStorage.getItem('alignlyrics-mode') ?? (matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light');

document.documentElement.dataset.theme = 'expressive';
$('#mode').addEventListener('click', () => {
  const next = document.documentElement.dataset.themeMode === 'dark' ? 'light' : 'dark';
  localStorage.setItem('alignlyrics-mode', next);
  theme(next);
});
theme(saved());

for (const nav of [$('m-navigation-rail'), $('m-navigation-bar')]) {
  const [first, second, third, fourth] = ['library', 'find', 'maker', 'videos'].map((value) => nav.querySelector(`[value="${value}"]:is(m-navigation-rail-item, m-navigation-bar-item)`));
  const fifth = nav.querySelector('[value="foryou"]:is(m-navigation-rail-item, m-navigation-bar-item)');
  fifth.setAttribute('icon', forYouIcon);
  fifth.setAttribute('selected-icon', forYouFill);
  third.setAttribute('icon', makerIcon);
  third.setAttribute('selected-icon', makerFill);
  fourth.setAttribute('icon', videosIcon);
  fourth.setAttribute('selected-icon', videosFill);
  first.setAttribute('icon', libraryIcon);
  first.setAttribute('selected-icon', libraryFill);
  second.setAttribute('icon', searchIcon);
  nav.addEventListener('change', guard((e) => {
    if (e.detail.value === 'find') { screen('find'); $('#search input').focus(); }
    else if (e.detail.value === 'maker') return video();
    else if (e.detail.value === 'videos') return videoLibrary();
    else if (e.detail.value === 'foryou') return forYou();
    else return library();
  }));
}
$('#share').addEventListener('click', guard(share));
// The hidden browser that films a video is told by the job instead.
if (!location.search.includes('render=')) useStickers().catch(() => {});
$('#settings').addEventListener('click', guard(settings));
$('#import').setAttribute('icon', addIcon);
for (const logo of document.querySelectorAll('.logo')) logo.innerHTML = logoSvg;
$('#settings').setAttribute('icon', settingsIcon);
$('#share').setAttribute('icon', devicesIcon);
$('#import').addEventListener('click', () => pick());
$('#files').addEventListener('change', guard((e) => {
  const files = [...e.target.files];
  e.target.value = '';
  return files.length && add(files, pickedFor);
}));
$('#filter').addEventListener('input', drawLibrary);
$('#chips').addEventListener('change', (e) => { filter = [e.detail.value].flat()[0] ?? 'all'; drawLibrary(); });
$('#search').addEventListener('submit', guard((e) => {
  e.preventDefault();
  const q = $('#search input').value.trim();
  return q && search(q);
}));

player.onplay = () => { tune?.pause(); const b = $('#play'); if (b) { b.innerHTML = pauseIcon; b.dataset.playing = ''; b.ariaLabel = 'Pause'; } frame(); };
player.onpause = () => { const b = $('#play'); if (b) { b.innerHTML = playIcon; delete b.dataset.playing; b.ariaLabel = 'Play'; } paint(); };
player.onseeked = paint;
player.onloadedmetadata = () => {
  const slider = $('#song m-slider');
  if (!slider) return;
  slider.setAttribute('max', player.duration);
  $('#length').textContent = clock(player.duration);
};
player.onerror = () => { if (player.getAttribute('src')) toast("The browser can't play this audio file."); };

addEventListener('dragover', (e) => e.preventDefault());
addEventListener('drop', guard((e) => {
  e.preventDefault();
  const files = [...e.dataTransfer.files];
  return files.length && add(files, current);
}));
addEventListener('keydown', (e) => {
  if (!$('#tune').hidden || !current?.audio || e.ctrlKey || e.metaKey || e.altKey) return;
  if (e.composedPath()[0].closest?.('button, input, textarea, a, [role=slider], [role=menuitem], dialog')) return;
  if (e.key === ' ') guard(toggle)();
  else if (e.key === 'ArrowLeft') jump(-5);
  else if (e.key === 'ArrowRight') jump(5);
  else return;
  e.preventDefault();
});

/* ---------- TunePlayer, the other side ---------- */

for (const deck of [$('#deck'), $('#deck2')]) deck.addEventListener('play', () => { player.pause(); social?.pause?.(); });

// The two marks as the change between them needs them: one outline each, and where it sits.
const MARK = { d: 'M24 176C24 98 70 40 148 30L218 20C228 19 236 26 236 36V164A44 44 0 1 1 192 120V76L148 83C118 88 100 106 92 139A44 44 0 1 1 24 176Z', shift: [-2, 8] };
const TUNE_MARK = { d: tuneSvg.match(/ d="([^"]+)"/)[1], shift: [0, 0] };
const PLUM = { ground: '#7a536a', ink: '#ffd8ec' }, PINK = { ground: '#ffd8ec', ink: '#7a536a' };

let tune = null;
function chip(item, playing) {
  $('.tp-chip')?.remove();
  if (!playing || !item || !$('#tune').hidden) return;
  const node = el('button', { class: 'tp-chip', title: 'Pause TunePlayer', onclick: () => { tune.pause(); node.remove(); } });
  node.innerHTML = pauseIcon;
  node.append(el('span', {}, `${item.title} on TunePlayer`));
  document.body.append(node);
}

function side(name) {
  const on = name === 'tune';
  localStorage.setItem('alignlyrics-side', name);
  $('#shell').hidden = on;
  $('#tune').hidden = !on;
  document.title = on ? 'TunePlayer' : 'AlignLyrics';
}

async function openTune() {
  tune ??= tunePlayer({ el, call, toast, guard, ask, feature, names, loadSongs, colorFrom, logo: tuneSvg, songs: () => songs,
    onPlaying: chip, me: () => me, openProfile, openVideo, back: (origin) => guard(toAlign)(origin), openInAlignLyrics: (file) => toAlign(null, file) });
  // Leaves the AlignLyrics side as if its library were showing.
  screen('library');
  side('tune');
  $('.tp-chip')?.remove();
  showMe();
  await tune.enter();
}

async function openAlign(file) {
  side('align');
  await library();
  const song = file && songs.find((s) => s.file === file);
  if (song) await open(song);
  else if (tune?.playing()) chip({ title: navigator.mediaSession?.metadata?.title ?? 'A song' }, true);
}

const toTune = (origin) => morph({ from: MARK, to: TUNE_MARK, ...PLUM, origin, swap: openTune,
  target: () => document.querySelectorAll('#tune .tp-logo, #tune .tp-mark') });
const toAlign = (origin, file) => morph({ from: TUNE_MARK, to: MARK, ...PINK, origin, swap: () => openAlign(file),
  target: () => document.querySelectorAll('#shell .logo') });

for (const logo of document.querySelectorAll('#shell .logo')) {
  logo.setAttribute('role', 'button');
  logo.setAttribute('tabindex', '0');
  logo.setAttribute('aria-label', 'Switch to TunePlayer');
  logo.setAttribute('title', 'Switch to TunePlayer');
  logo.classList.add('to-tune');
  logo.addEventListener('click', guard(() => toTune(logo)));
  logo.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); guard(toTune)(logo); } });
}

// The hidden browser on the computer opens the page like this to draw a video, and needs nothing else of it.
const drawing = new URLSearchParams(location.search).get('render');
// Only a video's id, or a link could put it in the middle of any address the page posts to.
if (drawing && /^[0-9a-f]{1,40}$/.test(drawing)) renderJob(drawing, { call, url, names });
else guard(async () => {
  const found = await json('/api/account/session');
  // The admin's account only manages accounts, which is on a page of its own.
  if (!found.me || found.me.role === 'admin') return location.replace('/accounts');
  me = { ...found.me, sharing: found.sharing };
  // Before anything below reads what this browser remembers for them.
  keepSettingsApart(me.id);
  // The key for other apps is the owner's.
  $('#share').hidden = !me.owner;
  showMe();
  helper = await fetch('/api/helper').then((r) => r.ok).catch(() => false);
  // A link to someone's profile wins over the side last used.
  const person = linked();
  if (person) { side('align'); openProfile(person); return loadSongs(); }
  if (localStorage.getItem('alignlyrics-side') === 'tune') return openTune();
  await library();
  const job = await json('/api/job');
  const busy = BUSY.includes(job.stage) && songs.find((s) => s.file === job.song);
  if (busy) await open(busy);
})();
