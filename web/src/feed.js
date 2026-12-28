// For You, a full screen of one shared video at a time, and the profile pages it leads to.
import favoriteSvg from '@material-symbols/svg-400/rounded/favorite.svg';
import favoriteFillSvg from '@material-symbols/svg-400/rounded/favorite-fill.svg';
import soundSvg from '@material-symbols/svg-400/rounded/volume_up-fill.svg';
import mutedSvg from '@material-symbols/svg-400/rounded/volume_off-fill.svg';
import publicSvg from '@material-symbols/svg-400/rounded/public.svg';
import lockSvg from '@material-symbols/svg-400/rounded/lock.svg';
import playSvg from '@material-symbols/svg-400/rounded/play_arrow-fill.svg';
import backSvg from '@material-symbols/svg-400/rounded/arrow_back.svg';
import linkSvg from '@material-symbols/svg-400/rounded/link.svg';
import linkOffSvg from '@material-symbols/svg-400/rounded/link_off.svg';
import commentSvg from '@material-symbols/svg-400/rounded/comment.svg';
import bellSvg from '@material-symbols/svg-400/rounded/notifications.svg';
import peopleSvg from '@material-symbols/svg-400/rounded/group.svg';
import { avatar, botTag, usedFor } from './me.js';
import { figures, shownSwitch } from './sharing.js';

const [favorite, favoriteFill, sound, muted, shared, only, play, back, talk, bell, group, linked, unlinked] = [favoriteSvg, favoriteFillSvg, soundSvg, mutedSvg, publicSvg, lockSvg, playSvg, backSvg, commentSvg, bellSvg, peopleSvg, linkSvg, linkOffSvg]
  .map((svg) => svg.replace('<svg ', '<svg fill="currentColor" aria-hidden="true" '));

// Kept while the app is open, so sound stays as you last had it.
let quiet = false;

const source = (v) => `/api/videos/${v.id}`;
const cover = (v) => v.song && `/api/songs/${encodeURIComponent(v.song)}/art?small`;

function icon(el, svg, label, onclick, extra = {}) {
  const node = el('button', { class: 'fy-button', 'aria-label': label, title: label, onclick, ...extra });
  node.innerHTML = svg;
  return node;
}

/** The share switch for one of your own videos. `done` gets the video as it is now. */
export function shareButton({ el, guard, call, toast, video, done, compact }) {
  const node = el('button', { class: compact ? 'vd-share' : 'fy-button fy-share', 'aria-pressed': String(video.shared) });
  const draw = () => {
    node.innerHTML = video.shared ? group : only;
    // "Shared" alone reads as open to the world, which only the public link is.
    node.append(el('span', {}, video.shared ? (compact ? 'Shared here' : 'Here') : 'Only you'));
    node.setAttribute('aria-pressed', String(video.shared));
    node.title = video.shared ? 'Everyone signed in here can see it. Press to take it back.' : 'Press to share it with everyone signed in here.';
  };
  draw();
  node.addEventListener('click', guard(async () => {
    Object.assign(video, await (await call(`${source(video)}/shared`, json({ on: !video.shared }))).json());
    draw();
    toast(video.shared ? 'Shared. It is now in For You and on your profile.' : 'Only you see it now.');
    done?.(video);
  }));
  return node;
}

const json = (body) => ({ method: 'PUT', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) });

/** Plain http, as on a home network, has no clipboard to write to, so the older way is kept. */
async function copy(input) {
  try { await navigator.clipboard.writeText(input.value); return true; }
  catch { input.select(); return document.execCommand('copy'); }
}

