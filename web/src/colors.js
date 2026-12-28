// Material 3 colours: the logo's plum, or those of the open song's album cover.
import { argbFromRgb, Hct, hexFromArgb, QuantizerCelebi, SchemeContent, SchemeMonochrome, SchemeTonalSpot, SchemeVibrant, Score } from '@material/material-color-utilities';

const ROLES = [
  'primary', 'on-primary', 'primary-container', 'on-primary-container', 'inverse-primary',
  'primary-fixed', 'primary-fixed-dim', 'on-primary-fixed', 'on-primary-fixed-variant',
  'secondary', 'on-secondary', 'secondary-container', 'on-secondary-container',
  'secondary-fixed', 'secondary-fixed-dim', 'on-secondary-fixed', 'on-secondary-fixed-variant',
  'tertiary', 'on-tertiary', 'tertiary-container', 'on-tertiary-container',
  'tertiary-fixed', 'tertiary-fixed-dim', 'on-tertiary-fixed', 'on-tertiary-fixed-variant',
  'surface', 'on-surface', 'surface-variant', 'on-surface-variant', 'surface-dim', 'surface-bright', 'surface-tint',
  'surface-container-lowest', 'surface-container-low', 'surface-container', 'surface-container-high',
  'surface-container-highest', 'inverse-surface', 'inverse-on-surface', 'outline', 'outline-variant',
];

/** The colour that stands for a picture, or null for a black-and-white one. */
export async function seedOf(source) {
  const image = new Image();
  image.src = source;
  await image.decode();
  const canvas = document.createElement('canvas');
  canvas.width = canvas.height = 96;
  const context = canvas.getContext('2d', { willReadFrequently: true });
  context.drawImage(image, 0, 0, 96, 96);
  const { data } = context.getImageData(0, 0, 96, 96);
  const pixels = [];
  for (let i = 0; i < data.length; i += 4)
    if (data[i + 3] === 255) pixels.push(argbFromRgb(data[i], data[i + 1], data[i + 2]));
  return Score.score(QuantizerCelebi.quantize(pixels, 128), { fallbackColorARGB: 0 })[0] || null;
}

// The plum behind the logo.
const BRAND = 0xff7a536a;

/** The colour roles, as hex, for a dark theme from a seed: a cover's colour, null for black and white, or none. */
export function schemeOf(seed, dark = true) {
  const scheme = seed === null ? new SchemeMonochrome(Hct.fromInt(0xff808080), dark, 0)
    // Stronger colour than the app's own pages take: a video is meant to be looked at.
    : new SchemeVibrant(Hct.fromInt(seed ?? BRAND), dark, 0);
  return Object.fromEntries(ROLES.map((role) => role.replace(/-(\w)/g, (_, c) => c.toUpperCase()))
    .filter((name) => scheme[name] !== undefined).map((name) => [name, hexFromArgb(scheme[name])]));
}

let wanted = null, seed;

/** Progress bars and sliders are drawn on a canvas, and only look at the colours again when the theme is set. */
function repaint() {
  const root = document.documentElement;
  root.dataset.theme = root.dataset.theme;
}

function apply() {
  const root = document.documentElement;
  const dark = root.dataset.themeMode === 'dark';
  const scheme = seed === undefined ? new SchemeTonalSpot(Hct.fromInt(BRAND), dark, 0)
    : seed === null ? new SchemeMonochrome(Hct.fromInt(0xff808080), dark, 0)
    : new SchemeContent(Hct.fromInt(seed), dark, 0);
  for (const role of ROLES) {
    const argb = scheme[role.replace(/-(\w)/g, (_, c) => c.toUpperCase())];
    if (argb !== undefined) root.style.setProperty(`--mtrl-sys-color-${role}`, hexFromArgb(argb));
  }
  repaint();
}

/** Colours the app after the picture at `source`, which this server must serve. Null goes back to the logo's. */
export async function colorFrom(source) {
  if (source === wanted) return;
  wanted = source;
  let found;
  // A cover that can't be read leaves the logo's colours.
  if (source) found = await seedOf(source).catch(() => undefined);
  if (source !== wanted) return;
  seed = found;
  apply();
}

// Light and dark each get their own colours.
new MutationObserver(apply).observe(document.documentElement, { attributeFilter: ['data-theme-mode'] });
