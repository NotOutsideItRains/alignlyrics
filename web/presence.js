// Tells the app what the player is doing, for the status on Discord.
const player = document.getElementById('player');
const decks = ['deck', 'deck2'].map((id) => document.getElementById(id)).filter(Boolean);
const client = Math.random().toString(36).slice(2);
let last = 0, file = '', from = player;

function report(event) {
  // Whichever of the two is playing, or was last.
  if (event?.target && (!event.target.paused || event.target === from)) from = event.target;
  const found = /\/api\/songs\/([^/]+)\/(?:audio|vocals|instrumental)$/.exec(from.getAttribute('src') ?? '');
  if (found) file = decodeURIComponent(found[1]);
  if (!file) return;
  last = Date.now();
  const playing = Boolean(found) && !from.paused && !from.ended;
  fetch('/api/playing', {
    method: 'PUT',
    keepalive: true,
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({
      client, file, playing,
      position: from.currentTime || 0,
      duration: Number.isFinite(from.duration) ? from.duration : null,
      rate: from.playbackRate,
    }),
  }).catch(() => {});
}

for (const event of ['playing', 'pause', 'seeked', 'ratechange', 'ended', 'emptied', 'durationchange']) {
  player.addEventListener(event, report);
  for (const deck of decks) deck.addEventListener(event, report);
}
// Keeps saying so while a song plays, so a closed page is noticed.
for (const audio of [player, ...decks]) audio.addEventListener('timeupdate', (e) => { if (Date.now() - last > 15000) report(e); });
addEventListener('pagehide', () => {
  if (!file) return;
  fetch('/api/playing', {
    method: 'PUT',
    keepalive: true,
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ client, file, playing: false, position: 0 }),
  }).catch(() => {});
});