/** The public link of a video: anyone who has it can watch, with no account. */
export function linkButton({ el, guard, call, toast, video, compact }) {
  const node = el('button', { class: compact ? 'vd-share' : 'fy-button fy-share' });
  const draw = () => {
    node.innerHTML = video.linked ? linked : unlinked;
    node.append(el('span', {}, video.linked ? (compact ? 'Public link on' : 'Public') : (compact ? 'Public link' : 'No link')));
    node.setAttribute('aria-pressed', String(Boolean(video.linked)));
    node.title = video.linked ? 'Anyone with the link can watch this.' : 'Make a link anyone can open, without an account.';
  };
  draw();
  const set = async (on) => {
    const found = await (await call(`${source(video)}/public`, json({ on }))).json();
    video.linked = on;
    draw();
    return found;
  };
  const show = ({ url, local }) => {
    const input = el('input', { class: 'field', readonly: true, value: url, 'aria-label': 'Public link', onfocus: (e) => e.target.select() });
    const dialog = sheet(el, 'Public link',
      el('p', {}, 'Anyone with this link can watch this video, without an account. It opens nothing else.'),
      local && el('p', {}, 'No public address is set on the account page, so this link only works on your own network.'),
      input,
      el('m-button', { slot: 'actions', variant: 'text', onclick: guard(async () => {
        await set(false);
        dialog.close();
        toast('The link no longer works.');
      }) }, 'Turn off'),
      el('m-button', { slot: 'actions', variant: 'filled', onclick: guard(async () => toast((await copy(input)) ? 'Link copied.' : 'Select the link and copy it.')) }, 'Copy'));
  };
  node.addEventListener('click', guard(async () => {
    // The owner sees others' links only to close them.
    if (!video.mine) {
      if (video.linked) { await set(false); toast('The link no longer works.'); node.remove(); }
      return;
    }
    if (video.linked) return show(await set(true));
    const dialog = sheet(el, 'Make a public link?',
      el('p', {}, 'Anyone who has the link can watch this video, with no account. You can turn it off again.'),
      el('m-button', { slot: 'actions', variant: 'filled', onclick: guard(async () => { dialog.close(); show(await set(true)); }) }, 'Make link'));
  }));
  return node;
}

/** A Material sheet that goes when it is closed. */
function sheet(el, headline, ...children) {
  const dialog = el('m-dialog', { headline }, ...children,
    el('m-button', { slot: 'actions', variant: 'text', onclick: () => dialog.close() }, 'Close'));
  dialog.addEventListener('close', () => setTimeout(() => dialog.remove(), 400));
  document.body.append(dialog);
  requestAnimationFrame(() => dialog.show());
  return dialog;
}

const ago = (at) => {
  const s = Math.max(0, Date.now() / 1000 - at);
  return s < 60 ? 'now' : s < 3600 ? `${Math.floor(s / 60)} min` : s < 86400 ? `${Math.floor(s / 3600)} h` : `${Math.floor(s / 86400)} d`;
};

export function followButton({ el, guard, call, person, followed, done }) {
  const node = el('m-button', { size: 's' });
  const draw = () => {
    node.textContent = followed ? 'Following' : 'Follow';
    node.setAttribute('variant', followed ? 'tonal' : 'filled');
    node.setAttribute('aria-pressed', String(followed));
  };
  draw();
  node.addEventListener('click', guard(async () => {
    await call(`/api/people/${encodeURIComponent(person.id)}/follow`, json({ on: !followed }));
    followed = !followed;
    draw();
    done?.(followed);
  }));
  return node;
}

/** Everyone with an account here, to find someone to follow. */
export async function people({ el, guard, call, openProfile }) {
  const all = await (await call('/api/people')).json();
  const dialog = sheet(el, 'People', el('ul', { class: 'so-list' }, all.map((p) => el('li', {},
    el('button', { class: 'so-who', onclick: () => { dialog.close(); openProfile(p.id); } }, avatar(p), el('b', {}, p.me ? `${p.name} (you)` : p.name, botTag(p))),
    !p.me && followButton({ el, guard, call, person: p, followed: p.followed })))));
}

/** Pick someone to send a song to. */
export async function sendSong({ el, guard, call, toast, track }) {
  const others = (await (await call('/api/people')).json()).filter((p) => !p.me && !p.bot);
  const dialog = sheet(el, `Send “${track.title}”`, others.length ? el('ul', { class: 'so-list' }, others.map((p) => el('li', {},
    el('button', { class: 'so-who', onclick: guard(async () => {
      dialog.close();
      await call('/api/social/send', { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ to: p.id, track }) });
      toast(`Sent to ${p.name}.`);
    }) }, avatar(p), el('b', {}, p.name)))))
    : el('p', {}, 'Nobody else has an account here yet.'));
}

