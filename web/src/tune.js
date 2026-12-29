// TunePlayer: the listening side of the app. It plays from the person's music server and YouTube
// Music without adding anything to the library, and plays library songs too.
import homeIconSvg from '@material-symbols/svg-400/rounded/home.svg';
import homeFillSvg from '@material-symbols/svg-400/rounded/home-fill.svg';
import searchIconSvg from '@material-symbols/svg-400/rounded/search.svg';
import { editDetails } from './details.js';
import libraryIconSvg from '@material-symbols/svg-400/rounded/library_music.svg';
import libraryFillSvg from '@material-symbols/svg-400/rounded/library_music-fill.svg';
import settingsIconSvg from '@material-symbols/svg-400/rounded/settings.svg';
import playIconSvg from '@material-symbols/svg-400/rounded/play_arrow-fill.svg';
import pauseIconSvg from '@material-symbols/svg-400/rounded/pause-fill.svg';
import nextIconSvg from '@material-symbols/svg-400/rounded/skip_next-fill.svg';
import prevIconSvg from '@material-symbols/svg-400/rounded/skip_previous-fill.svg';
import shuffleIconSvg from '@material-symbols/svg-400/rounded/shuffle.svg';
import repeatIconSvg from '@material-symbols/svg-400/rounded/repeat.svg';
import repeatOneIconSvg from '@material-symbols/svg-400/rounded/repeat_one.svg';
import downIconSvg from '@material-symbols/svg-400/rounded/keyboard_arrow_down.svg';
import backIconSvg from '@material-symbols/svg-400/rounded/arrow_back.svg';
import queueIconSvg from '@material-symbols/svg-400/rounded/playlist_add.svg';
import nextUpIconSvg from '@material-symbols/svg-400/rounded/playlist_play.svg';
import closeIconSvg from '@material-symbols/svg-400/rounded/close.svg';
import upIconSvg from '@material-symbols/svg-400/rounded/keyboard_arrow_up.svg';
import leftIconSvg from '@material-symbols/svg-400/rounded/chevron_left.svg';
import rightIconSvg from '@material-symbols/svg-400/rounded/chevron_right.svg';
import lyricsIconSvg from '@material-symbols/svg-400/rounded/lyrics.svg';
import listIconSvg from '@material-symbols/svg-400/rounded/queue_music.svg';
import waveIconSvg from '@material-symbols/svg-400/rounded/graphic_eq.svg';
import friendsIconSvg from '@material-symbols/svg-400/rounded/group.svg';
import friendsFillSvg from '@material-symbols/svg-400/rounded/group-fill.svg';
import likeIconSvg from '@material-symbols/svg-400/rounded/favorite.svg';
import likedIconSvg from '@material-symbols/svg-400/rounded/favorite-fill.svg';
import sendIconSvg from '@material-symbols/svg-400/rounded/send.svg';
import { bellButton, people, sendSong } from './feed.js';
import { waitCard } from './waitcard.js';
import { HELD_BACK, byWord, cleanSound, cleanText, cleanTtml, familyOn, holdsBack, setFamily, spansOf, wordsIn } from './family.js';
import { offerScore } from './score.js';

// The icons take the colour of the text around them.
import { isFeatured, starred } from './featured.js';
const [homeIcon, homeFill, searchIcon, libraryIcon, libraryFill, settingsIcon, playIcon, pauseIcon, nextIcon, prevIcon, shuffleIcon, repeatIcon, repeatOneIcon, downIcon, backIcon, queueIcon, nextUpIcon, closeIcon, upIcon, leftIcon, rightIcon, lyricsIcon, listIcon, waveIcon, friendsIcon, friendsFill, likeIcon, likedIcon, sendIcon] = [
  homeIconSvg, homeFillSvg, searchIconSvg, libraryIconSvg, libraryFillSvg, settingsIconSvg, playIconSvg, pauseIconSvg, nextIconSvg, prevIconSvg, shuffleIconSvg, repeatIconSvg, repeatOneIconSvg, downIconSvg, backIconSvg, queueIconSvg, nextUpIconSvg, closeIconSvg, upIconSvg, leftIconSvg, rightIconSvg, lyricsIconSvg, listIconSvg, waveIconSvg, friendsIconSvg, friendsFillSvg, likeIconSvg, likedIconSvg, sendIconSvg,
].map((svg) => svg.replace('<svg ', '<svg fill="currentColor" '));

const RECENT = 'tuneplayer-recent', QUEUE = 'tuneplayer-queue', MIX = 'tuneplayer-automix', VIDEO = 'tuneplayer-video', DEBUG = 'tuneplayer-debug';
/** How many beats a blend lasts, and how far a song's speed may be bent to match. */
const BLEND_BEATS = 16, BEND = 0.08;

/**
 * When to start blending `from` into `to` (their beat analyses), over how long, where the next song
 * comes in and at what speed. Without beats on both sides it is a plain six second crossfade.
 */
export function planMix(from, to) {
  const plain = { at: Math.max(0, from.end - 6), length: 6, in: to.start, rate: 1, beats: false };
  const out = from.tail.bpm, into = to.head.bpm;
  if (!out || !into) return plain;
  // A song at half or double the speed fits just as well.
  const rate = [1, 2, 0.5].map((m) => (out * m) / into).find((r) => Math.abs(r - 1) <= BEND);
  if (!rate) return plain;
  const length = (BLEND_BEATS * 60) / out;
  // Starts on the last bar line that leaves room for the whole blend.
  const at = from.tail.downbeats.filter((t) => t <= from.end - length).at(-1);
  if (at === undefined || from.end - at > length * 2) return plain;
  return { at, length, in: to.head.downbeats[0] ?? to.start, rate, beats: true };
}

const stored = (key, otherwise) => { try { return JSON.parse(localStorage.getItem(key)) ?? otherwise; } catch { return otherwise; } };
const plain = (s) => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
const titleOf = (title) => plain(title.replace(/[([][^)\]]*\b(feat|ft)\b[^)\]]*[)\]]/gi, '').replace(/\s(feat|ft)\.?\s.*$/i, ''));
const peopleOf = (artists) => artists.split(/,|&|\s(?:x|feat\.?|ft\.?)\s/i).map(plain).filter(Boolean);
export function sameSong(title, artists, otherTitle, otherArtists) {
  const others = peopleOf(otherArtists);
  return titleOf(title) === titleOf(otherTitle) && peopleOf(artists).some((a) => others.includes(a));
}
const xml = (s) => s.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]);
const stamp = (s) => `${Math.floor(s / 60)}:${(s % 60).toFixed(3).padStart(6, '0')}`;

/** Line-synced LRC as TTML, so one lyrics view shows everything. */
export function ttmlOfLrc(lrc, length) {
  const lines = [];
  for (const row of lrc.split(/\r?\n/)) {
    const times = [...row.matchAll(/\[(\d+):(\d+(?:\.\d+)?)\]/g)];
    const text = row.replace(/\[[^\]]*\]/g, '').replace(/<\d+:[\d.]+>/g, '').trim();
    for (const [, m, s] of times) lines.push({ at: Number(m) * 60 + Number(s), text });
  }
  lines.sort((a, b) => a.at - b.at);
  const body = lines.map((line, i) => {
    const end = lines[i + 1]?.at ?? Math.max(line.at + 4, length || 0);
    return line.text && end > line.at ? `<p begin="${stamp(line.at)}" end="${stamp(end)}">${xml(line.text)}</p>` : '';
  }).join('');
  return body && `<tt xmlns="http://www.w3.org/ns/ttml"><body><div>${body}</div></body></tt>`;
}

