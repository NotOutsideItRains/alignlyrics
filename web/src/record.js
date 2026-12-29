// Recording your own singing over the karaoke track, and asking for karaoke videos. A recording stays
// in this page until "Make video" or "Save recording" is pressed.
import { fromTtml } from './editor.js';
import { cleanTtml, familyOn } from './family.js';

export const make = (tag, attrs = {}, ...children) => {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attrs)) {
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value);
    else if (value !== false && value !== undefined) node.setAttribute(name, value);
  }
  node.append(...children.filter((c) => c !== null && c !== false && c !== undefined));
  return node;
};
export const button = (text, variant, onclick) => make('m-button', { variant, onclick }, text);

export function dialog(title, body, actions, closed) {
  const box = make('dialog', { class: 'score-dialog' }, make('h2', {}, title), ...body,
    make('div', { class: 'score-actions' }, ...actions.map(([text, variant, then]) => button(text, variant, () => {
      box.close();
      then?.();
    }))));
  box.addEventListener('close', () => { box.remove(); closed?.(); });
  // Escape closes this, not karaoke.
  box.addEventListener('keydown', (e) => e.stopPropagation());
  document.body.append(box);
  box.showModal();
  return box;
}

const sorry = (title, text) => dialog(title, [make('p', {}, text)], [['OK', 'filled']]);

/** The timed lines of a TTML, as the computer that makes the video takes them. */
export function karaokeLines(text, hide = (word) => word) {
  const model = fromTtml(text);
  if (!model) return [];
  const timed = (w) => Number.isFinite(w.begin) && Number.isFinite(w.end);
  const sent = (words) => words.filter(timed).map((w) => [`${hide(w.text)}${w.space ? ' ' : ''}`, w.begin, w.end]);
  return model.lines.map((line) => {
    const words = sent(line.words), back = sent(line.back);
    const all = [...words, ...back];
    if (!all.length) return null;
    return { begin: Math.min(...all.map((w) => w[1])), end: Math.max(...all.map((w) => w[2])), words, back };
  }).filter(Boolean).sort((a, b) => a.begin - b.begin);
}

/** The song's own TTML, or else the generated one. */
async function lyricsFor(call, song) {
  for (const kind of ['ttml', 'generated']) {
    try {
      let text = await (await call(`${song}/${kind}`)).text();
      if (familyOn()) text = cleanTtml(text);
      const lines = karaokeLines(text);
      if (lines.length) return lines;
    } catch { /* The other kind may be there. */ }
  }
  throw new Error('This song has no timed lyrics to put in a video.');
}

async function titleOf(call, file) {
  const song = (await (await call('/api/songs')).json()).find((s) => s.file === file);
  if (song?.fixed) return { title: song.fixed.title, artist: song.fixed.artists };
  const name = song?.name ?? file.replace(/\.[^.]+$/, '');
  const at = name.indexOf(' - ');
  return at < 0 ? { title: name, artist: '' } : { artist: name.slice(0, at), title: name.slice(at + 3) };
}

/**
 * Asks the computer for a karaoke video of `file`, a song whose karaoke track is ready. With `take`
 * it is that stretch of the song with the recording mixed in.
 */
export async function askKaraokeVideo(call, { file, shape, lines, take }) {
  const song = `/api/songs/${encodeURIComponent(file)}`;
  const [facts, timed] = await Promise.all([titleOf(call, file), lines ?? lyricsFor(call, song)]);
  const { sound, ...sung } = take ?? {};
  const head = new TextEncoder().encode(JSON.stringify({ song: file, shape, ...facts, lines: timed, ...(take && { take: sung }) }));
  const size = new Uint8Array(4);
  new DataView(size.buffer).setUint32(0, head.length, true);
  await call('/api/karaoke-videos', { method: 'POST', body: new Blob([size, head, ...(sound ? [sound] : [])]) });
}

export const madeNote = () => dialog('Your video is being made', [make('p', {}, 'You can leave or close this. It shows up on the Videos page.')], [['OK', 'filled']]);

/** Records the microphone while `audio` plays the karaoke track. Gives stop(), or null if it couldn't. */
export async function startTake({ audio, speakers, ended }) {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: speakers, noiseSuppression: speakers, autoGainControl: false, channelCount: 1 } });
  const release = () => stream.getTracks().forEach((t) => t.stop());
  try {
    const source = audio.src;
    const recorder = new MediaRecorder(stream, { audioBitsPerSecond: 128_000 });
    const pieces = [];
    let at = 0, length = 0, since = 0, last = 0, done = false;
    const here = () => audio.src === source;
    const running = () => { if (since) length += (performance.now() - since) / 1000; since = 0; };

    const hold = () => { if (recorder.state === 'recording') { recorder.pause(); running(); } };
    const resume = () => { if (recorder.state === 'paused' && here()) { recorder.resume(); since = performance.now(); last = audio.currentTime; } };
    // A jump would leave the voice against the wrong part of the song, so it ends the take there.
    const jumped = () => { if (Math.abs(audio.currentTime - last) > 1) stop(); };
    const moved = () => { if (!audio.seeking && here()) last = audio.currentTime; };
    const events = [['pause', hold], ['waiting', hold], ['playing', resume], ['seeking', jumped], ['timeupdate', moved], ['ended', () => stop()], ['emptied', () => stop()]];

    function stop() {
      if (done) return;
      done = true;
      for (const [name, then] of events) audio.removeEventListener(name, then);
      running();
      recorder.onstop = () => {
        release();
        const sound = new Blob(pieces, { type: recorder.mimeType });
        ended(length >= 1 && sound.size ? { sound, at, length } : null);
      };
      recorder.stop();
    }

    recorder.ondataavailable = (e) => { if (e.data.size) pieces.push(e.data); };
    if (audio.ended) audio.currentTime = 0;
    await audio.play();
    await new Promise((begun) => {
      recorder.onstart = begun;
      recorder.start(1000);
    });
    at = last = audio.currentTime;
    since = performance.now();
    for (const [name, then] of events) audio.addEventListener(name, then);
    return { stop };
  } catch (e) {
    release();
    throw e;
  }
}

