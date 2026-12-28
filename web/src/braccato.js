// The other lyrics renderer: braccato, from Better Lyrics (MIT). https://github.com/better-lyrics/braccato
import '@braccato/core/element';
import { injectTranslation } from '@braccato/core';
import { TTMLParser } from '@braccato/parsers';
import bugdroid from './bugdroid.svg';

/** Material's loading indicator, moving only while its break is being played. */
function addShapes(line) {
  const box = document.createElement('div');
  box.className = 'interlude shapes';
  const loader = document.createElement('m-loading-indicator');
  loader.setAttribute('aria-label', 'Instrumental break');
  loader.setAttribute('size', String(Math.round(parseFloat(getComputedStyle(line).getPropertyValue('font-size')) * 1.8)));
  box.append(loader);
  line.append(box);
  const run = () => {
    if (line.classList.contains('blyrics--active') && !line.classList.contains('blyrics--paused')) loader.start();
    else loader.stop();
  };
  new MutationObserver(run).observe(line, { attributeFilter: ['class'] });
  run();
}

/** A <braccato-lyrics> showing this TTML, following `player` when the song has audio. */
export function braccato(text, { player, translation, label, interlude }) {
  const view = document.createElement('braccato-lyrics');
  // It scrolls itself, so the page around it stays put.
  view.host = { getScrollElement: () => view };
  const lines = TTMLParser.parse(text, player ? (player.duration || 0) * 1000 : 0);
  view.addEventListener('braccato:lyrics-loaded', () => {
    // The translation is in the TTML, but braccato only shows the ones it is handed.
    if (translation) {
      for (const line of view.querySelectorAll('.blyrics--line')) {
        const lyric = lines[line.dataset.lineNumber];
        // The file writes some codes in capitals ("RO") that the app keeps as "ro".
        const said = Object.entries(lyric?.translations ?? {}).find(([code]) => code.toLowerCase() === translation.toLowerCase())?.[1];
        if (said) injectTranslation(document, line, said, translation);
      }
      view.renderer?.scheduleLyricPositionUpdate(() => !player?.paused, () => {});
    }
    // Bugdroid, or Material's morphing shapes, stands where braccato would draw a note in an instrumental break.
    for (const line of view.querySelectorAll('.blyrics--instrumental:not(:has(.interlude))')) {
      if (interlude === 'shapes') addShapes(line);
      else line.insertAdjacentHTML('beforeend', bugdroid);
    }
    view.querySelector('.braccato-source')?.remove();
    const source = document.createElement('p');
    source.className = 'braccato-source';
    source.textContent = `Source ${label}`;
    view.append(source);
  });
  // A break opens and closes around its picture, so the lines below have to be placed again.
  view.addEventListener('transitionend', (e) => {
    if (e.target.classList.contains('interlude')) view.renderer?.scheduleLyricPositionUpdate(() => !player?.paused, () => {});
  });
  view.lyrics = lines;
  if (player) {
    view.source = player;
    view.clock = () => player.currentTime;
  }
  return view;
}
