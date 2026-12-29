// The videos made on the computer: the ones being made, and the finished ones.
import { linkButton, shareButton } from './feed.js';
import { thanks } from './me.js';
const STAGES = { waiting: 'Waiting its turn', drawing: 'Drawing the video', encoding: 'Putting the sound under it' };

/** Fills `root` with the video library. Call close() on the result when the page is left. */
export function videos({ root, el, guard, call, ask, toast, owner }) {
  let closed = false, timer = 0, shown = null;
  const making = el('div', { class: 'vd-making' });
  const grid = el('ul', { class: 'vd-grid', 'aria-busy': 'true' },
    [1, 2, 3].map(() => el('li', { class: 'ghost', 'aria-hidden': 'true' }, el('i'), el('b'), el('small'))));
  const none = el('div', { class: 'empty', hidden: true }, el('h2', {}, 'No videos yet'), el('p', {}, 'Make one on the Create page and it shows up here.'));
  root.replaceChildren(el('h1', {}, 'Videos'), making, grid, none);

  const get = async (path) => (await call(path)).json();
  const drop = (path) => call(path, { method: 'DELETE' });

  function job(e) {
    const failed = e.stage === 'failed';
    const text = failed ? e.error : `${STAGES[e.stage]}${e.stage === 'drawing' ? ` (${e.percent}%)` : ''}`;
    return el('div', { class: 'vd-job' },
      el('div', {}, el('b', {}, e.title), el('p', {}, text), e.stage === 'waiting' && e.why && el('p', {}, e.why),
        !failed && el('m-progress', { value: e.stage === 'drawing' ? e.percent / 100 : false, 'aria-label': text }),
        e.by && thanks(e.by)),
      el('m-button', { variant: 'text', size: 's', onclick: guard(async () => { await drop(`/api/exports/${e.id}`); await refresh(); }) }, failed ? 'Dismiss' : 'Cancel'));
  }

  function card(v) {
    const source = `/api/videos/${v.id}`;
    const when = new Date(v.made * 1000).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' });
    return el('li', {},
      el('video', { src: source, controls: true, preload: 'metadata', playsinline: true }),
      el('b', {}, v.title),
      el('small', {}, `${{ card: 'Card', wide: 'Karaoke, wide', tall: 'Karaoke, tall' }[v.format] ?? 'Story'}, ${(v.size / 1048576).toFixed(1)} MB, ${when}${v.mine || !v.by ? '' : `, by ${v.by.name}`}`),
      el('div', { class: 'actions' },
        v.mine && shareButton({ el, guard, call, toast, video: v, compact: true }),
        (v.mine || v.linked) && linkButton({ el, guard, call, toast, video: v, compact: true })),
      el('div', { class: 'actions' },
        el('a', { class: 'vd-download', href: `${source}?download=1`, download: '' }, 'Download'),
        owner && el('m-button', { variant: 'text', size: 's', onclick: guard(async () => {
          if (!(await ask('Delete this video?', `“${v.title}” is deleted from the computer for good.`, 'Delete'))) return;
          await drop(source);
          await refresh();
        }) }, 'Delete')));
  }

  async function refresh() {
    clearTimeout(timer);
    try {
      const [jobs, done] = await Promise.all([get('/api/exports'), get('/api/videos')]);
      if (closed) return;
      making.replaceChildren(...jobs.map(job));
      // Redrawn only when the list changes, so a video being watched isn't reset.
      const list = done.map((v) => v.id).join();
      grid.removeAttribute('aria-busy');
      if (list !== shown) {
        // Cards already there are kept as they are.
        const old = new Map([...grid.children].map((li) => [li.dataset.id, li]));
        grid.replaceChildren(...done.map((v) => {
          const li = old.get(v.id) ?? card(v);
          li.dataset.id = v.id;
          return li;
        }));
        shown = list;
      }
      none.hidden = jobs.length + done.length > 0;
    } finally {
      clearTimeout(timer);
      if (!closed) timer = setTimeout(guard(refresh), 1500);
    }
  }
  guard(refresh)();
  return { close() { closed = true; clearTimeout(timer); for (const v of grid.querySelectorAll('video')) v.pause(); } };
}
