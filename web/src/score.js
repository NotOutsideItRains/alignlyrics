// The buttons under karaoke, and the score: listens to the singer's microphone while the instrumental plays and rates it
// against the song's vocals. Off until asked for; the sound is worked through here in the page and
// never sent or kept.
import { cleanTtml } from './family.js';
import { initial } from './me.js';
import { button, dialog, make, reviewTake, startTake } from './record.js';
import { clean, judgeSong, nearest, noteOf, off, rappedLines, remarks, verdict, voiceOf } from './scoring.js';

const seconds = (clock) => String(clock).split(':').reduce((sum, part) => sum * 60 + parseFloat(part), 0);

/** The lyrics' lines and words and when they are sung; none where the song has no timed lyrics. */
async function lyricsOf(call, song) {
  for (const kind of ['ttml', 'generated']) {
    try {
      const text = cleanTtml(await (await call(`${song}/${kind}`)).text());
      const doc = new DOMParser().parseFromString(text, 'application/xml');
      const timed = (node, words) => ({ start: seconds(node.getAttribute('begin')), end: seconds(node.getAttribute('end')), text: words.replace(/\s+/g, ' ').trim() });
      const lines = [];
      for (const p of doc.getElementsByTagName('p')) {
        // A translation or romanisation sits inside the line and is not sung.
        const sung = p.cloneNode(true);
        for (const extra of [...sung.getElementsByTagName('span')]) if (/x-(translation|roman)/.test(extra.getAttribute('ttm:role') ?? '')) extra.remove();
        const line = timed(p, sung.textContent);
        if (!(line.end > line.start)) continue;
        lines.push(line);
        const own = [...sung.getElementsByTagName('span')].filter((s) => s.hasAttribute('begin') && !s.getElementsByTagName('span').length)
          .map((s) => timed(s, s.textContent)).filter((word) => word.end > word.start);
        line.words = own.length ? own : [{ start: line.start, end: line.end, text: line.text }];
      }
      if (lines.length) return lines;
    } catch { /* The other kind may be there. */ }
  }
  return [];
}

/** Which page script the server has, to tell a tab left open across an update. */
const build = () => fetch('/app.js', { method: 'HEAD' }).then((r) => (r.ok ? r.headers.get('etag') : null)).catch(() => null);
const loadedAs = build();

let shown = null;
// Semitones either way; the computer takes no more.
const FURTHEST = 6;

/**
 * Puts the "Score me" button up while a karaoke track is in `audio`. It goes when `alive()` says
 * karaoke is over or the player moves to another sound, showing the result of a run first.
 */
