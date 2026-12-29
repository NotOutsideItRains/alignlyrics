// Sign-in, the first accounts, your profile, and the admin's page. Text is never parsed as HTML.
import 'material/elements/css/button';
import 'material/elements/css/ripple';
import 'material/elements/css/snackbar';
import { defineButton, defineSnackbar } from 'material/elements';
import logoSvg from './logo.svg';
import { colorFrom } from './colors.js';
import { avatar, balance, botTag, keepSettingsApart, USES, usedFor } from './me.js';

defineButton();
defineSnackbar();
// The logo's plum, in light or dark.
colorFrom('');
document.documentElement.dataset.themeMode = document.documentElement.dataset.themeMode;

const page = document.getElementById('page');

function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value);
    else node.setAttribute(name, value === true ? '' : value);
  }
  node.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return node;
}

function toast(message) {
  document.querySelector('m-snackbar')?.remove();
  const bar = el('m-snackbar', { message });
  document.body.append(bar);
  requestAnimationFrame(() => bar.show());
}

async function call(path, method = 'GET', body) {
  const json = body !== undefined && !(body instanceof Blob);
  let response;
  try {
    response = await fetch(path, { method, body: json ? JSON.stringify(body) : body, headers: json ? { 'Content-Type': 'application/json' } : {} });
  } catch {
    throw new Error("AlignLyrics isn't running. Start it again, then reload this page.");
  }
  // An HTML page here is an error page from something in between, such as Cloudflare.
  const page = response.headers.get('content-type')?.includes('text/html');
  if (!response.ok) throw new Error((!page && await response.text()) || `Request failed (${response.status})`);
  return response;
}

const field = (label, props = {}) => {
  const input = el('input', { class: 'field', ...props });
  return Object.assign(el('label', {}, el('span', {}, label), input), { input });
};
const username = (label = 'Username', props = {}) => field(label, { autocomplete: 'username', autocapitalize: 'none', spellcheck: 'false', required: true, maxlength: 32, ...props });
const password = (label, autocomplete = 'new-password') =>
  field(label, { type: 'password', autocomplete, required: true, minlength: autocomplete === 'new-password' ? 8 : undefined });

/** A form whose button runs `work`, showing what went wrong. */
function form(label, work, ...children) {
  const button = el('m-button', { size: 'm', type: 'submit' }, label);
  const node = el('form', {}, ...children, el('div', { class: 'actions' }, button));
  node.addEventListener('submit', async (e) => {
    e.preventDefault();
    if (node.dataset.busy) return;
    node.dataset.busy = '1';
    try { await work(node); } catch (error) { toast(error.message); }
    delete node.dataset.busy;
  });
  // The component's own button is not one of the form's, so it asks the form itself.
  button.addEventListener('click', (e) => { e.preventDefault(); node.requestSubmit(); });
  node.append(el('button', { type: 'submit', hidden: true, tabindex: -1 }));
  return node;
}

const action = (label, work, variant = 'tonal') =>
  el('m-button', { variant, size: 's', onclick: async () => { try { await work(); } catch (e) { toast(e.message); } } }, label);

const card = (...children) => el('section', { class: 'card' }, ...children);
const heading = (title, ...lines) => {
  const logo = el('span', { class: 'logo' });
  logo.innerHTML = logoSvg;
  return el('header', {}, logo, el('div', {}, el('h1', {}, title), ...lines));
};

/** Whether this page comes from the helper on this PC. */
let helper = false;

async function start() {
  helper = await fetch('/api/helper').then((r) => r.ok).catch(() => false);
  const now = await (await call('/api/account/session')).json();
  page.removeAttribute('aria-busy');
  if (!now.set_up) setUp(now);
  else if (!now.me && asked('invite')) await join(asked('invite'));
  else if (!now.me) signIn();
  else {
    const said = await useLink(now.me);
    if (said) return (await start()), toast(said);
    if (now.me.role === 'admin') await admin(now.me);
    else profile(now.me, now.prices, now);
  }
}

/* ---------- Invite and credit links ---------- */

const asked = (kind) => location.pathname.match(new RegExp(`^/${kind === 'invite' ? 'join' : kind}/([0-9a-f]+)$`))?.[1];
const spent = () => history.replaceState(null, '', '/accounts');