const NEWS = { follow: 'followed you', like: 'liked', comment: 'commented on', song: 'sent you' };

async function inbox({ el, call, openProfile, openVideo, playTrack }) {
  const found = await (await call('/api/notifications')).json();
  const row = (n) => el('li', { class: n.read ? false : 'new' }, el('button', { class: 'so-who', onclick: () => {
    dialog.close();
    if (n.video) openVideo(n.video);
    else if (n.track) playTrack(n.track);
    else openProfile(n.by.id);
  } }, avatar(n.by), el('span', {}, el('b', {}, n.by.name), ` ${NEWS[n.kind] ?? ''} ${n.title ?? n.track?.title ?? ''} `, el('small', {}, ago(n.at)))));
  const dialog = sheet(el, 'Notifications', found.items.length ? el('ul', { class: 'so-list' }, found.items.map(row)) : el('p', {}, 'New followers, likes, comments and songs show up here.'));
  if (found.unread) await call('/api/notifications/read', { method: 'POST' });
}

/** The bell, with how many are unread. `app` says how to open what a notification is about. */
export function bellButton({ el, guard, call, openProfile, openVideo, playTrack, className = 'fy-button' }) {
  const node = el('button', { class: `${className} so-bell`, 'aria-label': 'Notifications', title: 'Notifications' });
  node.innerHTML = bell;
  const count = el('b', { hidden: true });
  node.append(count);
  const unread = (n) => { count.hidden = !n; count.textContent = n > 99 ? '99+' : n; node.ariaLabel = n ? `Notifications, ${n} new` : 'Notifications'; };
  const look = () => call('/api/notifications').then((r) => r.json()).then((found) => unread(found.unread)).catch(() => {});
  look();
  const timer = setInterval(() => { if (!node.isConnected) clearInterval(timer); else if (!document.hidden) look(); }, 30000);
  node.addEventListener('click', guard(async () => { unread(0); await inbox({ el, call, openProfile, openVideo, playTrack }); }));
  return node;
}

async function comments({ el, guard, call, video, changed, openProfile }) {
  const path = `${source(video)}/comments`;
  const list = el('ul', { class: 'so-list' });
  const draw = (all) => {
    video.comments = all.length;
    changed();
    list.replaceChildren(...(all.length ? all.map((c) => el('li', {},
      el('button', { class: 'so-face', 'aria-label': `${c.by.name}'s profile`, onclick: () => { dialog.close(); openProfile(c.by.id); } }, avatar(c.by)),
      el('p', {}, el('b', {}, c.by.name), ' ', el('small', {}, ago(c.at)), el('br'), c.text),
      c.can_delete && el('m-button', { variant: 'text', size: 's', onclick: guard(async () => draw(await (await call(`${path}/${c.id}`, { method: 'DELETE' })).json())) }, 'Delete')))
      : [el('li', {}, el('p', {}, 'No comments yet.'))]));
  };
  const input = el('input', { class: 'field', maxlength: '500', placeholder: 'Add a comment', 'aria-label': 'Add a comment' });
  const form = el('form', { class: 'so-form', onsubmit: guard(async (e) => {
    e.preventDefault();
    const text = input.value.trim();
    if (!text) return;
    const all = await (await call(path, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify({ text }) })).json();
    input.value = '';
    draw(all);
    list.lastElementChild?.scrollIntoView({ block: 'nearest' });
  }) }, input, el('m-button', { type: 'submit', size: 's' }, 'Send'));
  const dialog = sheet(el, 'Comments', list, form);
  draw(await (await call(path)).json());
}

/**
 * Fills `root` with videos, one screen each. `load` gives them, `at` is the id to start on.
 * Call close() when the page is left.
 */
