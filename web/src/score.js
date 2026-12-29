// The karaoke score: listens to the singer's microphone while the instrumental plays and rates it
// against the song's vocals. Off until asked for; the sound is worked through here in the page and
// never sent or kept.
import { cleanTtml } from './family.js';
import { initial } from './me.js';
import { clean, judge, nearest, noteOf, off, remarks, verdict } from './scoring.js';

const make = (tag, attrs = {}, ...children) => {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs)) {
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value);
    else if (value !== false && value !== undefined) node.setAttribute(name, value);
  }
  node.append(...children.filter((c) => c !== null && c !== false && c !== undefined));
  return node;
};
const button = (text, variant, onclick) => make('m-button', { variant, onclick }, text);

const seconds = (clock) => String(clock).split(':').reduce((sum, part) => sum * 60 + parseFloat(part), 0);

/** The lyrics' lines and when they are sung; none where the song has no timed lyrics. */
async function linesOf(call, song) {
  for (const kind of ['ttml', 'generated']) {
    try {
      const text = cleanTtml(await (await call(`${song}/${kind}`)).text());
      const doc = new DOMParser().parseFromString(text, 'application/xml');
      const lines = [...doc.getElementsByTagName('p')].map((p) => {
        // A translation or romanisation sits inside the line and is not sung.
        const sung = p.cloneNode(true);
        for (const extra of [...sung.getElementsByTagName('span')]) if (/x-(translation|roman)/.test(extra.getAttribute('ttm:role') ?? '')) extra.remove();
        return { start: seconds(p.getAttribute('begin')), end: seconds(p.getAttribute('end')), text: sung.textContent.replace(/\s+/g, ' ').trim() };
      }).filter((line) => line.end > line.start);
      if (lines.length) return lines;
    } catch { /* The other kind may be there. */ }
  }
  return [];
}

let shown = null;

/**
 * Puts the "Score me" button up while a karaoke track is in `audio`. It goes when `alive()` says
 * karaoke is over or the player moves to another sound, showing the result of a run first.
 */