/** Acts on the link a signed-in person opened, giving what to tell them. */
async function useLink(me) {
  const credits = asked('credits');
  const invite = asked('invite');
  if (!credits && !invite) return null;
  spent();
  if (invite) return `That invite is for someone new. You're signed in as ${me.name}.`;
  try {
    const { added } = await (await call('/api/account/redeem', 'POST', { code: credits })).json();
    return `${added} credits added.`;
  } catch (e) { return e.message; }
}

async function join(code) {
  let by;
  try {
    ({ by } = await (await call('/api/account/invite', 'POST', { code })).json());
  } catch (e) {
    spent();
    signIn();
    return toast(e.message);
  }
  const mine = { username: username('Username'), name: field('Display name', { maxlength: 40, autocomplete: 'name' }), password: password('Password') };
  page.replaceChildren(heading('Join AlignLyrics', el('p', {}, `${by} invited you. Passwords need 8 characters or more.`)),
    card(form('Create my account', async () => {
      await call('/api/account/join', 'POST', { code, username: mine.username.input.value, name: mine.name.input.value, password: mine.password.input.value });
      spent();
      await enter();
    }, mine.username, mine.name, mine.password,
    el('p', { class: 'hint' }, 'By creating an account you accept the ', el('a', { href: '/terms', target: '_blank' }, 'terms of use'),
      ' and ', el('a', { href: '/privacy', target: '_blank' }, 'privacy policy'), ', and confirm you meet the minimum age in them.'))));
  mine.username.input.focus();
}

/** A link to hand to someone. `page` is this server's address for other people, when it differs. */
function linkRow(kind, code, page) {
  const address = `${page || location.origin}/${kind}/${code}`;
  const box = el('input', { class: 'field', readonly: true, value: address, 'aria-label': 'Link', onfocus: (e) => e.target.select() });
  // The clipboard's own way needs https, which a home network doesn't have.
  return el('div', { class: 'link' }, box, action('Copy', async () => {
    box.select();
    if (!document.execCommand('copy')) throw new Error('Select the link and copy it.');
    toast('Link copied.');
  }));
}

const reach = 'It only opens for people who can reach this server.';

/** Your invites, filled in once they arrive. */
function invites() {
  const body = el('div', {});
  const draw = async () => {
    const mine = await (await call('/api/account/invites')).json();
    body.replaceChildren(
      el('p', {}, `You can invite ${mine.most} people each month. ${mine.left} left this month.`),
      ...mine.invites.map((i) => (i.used_by
        ? el('p', { class: 'hint' }, `${i.used_by} joined with your invite.`)
        : el('div', {}, linkRow('join', i.code, mine.page),
          el('div', { class: 'row' }, el('small', {}, `For one person, until ${new Date(i.until * 1000).toLocaleDateString()}.`),
            action('Cancel', async () => { await call(`/api/account/invites/${i.code}`, 'DELETE'); await draw(); }, 'text'))))),
      el('div', { class: 'row' }, mine.left > 0 && action('New invite link', async () => { await call('/api/account/invites', 'POST'); await draw(); })),
      el('p', { class: 'hint' }, reach));
  };
  draw().catch((e) => toast(e.message));
  return card(el('h2', {}, 'Invite people'), body);
}

/** The admin's credit links. */
function creditLinks() {
  const body = el('div', {});
  const credits = field('Credits each', { type: 'number', min: 1, step: 1, value: 50, required: true });
  const uses = field('How many people can use it', { type: 'number', min: 1, step: 1, value: 1, required: true });
  const draw = async () => {
    const all = await (await call('/api/admin/links')).json();
    body.replaceChildren(...all.links.map((l) => el('div', {}, linkRow('credits', l.code, all.page),
      el('div', { class: 'row' }, el('small', {}, `${l.credits} credits, used by ${l.used_by.length} of ${l.uses}.`),
        action('Remove', async () => { await call(`/api/admin/links/${l.code}`, 'DELETE'); await draw(); }, 'text')))));
  };
  draw().catch((e) => toast(e.message));
  return card(el('h2', {}, 'Credit links'),
    el('p', {}, `Anyone signed in who opens one gets the credits, once each. ${reach}`),
    body,
    form('Make a link', async () => {
      await call('/api/admin/links', 'POST', { credits: Math.trunc(Number(credits.input.value) || 0), uses: Math.trunc(Number(uses.input.value) || 0) });
      await draw();
    }, credits, uses));
}