export function offerScore({ call, audio, file, alive }) {
  shown?.close();
  let source = audio.src;
  // Semitones the track is moved from the song's own key.
  let key = 0, wanted = 0, moving = 0;
  const song = `/api/songs/${encodeURIComponent(file)}`;
  const panel = make('div', { class: 'score-panel' });
  let run = null, closed = false, take = null;
  const here = () => alive() && audio.src === source;

  const me = { close() {
    closed = true;
    clearInterval(watching);
    clearTimeout(moving);
    run?.stop();
    run = null;
    // Ends it, and what was sung so far is still offered.
    take?.stop();
    panel.remove();
    if (shown === me) shown = null;
  } };
  shown = me;
  const watching = setInterval(() => {
    if (take) return;
    if (here() && !(run && audio.ended)) return;
    const result = run?.result();
    const again = here();
    if (run) {
      run.stop();
      run = null;
    }
    if (again) idle();
    else me.close();
    if (result?.enough) report(result, again ? () => { audio.currentTime = 0; audio.play(); start(remembered()); } : null);
  }, 250);

  const idle = () => {
    clearTimeout(moving);
    wanted = key;
    const shownKey = make('span', { role: 'status' });
    const down = make('m-button', { variant: 'text', 'aria-label': 'Lower the key', onclick: () => pick(-1) }, '−');
    const up = make('m-button', { variant: 'text', 'aria-label': 'Raise the key', onclick: () => pick(1) }, '+');
    const label = () => {
      shownKey.textContent = wanted ? `Key ${wanted > 0 ? '+' : '−'}${Math.abs(wanted)}` : 'Key';
      down.toggleAttribute('disabled', wanted <= -FURTHEST);
      up.toggleAttribute('disabled', wanted >= FURTHEST);
    };
    // Waits for the last press, so that three presses make one track.
    function pick(by) {
      wanted = Math.max(-FURTHEST, Math.min(FURTHEST, wanted + by));
      label();
      clearTimeout(moving);
      if (wanted !== key) moving = setTimeout(changeKey, 700);
    }
    label();
    panel.replaceChildren(make('div', { class: 'score-idle' },
      make('div', { class: 'score-key' }, down, shownKey, up),
      button('🎤 Score me · Beta', 'filled', ask), button('⏺ Record', 'filled', askRecord)));
  };

  /** Swaps in the track in the chosen key, carrying on from the same place. */
  async function changeKey() {
    const to = wanted, url = `${song}/instrumental${to ? `?key=${to}` : ''}`;
    panel.replaceChildren(make('span', { class: 'score-say', role: 'status' }, 'Changing key…'));
    try {
      // The first time in a key, the computer makes the track, and the old one plays on meanwhile.
      await call(url, { method: 'HEAD' });
      if (closed || !here()) return;
      const at = audio.currentTime, rate = audio.playbackRate, playing = !audio.paused;
      audio.addEventListener('loadedmetadata', () => {
        if (closed || !here()) return;
        audio.currentTime = at;
        audio.playbackRate = rate;
        if (playing) audio.play().catch(() => {});
      }, { once: true });
      audio.src = url;
      source = audio.src;
      key = to;
    } catch (e) {
      if (closed) return;
      dialog("Couldn't change the key", [make('p', {}, e.message)], [['OK', 'filled']]);
    }
    idle();
  }
  const remembered = () => localStorage.getItem('alignlyrics-score-speakers') === 'on';

  const micless = () => {
    if (window.isSecureContext && navigator.mediaDevices?.getUserMedia) return false;
    dialog('The mic needs a secure address', [
      make('p', {}, 'Browsers only let a page hear the microphone over https, or on the computer running AlignLyrics (localhost). Open this server by its public https address to use it.'),
    ], [['OK', 'filled']]);
    return true;
  };
  const refused = (e) => (e.name === 'NotAllowedError' ? 'The microphone was not allowed. Allow it for this site in the browser, then try again.'
    : e.name === 'NotFoundError' ? 'No microphone was found.' : e.message);

  function askRecord() {
    if (micless()) return;
    if (!window.MediaRecorder) return dialog("Can't record here", [make('p', {}, "This browser can't record sound.")], [['OK', 'filled']]);
    dialog('Record your take', [
      make('p', {}, 'Your voice is recorded from where the song is now until you press Stop. It stays on this device unless you make a video of it.'),
      make('p', {}, 'Headphones keep the music out of the recording.'),
    ], [['Cancel', 'text'], ['On speakers', 'tonal', () => record(true)], ['Headphones on', 'filled', () => record(false)]]);
  }

  async function record(speakers) {
    panel.replaceChildren(make('span', { class: 'score-say', role: 'status' }, 'Getting ready'));
    let started = null, early = false;
    try {
      started = await startTake({ audio, speakers, ended: (made) => {
        take = null;
        early = true;
        if (!closed && here()) idle();
        // Or the song would carry on under the take being played back.
        if (here()) audio.pause();
        if (made) reviewTake({ call, file, take: { ...made, key }, again: !closed && here() ? () => { audio.currentTime = made.at; record(speakers); } : null });
        else dialog('Nothing recorded', [make('p', {}, 'The take was too short.')], [['OK', 'filled']]);
      } });
    } catch (e) {
      if (!closed) idle();
      return dialog("Couldn't record", [make('p', {}, refused(e))], [['OK', 'filled']]);
    }
    if (early) return;
    take = started;
    if (closed || !here()) return take.stop();
    panel.replaceChildren(make('div', { class: 'score-idle' },
      make('span', { class: 'score-say take-on', role: 'status' }, '● Recording'), button('Stop', 'filled', () => take?.stop())));
  }

  async function ask() {
    const [then, now] = await Promise.all([loadedAs, build()]);
    if (closed) return;
    if (!then || !now || then === now) return askMic();
    dialog('AlignLyrics was updated', [make('p', {}, 'This page is still the old one. Reload it to get the newest score.')],
      [['Not now', 'text', askMic], ['Reload', 'filled', () => location.reload()]]);
  }

  function askMic() {
    if (micless()) return;
    dialog('Get your singing rated', [
      make('p', {}, "Your mic is compared with the song's vocals. It is worked out in this browser: nothing is recorded, sent or saved."),
      make('p', {}, 'Headphones give the fairest score. On speakers the music gets into the mic.'),
    ], [['Cancel', 'text'], ['On speakers', 'tonal', () => start(true)], ['Headphones on', 'filled', () => start(false)]]);
  }

  async function start(speakers) {
    localStorage.setItem('alignlyrics-score-speakers', speakers ? 'on' : 'off');
    panel.replaceChildren(make('span', { class: 'score-say', role: 'status' }, 'Getting ready'));
    let stream = null, context = null;
    const release = () => {
      stream?.getTracks().forEach((t) => t.stop());
      context?.close().catch(() => {});
    };
    try {
      // Made during the tap, or a phone leaves it asleep.
      context = new AudioContext();
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: speakers, noiseSuppression: false, autoGainControl: false } });
      const [track, lyrics, session] = await Promise.all([call(`${song}/tune`).then((r) => r.json()), lyricsOf(call, song),
        // Only for the picture, so a failure is not worth stopping for.
        call('/api/account/session').then((r) => r.json()).catch(() => null)]);
      await context.resume();
      if (closed || !here()) return release();
      // The tune to sing is the one in the key that is playing. Zero means no note.
      const notes = track.notes.map((n) => (n ? n + key * 10 : 0));
      run = listen(context, stream, { ...track, notes }, lyrics, session?.me, release);
      audio.play().catch(() => {});
    } catch (e) {
      release();
      if (closed) return;
      idle();
      dialog("Couldn't start the score", [make('p', {}, refused(e))], [['OK', 'filled']]);
    }
  }

  function listen(context, stream, track, lines, me, release) {
    const { step } = track;
    // In semitones from here on.
    const raw = track.notes.map((n) => n / 10);
    // Rapped lines have no tune to follow, so there the timing of the words is what counts.
    const rapped = rappedLines(raw, step, lines);
    // Without the tracker's slips.
    const notes = clean(raw);
    // What the lane draws and the live remarks go by: notes where it is sung, words where it is
    // rapped or no note was found, so the lane is never blank while there are words.
    const tune = [...notes];
    const blocks = [];
    lines.forEach((line, i) => {
      const from = Math.floor(line.start / step), to = Math.ceil(line.end / step);
      if (rapped[i]) tune.fill(0, from, to);
      if (rapped[i] || !tune.slice(from, to).some(Boolean)) blocks.push(...line.words);
    });
    const levels = new Map();
    // Where each dot is drawn, settled when it is sung so that it stays put.
    const dots = new Map();
    let height = notes.find(Boolean) ?? 60;
    const analyser = context.createAnalyser();
    analyser.fftSize = 4096;
    context.createMediaStreamSource(stream).connect(analyser);
    const samples = new Float32Array(analyser.fftSize);
    const heard = new Map();
    let last = null, said = 0, quiet = 0, frame = 0;
    const canvas = make('canvas', { class: 'score-canvas', 'aria-hidden': 'true' });
    const word = make('b', { role: 'status' }, 'Sing!');
    panel.classList.add('score-live');
    document.body.classList.add('score-on');
    const why = make('small', {}, !lines.length ? 'No timed lyrics for this song, so only its tune is scored'
      : rapped.every(Boolean) ? 'Mostly rap: scoring your rhythm, not your pitch'
      : rapped.some(Boolean) ? 'Sung parts score pitch, rap parts score rhythm' : '');
    panel.replaceChildren(canvas, make('div', { class: 'score-row' }, word, why, button('Finish', 'tonal', () => {
      const result = run.result();
      run.stop();
      run = null;
      idle();
      if (result.enough) report(result, null);
      else dialog('Not enough to judge', [make('p', {}, 'Sing through at least a few lines of vocals, then finish.')], [['OK', 'filled']]);
    })));
    // A list, so that a second singer is only another entry.
    const lane = makeLane(canvas, getComputedStyle(panel), tune, blocks, step, [{ dots, levels, face: faceOf(me) }]);
    const paint = () => {
      // About as far behind the music as a voice arrives, so the picture meets the note it sang.
      lane(audio.currentTime - LAG);
      frame = requestAnimationFrame(paint);
    };
    paint();
    const timer = setInterval(() => {
      if (audio.paused || audio.seeking || audio.src !== source) { last = null; return; }
      analyser.getFloatTimeDomainData(samples);
      const sung = noteOf(samples, context.sampleRate);
      // How loud the last 30 ms were, which is what rhythm is judged by.
      let power = 0;
      const recent = Math.round(context.sampleRate * 0.03);
      for (let i = samples.length - recent; i < samples.length; i++) power += samples[i] ** 2;
      const level = Math.sqrt(power / recent);
      const now = Math.round(audio.currentTime / step);
      // Fill in the steps since the last look; after a jump, only this one.
      const from = last !== null && now > last && now - last < 12 ? last + 1 : now;
      for (let i = from; i <= now; i++) {
        heard.set(i, sung);
        levels.set(i, level);
        // The note the voice was answering, in the octave of the song's.
        const then = i - Math.round(LAG / step);
        if (tune[then]) height = tune[then];
        // Between notes it is the last one's octave, so a long gap can't walk the dots away.
        if (sung) dots.set(i, height + off(sung, height));
        else dots.delete(i);
      }
      last = now;

      const then = now - Math.round(LAG / step);
      const wanted = tune[then];
      // In a stretch of blocks it is the voice that is wanted, on any note.
      const due = !wanted && blocks.some((w) => then * step >= w.start && then * step < w.end);
      const voiced = voiceOf(levels)(level) > 0;
      quiet = voiced ? 0 : quiet + (wanted || due ? 1 : 0);
      if (performance.now() - said > 250) {
        said = performance.now();
        // Judged as the score is, so the two agree.
        const away = sung && wanted ? nearest(tune, then, sung) : null;
        word.textContent = quiet > 250 ? "Can't hear you"
          : due ? (voiced ? 'On it' : 'Jump in!')
          : !wanted ? '\u2026' : !sung ? 'Sing!' : Math.abs(away) <= 0.8 ? 'On it' : Math.abs(away) <= 2 ? (away > 0 ? 'A bit high' : 'A bit low') : away > 0 ? 'Too high' : 'Too low';
      }
    }, 40);
    return {
      result: () => judgeSong({ notes, step, heard, levels, lines, rapped }),
      stop() {
        clearInterval(timer);
        cancelAnimationFrame(frame);
        release();
        panel.classList.remove('score-live');
        document.body.classList.remove('score-on');
      },
    };
  }

  idle();
  document.body.append(panel);
  return me;
}

