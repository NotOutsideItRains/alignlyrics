// The signed-in account, as both players and the account page show it.

export const initial = (who) => [...(who.name || who.username)][0]?.toUpperCase() ?? '?';

/** Their picture, or the first letter of their name. */
export function avatar(who) {
  const box = document.createElement('span');
  box.className = 'avatar';
  box.textContent = initial(who);
  if (who.picture) {
    const image = document.createElement('img');
    image.src = who.picture;
    image.alt = '';
    image.onerror = () => image.remove();
    box.append(image);
  }
  return box;
}

export const balance = (who) => (who.credits === null ? 'Unlimited credits' : `${who.credits} ${who.credits === 1 ? 'credit' : 'credits'}`);

/** Each account keeps its own queue, recent songs and choices on a shared browser. */
export function keepSettingsApart(id) {
  const who = localStorage.getItem('al-who') ?? 'owner';
  if (who !== id) {
    // Light or dark, and which side was open, belong to the screen.
    const own = (key) => /^(alignlyrics|tuneplayer)-/.test(key) && key !== 'alignlyrics-mode';
    try {
      for (const key of Object.keys(localStorage).filter(own)) {
        localStorage.setItem(`acct:${who}:${key}`, localStorage.getItem(key));
        localStorage.removeItem(key);
      }
      for (const key of Object.keys(localStorage).filter((k) => k.startsWith(`acct:${id}:`))) {
        localStorage.setItem(key.slice(`acct:${id}:`.length), localStorage.getItem(key));
        localStorage.removeItem(key);
      }
    } catch { /* A full store only means the choices start over. */ }
  }
  localStorage.setItem('al-who', id);
}

/** The label beside a bot's name, or nothing for a person. */
export function botTag(who) {
  if (!who.bot) return '';
  const tag = document.createElement('em');
  tag.className = 'bot-tag';
  tag.textContent = 'BOT';
  return tag;
}

/** What a bot can be made for, and how each is said. */
export const USES = {
  read: 'Read the library and lyrics',
  add: 'Add songs and lyrics',
  sync: 'Time lyrics',
  karaoke: 'Make karaoke tracks',
  video: 'Make lyrics videos',
  compute: 'Share computers',
};

export const usedFor = (bot) => bot.uses.map((u) => USES[u] ?? u).join(', ');

/** Said while someone else's PC does the job: who, and what it has when they chose to show that. */
export function thanks(by) {
  const box = document.createElement('div');
  box.className = 'thanks';
  const words = document.createElement('div');
  const line = (tag, text) => words.append(Object.assign(document.createElement(tag), { textContent: text }));
  // Their profile opens in a new tab, so what is playing or being timed here carries on.
  const name = by.id
    ? Object.assign(document.createElement('a'), { href: `#u=${encodeURIComponent(by.id)}`, target: '_blank', textContent: by.name })
    : by.name;
  const said = document.createElement('b');
  said.append('Thanks to ', name, ' for giving us hardware!', botTag(by));
  words.append(said);
  const specs = by.specs && [by.specs.cpu, by.specs.gpu, by.specs.memory && `${by.specs.memory} memory`, by.specs.os].filter(Boolean);
  for (const spec of specs || []) line('small', spec);
  box.append(avatar(by), words);
  return box;
}

export const waiting = (job) => (job.server ? 'Waiting for its turn' : 'Waiting for someone to lend their PC');