/** The name, what it is used for and its description, as typed for a bot. */
function botFields(bot) {
  const name = field('Display name', { maxlength: 40, value: bot?.name, autocomplete: 'off' });
  const about = field('Description (optional)', { maxlength: 300, value: bot?.about, autocomplete: 'off' });
  const boxes = Object.entries(USES).map(([use, label]) => {
    const box = el('input', { type: 'checkbox', value: use, checked: bot?.bot.uses.includes(use) });
    return { box, row: el('label', { class: 'check' }, box, label) };
  });
  const uses = el('fieldset', { class: 'uses' }, el('legend', {}, "What it's used for. Its key opens only this."), boxes.map((b) => b.row));
  return {
    nodes: [name, about, uses],
    read: () => ({ name: name.input.value, about: about.input.value, uses: boxes.filter((b) => b.box.checked).map((b) => b.box.value) }),
  };
}

/** Your bots. A new key is shown once, above the list. */
function bots() {
  const key = el('div', { class: 'key', 'aria-live': 'polite' });
  const body = el('div', {});
  const show = (name, value) => {
    const box = el('input', { class: 'field', readonly: true, value, 'aria-label': `Key of ${name}`, onfocus: (e) => e.target.select() });
    key.replaceChildren(el('p', { class: 'warn' }, `The key of ${name}. Copy it now: it isn't shown again.`),
      el('div', { class: 'link' }, box, action('Copy', async () => {
        box.select();
        if (!document.execCommand('copy')) throw new Error('Select the key and copy it.');
        toast('Key copied.');
      })));
    box.focus();
  };
  const one = (bot) => {
    const at = `/api/account/bots/${bot.id}`;
    const fields = botFields(bot);
    const file = el('input', { type: 'file', accept: 'image/*', hidden: true });
    file.addEventListener('change', async () => {
      const [chosen] = file.files;
      if (!chosen) return;
      try {
        await call(`${at}/picture`, 'PUT', await squared(chosen));
        await draw();
      } catch (e) { toast(e.message); }
    });
    return el('details', { class: 'person', 'data-id': bot.id },
      el('summary', {}, avatar(bot),
        el('div', {}, el('b', {}, bot.name, botTag(bot)), el('small', {}, `@${bot.username}, ${usedFor(bot.bot)}`)),
        el('span', { class: 'chip' }, balance(bot))),
      !bot.keyed && el('p', { class: 'warn' }, "It has no key that works. Make a new one."),
      form('Save bot', async () => {
        await call(at, 'PUT', fields.read());
        await draw();
        toast('Bot saved.');
      }, ...fields.nodes),
      file,
      el('div', { class: 'row' },
        action('Picture', async () => file.click()),
        action('New key', async () => {
          if (!confirm(`Make a new key for ${bot.name}? The old one stops working, and its computers are removed.`)) return;
          const made = await (await call(`${at}/key`, 'POST')).json();
          await draw();
          show(bot.name, made.key);
        }),
        action('Remove bot', async () => {
          if (!confirm(`Remove ${bot.name}? Its key, computers, credits, videos and everything it posted go with it. This can't be undone.`)) return;
          await call(at, 'DELETE');
          key.replaceChildren();
          await draw();
        }, 'text')));
  };
  const create = () => {
    const user = username('Bot username', { autocomplete: 'off' });
    const fields = botFields();
    return el('details', { class: 'person' }, el('summary', {}, el('b', {}, 'New bot')),
      form('Create bot', async () => {
        const wanted = { username: user.input.value, ...fields.read() };
        const made = await (await call('/api/account/bots', 'POST', wanted)).json();
        await draw();
        show(wanted.name || wanted.username, made.key);
      }, user, ...fields.nodes));
  };
  const draw = async () => {
    const mine = await (await call('/api/account/bots')).json();
    const open = new Set([...body.querySelectorAll('details[open]')].map((d) => d.dataset.id));
    body.replaceChildren(...[...mine.bots.map((bot) => {
      const node = one(bot);
      node.open = open.has(bot.id);
      return node;
    }), mine.bots.length < mine.most ? create() : el('p', { class: 'hint' }, `You have ${mine.most} bots, which is the most.`)]);
  };
  draw().catch((e) => toast(e.message));
  return card(el('h2', {}, 'Bots'),
    el('p', {}, 'Automated accounts that you answer for, run only through the API. Each has its own credits, which the admin gives, and its profile says you manage it.'),
    key, body);
}

