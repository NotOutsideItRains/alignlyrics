// Computer time lent and used, shown like a torrent's upload and download.
import publicSvg from '@material-symbols/svg-400/rounded/public.svg';
import lockSvg from '@material-symbols/svg-400/rounded/lock.svg';

const [shown, only] = [publicSvg, lockSvg].map((svg) => svg.replace('<svg ', '<svg fill="currentColor" aria-hidden="true" '));

export function time(seconds) {
  if (seconds < 60) return `${Math.round(seconds)} s`;
  const minutes = Math.round(seconds / 60);
  return minutes < 60 ? `${minutes} min` : `${Math.floor(minutes / 60)} h ${minutes % 60} min`;
}

/** Lent over used. With nothing used yet it has no end, as on a torrent tracker. */
export const ratio = ({ lent, used }) => (used > 0 ? (lent / used).toFixed(2) : lent > 0 ? '∞' : '–');

const jobs = (n) => `${n} ${n === 1 ? 'job' : 'jobs'}`;

/** The ratio and what it is made of. `mine` says it to the account itself. */
export function figures(el, sharing, mine) {
  return el('dl', { class: 'sh-figures' },
    el('div', { class: 'sh-ratio' }, el('dt', {}, 'Ratio'), el('dd', {}, ratio(sharing))),
    el('div', {}, el('dt', {}, 'Lent'), el('dd', {}, time(sharing.lent)), el('small', {}, `${jobs(sharing.lent_jobs)} for others`)),
    el('div', {}, el('dt', {}, 'Used'), el('dd', {}, time(sharing.used)), el('small', {}, `${jobs(sharing.used_jobs)} for ${mine ? 'you' : 'them'}`)));
}

/** The switch between showing it on your profile and keeping it to yourself. */
export function shownSwitch({ el, guard, call, toast, sharing }) {
  const node = el('button', { class: 'sh-switch', type: 'button' });
  const draw = () => {
    node.innerHTML = sharing.public ? shown : only;
    node.append(el('span', {}, sharing.public ? 'Public' : 'Only you'));
    node.setAttribute('aria-pressed', String(sharing.public));
    node.title = sharing.public ? 'Shown on your profile, and on the public leaderboard anyone can see. Press to hide it.' : 'Press to show it on your profile and the public leaderboard.';
  };
  draw();
  node.addEventListener('click', guard(async () => {
    const on = !sharing.public;
    await call('/api/account/sharing', { method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ public: on }) });
    sharing.public = on;
    draw();
    toast(on ? 'Your ratio is now on your profile.' : 'Only you see your ratio now.');
  }));
  return node;
}