export function feed({ root, el, guard, call, toast, load, at, me, openProfile, openCreate, onBack, tab, openTab, openVideo, playTrack, hush }) {
  let closed = false, playing = null;
  const slides = new Map();
  const scroller = el('div', { class: 'fy', tabindex: '0', 'aria-label': 'For You videos' });
  const choose = (name, label) => el('button', { class: 'fy-tab', 'aria-current': tab === name ? 'page' : false, onclick: () => openTab(name) }, label);
  const top = el('div', { class: 'fy-top' },
    onBack ? icon(el, back, 'Back', onBack) : el('nav', { 'aria-label': 'Which videos' }, choose('foryou', 'For You'), choose('following', 'Following')),
    el('div', { class: 'fy-tools' },
      icon(el, group, 'People', guard(() => people({ el, guard, call, openProfile }))),
      bellButton({ el, guard, call, openProfile, openVideo, playTrack }),
      me && el('button', { class: 'fy-person fy-me', 'aria-label': 'Your profile', title: 'Your profile', onclick: () => openProfile(me.id) }, avatar(me))));
  root.replaceChildren(scroller, top);
  scroller.append(el('div', { class: 'fy-note' }, el('m-loading-indicator', { 'aria-label': 'Loading videos' })));

  const speaker = () => { for (const s of slides.values()) { s.speaker.innerHTML = quiet ? muted : sound; s.speaker.ariaLabel = s.speaker.title = quiet ? 'Turn sound on' : 'Turn sound off'; } };

  async function start(slide) {
    const { clip } = slide;
    clip.muted = quiet;
    // Two things at once is noise.
    if (!quiet) hush?.();
    try { await clip.play(); }
    catch (e) {
      // A browser only plays sound by itself once the page has been touched.
      if (e.name !== 'NotAllowedError' || closed || playing !== slide) return;
      quiet = true;
      clip.muted = true;
      speaker();
      clip.play().catch(() => {});
    }
  }

  /** Plays the slide on screen and holds only it and its neighbours, to go easy on a slow link. */
  function show(node) {
    const all = [...slides.values()];
    const i = all.findIndex((s) => s.node === node);
    if (i < 0 || playing === all[i]) return;
    playing?.clip.pause();
    playing = all[i];
    all.forEach((s, j) => {
      if (j === i || j === i + 1 || j === i - 1) {
        s.clip.preload = j === i ? 'auto' : 'metadata';
        if (!s.clip.getAttribute('src')) s.clip.src = source(s.video);
      } else if (s.clip.getAttribute('src')) {
        s.clip.removeAttribute('src');
        s.clip.load();
      }
    });
    playing.clip.currentTime = 0;
    playing.node.classList.remove('held');
    start(playing);
  }
  const watching = new IntersectionObserver((entries) => {
    for (const e of entries) if (e.isIntersecting) show(e.target);
  }, { root: scroller, threshold: 0.6 });

  function slide(video) {
    let counted = false;
    const clip = el('video', { loop: true, playsinline: true, preload: 'none' });
    const mark = el('span', { class: 'fy-held' });
    mark.innerHTML = play;
    const heart = el('button', { class: 'fy-button' });
    const count = el('small', {});
    const liked = () => {
      heart.innerHTML = video.liked ? favoriteFill : favorite;
      heart.setAttribute('aria-pressed', String(video.liked));
      heart.ariaLabel = heart.title = video.liked ? 'Take back your like' : 'Like';
      count.textContent = video.likes;
    };
    liked();
    heart.addEventListener('click', guard(async () => {
      Object.assign(video, await (await call(`${source(video)}/like`, json({ on: !video.liked }))).json());
      liked();
    }));
    const speakerButton = icon(el, quiet ? muted : sound, quiet ? 'Turn sound on' : 'Turn sound off', () => {
      quiet = !quiet;
      clip.muted = quiet;
      if (!quiet) hush?.();
      speaker();
      if (clip.paused) toggle();
    });
    const said = el('small', {}, video.comments);
    const talkButton = icon(el, talk, 'Comments', guard(() => comments({ el, guard, call, video, openProfile, changed: () => { said.textContent = video.comments; } })));
    const node = el('article', { class: 'fy-slide', 'aria-label': video.title },
      cover(video) && el('img', { class: 'fy-back', src: cover(video), alt: '', loading: 'lazy', onerror: (e) => e.target.remove() }),
      clip, mark,
      el('div', { class: 'fy-about' },
        video.by && el('div', { class: 'fy-by' },
          el('button', { class: 'fy-person', onclick: () => openProfile(video.by.id) }, avatar(video.by), el('b', {}, video.mine ? 'You' : video.by.name, botTag(video.by))),
          !video.mine && !video.followed && followButton({ el, guard, call, person: video.by, followed: false })),
        el('p', {}, video.title)),
      el('div', { class: 'fy-side' },
        el('div', {}, heart, count),
        el('div', {}, talkButton, said),
        speakerButton,
        video.mine && shareButton({ el, guard, call, toast, video }),
        video.mine && linkButton({ el, guard, call, toast, video })));
    function toggle() {
      if (clip.paused) start(entry); else clip.pause();
      node.classList.toggle('held', clip.paused);
    }
    clip.addEventListener('click', toggle);
    clip.addEventListener('playing', () => node.classList.remove('held'));
    clip.addEventListener('timeupdate', () => {
      if (counted || clip.currentTime < Math.min(3, (clip.duration || 6) / 2)) return;
      counted = true;
      call(`${source(video)}/seen`, { method: 'POST' }).catch(() => {});
    });
    const entry = { node, clip, video, speaker: speakerButton };
    return entry;
  }

  scroller.addEventListener('keydown', (e) => {
    if (e.target.closest('button') && e.key === ' ') return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') scroller.scrollBy({ top: (e.key === 'ArrowDown' ? 1 : -1) * scroller.clientHeight, behavior: 'smooth' });
    else if (e.key === ' ') playing?.clip.click();
    else return;
    e.preventDefault();
    // The app's own space and arrow keys are for the song player.
    e.stopPropagation();
  });
  // A hidden tab or a locked phone stops the video; coming back carries on.
  const hidden = () => { if (!playing) return; if (document.hidden) playing.clip.pause(); else if (!playing.node.classList.contains('held')) start(playing); };
  document.addEventListener('visibilitychange', hidden);

  guard(async () => {
    let videos;
    try { videos = await load(); }
    catch (e) {
      scroller.replaceChildren(el('div', { class: 'fy-note' }, el('p', {}, e.message)));
      throw e;
    }
    if (closed) return;
    if (!videos.length) {
      scroller.replaceChildren(el('div', { class: 'fy-note' },
        el('h2', {}, 'Nothing here yet'),
        el('p', {}, tab === 'following' ? 'Videos shared by people you follow show up here.' : 'Videos people share show up here, and so do your own.'),
        tab === 'following'
          ? el('m-button', { variant: 'filled', size: 'm', onclick: guard(() => people({ el, guard, call, openProfile })) }, 'Find people')
          : openCreate && el('m-button', { variant: 'filled', size: 'm', onclick: guard(openCreate) }, 'Make a video')));
      return;
    }
    for (const video of videos) slides.set(video.id, slide(video));
    scroller.replaceChildren(...[...slides.values()].map((s) => s.node));
    const first = slides.get(at) ?? slides.values().next().value;
    first.node.scrollIntoView({ block: 'start' });
    show(first.node);
    for (const s of slides.values()) watching.observe(s.node);
    scroller.focus({ preventScroll: true });
  })();

  return {
    pause() {
      if (!playing) return;
      playing.clip.pause();
      playing.node.classList.add('held');
    },
    close() {
      closed = true;
      watching.disconnect();
      document.removeEventListener('visibilitychange', hidden);
      for (const s of slides.values()) { s.clip.pause(); s.clip.removeAttribute('src'); s.clip.load(); }
      root.replaceChildren();
    },
  };
}