/** After signing in, straight to the app, or to the admin's page. */
async function enter() {
  const { me } = await (await call('/api/account/session')).json();
  if (!me) throw new Error("The browser didn't keep the sign-in. Allow cookies for this page.");
  // A link that was waiting for the sign-in is used on this page.
  if (me.role === 'admin' || asked('credits')) return start();
  keepSettingsApart(me.id);
  location.replace('/');
}

function setUp(now) {
  if (!now.here && !now.setup_code) {
    return page.replaceChildren(heading('Set up accounts'),
      card(el('p', {}, 'AlignLyrics has no accounts yet. Open it on the computer it runs on and set them up there, then sign in here.'),
        el('div', { class: 'actions' }, action('Check again', start))));
  }
  const admin = { username: username('Admin username', { value: 'admin', autocomplete: 'off' }), password: password('Admin password') };
  const mine = { username: username('Your username'), name: field('Display name', { maxlength: 40, autocomplete: 'name' }), password: password('Your password') };
  const code = now.here ? null : field('Setup code', { autocomplete: 'off', required: true });
  page.replaceChildren(heading('Set up accounts', el('p', {}, 'Two accounts to start with. Passwords need 8 characters or more.')),
    card(form('Create both', async () => {
      await call('/api/account/setup', 'POST', {
        admin: { username: admin.username.input.value, password: admin.password.input.value },
        owner: { username: mine.username.input.value, name: mine.name.input.value, password: mine.password.input.value },
        code: code?.input.value,
      });
      await enter();
    },
    code && el('p', {}, 'Type the code AlignLyrics printed when it started on the server.'), code,
    el('h2', {}, 'Your account'), el('p', {}, 'For your music and lyrics. Your library, keys and settings stay with it, and its credits are unlimited.'),
    mine.username, mine.name, mine.password,
    el('h2', {}, 'Admin account'), el('p', {}, 'Only for adding people, giving credits and resetting passwords.'),
    admin.username, admin.password)));
}

function signIn() {
  const name = username();
  const secret = password('Password', 'current-password');
  page.replaceChildren(...[heading('Sign in'),
    asked('credits') && card(el('p', {}, 'Sign in to get your credits.')),
    card(form('Sign in', async () => {
      await call('/api/account/login', 'POST', { username: name.input.value, password: secret.input.value });
      await enter();
    }, name, secret),
    el('p', { class: 'hint' }, 'Forgot your password? The admin can set a new one.'))].filter(Boolean));
  name.input.focus();
}

const signOut = () => action('Sign out', async () => {
  await call('/api/account/logout', 'POST');
  location.replace('/accounts');
}, 'text');

/** A picture cut square and made small, as a JPEG. */
async function squared(file) {
  const image = await createImageBitmap(file).catch(() => { throw new Error("That file isn't a picture the browser can read."); });
  const side = Math.min(image.width, image.height);
  const canvas = Object.assign(document.createElement('canvas'), { width: 320, height: 320 });
  canvas.getContext('2d').drawImage(image, (image.width - side) / 2, (image.height - side) / 2, side, side, 0, 0, 320, 320);
  return new Promise((done) => canvas.toBlob(done, 'image/jpeg', 0.88));
}

function profileCards(me) {
  const name = field('Display name', { maxlength: 40, value: me.name, autocomplete: 'name' });
  const about = field('About you', { maxlength: 160, value: me.about, autocomplete: 'off' });
  const file = el('input', { type: 'file', accept: 'image/*', hidden: true });
  file.addEventListener('change', async () => {
    const [chosen] = file.files;
    if (!chosen) return;
    try {
      await call('/api/account/picture', 'PUT', await squared(chosen));
      await start();
    } catch (e) { toast(e.message); }
  });
  const old = password('Current password', 'current-password');
  const next = password('New password');
  return [
    card(el('h2', {}, 'Profile'),
      el('div', { class: 'who' }, avatar(me), el('div', {}, el('b', {}, me.name), el('small', {}, `@${me.username}`), me.invited_by && el('small', {}, `Invited by ${me.invited_by}`))),
      el('div', { class: 'row' }, action(me.picture ? 'Change picture' : 'Add a picture', async () => file.click()),
        me.picture && action('Remove picture', async () => { await call('/api/account/picture', 'DELETE'); await start(); }, 'text')),
      file,
      form('Save profile', async () => {
        await call('/api/account/profile', 'PUT', { name: name.input.value, about: about.input.value });
        await start();
        toast('Profile saved.');
      }, name, about)),
    card(el('h2', {}, 'Password'),
      form('Change password', async (node) => {
        await call('/api/account/password', 'PUT', { old: old.input.value, new: next.input.value });
        node.reset();
        toast('Password changed. Other devices are signed out.');
      }, el('input', { class: 'offscreen', autocomplete: 'username', value: me.username, tabindex: -1, 'aria-hidden': 'true', readonly: true }), old, next)),
  ];
}

