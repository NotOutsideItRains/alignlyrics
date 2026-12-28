// A small card for a karaoke job that is queued or on someone's lent PC, while the page carries on.
import { thanks, waiting } from './me.js';

/** `job` is the address that tells how it stands, and that takes it back when deleted. */
export function waitCard({ el, call, job: about }) {
  let box = null, shown = '';
  const remove = () => { box?.remove(); box = null; shown = ''; };
  return {
    remove,
    show(job) {
      const queued = job.stage === 'waiting';
      // The page's own waiting screen says the same, so one of them is enough.
      if ((!queued && !job.by) || document.querySelector('#stage .following')) return remove();
      const now = JSON.stringify([queued, job.by]);
      if (now === shown) return;
      remove();
      shown = now;
      box = el('div', { class: 'floating', role: 'status' }, ...(queued
        ? [el('span', {}, waiting(job)), el('m-button', { variant: 'text', size: 's', onclick: () => call(about, { method: 'DELETE' }) }, 'Cancel')]
        : [thanks(job.by)]));
      document.body.append(box);
    },
  };
}