/** What to do with a finished take: hear it, set it right, and make the video or keep the file. */
export function reviewTake({ call, file, take, again }) {
  const music = new Audio(`/api/songs/${encodeURIComponent(file)}/instrumental${take.key ? `?key=${take.key}` : ''}`);
  music.preload = 'auto';
  let context = null, voice = null, source = null, decoded = null, gain = null;

  const slider = (label, min, max, step, value, shown) => {
    const input = make('input', { type: 'range', min, max, step, value });
    const out = make('output', {}, shown(value));
    input.addEventListener('input', () => { out.textContent = shown(Number(input.value)); set(); });
    return { input, row: make('label', { class: 'take-row' }, make('span', {}, label), input, out) };
  };
  const percent = (v) => `${Math.round(v * 100)}%`;
  const voiceLevel = slider('Your voice', 0, 4, 0.05, 1.5, percent);
  const musicLevel = slider('Music', 0, 1.5, 0.05, 0.8, percent);
  // Phones and headsets hand a voice over late, so it starts a little earlier.
  const nudge = slider('Voice timing', -500, 500, 10, -120, (v) => (v === 0 ? 'as recorded' : `${Math.abs(v)} ms ${v < 0 ? 'earlier' : 'later'}`));
  const set = () => {
    music.volume = Math.min(1, Number(musicLevel.input.value));
    if (gain) gain.gain.value = Number(voiceLevel.input.value);
  };

  const play = button('Play it back', 'tonal', () => (voice || !music.paused ? stop() : start().catch((e) => sorry("Couldn't play it", e.message))));
  function stop() {
    music.pause();
    voice?.stop();
    voice = null;
    play.textContent = 'Play it back';
  }
  async function start() {
    context ??= new AudioContext();
    await context.resume();
    decoded ??= await context.decodeAudioData(await take.sound.arrayBuffer());
    // The preview is the music turned down and the voice laid over it, as the video will be.
    gain = context.createGain();
    gain.connect(context.destination);
    set();
    music.currentTime = take.at;
    play.textContent = 'Stop';
    await music.play();
    source = context.createBufferSource();
    source.buffer = decoded;
    source.connect(gain);
    const late = take.at + Number(nudge.input.value) / 1000 - music.currentTime;
    source.start(context.currentTime + Math.max(0, late), Math.max(0, -late));
    voice = source;
    source.onended = () => { if (voice === source) stop(); };
  }
  nudge.input.addEventListener('change', () => { if (voice) stop(); });

  const save = button('Save recording', 'text', () => {
    const kind = take.sound.type.includes('mp4') ? 'm4a' : take.sound.type.includes('ogg') ? 'ogg' : 'webm';
    const link = make('a', { href: URL.createObjectURL(take.sound), download: `${file.replace(/\.[^.]+$/, '')} (my voice).${kind}` });
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
    saved = true;
  });

  let saved = false;
  const shape = make('select', { class: 'field', 'aria-label': 'Video shape' },
    make('option', { value: 'tall' }, 'Tall, for a phone'), make('option', { value: 'wide' }, 'Wide, for a screen'));
  const status = make('p', { role: 'status' });
  const video = button('Make video', 'filled', async () => {
    stop();
    video.setAttribute('disabled', '');
    status.textContent = 'Sending your recording…';
    try {
      await askKaraokeVideo(call, { file, shape: shape.value, take: { ...take, nudge: Number(nudge.input.value) / 1000, voice: Number(voiceLevel.input.value), music: Number(musicLevel.input.value) } });
      saved = true;
      box.close();
      madeNote();
    } catch (e) {
      video.removeAttribute('disabled');
      status.textContent = e.message;
    }
  });

  const length = `${Math.floor(take.length / 60)}:${String(Math.floor(take.length % 60)).padStart(2, '0')}`;
  const discard = () => {
    stop();
    if (saved) return box.close();
    dialog('Throw this recording away?', [make('p', {}, "It isn't saved anywhere else.")], [['Keep it', 'text'], ['Throw away', 'filled', () => box.close()]]);
  };
  const box = make('dialog', { class: 'score-dialog take-dialog' },
    make('h2', {}, `Your take, ${length}`),
    make('p', {}, 'It is only on this device. Making a video sends it to the computer running AlignLyrics, which keeps the video and not the recording.'),
    voiceLevel.row, musicLevel.row, nudge.row,
    make('div', { class: 'score-actions' }, play, save),
    make('div', { class: 'score-actions' }, shape, video),
    status,
    make('div', { class: 'score-actions' }, button('Close', 'text', discard), again && button('Record again', 'text', () => {
      stop();
      box.close();
      again();
    })));
  box.addEventListener('cancel', (e) => { e.preventDefault(); discard(); });
  box.addEventListener('keydown', (e) => e.stopPropagation());
  box.addEventListener('close', () => {
    stop();
    context?.close().catch(() => {});
    music.removeAttribute('src');
    box.remove();
  });
  document.body.append(box);
  box.showModal();
}