/** The owner's: where the page is reached from the internet. */
function publicAddress(current, tunnel) {
  const url = field('Public address', { value: current ?? '', placeholder: 'https://music.example.com', autocapitalize: 'none', spellcheck: 'false' });
  const from = field('Tunnel on another machine', { value: tunnel ?? '', placeholder: '192.168.0.20', autocapitalize: 'none', spellcheck: 'false' });
  return card(el('h2', {}, 'Public address'),
    el('p', {}, 'If you put AlignLyrics behind a tunnel such as cloudflared, type the address people open. Invite and credit links use it. Empty means home network only.'),
    el('p', { class: 'hint' }, 'If cloudflared runs on a different machine at home, type that machine\u2019s IP, so each visitor counts separately. Only do this for a machine you control. Leave it empty when the tunnel runs next to AlignLyrics.'),
    form('Save address', async () => {
      await call('/api/account/public', 'PUT', { url: url.input.value, tunnel: from.input.value });
      await start();
      toast('Address saved.');
    }, url, from));
}

/** The owner's: who the terms and privacy pages say to write to, and how old members must be. */
function legalPages() {
  const contact = field('Contact address', { maxlength: 200, placeholder: 'contact@example.com', autocapitalize: 'none', spellcheck: 'false', disabled: true });
  const age = field('Youngest age', { type: 'number', min: 13, max: 21, required: true, disabled: true });
  call('/api/account/legal').then((r) => r.json()).then((s) => {
    contact.input.value = s.contact;
    age.input.value = s.age;
    contact.input.disabled = age.input.disabled = false;
  }).catch((e) => toast(e.message));
  return card(el('h2', {}, 'Terms and privacy'),
    el('p', {}, 'Both pages are open to anyone and show this contact. Use an address you are happy to make public.'),
    form('Save', async () => {
      if (contact.input.disabled) throw new Error('Still loading. Try again in a moment.');
      await call('/api/account/legal', 'PUT', { contact: contact.input.value, age: Number(age.input.value) });
      toast('Saved.');
    }, contact, age),
    el('div', { class: 'row' }, el('a', { href: '/terms' }, 'Terms'), el('a', { href: '/privacy' }, 'Privacy')));
}

/** The owner's switch for the page and API anyone can see. */
function publicPage() {
  const box = el('input', { type: 'checkbox', disabled: true });
  call('/api/account/public-page').then((r) => r.json()).then((s) => { box.checked = s.on; box.disabled = false; }).catch((e) => toast(e.message));
  box.addEventListener('change', async () => {
    try {
      await call('/api/account/public-page', 'PUT', { on: box.checked });
      toast('Saved.');
    } catch (e) {
      box.checked = !box.checked;
      toast(e.message);
    }
  });
  return card(el('h2', {}, 'Public page'),
    el('p', {}, 'Anyone who can open this server sees what it is, your song titles with their marks, totals, and the ratios people chose to show. No music or lyrics.'),
    el('label', { class: 'check' }, box, el('span', {}, 'Show the public page and API')),
    el('a', { href: '/about' }, 'Open it'));
}

/** The owner's switch for AI work on the server. */
function processing(on) {
  const box = el('input', { type: 'checkbox' });
  box.checked = on;
  box.addEventListener('change', async () => {
    try {
      await call('/api/account/processing', 'PUT', { server: box.checked });
      toast('Saved.');
    } catch (e) { box.checked = !box.checked; toast(e.message); }
  });
  return card(el('h2', {}, 'Processing'),
    el('label', { class: 'check' }, box, 'Time lyrics and separate vocals on the server'),
    el('p', { class: 'hint' }, 'Off, that work waits for someone lending their PC, or is done on the member\'s own PC. Videos are still made on the server.'));
}