export function tunePlayer(app) {
  const { el, call, toast, guard, ask } = app;
  const json = async (path) => (await call(path)).json();
  const sendJson = (path, method, body) => call(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  const root = document.getElementById('tune');
  // Two decks, so that one song can fade in while the other fades out. `deck` is the one in charge.
  const decks = [document.getElementById('deck'), document.getElementById('deck2')];
  let deck = decks[0];
  const other = () => decks.find((d) => d !== deck);
  const $ = (selector) => root.querySelector(selector);
  const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  let settings = null, shelves = null, page = 'home', view = 0;
  let { queue, at, repeat } = { queue: [], at: -1, repeat: 'off', ...stored(QUEUE, {}) };
  // The song in the deck: `turn` goes up with every change, so slow answers for an old one are dropped.
  let turn = 0, loaded = -1, got = null, karaoke = false, failures = 0, seeking = false, tab = 'lyrics', words = null, sleep = 0, asked = null;
  // Automix: the plan for leaving the current song, the blend going on, and the timer that starts it.
  // A phone that doesn't let a page set the volume can't fade, so automix is not offered there.
  const canFade = (() => { const probe = new Audio(); probe.volume = 0.5; return probe.volume === 0.5; })();
  let automix = canFade && localStorage.getItem(MIX) === 'on', plan = null, mixing = null, due = 0;

  // The music video of the song: asked for only while the person has videos switched on.
  let videos = localStorage.getItem(VIDEO) === 'on', clip = null;

  // What automix last did or why it isn't doing anything, for the debug panel.
  let mixNote = '', lastError = '';

  const current = () => queue[at] ?? null;

  /* ---------- Friends and likes ---------- */

  // What this account shows others and has liked, kept on the server so every device agrees.
  let social = { show_liked: false, share_playing: false, liked: [], friends: [] };
  const loadSocial = async () => { social = await json('/api/social'); paintHearts(); };
  const shared = (item) => ({ id: item.id, title: item.title, artists: item.artists ?? '', cover: item.cover ?? null, file: item.file ?? null });
  const isLiked = (item) => social.liked.some((s) => s.id === item.id);
  function heart(item) {
    const node = el('m-icon-button', { class: 'tp-heart', onclick: guard(async () => {
      const on = !isLiked(item);
      await sendJson('/api/social/liked', 'PUT', { track: shared(item), on });
      social.liked = on ? [shared(item), ...social.liked] : social.liked.filter((s) => s.id !== item.id);
      paintHearts();
      if (page === 'friends') guard(friendsPage)();
    }) });
    node.dataset.id = item.id;
    paintHeart(node, isLiked(item), item.title);
    return node;
  }
  function paintHeart(node, on, title = '') {
    node.setAttribute('icon', on ? likedIcon : likeIcon);
    node.setAttribute('aria-pressed', String(on));
    node.setAttribute('aria-label', `${on ? 'Unlike' : 'Like'} ${title}`);
    node.title = on ? 'Liked' : 'Like';
  }
  const paintHearts = () => { for (const node of root.querySelectorAll('.tp-heart')) paintHeart(node, social.liked.some((s) => s.id === node.dataset.id)); };
  const sendButton = (item) => el('m-icon-button', { icon: sendIcon, 'aria-label': `Send ${item.title} to someone`, title: 'Send to someone',
    onclick: guard(() => sendSong({ el, guard, call, toast, track: shared(item) })) });
  const playTrack = (track) => guard(start)([{ kind: 'song', album: '', duration: null, ...track, file: track.file ?? undefined }]);

  /** Tells the server what is on, only while the person has chosen to share it. */
  function report(playing = !deck.paused) {
    if (!social.share_playing) return;
    const item = current();
    sendJson('/api/social/playing', 'PUT', { track: playing && item ? shared(item) : null }).catch(() => {});
  }
  setInterval(() => { if (!deck.paused) report(); }, 30000);

  async function friendsPage() {
    const mine = ++view;
    await loadSocial();
    if (mine !== view) return;
    const choice = (key, label, about) => {
      const box = el('input', { type: 'checkbox', onchange: guard(async () => {
        const on = box.checked;
        // Said before turning off, or the server still holds the song.
        if (key === 'share_playing' && !on) await sendJson('/api/social/playing', 'PUT', { track: null });
        await sendJson('/api/social/settings', 'PUT', { [key]: on });
        social[key] = on;
        report();
      }) });
      box.checked = social[key];
      return el('div', { class: 'tp-choice' }, el('label', { class: 'check' }, box, label), el('p', {}, about));
    };
    main().replaceChildren(heading('Friends'),
      el('div', { class: 'tp-go' },
        el('m-button', { onclick: guard(() => people({ el, guard, call, openProfile: app.openProfile })) }, 'Find people'),
        el('m-button', { variant: 'tonal', onclick: () => app.me() && app.openProfile(app.me().id) }, 'Your profile')),
      el('section', {}, el('h2', {}, 'Listening now'),
        social.friends.length ? el('ul', { class: 'tp-list' }, social.friends.map((f) => el('li', {},
          el('button', { class: 'tp-row', onclick: () => playTrack(f.track) },
            art(f.track), el('span', {}, el('b', {}, f.track.title), el('small', {}, `${f.person.name} · `, starred(f.track.artists)))),
          songActions({ kind: 'song', album: '', duration: null, ...f.track, file: f.track.file ?? undefined }))))
          : el('p', { class: 'tp-about' }, 'People you follow show up here while they play something, if they share it.')),
      el('section', {}, el('h2', {}, 'What others see'),
        choice('share_playing', 'Share what I’m playing', 'Anyone here who follows you sees the song while you play it. Off, it is not sent.'),
        choice('show_liked', 'Show my liked songs on my profile', 'Everyone signed in here can see the list. Off, it is yours alone.')),
      el('section', {}, el('h2', {}, 'Liked songs'),
        social.liked.length ? rows(social.liked.map((s) => ({ kind: 'song', album: '', duration: null, ...s, file: s.file ?? undefined })))
          : el('p', { class: 'tp-about' }, 'Press the heart on a song to keep it here.')));
  }

  const save = () => localStorage.setItem(QUEUE, JSON.stringify({ queue: queue.slice(0, 200), at, repeat }));

  /* ---------- Songs ---------- */

  const fromLibrary = (song) => {
    const { title, artist } = app.names(song);
    return { kind: 'song', id: `lib:${song.file}`, title, artists: artist, album: song.fixed?.album ?? '', duration: null, cover: song.cover, file: song.file, explicit: song.explicit, year: song.fixed?.year ?? undefined };
  };
  /** The library's song that is this one, which brings its own audio and timed lyrics. Services
   *  and file names write guests differently ("A, B - Song" against "Song (feat. B)" by A), so the
   *  titles are compared without the guests, and one artist in common is enough. */
  const inLibrary = (item) => (item.file ? app.songs().find((s) => s.file === item.file)
    : app.songs().find((s) => s.source === item.id) ?? app.songs().find((s) => {
      const theirs = app.names(s);
      return sameSong(theirs.title, theirs.artist, item.title, item.artists);
    }));

  /* ---------- Corrected details ---------- */

  /** Lays people's corrections over a song this device remembered from before. */
  function corrected(item, fixes) {
    const fix = fixes[item.id?.startsWith('lib:') ? `file:${item.id.slice(4)}` : item.id];
    if (!fix) return item;
    return { ...item, title: fix.title, artists: fix.artists, album: fix.album || item.album,
      cover: fix.cover ?? item.cover, explicit: fix.explicit ?? item.explicit, year: fix.year ?? undefined };
  }
  async function refreshRemembered() {
    const fixes = await json('/api/details/all');
    queue = queue.map((item) => corrected(item, fixes));
    save();
    localStorage.setItem(RECENT, JSON.stringify(stored(RECENT, []).map((item) => corrected(item, fixes))));
    social.liked = social.liked.map((item) => corrected(item, fixes));
  }
  async function edit(item) {
    const own = inLibrary(item);
    const which = { id: item.id, file: own?.file };
    if (!(await editDetails({ el, call, toast }, which, item))) return;
    await app.loadSongs();
    // An undone fix leaves nothing to lay over, so the song playing keeps what it had until found again.
    const standing = await json(`/api/details?${new URLSearchParams(Object.entries(which).filter(([, v]) => v))}`);
    const fix = standing.details;
    if (fix) {
      for (const same of queue.filter((s) => s.id === item.id)) {
        Object.assign(same, { title: fix.title, artists: fix.artists, album: fix.album || same.album,
          cover: fix.cover ?? same.cover, explicit: fix.explicit ?? same.explicit, year: fix.year ?? undefined });
      }
    }
    await refreshRemembered();
    words = null;
    drawBar();
    drawNow();
    if (current()) { announce(current()); app.colorFrom(coloured(current().cover)); }
    show(page);
  }
  /** Plays the library's copy of a song that was found elsewhere, when there is one. */
  function adopt(item) {
    if (item.file && !item.id.startsWith('lib:') && !app.songs().some((s) => s.file === item.file)) delete item.file;
    const own = !item.file && inLibrary(item);
    if (own?.audio) item.file = own.file;
  }
  const thumb = (cover) => (cover?.startsWith('/api/') ? `${cover}?small` : cover);
  const coloured = (cover) => (!cover ? null : cover.startsWith('/api/') ? `${cover}?small` : `/api/player/art?u=${encodeURIComponent(cover)}`);

  // Who says each song is AI-made, asked when it is played. A library song carries its own mark.
  const labels = new Map();
  const labelOf = (item) => {
    const own = inLibrary(item);
    if (own?.ai) return { from: own.ai_from };
    return own ? null : labels.get(item.id);
  };
  function findLabel(item) {
    if (inLibrary(item) || item.id.startsWith('lib:') || labels.has(item.id)) return;
    labels.set(item.id, null);
    const query = { id: item.id, title: item.title, artists: item.artists, ...(item.duration ? { duration: item.duration } : {}) };
    json(`/api/player/ai?${new URLSearchParams(query)}`).then((found) => {
      if (!found.ai) return;
      labels.set(item.id, found);
      drawBar();
      drawNow();
    }, () => labels.delete(item.id));
  }
  function mark(item) {
    const label = labelOf(item);
    return [
      item.explicit && el('span', { class: 'mark', title: 'Explicit' }, 'E'),
      label && el('span', { class: 'mark ai', title: label.from ? `AI-made music, says ${label.from}` : 'AI-made music' }, 'AI'),
    ].filter(Boolean);
  }

  function art(item) {
    const box = el('div', { class: 'tp-art' }, el('span', { 'aria-hidden': 'true' }, [...(item?.title ?? '♪')][0]?.toUpperCase() ?? '♪'));
    if (item?.cover) box.append(el('img', { src: thumb(item.cover), alt: '', loading: 'lazy', referrerpolicy: 'no-referrer', onerror: (e) => e.target.remove() }));
    return box;
  }

  /* ---------- Playing ---------- */

  function start(list, index = 0) {
    queue = list.map((item) => ({ ...item }));
    at = index;
    asked = null;
    failures = 0;
    return load(true);
  }

  function empty_(audio) {
    audio.pause();
    audio.removeAttribute('src');
    audio.load();
    audio.volume = 1;
    audio.playbackRate = 1;
  }

  function dropMix() {
    clearTimeout(due);
    clearInterval(mixing?.timer);
    mixing = null;
    plan = null;
    empty_(other());
  }

  /* ---------- Family friendly ---------- */

  // What the lyric sources said about each song, asked once for both the sound and the screen.
  const sourced = new Map();
  function lyricsFor(item) {
    if (!sourced.has(item.id)) {
      const query = { title: item.title, artists: item.artists, album: item.album, ...(item.duration ? { duration: item.duration } : {}) };
      const asked_ = json(`/api/player/lyrics?${new URLSearchParams(query)}`);
      sourced.set(item.id, asked_);
      // A failed or empty answer is asked again next time.
      asked_.then((found) => { if (!found.length) sourced.delete(item.id); }, () => sourced.delete(item.id));
    }
    return sourced.get(item.id);
  }

  /** Where to play a song from: `plainly`, or in family friendly mode a censored copy. */
  async function soundOf(item, plainly, quiet = false) {
    if (!familyOn()) return plainly;
    const song = inLibrary(item);
    let timed = [], unsynced = '';
    const own = song && (song.ttml || song.aligned);
    const explicit = item.explicit || song?.explicit;
    // A library song's own timing was made from this very audio, so nothing else is needed.
    if (own) {
      timed = [await (await call(`/api/songs/${encodeURIComponent(song.file)}/${song.ttml ? 'ttml' : 'generated'}`)).text()];
    } else {
      for (const f of await lyricsFor(item)) {
        const ttml = f.kind === 'ttml' ? f.text : f.kind === 'lrc' ? ttmlOfLrc(f.text, item.duration) : '';
        if (ttml) timed.push(ttml);
        else if (f.kind === 'plain') unsynced ||= f.text;
      }
    }
    // An explicit library song goes by its own timing alone, so it is held back here as in AlignLyrics.
    if (holdsBack(explicit, song && !own ? [] : timed)) throw new Error(HELD_BACK);
    if (!timed.length) {
      if (wordsIn([unsynced]).size) throw new Error("Family friendly mode held it back, as there are no timed lyrics to censor it by.");
      if (!quiet) toast(`Family friendly mode couldn't check "${item.title}": no timed lyrics were found.`);
      return plainly;
    }
    // Word timing first. A source that shows no swearing may have been cleaned, so the others are asked too.
    timed.sort((a, b) => byWord(b) - byWord(a));
    for (const ttml of timed) {
      const spans = spansOf(ttml);
      if (spans.length) return cleanSound(call, item.file ? { file: item.file } : { id: item.id }, spans);
    }
    return plainly;
  }

  const plainSound = (item) => (item.file ? `/api/songs/${encodeURIComponent(item.file)}/audio` : `/api/player/stream/${encodeURIComponent(item.id)}`);

  addEventListener('familychange', guard(async () => {
    words = null;
    if (!current() || loaded !== at) return drawNow();
    const time = deck.currentTime, playing = !deck.paused;
    await load(false);
    deck.addEventListener('loadedmetadata', () => {
      deck.currentTime = time;
      if (playing) guard(() => deck.play())();
    }, { once: true });
  }));

  async function load(play) {
    const item = current(), mine = ++turn;
    dropMix();
    empty_(deck);
    got = null;
    loaded = -1;
    words = null;
    karaoke = false;
    clip = null;
    save();
    drawBar();
    drawNow();
    if (!item) return;
    app.colorFrom(coloured(item.cover));
    announce(item);
    findLabel(item);
    drawLyrics(mine).catch(() => {});
    try {
      adopt(item);
      if (item.file) {
        if (!inLibrary(item)?.file) await app.loadSongs();
        got = fromFile(item.file);
        const from = await soundOf(item, plainSound(item));
        if (mine !== turn) return;
        deck.src = from;
      } else {
        const fetched = await (await call(readyPath(item), { method: 'POST' })).json();
        if (mine !== turn) return;
        got = fetched;
        const from = await soundOf(item, plainSound(item));
        if (mine !== turn) return;
        deck.src = from;
      }
      loaded = at;
      drawNow();
      drawBar();
      // A browser may refuse to start sound by itself; the play button is there for that.
      if (play) await deck.play().catch((e) => { if (e.name !== 'NotAllowedError' && e.name !== 'AbortError') throw e; });
      remember(item);
      findClip().catch(() => {});
      // A next song that can't be fetched says so when its turn comes.
      lookAhead(mine).catch(() => {});
    } catch (e) {
      if (mine !== turn) return;
      const [why, detail] = e.message.split('\n');
      lastError = `${item.title}: ${detail || why}`;
      toast(`Couldn't play "${item.title}". ${why}`);
      // The only song asked for failing shouldn't leave silence when others can follow it.
      if (play && at === queue.length - 1) await fill(mine);
      if (mine !== turn) return;
      // One bad song shouldn't end the music, but a dead connection shouldn't run through the queue.
      if (play && ++failures < 3 && at < queue.length - 1) { at++; await load(true); }
      else drawBar();
    }
  }

  const readyPath = (item) => `/api/player/ready/${encodeURIComponent(item.id)}?${new URLSearchParams({
    title: item.title, artists: item.artists, ...(item.duration ? { duration: item.duration } : {}),
  })}`;

  /** Adds recommendations when the queue is nearly done. */
  async function fill(mine) {
    const item = current();
    if (!settings?.recommendations || repeat !== 'off' || queue.length - at > 3 || asked === item.id) return;
    asked = item.id;
    const query = { q: `${item.artists} ${item.title}`, title: item.title, ...(item.id.startsWith('yt:') ? { id: item.id } : {}) };
    let more;
    try { more = await json(`/api/player/next?${new URLSearchParams(query)}`); }
    catch (e) { asked = null; lastError = `Recommendations: ${e.message}`; toast("Couldn't get recommendations for this song."); return; }
    if (mine !== turn) return;
    if (!more.length) toast('YouTube Music has nothing to recommend after this song.');
    const have = new Set(queue.map((s) => plain(`${s.artists} ${s.title}`)));
    const fresh = more.filter((s) => {
      const name = plain(`${s.artists} ${s.title}`);
      return !have.has(name) && have.add(name);
    });
    queue.push(...fresh.slice(0, 20).map((s) => ({ ...s, radio: item.title })));
    save();
    drawNow();
  }

  /** Fills the queue, and gets the next song's audio ready. */
  async function lookAhead(mine) {
    const item = current();
    await fill(mine);
    if (mine !== turn) return;
    const next = queue[at + 1];
    if (!next) return;
    adopt(next);
    const fetched = next.file ? null : await (await call(readyPath(next), { method: 'POST' })).json();
    // The next song's censored copy is made ahead of its turn.
    const coming = familyOn() ? await soundOf(next, plainSound(next), true) : plainSound(next);
    if (mine !== turn || !automix || repeat === 'one' || karaoke) return;
    const beats = async (song) => (await call(`/api/player/beats/${encodeURIComponent(song.file ? `lib:${song.file}` : song.id)}`, { method: 'POST' })).json();
    mixNote = 'Finding the beats';
    let from, to;
    try { [from, to] = [await beats(item), await beats(next)]; }
    catch (e) { mixNote = `No beats: ${e.message}`; throw e; }
    if (mine !== turn || queue[at + 1] !== next) return;
    plan = { ...planMix(from, to), next, fetched, src: coming, out: from.tail.bpm, into: to.head.bpm };
    mixNote = '';
  }

  /** Forgets the plan when the queue changes under it, and makes a new one. */
  function replan() {
    if (mixing || !current()) return;
    clearTimeout(due);
    plan = null;
    lookAhead(turn).catch(() => {});
  }

  /** Watches for the moment to start the blend; `timeupdate` alone is too coarse to hit a beat. */
  function watchMix() {
    if (!plan || mixing || deck.paused || !automix) return;
    if (queue[at + 1] !== plan.next) return replan();
    const wait = (plan.at - deck.currentTime) / deck.playbackRate;
    clearTimeout(due);
    // Past the point already, as after seeking near the end: only if a good part of the blend is left.
    if (wait < -plan.length / 2) return;
    if (wait < 1) due = setTimeout(blend, Math.max(0, wait * 1000));
  }

  async function blend() {
    if (!plan || mixing || deck.paused) return;
    const { next, fetched, length, rate } = plan, leaving = deck, coming = other();
    coming.src = plan.src;
    coming.volume = 0;
    coming.preservesPitch = true;
    coming.addEventListener('loadedmetadata', () => { coming.currentTime = plan?.in ?? 0; coming.playbackRate = rate; }, { once: true });
    const mine = ++turn;
    mixing = { leaving, done: 0, length };
    // Where the old song was when this one started, to hold the two beats together.
    const from = plan.beats ? { out: plan.at, in: plan.in, rate } : null;
    try { await coming.play(); } catch { if (mine === turn) { at++; await load(true); } return; }
    if (mine !== turn) return;
    coming.playbackRate = rate;
    // From here the new song is the one on screen.
    deck = coming;
    at++;
    loaded = at;
    got = next.file ? fromFile(next.file) : fetched;
    plan = null;
    words = null;
    clip = null;
    save();
    app.colorFrom(coloured(next.cover));
    announce(next);
    findLabel(next);
    drawBar();
    drawNow();
    drawLyrics(mine).catch(() => {});
    remember(next);
    findClip().catch(() => {});
    let last = performance.now();
    mixing.timer = setInterval(() => {
      const now = performance.now();
      if (!deck.paused) mixing.done += (now - last) / 1000;
      last = now;
      const t = Math.min(1, mixing.done / length);
      // Equal power, so the middle of the blend is as loud as its ends.
      leaving.volume = Math.cos((t * Math.PI) / 2);
      deck.volume = Math.sin((t * Math.PI) / 2);
      // A player element starts a little late and drifts, so its speed is nudged until the beats meet.
      if (from && t < 1 && !deck.paused && !leaving.paused && !leaving.ended) {
        const behind = from.in + (leaving.currentTime - from.out) * from.rate - deck.currentTime;
        if (Math.abs(behind) < 0.5) deck.playbackRate = from.rate * (1 + Math.max(-0.03, Math.min(0.03, behind * 0.4)));
      }
      if (t < 1) return;
      clearInterval(mixing.timer);
      mixing = null;
      empty_(leaving);
      // Back to its own speed, slowly enough not to hear it.
      const ease = setInterval(() => {
        if (mine !== turn) return clearInterval(ease);
        const off = deck.playbackRate - 1;
        deck.playbackRate = Math.abs(off) < 0.005 ? 1 : 1 + off * 0.9;
        if (deck.playbackRate === 1) clearInterval(ease);
      }, 250);
      lookAhead(mine).catch(() => {});
    }, 40);
  }

  /* ---------- Debug panel ---------- */

  let debugTimer = 0;
  function mixState() {
    if (!canFade) return 'not available: this browser cannot set the volume';
    if (!automix) return 'off';
    if (mixing) return `blending, ${Math.round(Math.min(1, mixing.done / mixing.length) * 100)}% of ${mixing.length.toFixed(1)} s`;
    if (plan) {
      const how = plan.beats ? `on the beat, ${plan.out.toFixed(1)} to ${plan.into.toFixed(1)} BPM at ${plan.rate.toFixed(3)}x` : 'plain crossfade (no matching tempo)';
      return `ready: starts ${clock(plan.at)}, ${plan.length.toFixed(1)} s, ${how}`;
    }
    if (repeat === 'one') return 'waiting: repeat one is on';
    if (karaoke) return 'waiting: karaoke is on';
    if (!queue[at + 1]) return 'waiting: nothing is queued after this song';
    return mixNote || 'getting the next song ready';
  }

  function debugLines(known) {
    const item = current(), file = known?.file, stream = file?.streams?.[0] ?? {}, g = known?.got ?? {};
    const kbps = stream.bit_rate || file?.format?.bit_rate;
    const bits = Number(stream.bits_per_raw_sample) || Number(stream.bits_per_sample);
    return [
      ['Song', item ? `${item.artists} - ${item.title}` : 'nothing'],
      ['Id', item?.id],
      ['Playing from', got ? `${got.from}${got.source ? ` (${got.source})` : ''}` : '…'],
      ['Server id', g.id],
      ['YouTube format', g.format_id],
      ['Premium asked', g.from === 'YouTube Music' ? (g.premium ? (['774', '141'].includes(g.format_id) ? 'yes, got it' : 'yes, got normal quality') : 'no') : undefined],
      ['Why not Premium', g.note],
      ['Codec', [stream.codec_name, stream.profile].filter(Boolean).join(' ')],
      ['Container', file?.format?.format_name],
      ['Bitrate', kbps && `${Math.round(kbps / 1000)} kbps`],
      ['Sample rate', stream.sample_rate && `${stream.sample_rate / 1000} kHz`],
      ['Bit depth', bits ? `${bits} bit` : undefined],
      ['Channels', stream.channels],
      ['Size', file?.format?.size && `${(file.format.size / 1048576).toFixed(1)} MB`],
      ['ffprobe', file?.error],
      ['Player', `${clock(deck.currentTime || 0)} at ${deck.playbackRate.toFixed(3)}x, volume ${Math.round(deck.volume * 100)}%`],
      ['Automix', mixState()],
      ['Last error', lastError],
    ].filter(([, v]) => v !== undefined && v !== null && v !== '');
  }

  /** Lets the box be dragged by its header, and remembers where it was left. */
  function movable(box) {
    const head = box.querySelector('header');
    const place = (x, y) => {
      const most = (size, own) => Math.max(0, size - own);
      box.style.left = `${Math.min(Math.max(0, x), most(innerWidth, box.offsetWidth))}px`;
      box.style.top = `${Math.min(Math.max(0, y), most(innerHeight, 48))}px`;
      box.style.right = 'auto';
    };
    const saved = JSON.parse(localStorage.getItem(`${DEBUG}-at`) || 'null');
    if (saved) place(...saved);
    head.addEventListener('pointerdown', (e) => {
      if (e.target.closest('m-icon-button')) return;
      const from = box.getBoundingClientRect(), dx = e.clientX - from.left, dy = e.clientY - from.top;
      head.setPointerCapture(e.pointerId);
      const move = (m) => place(m.clientX - dx, m.clientY - dy);
      head.addEventListener('pointermove', move);
      head.addEventListener('lostpointercapture', () => {
        head.removeEventListener('pointermove', move);
        const now = box.getBoundingClientRect();
        localStorage.setItem(`${DEBUG}-at`, JSON.stringify([now.left, now.top]));
      }, { once: true });
    });
  }

  /** A small box of live figures, over whatever is on screen. */
  function showDebug(on) {
    localStorage.setItem(DEBUG, on ? 'on' : 'off');
    clearInterval(debugTimer);
    root.querySelector('.tp-debug')?.remove();
    if (!on) return;
    const list = el('dl', {});
    root.append(el('aside', { class: 'tp-debug', 'aria-label': 'Debug info' },
      el('header', {}, el('b', {}, 'Debug'), el('m-icon-button', { icon: closeIcon, 'aria-label': 'Close debug info', onclick: () => showDebug(false) })), list));
    movable(root.querySelector('.tp-debug'));
    let asked = '', known = null;
    const tick = () => {
      const item = current(), key = item && loaded === at ? (item.file ? `lib:${item.file}` : item.id) : '';
      if (key !== asked) {
        asked = key;
        known = null;
        if (key) json(`/api/player/debug/${encodeURIComponent(key)}`).then((found) => { if (asked === key) known = found; }).catch(() => {});
      }
      list.replaceChildren(...debugLines(known).flatMap(([name, value]) => [el('dt', {}, name), el('dd', {}, String(value))]));
    };
    tick();
    debugTimer = setInterval(tick, 500);
  }

  async function setAutomix(on) {
    if (on) {
      toast('Setting up automix.');
      await call('/api/player/automix', { method: 'POST' });
      toast('Automix is on. Songs blend on the beat.');
    } else dropMix();
    automix = on;
    localStorage.setItem(MIX, on ? 'on' : 'off');
    drawNow();
    if (on) replan();
  }

  function step(by) {
    if (by < 0 && deck.currentTime > 4) { deck.currentTime = 0; return; }
    let to = at + by;
    if (to >= queue.length) { if (repeat !== 'all') return; to = 0; }
    if (to < 0) { deck.currentTime = 0; return; }
    at = to;
    return load(true);
  }

  async function toggle() {
    if (!current()) return;
    if (loaded !== at) return load(true);
    if (deck.paused) return Promise.all([deck.play(), mixing && !mixing.leaving.ended && mixing.leaving.play()]);
    deck.pause();
  }

  function remember(item) {
    const recent = [item, ...stored(RECENT, []).filter((s) => s.id !== item.id)].slice(0, 18);
    localStorage.setItem(RECENT, JSON.stringify(recent));
  }

  /** Puts the song on the lock screen and the keyboard's media keys. */
  function announce(item) {
    if (!navigator.mediaSession) return;
    const src = item.cover && new URL(thumb(item.cover), location.href).href;
    navigator.mediaSession.metadata = new MediaMetadata({ title: item.title, artist: item.artists, album: item.album, artwork: src ? [{ src }] : [] });
    const set = (name, work) => navigator.mediaSession.setActionHandler(name, work);
    set('play', () => guard(toggle)());
    set('pause', () => deck.pause());
    set('previoustrack', () => guard(step)(-1));
    set('nexttrack', () => guard(step)(1));
    set('seekto', (e) => { deck.currentTime = e.seekTime; });
  }

  /* ---------- Lyrics ---------- */

  async function drawLyrics(mine) {
    const item = current(), box = $('.tp-words');
    if (!box || !item) return;
    if (words?.turn === mine) return box.replaceChildren(words.node);
    box.replaceChildren(el('m-loading-indicator', { 'aria-label': 'Looking for lyrics' }));
    const note = (title, text) => el('div', { class: 'tp-note' }, el('h3', {}, title), el('p', {}, text));
    const show = (node) => {
      words = { turn: mine, node };
      $('.tp-words')?.replaceChildren(node);
      paint();
    };
    const song = inLibrary(item);
    let shown = null, problem = null;
    // The library's own timing first, straight away; the other sources join it in the list.
    if (song && (song.ttml || song.aligned)) {
      try {
        const text = await (await call(`/api/songs/${encodeURIComponent(song.file)}/${song.ttml ? 'ttml' : 'generated'}`)).text();
        if (mine !== turn) return;
        shown = sheet([{ kind: 'ttml', words: (text.match(/<span (begin|end)=/g)?.length ?? 0) * 2 >= (text.match(/<p /g)?.length ?? 1) * 3, text, from: !song.ttml ? 'Timed by AlignLyrics' : song.ttml_mine ? 'Your TTML' : `TTML by ${song.ttml_by ?? 'someone else'}` }], item);
        show(shown.node);
      } catch (e) { problem = e; }
    }
    let others = [];
    try {
      others = [...await lyricsFor(item)];
    } catch (e) { problem = e; }
    if (mine !== turn) return;
    if (shown) shown.add(others);
    else if (others.length) show(sheet(others, item).node);
    else show(problem ? note("Couldn't get the lyrics", problem.message) : note('No lyrics found', 'Open the song in AlignLyrics to paste them and time them.'));
  }

  /** The lyrics of one source, with a choice of the others under them. */
  function sheet(found, item) {
    const holder = el('div', { class: 'tp-sheet' });
    const how = (f) => (f.words ? 'word by word' : f.kind === 'plain' ? 'not timed' : 'line by line');
    const choice = el('select', { class: 'tp-sleep tp-source', 'aria-label': 'Lyrics source' });
    const list = () => {
      const chosen = choice.value || '0';
      choice.replaceChildren(...found.map((f, i) => el('option', { value: i }, `${f.from}, ${how(f)}`)));
      choice.value = chosen;
    };
    const pick = (index) => {
      const { kind, text, from } = found[index];
      const ttml = cleanTtml(kind === 'ttml' ? text : kind === 'lrc' ? ttmlOfLrc(text, item.duration) : '');
      let body;
      if (ttml) {
        body = el('am-lyrics', { autoscroll: true });
        // am-lyrics would otherwise send the lyrics to Google to translate or romanise them.
        body.noAutoAlternates = true;
        body.ttml = ttml;
        body.addEventListener('line-click', (e) => { deck.currentTime = e.detail.timestamp / 1000; guard(() => deck.play())(); });
        body.updateComplete?.then(() => {
          if (body.availableSources?.[0]) body.availableSources[0].source = from;
          body.lyricsSource = from;
          body.shadowRoot?.append(el('style', {}, '.lyrics-header { display: none !important; } .lyrics-footer { visibility: hidden !important; } :host, * { font-family: var(--font) !important; }'));
        });
      } else body = el('div', { class: 'tp-plain' }, el('p', {}, cleanText(text)));
      holder.replaceChildren(body, choice);
    };
    choice.addEventListener('change', () => { pick(Number(choice.value)); paint(); });
    list();
    pick(0);
    return { node: holder, add: (more) => { found.push(...more); list(); } };
  }

  /* ---------- Music video ---------- */

  /** Looks for the current song's video, when videos are on and the song's audio is in the deck. */
  async function findClip() {
    const item = current(), mine = turn;
    if (!videos || !item || loaded !== at || clip?.turn === mine) return;
    const here = (clip = { turn: mine, note: 'Looking for the music video' });
    const stale = () => clip !== here || mine !== turn || !videos;
    const tell = (note) => {
      here.note = note;
      const line = $('.tp-clip-note');
      if (line && !stale()) line.textContent = note;
    };
    drawNow();
    const base = item.file ? `/api/songs/${encodeURIComponent(item.file)}/video` : `/api/player/video/${encodeURIComponent(item.id)}`;
    const watch = setInterval(async () => {
      try {
        const step = await json(`${base}/progress`);
        if (!here.node && !stale()) tell(step.percent == null ? step.text : `${step.text} ${step.percent}%`);
      } catch { /* the answer itself says what went wrong */ }
    }, 1000);
    try {
      let offset = null;
      if (item.file) {
        await app.loadSongs();
        let song = inLibrary(item);
        if (song && !song.video_checked) {
          await call(base, { method: 'POST', body: '' });
          await app.loadSongs();
          song = inLibrary(item);
        }
        if (song?.video != null) offset = song.video + song.video_nudge;
      } else {
        const query = { title: item.title, artists: item.artists, ...(item.video ? { video: item.video } : {}) };
        const found = await (await call(`${base}?${new URLSearchParams(query)}`, { method: 'POST' })).json();
        offset = found?.offset ?? null;
      }
      clearInterval(watch);
      if (stale()) return;
      if (offset === null) return tell('No music video found for this song.');
      const video = el('video', { class: 'tp-video', src: base, playsinline: true, preload: 'auto', 'aria-label': 'Music video', title: 'Double-click for full screen', ondblclick: () => video.requestFullscreen?.() });
      video.muted = true;
      Object.assign(here, { node: video, offset, note: '' });
      drawNow();
      paint();
    } catch (e) {
      clearInterval(watch);
      if (!stale()) tell(`Couldn't get the video. ${e.message}`);
    }
  }

  function setVideos(on) {
    videos = on;
    clip = null;
    localStorage.setItem(VIDEO, on ? 'on' : 'off');
    if (on && tab === 'song' && matchMedia('(max-width: 800px)').matches) tab = 'song';
    drawNow();
    findClip().catch(() => {});
  }

  /** Keeps the video in step with the song, making up small differences by speed. */
  function follow() {
    const video = clip?.turn === turn ? clip.node : null;
    if (!video?.isConnected || !video.duration) return;
    const to = deck.currentTime + clip.offset;
    const inside = to >= 0 && to < video.duration;
    const off = to - video.currentTime;
    if (inside && Math.abs(off) > 0.4) video.currentTime = to;
    video.playbackRate = deck.playbackRate * (1 + (Math.abs(off) < 0.4 ? Math.max(-0.08, Math.min(0.08, off * 0.5)) : 0));
    if (deck.paused || !inside) video.pause();
    else if (video.paused) video.play().catch(() => {});
  }

  /* ---------- Library and karaoke ---------- */

  /** The library's copy of the song that is playing, adding it first when the person agrees. */
  async function keep(why) {
    const item = current();
    await app.loadSongs();
    let song = inLibrary(item);
    if (song?.audio) return song;
    if (!(await ask('Add to the library?', `${why} This saves "${item.title}" in the songs folder.`, 'Add'))) return null;
    toast('Adding it to the library.');
    // The server's copy, when that is what has been playing.
    const id = got?.id || item.id;
    const added = await (await sendJson('/api/import', 'POST', { id })).json();
    await app.loadSongs();
    song = app.songs().find((s) => s.file === added.file);
    if (song) Object.assign(item, { file: song.file, cover: song.cover ?? item.cover });
    save();
    return song;
  }

  async function sing() {
    const item = current(), mine = turn;
    if (!item) return;
    if (!karaoke) {
      const song = await keep('Karaoke needs the vocals separated from the song.');
      if (!song || mine !== turn) return;
      const response = await call(`/api/songs/${encodeURIComponent(song.file)}/karaoke`, { method: 'POST' });
      if (response.status === 202) {
        toast('Separating the vocals. This takes a couple of minutes; the music carries on.');
        const about = `/api/job?song=${encodeURIComponent(song.file)}`, card = waitCard({ el, call, job: about });
        try {
          for (;;) {
            await new Promise((r) => setTimeout(r, 900));
            const job = await json(about);
            if (mine !== turn) return;
            if (job.song !== song.file) return;
            if (job.stage === 'failed') throw new Error(job.error);
            const button = $('.tp-karaoke');
            if (job.stage === 'done') break;
            card.show(job);
            if (button && job.total) button.textContent = `Separating ${Math.round((job.done / job.total) * 100)}%`;
          }
        } finally { card.remove(); }
      }
      item.file = song.file;
    }
    dropMix();
    deck.volume = 1;
    const time = deck.currentTime, playing = !deck.paused;
    karaoke = !karaoke;
    const to = karaoke ? `/api/songs/${encodeURIComponent(item.file)}/instrumental` : await soundOf(item, plainSound(item));
    if (mine !== turn) return;
    deck.src = to;
    loaded = at;
    if (karaoke) offerScore({ call, audio: deck, file: item.file, alive: () => karaoke && mine === turn });
    deck.addEventListener('loadedmetadata', () => {
      deck.currentTime = time;
      if (playing) guard(() => deck.play())();
    }, { once: true });
    if (karaoke) tab = 'lyrics';
    open(true);
    drawNow();
  }

  async function toAlignLyrics() {
    const song = await keep('AlignLyrics works on songs in the library.');
    if (!song) return;
    deck.pause();
    open(false);
    await app.openInAlignLyrics(song.file);
  }

  /* ---------- Now playing ---------- */

  function open(yes) {
    const now = $('.tp-now');
    now.classList.toggle('open', yes);
    now.inert = !yes;
    if (yes) drawNow();
  }

  const transport = (large) => el('div', { class: 'tp-transport' },
    large && el('m-icon-button', { icon: shuffleIcon, 'aria-label': 'Shuffle what is coming', onclick: () => shuffle() }),
    el('m-icon-button', { icon: prevIcon, size: 'm', 'aria-label': 'Previous song', onclick: guard(() => step(-1)) }),
    el('button', { class: 'tp-play', 'aria-label': 'Play or pause', onclick: guard(toggle) }),
    el('m-icon-button', { icon: nextIcon, size: 'm', 'aria-label': 'Next song', onclick: guard(() => step(1)) }),
    large && el('m-icon-button', { icon: repeat === 'one' ? repeatOneIcon : repeatIcon, variant: repeat === 'off' ? 'standard' : 'tonal',
      'aria-label': `Repeat: ${repeat}`, title: `Repeat: ${repeat}`, onclick: () => {
        repeat = { off: 'all', all: 'one', one: 'off' }[repeat];
        save();
        drawNow();
        replan();
      } }));

  function shuffle() {
    const rest = queue.slice(at + 1);
    for (let i = rest.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [rest[i], rest[j]] = [rest[j], rest[i]];
    }
    queue.splice(at + 1, rest.length, ...rest);
    save();
    drawNow();
    replan();
    toast(rest.length ? 'Shuffled what is coming up.' : 'Nothing is coming up yet.');
  }

  function seeker() {
    const slider = el('m-slider', { min: 0, max: deck.duration || 1, step: 0.01, value: deck.currentTime || 0, 'aria-label': 'Position in the song' });
    slider.addEventListener('input', (e) => { seeking = true; if (e.detail) deck.currentTime = e.detail.value; });
    slider.addEventListener('change', (e) => { seeking = false; if (e.detail) deck.currentTime = e.detail.value; });
    return el('div', { class: 'tp-seek' }, el('time', { class: 'tp-at' }, clock(deck.currentTime || 0)), slider,
      el('time', { class: 'tp-length' }, clock(deck.duration || current()?.duration || 0)));
  }

  /** "Hi-res lossless · Tidal" with its mark, or the format and where it came from. */
  function quality() {
    if (!current()) return [];
    if (!got) return ['Getting the audio'];
    const kind = got.lossless ? (got.hires ? 'Hi-res lossless' : 'Lossless') : (got.format || '').toUpperCase();
    const mark = got.lossless && el('span', { class: 'tp-wave', 'aria-hidden': 'true' });
    if (mark) mark.innerHTML = waveIcon;
    return [mark, `${kind} · ${got.source || got.from}`].filter(Boolean);
  }

  /** What is known of a library song's audio; reading the file for its quality takes a moment. */
  function fromFile(file) {
    const format = file.split('.').pop().toLowerCase();
    const known = { from: 'The library', format, lossless: format === 'flac' || format === 'wav' };
    json(`/api/player/quality/${encodeURIComponent(file)}`).then((found) => {
      Object.assign(known, found);
      if (got === known) $('.tp-badge')?.replaceChildren(...quality());
    }).catch(() => {});
    return known;
  }

  function queueList() {
    const row = (item, i) => el('li', { class: i === at ? 'on' : i < at ? 'done' : '' },
      el('button', { class: 'tp-row', 'aria-current': i === at ? 'true' : undefined, onclick: guard(() => { at = i; failures = 0; return load(true); }) },
        art(item), el('span', {}, el('b', {}, item.title), el('small', {}, starred(item.artists)))),
      i > at + 1 && el('m-icon-button', { icon: upIcon, 'aria-label': `Move ${item.title} up`, onclick: () => { queue.splice(i - 1, 2, queue[i], queue[i - 1]); save(); drawNow(); replan(); } }),
      i !== at && el('m-icon-button', { icon: closeIcon, 'aria-label': `Remove ${item.title} from the queue`, onclick: () => { queue.splice(i, 1); if (i < at) { at--; loaded--; } save(); drawNow(); replan(); } }));
    return el('div', { class: 'tp-queue' },
      el('ol', {}, queue.flatMap((item, i) => [
        item.radio && item.radio !== queue[i - 1]?.radio && el('li', { class: 'tp-from' }, `Recommended by YouTube Music after "${item.radio}"`),
        row(item, i),
      ].filter(Boolean))),
      !settings?.recommendations && el('p', { class: 'tp-hint' }, 'With recommendations on, the queue carries on with similar songs.'));
  }

  function drawNow() {
    const now = $('.tp-now'), item = current();
    if (!now?.classList.contains('open')) return;
    if (!item) return open(false);
    const pick = (value, label) => el('button', { class: 'tp-tab', role: 'tab', 'aria-selected': String(tab === value), onclick: () => { tab = value; drawNow(); } }, label);
    const timer = el('select', { class: 'tp-sleep', 'aria-label': 'Sleep timer' },
      [[0, 'Sleep timer off'], [15, 'Sleep in 15 min'], [30, 'Sleep in 30 min'], [60, 'Sleep in 1 hour']]
        .map(([value, label]) => el('option', { value }, label)));
    timer.value = String(sleep);
    timer.addEventListener('change', () => setSleep(Number(timer.value)));
    const scroll = $('.tp-queue')?.scrollTop;
    now.dataset.tab = tab;
    now.classList.toggle('singing', karaoke);
    const showing = videos && !karaoke && clip?.turn === turn ? clip : null;
    now.classList.toggle('watching', Boolean(showing?.node));
    now.replaceChildren(
      el('header', {},
        el('m-icon-button', { icon: downIcon, variant: 'tonal', 'aria-label': 'Close now playing', onclick: () => open(false) }),
        el('div', { class: 'tp-tabs', role: 'tablist' }, pick('song', 'Song'), pick('lyrics', 'Lyrics'), pick('queue', 'Up next'))),
      el('div', { class: 'tp-song' },
        showing?.node ?? art(item),
        el('div', { class: 'tp-names' }, el('h2', {}, item.title, mark(item)), el('p', {}, starred(item.artists), item.year ? `${item.artists ? ' · ' : ''}${item.year}` : null), el('small', { class: 'tp-quality tp-badge' }, ...quality()),
          showing?.note && el('small', { class: 'tp-quality tp-clip-note', role: 'status' }, showing.note)),
        seeker(),
        transport(true),
        el('div', { class: 'tp-more' },
          el('m-button', { class: 'tp-karaoke', variant: karaoke ? 'filled' : 'tonal', onclick: guard(sing) }, karaoke ? 'Exit karaoke' : 'Karaoke'),
          el('m-button', { variant: familyOn() ? 'filled' : 'tonal', 'aria-pressed': String(familyOn()), title: 'Censor swear words in the lyrics and the sound', onclick: () => setFamily(!familyOn()) }, 'Family friendly'),
          el('m-button', { variant: videos ? 'filled' : 'tonal', 'aria-pressed': String(videos), title: 'Show the music video', onclick: () => setVideos(!videos) }, 'Video'),
          canFade && el('m-button', { variant: automix ? 'filled' : 'tonal', 'aria-pressed': String(automix), title: 'Blend each song into the next on the beat', onclick: guard(() => setAutomix(!automix)) }, 'Automix'),
          el('m-button', { variant: 'text', onclick: guard(toAlignLyrics) }, 'Open in AlignLyrics'),
          el('m-button', { variant: 'text', onclick: guard(() => edit(current())) }, 'Edit details'),
          heart(item), sendButton(item),
          timer)),
      el('div', { class: 'tp-side' }, tab === 'queue' ? queueList() : el('div', { class: 'tp-words' })));
    if (tab === 'queue') { const list = $('.tp-queue'); if (scroll) list.scrollTop = scroll; }
    else drawLyrics(turn).catch(() => {});
    setPlaying();
    follow();
  }

  function setSleep(minutes) {
    clearTimeout(setSleep.timer);
    sleep = minutes;
    if (minutes) setSleep.timer = setTimeout(() => { deck.pause(); sleep = 0; drawNow(); }, minutes * 60000);
  }

  function drawBar() {
    const bar = $('.tp-bar'), item = current();
    bar.hidden = !item;
    if (!item) return;
    const see = (which) => () => { tab = which; open(true); };
    bar.replaceChildren(
      el('button', { class: 'tp-row', 'aria-label': `Now playing: ${item.title}`, onclick: () => open(true) },
        art(item), el('span', {}, el('b', {}, item.title, mark(item)), el('small', {}, loaded === at ? starred(item.artists) : 'Getting the audio'))),
      el('div', { class: 'tp-middle' }, transport(false), seeker()),
      el('div', { class: 'tp-ends' },
        el('m-icon-button', { icon: lyricsIcon, 'aria-label': 'Lyrics', title: 'Lyrics', onclick: see('lyrics') }),
        el('m-icon-button', { icon: listIcon, 'aria-label': 'Up next', title: 'Up next', onclick: see('queue') })),
      el('i', { class: 'tp-line' }));
    setPlaying();
    app.onPlaying?.(item, !deck.paused);
  }

  function setPlaying() {
    for (const play of root.querySelectorAll('.tp-play')) {
      play.innerHTML = deck.paused ? playIcon : pauseIcon;
      play.toggleAttribute('data-playing', !deck.paused);
    }
  }

  function paint() {
    const time = deck.currentTime;
    const node = words?.turn === turn ? words.node.querySelector?.('am-lyrics') : null;
    if (node) {
      node.paused = deck.paused;
      node.noBlur = deck.paused;
      node.currentTime = time * 1000;
    }
    for (const t of root.querySelectorAll('.tp-at')) t.textContent = clock(time);
    if (!seeking) for (const slider of root.querySelectorAll('.tp-seek m-slider')) if (Math.abs(slider.value - time) >= 0.1) slider.value = time;
    follow();
    root.style.setProperty('--played', deck.duration ? time / deck.duration : 0);
  }
  const frame = () => { paint(); if (!deck.paused) requestAnimationFrame(frame); };

  for (const audio of decks) {
    const on = (event, work) => audio.addEventListener(event, () => { if (audio === deck) work(); });
    on('play', () => { failures = 0; setPlaying(); frame(); app.onPlaying?.(current(), true); report(true); });
    on('pause', () => { mixing?.leaving.pause(); clearTimeout(due); setPlaying(); paint(); app.onPlaying?.(current(), false); report(false); });
    on('timeupdate', () => { paint(); watchMix(); });
    on('loadedmetadata', () => {
      for (const slider of root.querySelectorAll('.tp-seek m-slider')) slider.setAttribute('max', deck.duration);
      for (const t of root.querySelectorAll('.tp-length')) t.textContent = clock(deck.duration);
    });
    on('ended', () => {
      if (repeat === 'one') { deck.currentTime = 0; return guard(() => deck.play())(); }
      guard(step)(1);
    });
    on('error', () => { if (deck.getAttribute('src')) toast("The browser can't play this audio file."); });
  }

  /* ---------- Pages ---------- */

  const songActions = (item) => el('span', { class: 'tp-actions' },
    el('m-icon-button', { icon: nextUpIcon, 'aria-label': `Play ${item.title} next`, title: 'Play next', onclick: () => enqueue(item, true) }),
    el('m-icon-button', { icon: queueIcon, 'aria-label': `Add ${item.title} to the queue`, title: 'Add to queue', onclick: () => enqueue(item) }),
    heart(item), sendButton(item));

  function enqueue(item, first) {
    if (!current()) return guard(start)([item]);
    queue.splice(first ? at + 1 : queue.length, 0, { ...item });
    save();
    drawNow();
    replan();
    toast(first ? 'Plays next.' : 'Added to the queue.');
  }

  /** Rows of songs. Playing one queues the rest after it, except among search results (`alone`),
   *  which are other people's songs of a similar name: there, recommendations follow instead. */
  const rows = (list, numbered, alone) => el('ul', { class: 'tp-list' }, list.map((item, i) => el('li', {},
    el('button', { class: 'tp-row', onclick: guard(() => {
      if (item.kind !== 'song') return choose(item);
      const songs = list.filter((s) => s.kind === 'song');
      return alone ? start([item]) : start(songs, songs.indexOf(item));
    }) },
      numbered ? el('i', { class: 'tp-number' }, String(i + 1)) : art(item), el('span', {}, el('b', {}, item.title, mark(item)), el('small', {}, starred(item.artists), item.album ? `${item.artists ? ' · ' : ''}${item.album}` : null)),
      item.duration ? el('time', {}, clock(item.duration)) : null),
    item.kind === 'song' && songActions(item))));

  /** A song plays; an album, playlist or artist opens. */
  const choose = (item) => (item.kind === 'list' ? openList(item) : item.kind === 'artist' ? openArtist(item) : start([item]));

  const tiles = (list) => el('ul', { class: 'tp-tiles' }, list.map((item) => el('li', {},
    el('button', { class: item.kind === 'artist' ? 'tp-tile round' : 'tp-tile', onclick: guard(() => choose(item)) },
      art(item), el('b', {}, item.kind === 'artist' ? starred(item.title) : item.title), el('small', {}, starred(item.artists))))));

  /** A row that scrolls sideways, with arrows for a mouse. */
  const shelf = (title, list) => {
    if (!list.length) return null;
    const row = tiles(list);
    const move = (by) => () => row.scrollBy({ left: by * row.clientWidth * 0.85, behavior: 'smooth' });
    return el('section', {}, el('header', { class: 'tp-shelf' }, el('h2', {}, title),
      el('m-icon-button', { icon: leftIcon, 'aria-label': `Scroll ${title} back`, onclick: move(-1) }),
      el('m-icon-button', { icon: rightIcon, 'aria-label': `Scroll ${title} forward`, onclick: move(1) })), row);
  };
  const loading = (label) => el('div', { class: 'tp-note' }, el('m-loading-indicator', { 'aria-label': label }));

  const main = () => $('.tp-page');
  function heading(text, ...more) { return el('header', { class: 'tp-head' }, el('h1', {}, text), ...more); }

  async function home() {
    const mine = ++view;
    const recent = stored(RECENT, []);
    const own = app.songs().filter((s) => s.audio).sort((a, b) => b.added - a.added).slice(0, 12).map(fromLibrary);
    const local = () => [shelf('Played lately', recent), shelf('AlignLyrics songs', own)];
    if (!settings.recommendations) {
      main().replaceChildren(heading('Home'), ...local().filter(Boolean),
        el('div', { class: 'tp-note' },
          el('h3', {}, recent.length || own.length ? 'Want suggestions too?' : 'Nothing played yet'),
          el('p', {}, 'Recommendations come from YouTube Music and are off. Search for a song to start listening.'),
          el('m-button', { variant: 'tonal', onclick: () => setup(1) }, 'Set up recommendations')));
      return;
    }
    const draw = (rest) => main().replaceChildren(heading('Home'), ...[shelf('Played lately', recent), ...rest, shelf('AlignLyrics songs', own)].filter(Boolean));
    if (!shelves) draw([loading('Getting your recommendations')]);
    try {
      shelves ??= await json('/api/player/home');
      if (mine === view) draw(shelves.map((s) => shelf(s.title, s.items)));
    } catch (e) {
      if (mine === view) draw([el('div', { class: 'tp-note' }, el('h3', {}, "Couldn't get recommendations"), el('p', {}, e.message))]);
    }
  }

  // Where Back goes from an album or artist: the pages opened on the way there.
  let trail = [];
  const backButton = () => el('m-icon-button', { icon: backIcon, variant: 'tonal', 'aria-label': 'Back', onclick: () => {
    trail.pop();
    const before = trail.at(-1);
    if (before) guard(() => before.open())();
    else show(page);
  } });
  /** Remembers a page for Back, once. */
  const visit = (id, open) => { if (trail.at(-1)?.id !== id) trail.push({ id, open }); };

  async function openArtist(item) {
    const mine = ++view;
    visit(item.id, () => openArtist(item));
    const back = backButton();
    main().replaceChildren(heading(item.title, back), loading('Opening'));
    main().scrollTop = 0;
    let found;
    try {
      found = await json(`/api/player/artist?id=${encodeURIComponent(item.id)}`);
    } catch (e) {
      if (mine === view) main().replaceChildren(heading(item.title, back), el('div', { class: 'tp-note' }, el('h3', {}, "Couldn't open the artist"), el('p', {}, e.message)));
      return;
    }
    if (mine !== view) return;
    const name = found.name || item.title;
    const portrait = art({ title: name, cover: found.cover || item.cover });
    portrait.classList.add('round');
    main().replaceChildren(el('div', { class: 'tp-album' },
      back,
      el('header', { class: 'tp-cover' }, portrait,
        el('div', {},
          el('small', {}, 'Artist'),
          el('h1', {}, starred(name)),
          found.listeners && el('small', {}, found.listeners),
          app.me()?.owner ? el('div', { class: 'tp-go' }, el('m-button', { variant: isFeatured(name) ? 'filled' : 'tonal', 'aria-pressed': String(isFeatured(name)), onclick: guard(async () => {
            await app.feature(name, !isFeatured(name));
            drawBar();
            return openArtist(item);
          }) }, isFeatured(name) ? '★ Featured' : '☆ Feature')) : null,
          found.songs.length ? el('div', { class: 'tp-go' },
            el('m-button', { size: 'm', onclick: guard(() => start(found.songs)) }, 'Play top songs')) : null)),
      found.songs.length ? el('section', {}, el('h2', {}, 'Top songs'), rows(found.songs),
        found.all_songs ? el('m-button', { variant: 'text', onclick: guard(() => openList({ id: found.all_songs, title: `${name}: songs`, artists: '' })) }, 'All songs') : null) : null,
      ...found.shelves.map((s) => shelf(s.title, s.items)),
      found.about ? el('section', {}, el('h2', {}, 'About'), el('p', { class: 'tp-bio' }, found.about)) : null));
  }

  async function openList(item) {
    const mine = ++view;
    visit(item.id, () => openList(item));
    const back = backButton();
    main().replaceChildren(heading(item.title, back), loading('Opening'));
    main().scrollTop = 0;
    let found;
    try {
      found = await json(`/api/player/list?id=${encodeURIComponent(item.id)}`);
    } catch (e) {
      if (mine === view) main().replaceChildren(heading(item.title, back), el('div', { class: 'tp-note' }, el('h3', {}, "Couldn't open it"), el('p', {}, e.message)));
      return;
    }
    if (mine !== view) return;
    const { songs } = found;
    const title = found.title || item.title;
    const album = item.id.startsWith('MPRE');
    const mixed = () => [...songs].sort(() => Math.random() - 0.5);
    main().replaceChildren(el('div', { class: 'tp-album' },
      back,
      el('header', { class: 'tp-cover' },
        art({ title, cover: found.cover || item.cover }),
        el('div', {},
          el('small', {}, found.kind || item.artists),
          el('h1', {}, title),
          found.by && el('p', {}, found.by),
          el('small', {}, found.length || `${songs.length} ${songs.length === 1 ? 'song' : 'songs'}`),
          songs.length ? el('div', { class: 'tp-go' },
            el('m-button', { size: 'm', onclick: guard(() => start(songs)) }, 'Play'),
            el('m-button', { size: 'm', variant: 'tonal', onclick: guard(() => start(mixed())) }, 'Shuffle'),
            el('m-button', { size: 'm', variant: 'text', onclick: () => songs.forEach((s) => enqueue(s)) }, 'Add to queue')) : null)),
      songs.length ? rows(songs, album) : el('p', {}, 'This list has no songs.')));
  }

  let query = '', looking = 'songs';
  function searchPage() {
    ++view;
    const box = el('input', { type: 'search', 'aria-label': 'Search songs, albums and artists, or paste a YouTube link', placeholder: 'Song, album, artist or YouTube link', maxlength: 200, required: true });
    box.value = query;
    const found = el('div', { class: 'tp-found' });
    const which = el('div', { class: 'tp-tabs tp-which', role: 'tablist' }, [['songs', 'Songs'], ['albums', 'Albums'], ['artists', 'Artists']].map(([value, label]) =>
      el('button', { class: 'tp-tab', role: 'tab', 'aria-selected': String(looking === value), onclick: (e) => {
        looking = value;
        for (const other of which.children) other.setAttribute('aria-selected', String(other === e.currentTarget));
        found.replaceChildren();
        if (box.value.trim()) form.requestSubmit();
      } }, label)));
    const form = el('form', { class: 'pill', onsubmit: guard(async (e) => {
      e.preventDefault();
      query = box.value.trim();
      if (!query) return;
      const mine = ++view, kind = looking;
      found.replaceChildren(loading('Searching'));
      try {
        const results = await json(`/api/player/search?${new URLSearchParams({ q: query, kind })}`);
        if (mine !== view) return;
        const part = (title, list) => (list.length ? el('section', {}, el('h2', {}, title), rows(list, false, true)) : null);
        const nothing = !results.server.length && !results.youtube.length && el('p', {}, `No ${kind} match "${query}".`);
        found.replaceChildren(...(kind === 'songs' ? [
          part('Your music server', results.server),
          part('YouTube Music', results.youtube),
          nothing,
          results.notes.length && el('p', { class: 'tp-hint' }, results.notes.join(' ')),
        ] : [nothing, results.youtube.length && el('div', { class: 'tp-grid' }, tiles(results.youtube))]).filter(Boolean));
      } catch (error) {
        if (mine === view) found.replaceChildren(el('div', { class: 'tp-note' }, el('h3', {}, 'Search failed'), el('p', {}, error.message)));
      }
    }) }, box, el('m-button', { type: 'submit', size: 'm' }, 'Search'));
    main().replaceChildren(heading('Search'), form, which, found);
    if (query) form.requestSubmit();
    else box.focus();
  }

  // Which library is showing: the person's YouTube Music one, or the songs kept in AlignLyrics.
  let shelfOf = localStorage.getItem('tuneplayer-library') === 'songs' ? 'songs' : 'youtube';

  async function libraryPage() {
    const mine = ++view;
    const tab = (value, label) => el('button', { class: 'tp-tab', role: 'tab', 'aria-selected': String(shelfOf === value), onclick: guard(() => {
      shelfOf = value;
      localStorage.setItem('tuneplayer-library', value);
      return libraryPage();
    }) }, label);
    const draw = (...content) => main().replaceChildren(heading('Library'),
      el('div', { class: 'tp-tabs tp-which', role: 'tablist' }, tab('youtube', 'YouTube Music'), tab('songs', 'AlignLyrics songs')),
      ...content.filter(Boolean));
    const note = (title, text, label, work) => el('div', { class: 'tp-note' }, el('h3', {}, title), el('p', {}, text),
      label && el('m-button', { variant: 'tonal', onclick: work }, label));
    draw(loading('Opening your library'));
    if (shelfOf === 'songs') {
      await app.loadSongs();
      if (mine !== view) return;
      const songs = app.songs().filter((s) => s.audio).map(fromLibrary);
      return draw(
        el('p', { class: 'tp-about' }, 'The songs saved in AlignLyrics, on this computer.'),
        songs.length ? el('div', { class: 'tp-go' },
          el('m-button', { onclick: guard(() => start(songs)) }, 'Play all'),
          el('m-button', { variant: 'tonal', onclick: guard(() => start([...songs].sort(() => Math.random() - 0.5))) }, 'Shuffle')) : null,
        songs.length ? rows(songs) : note('No songs yet', 'Songs you add in AlignLyrics appear here.'));
    }
    try {
      const found = await json('/api/player/library');
      if (mine !== view) return;
      if (!found.signed_in) return draw(note('Your playlists need a sign-in', 'Paste your YouTube Music cookie in the settings to see your playlists and saved albums here.', 'Add the cookie', () => setup(1)));
      if (!found.shelves.length) return draw(note('Nothing saved', 'YouTube Music has no playlists or albums for this account. If you use more than one account, copy the cookie from the right one.', 'Open settings', () => setup(1)));
      draw(...found.shelves.map((s) => el('section', {}, el('h2', {}, s.title), el('div', { class: 'tp-grid' }, tiles(s.items)))));
    } catch (e) {
      if (mine === view) draw(note("Couldn't open your YouTube Music library", e.message, 'Open settings', () => setup(1)));
    }
  }

  function show(which) {
    page = which;
    trail = [];
    for (const nav of root.querySelectorAll('m-navigation-rail, m-navigation-bar')) nav.value = which;
    main().scrollTop = 0;
    if (which === 'search') searchPage();
    else if (which === 'library') guard(libraryPage)();
    else if (which === 'friends') guard(friendsPage)();
    else guard(home)();
  }

  /* ---------- First run and settings ---------- */

  /** Three short steps, shown the first time and again from the settings button. */
  function setup(from = 0) {
    let stepAt = from;
    const wanted = { recommendations: settings.recommendations, premium: settings.premium, youtube_labels: settings.youtube_labels };
    const box = el('div', { class: 'tp-setup', role: 'dialog', 'aria-modal': 'true', 'aria-label': 'Set up TunePlayer' });
    const finish = guard(async () => {
      await sendJson('/api/player/settings', 'PUT', { setup: true, ...wanted });
      settings = await json('/api/player/settings');
      shelves = null;
      box.remove();
      show(page);
    });
    const go = (to) => { stepAt = to; draw(); };
    const next = (label, work) => el('m-button', { size: 'm', onclick: guard(work) }, label);
    const skip = (label, work) => el('m-button', { variant: 'text', size: 'm', onclick: guard(work) }, label);
    function draw() {
      const key = el('input', { class: 'field', type: 'password', autocomplete: 'off', 'aria-label': 'Undertow API key', placeholder: settings.server ? 'Saved. Type to replace it.' : 'ut_...' });
      const cookie = el('textarea', { class: 'field', rows: 3, autocomplete: 'off', spellcheck: 'false', 'aria-label': 'YouTube Music cookie',
        placeholder: settings.signed_in ? 'Saved. Paste a new one to replace it.' : 'Cookie from music.youtube.com (optional)' });
      const check = el('input', { type: 'checkbox' });
      check.checked = wanted.recommendations;
      const best = el('input', { type: 'checkbox' });
      best.checked = wanted.premium;
      best.addEventListener('change', () => { wanted.premium = best.checked; });
      const labelled = el('input', { type: 'checkbox' });
      labelled.checked = wanted.youtube_labels;
      labelled.addEventListener('change', () => { wanted.youtube_labels = labelled.checked; });
      const extra = el('div', {},
        el('p', {}, 'For your own picks and your playlists, paste your cookie. Open a private window, sign in to music.youtube.com, press F12, open Network, click any request to music.youtube.com and copy the Cookie request header, then close that window so the cookie stays good. A cookies.txt file exported from that window works too. It stays on this computer. Treat it like a password.'),
        cookie,
        el('label', { class: 'check' }, 'Or choose a cookies.txt ', el('input', { type: 'file', accept: '.txt', onchange: async (e) => { const [file] = e.target.files; if (file) cookie.value = await file.text(); } })),
        el('label', { class: 'check' }, best, 'Premium audio (256 kbps) with this cookie'),
        el('p', {}, 'Needs YouTube Music Premium. Songs are then downloaded signed in, and YouTube may limit an account that downloads a lot.'),
        settings.signed_in && skip('Sign out', async () => {
          await call('/api/player/cookie', { method: 'PUT', body: '' });
          settings.signed_in = false;
          draw();
        }));
      check.addEventListener('change', () => { wanted.recommendations = check.checked; });
      const steps = [
        [el('span', { class: 'tp-mark' }), el('h2', {}, 'TunePlayer'),
          el('p', {}, 'Play music from your own server and YouTube Music, with lyrics, karaoke and a queue. Songs stay out of the library unless you add them.'),
          el('div', { class: 'actions' }, next('Set it up', () => go(1)))],
        [el('h2', {}, 'YouTube Music'),
          el('p', {}, 'YouTube Music can fill your home page and keep the queue going. To do that, it is told which song you are playing.'),
          el('label', { class: 'check' }, check, 'Show recommendations'),
          el('label', { class: 'check' }, labelled, 'Mark AI songs by YouTube’s "Made with AI" label too'),
          extra,
          el('div', { class: 'actions' }, next('Continue', async () => {
            if (cookie.value.trim()) {
              await call('/api/player/cookie', { method: 'PUT', body: cookie.value });
              settings.signed_in = true;
            }
            go(2);
          }))],
        [el('h2', {}, 'Your music server'),
          el('p', {}, settings.server ? 'Your Undertow server is connected. Songs play from it first, lossless when it has them, with YouTube as the backup.'
            : 'Add your Undertow API key to play lossless audio from your server. Without it, songs play from YouTube.'),
          key,
          el('div', { class: 'actions' }, next('Start listening', async () => {
            if (key.value.trim()) await call('/api/key', { method: 'PUT', body: key.value });
            finish();
          }))],
      ];
      box.replaceChildren(el('div', { class: 'tp-card' },
        ...steps[stepAt],
        settings.setup && skip(localStorage.getItem(DEBUG) === 'on' ? 'Hide debug info' : 'Show debug info', () => {
          showDebug(localStorage.getItem(DEBUG) !== 'on');
          box.remove();
        }),
        el('footer', {},
          stepAt > 0 ? skip('Back', () => go(stepAt - 1)) : el('span'),
          el('span', { class: 'tp-dots', 'aria-label': `Step ${stepAt + 1} of 3` }, [0, 1, 2].map((i) => el('i', { class: i === stepAt ? 'on' : '' }))),
          settings.setup ? skip('Close', () => box.remove()) : skip('Skip', finish))));
      const mark = box.querySelector('.tp-mark');
      if (mark) mark.innerHTML = app.logo;
    }
    draw();
    root.querySelector('.tp-setup')?.remove();
    root.append(box);
  }

  /* ---------- The shell ---------- */

  const items = [['home', 'Home', homeIcon, homeFill], ['search', 'Search', searchIcon], ['library', 'Library', libraryIcon, libraryFill], ['friends', 'Friends', friendsIcon, friendsFill]];
  const nav = (tag) => {
    const node = el(tag, { value: 'home', ...(tag === 'm-navigation-rail' ? { 'no-toggle': true } : {}), 'aria-label': 'TunePlayer sections' },
      tag === 'm-navigation-rail' && el('button', { slot: 'header', class: 'tp-logo switch', 'aria-label': 'Switch to AlignLyrics', title: 'Switch to AlignLyrics', onclick: (e) => app.back(e.currentTarget) }),
      items.map(([value, label, icon, fill]) => el(`${tag}-item`, { value, icon, 'selected-icon': fill }, label)));
    node.addEventListener('change', (e) => show(e.detail.value));
    return node;
  };
  const now = el('div', { class: 'tp-now', role: 'dialog', 'aria-label': 'Now playing' });
  now.inert = true;
  root.replaceChildren(
    nav('m-navigation-rail'),
    el('div', { class: 'tp-main' },
      el('div', { class: 'tp-top' },
        el('button', { class: 'tp-logo switch', 'aria-label': 'Switch to AlignLyrics', title: 'Switch to AlignLyrics', onclick: (e) => app.back(e.currentTarget) }),
        el('b', {}, 'TunePlayer'),
        bellButton({ el, guard, call, openProfile: (id) => app.openProfile(id), openVideo: (id) => app.openVideo(id), playTrack, className: 'tp-bell' }),
        el('a', { class: 'me', href: '/accounts', 'aria-label': 'Your account', title: 'Your account' }),
        el('m-icon-button', { icon: settingsIcon, 'aria-label': 'TunePlayer settings', title: 'TunePlayer settings', onclick: () => settings && setup(1) })),
      el('div', { class: 'tp-page' })),
    el('div', { class: 'tp-bar', hidden: true }),
    nav('m-navigation-bar'),
    now);
  for (const logo of root.querySelectorAll('.tp-logo')) logo.innerHTML = app.logo;

  addEventListener('keydown', (e) => {
    if (root.hidden || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === 'Escape' && now.classList.contains('open')) return open(false);
    if (e.composedPath()[0].closest?.('button, input, textarea, select, a, [role=slider], [role=menuitem], dialog')) return;
    if (e.key === ' ') guard(toggle)();
    else if (e.key === 'ArrowLeft') deck.currentTime = Math.max(0, deck.currentTime - 5);
    else if (e.key === 'ArrowRight') deck.currentTime += 5;
    else return;
    e.preventDefault();
  });

  return {
    /** Draws the current page, asking for the setup the first time. */
    async enter() {
      await app.loadSongs();
      const first = !settings;
      settings = await json('/api/player/settings');
      const item = current();
      app.colorFrom(coloured(item?.cover));
      drawBar();
      // The songs play without it.
      await loadSocial().catch(() => {});
      await refreshRemembered().catch(() => {});
      show(page);
      if (first && !settings.setup) setup(0);
      if (first && localStorage.getItem(DEBUG) === 'on') showDebug(true);
    },
    toggle: guard(toggle),
    playTrack,
    pause: () => deck.pause(),
    playing: () => !deck.paused,
  };
}