// Seconds of the song across the lane, and how far along it the singers stand.
const SPAN = 6, HERE = 0.3;
const LAG = 0.15;

/** The signed-in singer's picture, or their initial, as something the canvas can draw. */
function faceOf(me) {
  const picture = new Image();
  if (me?.picture) picture.src = me.picture;
  return { picture, letter: initial(me ?? { username: '?' }) };
}

/** A singer's picture in the lane: faded while silent, ringed when they are on it. */
function picture(c, colour, face, x, y, radius, voiced, on) {
  c.save();
  c.globalAlpha = voiced ? 1 : 0.5;
  c.beginPath();
  c.arc(x, y, radius, 0, 7);
  c.fillStyle = colour('--score-voice');
  c.fill();
  c.clip();
  if (face.picture.complete && face.picture.naturalWidth) {
    // The middle square of it, as the account page shows it.
    const side = Math.min(face.picture.naturalWidth, face.picture.naturalHeight);
    c.drawImage(face.picture, (face.picture.naturalWidth - side) / 2, (face.picture.naturalHeight - side) / 2, side, side, x - radius, y - radius, radius * 2, radius * 2);
  } else {
    c.fillStyle = colour('--score-on-voice');
    c.font = `700 ${radius}px system-ui, sans-serif`;
    c.textAlign = 'center';
    c.textBaseline = 'middle';
    c.fillText(face.letter, x, y);
  }
  c.restore();
  c.beginPath();
  c.arc(x, y, radius + 1.5, 0, 7);
  c.lineWidth = on ? 4 : 2;
  c.strokeStyle = colour(on ? '--score-voice' : '--score-faint');
  c.stroke();
}