/** One of the account's computers, with its switches. `here` marks the one the page is on. */
function computer(pc, here, auto, again) {
  const name = el('input', { type: 'text', class: 'field', 'aria-label': 'Name', value: pc.name, maxlength: 40 });
  const on = el('input', { type: 'checkbox', checked: pc.on });
  const specs = el('input', { type: 'checkbox', checked: pc.specs });
  const tasks = el('select', { class: 'field', 'aria-label': 'Jobs at once' },
    el('option', { value: 0 }, here && auto ? `Auto (${auto} now)` : 'Auto'),
    [1, 2, 3, 4, 5, 6, 7, 8].map((n) => el('option', { value: n }, String(n))));
  tasks.value = pc.tasks;
  const send = async () => {
    try {
      await call(`/api/computers/${pc.id}`, 'PUT', { name: name.value, on: on.checked, specs: specs.checked, tasks: Number(tasks.value) });
    } catch (e) { toast(e.message); }
    again();
  };
  for (const input of [name, on, specs, tasks]) input.addEventListener('change', send);
  const state = [
    here && 'This PC.',
    pc.online ? (pc.on ? `Lending, ${pc.working} ${pc.working === 1 ? 'job' : 'jobs'} running.` : 'Helper running, not lending.')
      : 'The helper isn\'t running there.',
    pc.video === false && 'It can\'t draw videos: that takes Chrome, Chromium or Edge, and ffmpeg with libx264.',
    pc.seconds && `The benchmark's sample took ${Math.round(pc.seconds)} seconds.`,
  ].filter(Boolean).join(' ');
  return el('div', { class: 'computer' },
    el('label', {}, el('span', {}, 'Name'), name),
    el('p', { class: 'hint' }, state),
    el('label', { class: 'check' }, on, 'Lend it'),
    el('label', { class: 'check' }, specs, 'Show its hardware (processor, graphics card, memory, system version)'),
    el('label', {}, el('span', {}, 'Jobs at once'), tasks),
    el('div', { class: 'row' }, action('Remove', async () => {
      if (!confirm(`Remove "${pc.name}"? It stops lending and its helper is signed out.`)) return;
      await call(`/api/computers/${pc.id}`, 'DELETE');
      // Removing the PC the page is on ends this sign-in too.
      if (here) location.reload();
      else again();
    })));
}

/** The account's computers, to lend from anywhere. Each is set up through the helper on it. */
function computers(prices) {
  const list = el('div', {});
  const own = el('div', {});
  const status = el('p', { class: 'hint', 'aria-live': 'polite' });
  const old = el('p', { class: 'warn', role: 'alert', hidden: true });
  let shown = '';
  let told = false;
  let waiting;
  const setUp = () => {
    const name = el('input', { type: 'text', class: 'field', maxlength: 40, placeholder: 'Desktop, laptop\u2026' });
    return el('div', {},
      el('p', {}, "This PC isn't set up for lending from this account."),
      el('label', {}, el('span', {}, 'Name this PC'), name),
      el('div', { class: 'row' }, action('Set up this PC', async () => {
        await call('/api/helper/lend/setup', 'POST', { name: name.value.trim() || `Computer ${list.childElementCount + 1}` });
        again();
      })));
  };
  const draw = async () => {
    const { computers: all, outdated } = await (await call('/api/computers')).json();
    const local = helper ? await (await call('/api/helper/lend')).json() : null;
    // A helper from before computers were set up says nothing about which one it is.
    const stale = local !== null && !('id' in local);
    old.hidden = !stale && !outdated;
    old.textContent = stale
      ? "This helper is out of date, so this PC isn't lending. Close it, download the helper again below, then set this PC up here."
      : "A computer of yours is running an old helper, so it isn't lending. On that computer, close the helper, download it again and set it up on its account page.";
    const here = all.find((pc) => pc.id === local?.id);
    if (here && !told) {
      told = true;
      await call(`/api/computers/${here.id}/here`, 'POST');
    }
    // Nothing is rebuilt under someone typing or choosing.
    const busy = list.contains(document.activeElement) && document.activeElement.matches('input[type=text], select')
      || own.contains(document.activeElement) && document.activeElement.matches('input[type=text]');
    const next = JSON.stringify([all, local?.id, local?.auto]);
    if (next !== shown && !busy) {
      shown = next;
      list.replaceChildren(...all.map((pc) => computer(pc, pc === here, local?.auto, again)));
      if (!all.length && !helper) list.replaceChildren(el('p', { class: 'hint' }, 'None yet. To add one, run the helper on it and set it up on its account page.'));
      own.replaceChildren(...!helper ? [] : stale ? [ownPc()] : !here ? [setUp()] : [
        el('div', { class: 'row' }, action('Run benchmark on this PC', async () => {
          await call('/api/helper/benchmark', 'POST');
          again();
        })),
        el('p', { class: 'hint' }, 'The benchmark loads this PC with a built-in sound, not a song. Auto runs one job until it has run.')]);
    }
    status.textContent = local?.note ?? (local?.measuring ? `Benchmark: ${local.measuring}. This takes a few minutes.` : '');
  };
  const again = async () => {
    clearTimeout(waiting);
    try { await draw(); } catch { /* Asked again shortly. */ }
    clearTimeout(waiting);
    if (list.isConnected) waiting = setTimeout(again, 4000);
  };
  requestAnimationFrame(again);
  return card(el('h2', {}, 'Lend your computers'),
    el('p', {}, `While a computer is lending, it does other people's timing, karaoke and lyrics video jobs, and you get ${prices.reward} credits for each. Their song, lyrics and cover are there only while it works. Videos need Chrome, Chromium or Edge. They see your name and picture, not what you call the computer.`),
    old, own, list, status);
}

