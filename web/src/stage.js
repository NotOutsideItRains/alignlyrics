// A picture or video whose lyrics are drawn by one of the player's own renderers, braccato or
// am-lyrics, inside the Story or Card frame. The preview plays it live. For a video, the hidden
// browser on the computer steps it one frame at a time and takes a picture of each.
import '@uimaxbai/am-lyrics/am-lyrics.js';
import { braccato } from './braccato.js';

const seconds = (clock) => String(clock).split(':').reduce((sum, part) => sum * 60 + parseFloat(part), 0);

/** The TTML with only the lines that begin between `from` and `to`. */
export function only(text, from, to) {
  const doc = new DOMParser().parseFromString(text, 'application/xml');
  for (const p of [...doc.getElementsByTagName('p')]) {
    const begin = seconds(p.getAttribute('begin'));
    if (begin < from - 0.01 || begin > to + 0.01) p.remove();
  }
  return new XMLSerializer().serializeToString(doc);
}

// am-lyrics' own buttons, and under the last line its name and where the words came from.
const AM = `.lyrics-header { display: none !important; }
/* Kept in the layout: am-lyrics measures how far it can scroll by it. */
.lyrics-footer { visibility: hidden !important; }
:host, * { font-family: 'Flex', system-ui, sans-serif !important; }
/* It otherwise stops at the height of the screen, and this frame is shrunk to fit one. */
.lyrics-container { scrollbar-width: none; max-height: none !important; }
/* The translation is read on a phone, so it is set larger than in the player. */
.lyrics-translation-container { font-size: calc(var(--stage-size) * .6) !important; }`;

/** The frame at full size. `base` is everything except the lyrics; show() puts them at a moment of the song. */
export function stage({ format, ttml, style, base, lang, ink }) {
  const { text, width, height } = format;
  const node = document.createElement('div');
  node.className = 'mk-stage';
  Object.assign(node.style, { width: `${width}px`, height: `${height}px` });
  const back = document.createElement('canvas');
  back.width = width;
  back.height = height;
  back.getContext('2d').drawImage(base, 0, 0);
  const box = document.createElement('div');
  box.className = 'mk-words';
  Object.assign(box.style, { left: `${text.x}px`, top: `${text.top}px`, width: `${text.w}px`, height: `${text.bottom - text.top}px` });
  box.style.setProperty('--stage-size', `${text.size}px`);
  if (ink) {
    box.classList.add('mk-inked');
    box.style.setProperty('--mk-lit', ink.lit);
    box.style.setProperty('--mk-plain', ink.plain);
  }

  let lyrics, ready;
  if (style === 'braccato') {
    lyrics = braccato(ttml, { player: null, translation: lang || null, label: '', interlude: 'bugdroid' });
    ready = new Promise((done) => lyrics.addEventListener('braccato:lyrics-loaded', done, { once: true }));
  } else {
    lyrics = document.createElement('am-lyrics');
    lyrics.autoscroll = true;
    // am-lyrics would otherwise send the lyrics to Google to translate or romanise them.
    lyrics.noAutoAlternates = true;
    lyrics.interpolate = false;
    lyrics.showTranslation = Boolean(lang);
    lyrics.ttml = ttml;
    ready = customElements.whenDefined('am-lyrics').then(() => lyrics.updateComplete).then(() => {
      const css = document.createElement('style');
      css.textContent = AM;
      lyrics.shadowRoot.append(css);
    });
  }
  box.append(lyrics);
  node.append(back, box);

  return {
    node,
    back,
    ready,
    show(t, playing) {
      if (style === 'braccato') {
        lyrics.playing = playing;
        lyrics.currentTime = t;
      } else {
        lyrics.paused = !playing;
        lyrics.noBlur = !playing;
        lyrics.currentTime = t * 1000;
      }
    },
  };
}

/**
 * Keeps every animation in step with the page's clock, which the computer moves on one frame at a
 * time. Left alone they would follow how long each picture takes to take.
 */
export function stepper(style) {
  const seen = new WeakMap(), held = new WeakSet();
  // The renderers hold some animations back on purpose. Note which, as pausing here looks the same.
  const { pause, play } = Animation.prototype;
  Animation.prototype.pause = function () { held.add(this); pause.call(this); };
  Animation.prototype.play = function () { held.delete(this); play.call(this); };
  // braccato starts an animation at a time on the page's clock, and the timeline animations count
  // from is a different one here. So for braccato a start time is taken to mean the page's clock.
  // am-lyrics counts from the timeline, so it is left alone.
  const start = Object.getOwnPropertyDescriptor(Animation.prototype, 'startTime');
  // It also starts its scroll at a time read off the timeline, so that has to be the same clock.
  if (style === 'braccato') Object.defineProperty(document.timeline, 'currentTime', { get: () => performance.now() });
  if (style === 'braccato') Object.defineProperty(Animation.prototype, 'startTime', {
    ...start,
    set(at) {
      if (typeof at !== 'number') return start.set.call(this, at);
      held.delete(this);
      pause.call(this);
      this.currentTime = performance.now() - at;
      seen.set(this, { born: at, set: this.currentTime ?? 0 });
    },
  });
  const roots = (root, found = [root]) => {
    for (const node of root.querySelectorAll('*')) {
      if (node.shadowRoot) { found.push(node.shadowRoot); roots(node.shadowRoot, found); }
    }
    return found;
  };
  // Says whether it came across an animation for the first time.
  return () => {
    const now = performance.now();
    let fresh = false;
    for (const a of new Set(roots(document).flatMap((root) => root.getAnimations()))) {
      let was = seen.get(a);
      if (held.has(a) || (!was && a.playState === 'paused')) { seen.delete(a); continue; }
      // New, or moved by the renderer itself: count on from where it is.
      fresh ||= !was;
      if (!was || Math.abs((a.currentTime ?? 0) - was.set) > 1) was = { born: now - (a.currentTime ?? 0) };
      const to = now - was.born;
      const end = a.effect?.getComputedTiming().endTime;
      if (to >= end && a.playbackRate > 0) a.finish();
      else { pause.call(a); a.currentTime = to; }
      was.set = a.currentTime ?? 0;
      seen.set(a, was);
    }
    return fresh;
  };
}