/** Makes the canvas as sharp as the screen and clear; null while it has no size. */
function ready(canvas, c) {
  const ratio = devicePixelRatio || 1, width = canvas.clientWidth, height = canvas.clientHeight;
  if (!width || !height) return null;
  if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
    canvas.width = Math.round(width * ratio);
    canvas.height = Math.round(height * ratio);
  }
  c.setTransform(ratio, 0, 0, ratio, 0, 0);
  c.clearRect(0, 0, width, height);
  return { width, height };
}

/** Word blocks across the top of the lane, the one being said lit. */
function drawWords(c, colour, words, x, here, width, row, tall) {
  c.font = `600 ${Math.round(tall * 0.5)}px system-ui, sans-serif`;
  c.textAlign = 'center';
  c.textBaseline = 'middle';
  for (const word of words) {
    const from = x(word.start), to = x(word.end);
    if (to < 0 || from > width) continue;
    const wide = Math.max(4, to - from - 2);
    c.globalAlpha = to < here ? 0.35 : 0.9;
    c.fillStyle = colour(from <= here && to >= here ? '--score-voice' : '--score-note');
    c.beginPath();
    c.roundRect(from, row - tall / 2, wide, tall, Math.min(10, wide / 2));
    c.fill();
    // Only where it fits: fast words are told apart by their blocks alone.
    if (c.measureText(word.text).width <= wide - 6) {
      c.fillStyle = colour('--score-on-voice');
      c.fillText(word.text, from + wide / 2, row);
    }
  }
  c.globalAlpha = 1;
}