function profile(me, prices, now) {
  keepSettingsApart(me.id);
  page.replaceChildren(...[heading('Your account'),
    el('div', { class: 'row top-row' }, el('m-button', { size: 'm', onclick: () => location.assign('/') }, 'Back to the music'), signOut()),
    card(el('h2', {}, 'Credits'),
      el('p', { class: 'balance' }, balance(me)),
      el('p', {}, `Timing a song's lyrics costs ${prices.sync}, a karaoke track ${prices.karaoke} and a lyrics video ${prices.video}. Listening is free, and credits come back when a job fails.`),
      me.credits !== null && el('p', { class: 'hint' }, 'Ask the admin for more.')),
    computers(prices),
    !helper && ownPc(),
    invites(),
    bots(),
    me.owner && publicAddress(now.public, now.tunnel),
    me.owner && publicPage(),
    me.owner && legalPages(),
    me.owner && processing(now.server_ai),
    ...profileCards(me)].filter(Boolean));
}

const SYSTEMS = {
  windows: {
    name: 'Windows',
    open: 'Download it, extract the zip and open alignlyrics-helper. Windows may warn about a new program: pick More info, then Run anyway.',
    ffmpeg: 'winget install ffmpeg',
  },
  linux: {
    name: 'Linux',
    open: 'Download it, extract the zip, and in a terminal in that folder run: chmod +x alignlyrics-helper && ./alignlyrics-helper',
    ffmpeg: 'sudo apt install ffmpeg',
  },
};

/** The helper download, offered for this computer's system first. Filled in once the server says which it has. */
function ownPc() {
  const body = el('div', {});
  const mine = /Windows/.test(navigator.userAgent) ? 'windows' : /Linux/.test(navigator.userAgent) && !/Android/.test(navigator.userAgent) ? 'linux' : null;
  const draw = async () => {
    const there = await (await call('/api/helper/programs')).json();
    there.sort((a) => (a === mine ? -1 : 1));
    const first = SYSTEMS[there.includes(mine) ? mine : there[0]];
    if (!first) return body.replaceChildren(el('p', { class: 'hint' }, "This server doesn't have the helper to download yet."));
    body.replaceChildren(
      el('ol', {}, el('li', {}, first.open),
        el('li', {}, 'Type the address you use for AlignLyrics when it asks, with https:// if it has that.'),
        el('li', {}, 'Sign in on the page it opens, then time a song and pick This PC.')),
      el('p', { class: 'hint' }, `It also needs ffmpeg (run "${first.ffmpeg}"). The first sync downloads about 850 MB of models.`),
      el('div', { class: 'actions' }, ...there.map((os) => el('m-button', {
        variant: 'tonal', size: 's',
        onclick: () => el('a', { href: `/api/helper/program?os=${os}`, download: 'alignlyrics-helper.zip' }).click(),
      }, `Download for ${SYSTEMS[os].name}`))));
  };
  draw().catch((e) => body.replaceChildren(el('p', { class: 'hint' }, e.message)));
  return card(el('h2', {}, 'Sync on your own PC'),
    el('p', {}, "The helper app syncs songs on your own computer instead of the server. It's free, and what it syncs stays on that computer."),
    body);
}

