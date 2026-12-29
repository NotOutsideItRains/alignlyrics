// Featured artists: who they are, and the star that goes beside their names.

let list = [];

export const featured = () => list;
export const setFeatured = (names) => { list = names; };
export const isFeatured = (name) => list.some((n) => n.toLowerCase() === name.toLowerCase());

/** The names in an artist line, for choosing one of them. */
export const namesIn = (line) => (line ?? '').split(/\s*[,&;/]\s*|\s+(?:x|feat\.?|ft\.?)\s+/i).map((n) => n.trim()).filter(Boolean);

/** A whole name among others, so a name with a comma or "&" of its own still matches. */
const within = (name) => new RegExp(`(?<=^\\s*|[,&;/(]\\s*|\\s(?:x|feat\\.?|ft\\.?)\\s+)${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?=\\s*(?:$|[,&;/)(])|\\s+(?:x|feat\\.?|ft\\.?)\\s)`, 'iu');

export const credits = (line, name) => within(name).test(line ?? '');

/** An artist line with a star after each featured name, as children for an element. */
export function starred(line) {
  if (!line) return [];
  const ends = [...new Set(list.map((name) => within(name).exec(line)).filter(Boolean).map((m) => m.index + m[0].length))].sort((a, b) => a - b);
  const out = [];
  let from = 0;
  for (const end of ends) {
    const star = document.createElement('span');
    Object.assign(star, { className: 'star', title: 'Featured artist', textContent: '★' });
    star.setAttribute('role', 'img');
    star.setAttribute('aria-label', 'featured artist');
    out.push(line.slice(from, end), star);
    from = end;
  }
  out.push(line.slice(from));
  return out;
}