/**
 * The live lane: the song's notes scroll past as bars, and each singer's picture rides up and down
 * with the note they sing, leaving a trail. Returns what draws it at a moment of the song.
 */
function makeLane(canvas, ink, notes, blocks, step, singers) {
  const c = canvas.getContext('2d');
  const colour = (name) => ink.getPropertyValue(name).trim() || '#c6a';
  // The same height for a note all through the song, so bars don't jump about.
  const all = notes.filter(Boolean).sort((a, b) => a - b);
  const low = (all[Math.floor(all.length * 0.03)] ?? 57) - 3, high = (all[Math.floor(all.length * 0.97)] ?? 69) + 3;
  // A run of the same note is one bar.
  const bars = [];
  notes.forEach((note, i) => {
    if (!note) return;
    const bar = bars[bars.length - 1];
    if (bar && i - bar.end <= 5 && Math.abs(note - bar.note) < 0.9) {
      bar.note += (note - bar.note) / (i - bar.from + 1);
      bar.end = i + 1;
    } else bars.push({ from: i, end: i + 1, note });
  });
  const places = singers.map(() => ({ note: (low + high) / 2, up: 0, rapping: false }));

  return (at) => {
    const size = ready(canvas, c);
    if (!size) return;
    const { width, height } = size;
    const radius = Math.max(14, Math.min(24, height * 0.16)), thick = Math.max(8, height / (high - low) * 1.2);
    const here = width * HERE;
    const x = (time) => here + ((time - at) / SPAN) * width;
    const y = (note) => Math.max(radius, Math.min(height - radius, ((high - note) / (high - low)) * height));

    c.fillStyle = colour('--score-faint');
    c.fillRect(here - 1, 0, 2, height);
    const row = height * 0.24, tall = Math.max(22, height * 0.28);
    drawWords(c, colour, blocks, x, here, width, row, tall);
    const block = blocks.find((w) => at >= w.start && at < w.end);
    for (const bar of bars) {
      const from = x(bar.from * step), to = x(bar.end * step);
      if (to < 0 || from > width) continue;
      c.fillStyle = colour(from <= here && to >= here ? '--score-voice' : '--score-note');
      c.globalAlpha = to < here ? 0.35 : 0.85;
      c.beginPath();
      c.roundRect(from, y(bar.note) - thick / 2, Math.max(thick / 2, to - from - 1), thick, thick / 2);
      c.fill();
    }
    c.globalAlpha = 1;

    singers.forEach(({ dots, levels, face }, i) => {
      const place = places[i];
      const now = Math.round((at + LAG) / step);
      const voice = voiceOf(levels);
      // Rapping from a stretch of blocks until the next note.
      if (block) place.rapping = true;
      else if (notes[Math.round(at / step)]) place.rapping = false;
      c.fillStyle = colour('--score-trail');
      for (let j = Math.max(0, now - Math.round((SPAN * HERE) / step)); j < now; j++) {
        const moment = j * step - LAG;
        // Where there are words and no notes, when the voice was heard rather than how high.
        if (blocks.some((w) => moment >= w.start - 0.1 && moment < w.end + 0.1)) {
          const loud = voice(levels.get(j) ?? 0);
          if (loud) c.fillRect(x(moment), height - loud * height * 0.14 - 2, (step / SPAN) * width + 1, loud * height * 0.14 + 2);
          continue;
        }
        const dot = dots.get(j);
        if (dot === undefined) continue;
        c.beginPath();
        c.arc(x(j * step - LAG), y(dot), 3, 0, 7);
        c.fill();
      }
      if (place.rapping) {
        let loud = 0;
        for (let j = now; j > now - 4; j--) loud = Math.max(loud, voice(levels.get(j) ?? 0));
        place.up += ((loud ? 1 : 0) - place.up) * 0.25;
        // Down near the trail while silent, up under the words while heard.
        const bottom = height * 0.82 - radius * 0.5, top = row + tall / 2 + radius + 3;
        picture(c, colour, face, here, bottom + (top - bottom) * place.up, radius, loud > 0, loud > 0 && Boolean(block));
        return;
      }
      let dot;
      for (let j = now; j > now - 6 && dot === undefined; j--) dot = dots.get(j);
      const sung = dot !== undefined;
      if (sung) place.note += (dot - place.note) * 0.3;
      const away = sung ? nearest(notes, Math.round(at / step), dot) : null;
      picture(c, colour, face, here, y(place.note), radius, sung, away !== null && Math.abs(away) <= 0.8);
    });
  };
}

function report(result, again) {
  const [title, line] = verdict(result);
  dialog(title, [
    make('div', { class: 'score-big' }, String(result.score), make('small', {}, '/100')),
    make('p', {}, line),
    make('p', { class: 'score-parts' }, result.mixed ? `Pitch ${result.pitch}% on the sung parts · Rhythm ${result.rhythm}% on the rap · In on ${result.coverage}%`
      : result.rap ? `Rhythm ${result.rhythm}% · In on ${result.coverage}% of the words · Mostly rap, so pitch isn't scored`
      : `Pitch ${result.pitch}% · Sang ${result.coverage}% of the vocals`),
    ...remarks(result).map((text) => make('p', {}, text)),
    result.best && result.score >= 25 && result.best.worth > 0.5 && make('p', { class: 'score-line' }, make('b', {}, 'Best line: '), `“${result.best.text}”`),
    result.worst && result.coverage >= 8 && result.worst.worth < 0.6 && make('p', { class: 'score-line' }, make('b', {}, 'Worst line: '), `“${result.worst.text}”`),
  ].filter(Boolean), again ? [['Done', 'text'], ['Go again', 'filled', again]] : [['Done', 'filled']]);
}