/** One person, as the admin sees them. */
function person(account) {
  const amount = field('Credits to add', { type: 'number', step: 1, value: 50, inputmode: 'numeric' });
  const secret = password('New password');
  secret.input.required = false;
  const change = async (body, said) => {
    await call(`/api/admin/accounts/${account.id}`, 'PUT', body);
    await start();
    toast(said);
  };
  const counted = account.credits !== null;
  const kind = account.bot ? `bot managed by ${account.bot.manager_name}` : account.role === 'admin' ? 'admin' : account.owner ? 'owner of this computer' : 'member';
  return el('details', { class: 'person', 'data-id': account.id },
    el('summary', {}, avatar(account),
      el('div', {}, el('b', {}, account.name, botTag(account)), el('small', {}, `@${account.username}, ${kind}`)),
      el('span', { class: 'chip' }, account.role === 'admin' ? 'Admin' : balance(account))),
    account.bot && el('p', { class: 'hint' }, `Used for: ${usedFor(account.bot)}`),
    account.about && el('p', {}, account.about),
    account.invited_by && el('p', { class: 'hint' }, `Invited by ${account.invited_by}`),
    account.role === 'user' && [
      counted && form('Add', () => {
        const add = Math.trunc(Number(amount.input.value));
        if (!add) throw new Error('Type how many credits. A minus takes them away.');
        return change({ add }, 'Credits changed.');
      }, amount),
      el('div', { class: 'row' }, action(counted ? 'Make unlimited' : 'Count credits', () => change({ unlimited: counted }, 'Saved.'))),
    ],
    !account.bot && form('Set password', async () => {
      if (!secret.input.value) throw new Error('Type the new password first.');
      await change({ password: secret.input.value }, 'Password set.');
    }, secret),
    !account.owner && account.role === 'user' && el('div', { class: 'row' }, action('Remove account', async () => {
      if (!confirm(`Remove ${account.name}'s account? This also deletes their videos and public links, comments, likes, follows, saved keys and cookies, lent computers and bots. It can't be undone. Songs, lyrics and fixes they added stay, without their name.`)) return;
      await call(`/api/admin/accounts/${account.id}`, 'DELETE');
      await start();
    }, 'text')));
}

async function admin(me) {
  const { accounts, prices } = await (await call('/api/admin/accounts')).json();
  const open = new Set([...page.querySelectorAll('details.person[open]')].map((d) => d.dataset.id));
  const added = { username: username('Username', { autocomplete: 'off' }), name: field('Display name', { maxlength: 40, autocomplete: 'off' }),
    password: password('Password'), credits: field('Credits', { type: 'number', min: 0, step: 1, value: 100 }) };
  const unlimited = el('input', { type: 'checkbox' });
  const price = Object.fromEntries([['sync', 'Timing a song'], ['karaoke', 'Karaoke track'], ['video', 'Lyrics video'], ['welcome', 'Credits an invited person starts with'], ['reward', 'Earned for a job on a lent PC'], ['storage', 'Megabytes of songs a member may add']]
    .map(([key, label]) => [key, field(label, { type: 'number', min: 0, step: 1, value: prices[key], required: true })]));
  page.replaceChildren(heading('Accounts', el('p', {}, `Signed in as ${me.name}. This account only manages accounts.`)),
    el('div', { class: 'row top-row' }, signOut()),
    card(el('h2', {}, 'People'), accounts.map((account) => {
      const node = person(account);
      node.open = open.has(account.id);
      return node;
    })),
    card(el('h2', {}, 'Add a member'), form('Create account', async () => {
      await call('/api/admin/accounts', 'POST', {
        username: added.username.input.value, name: added.name.input.value, password: added.password.input.value,
        credits: unlimited.checked ? null : Math.max(0, Math.trunc(Number(added.credits.input.value) || 0)),
      });
      await start();
      toast('Account created.');
    }, added.username, added.name, added.password, added.credits, el('label', { class: 'check' }, unlimited, 'Unlimited credits'))),
    card(el('h2', {}, 'What work costs'), form('Save prices', async () => {
      await call('/api/admin/prices', 'PUT', Object.fromEntries(Object.entries(price).map(([key, box]) => [key, Math.max(0, Math.trunc(Number(box.input.value) || 0))])));
      toast('Prices saved.');
    }, price.sync, price.karaoke, price.video, price.welcome, price.reward, price.storage)),
    creditLinks(),
    ...profileCards(me).slice(1));
}

const go = () => start().catch((e) => { page.removeAttribute('aria-busy'); page.replaceChildren(card(el('p', {}, e.message))); });
go();