/** Fills `root` with someone's profile. `watch(videos, id)` plays theirs, starting on that one. */
export function profile({ root, el, guard, call, toast, id, watch, onBack, playTrack, openProfile }) {
  let closed = false;
  const body = el('div', { class: 'pf' }, el('m-loading-indicator', { 'aria-label': 'Loading the profile' }));
  root.replaceChildren(el('div', { class: 'pf' }, icon(el, back, 'Back', onBack)), body);

  guard(async () => {
    let page;
    try { page = await (await call(`/api/people/${encodeURIComponent(id)}`)).json(); }
    catch (e) {
      body.replaceChildren(el('p', {}, e.message));
      return;
    }
    if (closed) return;
    const { person, videos, me } = page;
    const total = el('p', { class: 'pf-count' });
    const count = () => {
      const open = videos.filter((v) => v.shared).length;
      const n = (many, word) => `${many} ${word}${many === 1 ? '' : 's'}`;
      total.textContent = me ? `${n(open, 'shared video')}, ${videos.length - open} only you, ${n(page.likes, 'like')}` : `${n(open, 'video')}, ${n(page.likes, 'like')}`;
    };
    count();
    const followers = el('p', { class: 'pf-count' });
    let fans = page.followers;
    const follows = () => { followers.textContent = `${fans} ${fans === 1 ? 'follower' : 'followers'}, ${page.following} following`; };
    follows();
    const song = (t) => el('li', {}, el('button', { class: 'so-who', onclick: () => playTrack(t) },
      el('span', { class: 'so-cover' }, t.cover && el('img', { src: t.cover, alt: '', loading: 'lazy', referrerpolicy: 'no-referrer', onerror: (e) => e.target.remove() })),
      el('span', {}, el('b', {}, t.title), el('small', {}, t.artists))));
    const tile = (v) => {
      const open = el('button', { class: 'pf-tile', 'aria-label': `Watch ${v.title}`, onclick: () => watch(videos, v.id) },
        el('span', {}, v.title),
        cover(v) && el('img', { src: cover(v), alt: '', loading: 'lazy', onerror: (e) => e.target.remove() }));
      const mark = el('i', {});
      mark.innerHTML = play;
      open.append(mark);
      return el('li', {}, open, el('b', {}, v.title),
        me && shareButton({ el, guard, call, toast, video: v, done: count, compact: true }));
    };
    body.replaceChildren(...[
      el('header', {}, avatar(person), el('div', {}, el('h1', {}, person.name, botTag(person)),
        person.bot && el('p', { class: 'pf-managed' }, 'Automated system managed by: ',
          el('button', { onclick: () => openProfile(person.bot.manager) }, person.bot.manager_name)),
        person.bot && el('p', { class: 'pf-count' }, `Used for: ${usedFor(person.bot)}`),
        person.about && el('p', {}, person.about), person.invited_by && el('p', {}, `Invited by ${person.invited_by}`), followers, total,
        me ? el('a', { href: '/accounts' }, 'Edit profile')
          : followButton({ el, guard, call, person, followed: page.followed, done: (on) => { fans += on ? 1 : -1; follows(); } }))),
      page.sharing && el('section', { class: 'sh-card' }, el('h2', {}, 'Sharing'), figures(el, page.sharing, me),
        me && shownSwitch({ el, guard, call, toast, sharing: page.sharing })),
      page.playing && el('section', {}, el('h2', {}, 'Playing now'), el('ul', { class: 'so-list' }, song(page.playing))),
      videos.length
        ? el('ul', { class: 'pf-grid' }, videos.map(tile))
        : el('div', { class: 'empty' }, el('h2', {}, me ? 'No videos yet' : 'Nothing shared yet'), me && el('p', {}, 'Make one on the Create page.')),
      page.liked?.length > 0 && el('section', {}, el('h2', {}, 'Liked songs'), el('ul', { class: 'so-list' }, page.liked.slice(0, 100).map(song))),
    ].filter(Boolean));
  })();
  return { close() { closed = true; root.replaceChildren(); } };
}