export function offerScore({ call, audio, file, alive }) {
  shown?.close();
  const source = audio.src;
  const song = `/api/songs/${encodeURIComponent(file)}`;
  const panel = make('div', { class: 'score-panel' });
  let run = null, closed = false;
  const here = () => alive() && audio.src === source;

  const me = { close() {
    closed = true;
    clearInterval(watching);
    run?.stop();
    run = null;
    panel.remove();
    if (shown === me) shown = null;
  } };
  shown = me;
  const watching = setInterval(() => {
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

  const idle = () => panel.replaceChildren(button('🎤 Score me · Beta', 'filled', ask));
  const remembered = () => localStorage.getItem('alignlyrics-score-speakers') === 'on';

  function ask() {
    if (!window.isSecureContext || !navigator.mediaDevices?.getUserMedia) {
      return dialog('The mic needs a secure address', [
        make('p', {}, 'Browsers only let a page hear the microphone over https, or on the computer running AlignLyrics (localhost). Open this server by its public https address to be scored.'),
      ], [['OK', 'filled']]);
    }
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
      const [track, lines, session] = await Promise.all([call(`${song}/tune`).then((r) => r.json()), linesOf(call, song),
        // Only for the picture, so a failure is not worth stopping for.
        call('/api/account/session').then((r) => r.json()).catch(() => null)]);
      await context.resume();
      if (closed || !here()) return release();
      run = listen(context, stream, track, lines, session?.me, release);
      audio.play().catch(() => {});
    } catch (e) {
      release();
      if (closed) return;
      idle();
      dialog("Couldn't start the score", [make('p', {}, e.name === 'NotAllowedError' ? 'The microphone was not allowed. Allow it for this site in the browser, then try again.'
        : e.name === 'NotFoundError' ? 'No microphone was found.' : e.message)], [['OK', 'filled']]);
    }
  }

  function listen(context, stream, track, lines, me, release) {
    const { step } = track;
    // In semitones from here on, without the tracker's slips.
    const notes = clean(track.notes.map((n) => n / 10));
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
    panel.replaceChildren(canvas, make('div', { class: 'score-row' }, word, button('Finish', 'tonal', () => {
      const result = run.result();
      run.stop();
      run = null;
      idle();
      if (result.enough) report(result, null);
      else dialog('Not enough to judge', [make('p', {}, 'Sing through at least a few lines of vocals, then finish.')], [['OK', 'filled']]);
    })));
    // A list, so that a second singer is only another entry.
    const lane = makeLane(canvas, getComputedStyle(panel), notes, step, [{ dots, face: faceOf(me) }]);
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
      const now = Math.round(audio.currentTime / step);
      // Fill in the steps since the last look; after a jump, only this one.
      const from = last !== null && now > last && now - last < 12 ? last + 1 : now;
      for (let i = from; i <= now; i++) {
        heard.set(i, sung);
        // The note the voice was answering, in the octave of the song's.
        const then = i - Math.round(LAG / step);
        if (notes[then]) height = notes[then];
        // Between notes it is the last one's octave, so a long gap can't walk the dots away.
        if (sung) dots.set(i, height + off(sung, height));
        else dots.delete(i);
      }
      last = now;

      const then = now - Math.round(LAG / step);
      const wanted = notes[then];
      quiet = sung ? 0 : quiet + (wanted ? 1 : 0);
      if (performance.now() - said > 250) {
        said = performance.now();
        // Judged as the score is, so the two agree.
        const away = sung && wanted ? nearest(notes, then, sung) : null;
        word.textContent = quiet > 250 ? "Can't hear you" : !wanted ? '…' : !sung ? 'Sing!' : Math.abs(away) <= 0.8 ? 'On it' : Math.abs(away) <= 2 ? (away > 0 ? 'A bit high' : 'A bit low') : away > 0 ? 'Too high' : 'Too low';
      }
    }, 40);
    return {
      result: () => judge(notes, step, heard, lines),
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

/**
 * The live lane: the song's notes scroll past as bars, and each singer's picture rides up and down
 * with the note they sing, leaving a trail. Returns what draws it at a moment of the song.
 */
function makeLane(canvas, ink, notes, step, singers) {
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
  const places = singers.map(() => ({ note: (low + high) / 2 }));

  return (at) => {
    const ratio = devicePixelRatio || 1, width = canvas.clientWidth, height = canvas.clientHeight;
    if (!width || !height) return;
    if (canvas.width !== Math.round(width * ratio) || canvas.height !== Math.round(height * ratio)) {
      canvas.width = Math.round(width * ratio);
      canvas.height = Math.round(height * ratio);
    }
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    c.clearRect(0, 0, width, height);
    const radius = Math.max(14, Math.min(24, height * 0.16)), thick = Math.max(8, height / (high - low) * 1.2);
    const here = width * HERE;
    const x = (time) => here + ((time - at) / SPAN) * width;
    const y = (note) => Math.max(radius, Math.min(height - radius, ((high - note) / (high - low)) * height));

    c.fillStyle = colour('--score-faint');
    c.fillRect(here - 1, 0, 2, height);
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

    singers.forEach(({ dots, face }, i) => {
      const place = places[i];
      const now = Math.round((at + LAG) / step);
      c.fillStyle = colour('--score-trail');
      for (let j = Math.max(0, now - Math.round((SPAN * HERE) / step)); j < now; j++) {
        const dot = dots.get(j);
        if (dot === undefined) continue;
        c.beginPath();
        c.arc(x(j * step - LAG), y(dot), 3, 0, 7);
        c.fill();
      }
      let dot;
      for (let j = now; j > now - 6 && dot === undefined; j--) dot = dots.get(j);
      const sung = dot !== undefined;
      if (sung) place.note += (dot - place.note) * 0.3;
      const top = y(place.note);
      const away = sung ? nearest(notes, Math.round(at / step), dot) : null;
      const on = away !== null && Math.abs(away) <= 0.8;
      c.save();
      c.globalAlpha = sung ? 1 : 0.5;
      c.beginPath();
      c.arc(here, top, radius, 0, 7);
      c.fillStyle = colour('--score-voice');
      c.fill();
      c.clip();
      if (face.picture.complete && face.picture.naturalWidth) {
        // The middle square of it, as the account page shows it.
        const side = Math.min(face.picture.naturalWidth, face.picture.naturalHeight);
        c.drawImage(face.picture, (face.picture.naturalWidth - side) / 2, (face.picture.naturalHeight - side) / 2, side, side, here - radius, top - radius, radius * 2, radius * 2);
      } else {
        c.fillStyle = colour('--score-on-voice');
        c.font = `700 ${radius}px system-ui, sans-serif`;
        c.textAlign = 'center';
        c.textBaseline = 'middle';
        c.fillText(face.letter, here, top);
      }
      c.restore();
      c.beginPath();
      c.arc(here, top, radius + 1.5, 0, 7);
      c.lineWidth = on ? 4 : 2;
      c.strokeStyle = colour(on ? '--score-voice' : '--score-faint');
      c.stroke();
    });
  };
}

function dialog(title, body, actions) {
  const box = make('dialog', { class: 'score-dialog' }, make('h2', {}, title), ...body,
    make('div', { class: 'score-actions' }, ...actions.map(([text, variant, then]) => button(text, variant, () => {
      box.close();
      then?.();
    }))));
  box.addEventListener('close', () => box.remove());
  // Escape closes this, not karaoke.
  box.addEventListener('keydown', (e) => e.stopPropagation());
  document.body.append(box);
  box.showModal();
}

function report(result, again) {
  const [title, line] = verdict(result);
  dialog(title, [
    make('div', { class: 'score-big' }, String(result.score), make('small', {}, '/100')),
    make('p', {}, line),
    make('p', { class: 'score-parts' }, `Pitch ${result.pitch}% · Sang ${result.coverage}% of the vocals`),
    ...remarks(result).map((text) => make('p', {}, text)),
    result.best && result.score >= 25 && result.best.worth > 0.5 && make('p', { class: 'score-line' }, make('b', {}, 'Best line: '), `“${result.best.text}”`),
    result.worst && result.coverage >= 8 && result.worst.worth < 0.6 && make('p', { class: 'score-line' }, make('b', {}, 'Worst line: '), `“${result.worst.text}”`),
  ].filter(Boolean), again ? [['Done', 'text'], ['Go again', 'filled', again]] : [['Done', 'filled']]);
}
