// The "Material 3 Expressive" look for videos: tonal colours from the cover, large soft shapes,
// a cookie-shaped cover and a wavy bar for how far the song has got. "Liquid Glass", the other
// look, is drawn by maker.js itself.
import { schemeOf } from './colors.js';

export const THEMES = { glass: 'Liquid Glass', m3e: 'Material 3 Expressive' };

/** A round shape with soft scallops, as Material's cookie shapes. */
function cookie(path, x, y, r, waves, depth, turn = 0) {
  for (let i = 0; i <= 180; i++) {
    const a = (i / 180) * Math.PI * 2;
    const out = r * (1 - depth + depth * Math.cos(waves * a));
    path[i ? 'lineTo' : 'moveTo'](x + out * Math.cos(a + turn), y + out * Math.sin(a + turn));
  }
  path.closePath();
}

const coverShape = (path, cover) => cookie(path, cover.x + cover.size / 2, cover.y + cover.size / 2, cover.size / 2, 9, 0.045);

// Where each layout's parts go. The words and the cover keep the places maker.js gives them.
const PARTS = {
  story: {
    card: [160, 440, 760, 1040, 96], block: [184, 1288, 712, 176, 64], wave: [224, 856, 1266],
    shapes: [{ x: 915, y: 300, r: 210, waves: 9, depth: 0.07, role: 'tertiaryContainer', spin: 0.12 }, { x: 150, y: 1660, r: 260, waves: 4, depth: 0.12, role: 'secondaryContainer', spin: -0.09 }],
  },
  card: {
    block: [40, 1344, 1000, 252, 80], wave: [72, 1008, 1326],
    shapes: [{ x: 1040, y: 20, r: 250, waves: 9, depth: 0.07, role: 'tertiaryContainer', spin: 0.12 }],
  },
  tiktok: {
    block: [48, 46, 912, 218, 72], wave: [80, 920, 290],
    shapes: [{ x: 1070, y: 1610, r: 260, waves: 4, depth: 0.12, role: 'secondaryContainer', spin: -0.09 }],
  },
};

/**
 * `base` is what stays still; `below` and `above` draw what moves, under and over it; `ink` is the
 * colour of the words.
 */
export function expressive({ look, format, song, motion, clip, canvas, fitted, font }) {
  const scheme = schemeOf(song.seed);
  const { width, height, cover, title, artist, top } = format;
  const parts = PARTS[look];
  const base = canvas(width, height);
  const ctx = base.getContext('2d');
  const overVideo = motion === 'canvas' || motion === 'video';
  const fill = (colour, alpha, shape) => {
    ctx.globalAlpha = alpha;
    ctx.fillStyle = colour;
    ctx.beginPath();
    shape();
    ctx.fill();
    ctx.globalAlpha = 1;
  };
  if (overVideo) fill(scheme.surface, motion === 'video' ? 0.6 : 0.45, () => ctx.rect(0, 0, width, height));
  if (parts.card) {
    const [x, y, w, h, r] = parts.card;
    fill(scheme.surfaceContainerHigh, overVideo ? 0.82 : 1, () => ctx.roundRect(x, y, w, h, r));
  }
  const [bx, by, bw, bh, br] = parts.block;
  fill(scheme.primaryContainer, 1, () => ctx.roundRect(bx, by, bw, bh, br));

  ctx.save();
  ctx.beginPath();
  coverShape(ctx, cover);
  ctx.clip();
  if (song.image) {
    const side = Math.min(song.image.naturalWidth, song.image.naturalHeight);
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(song.image, (song.image.naturalWidth - side) / 2, (song.image.naturalHeight - side) / 2, side, side, cover.x, cover.y, cover.size, cover.size);
  } else {
    ctx.fillStyle = scheme.primary;
    ctx.fillRect(cover.x, cover.y, cover.size, cover.size);
  }
  ctx.restore();
  if (motion === 'apple') {
    // A hole for the moving cover to show through.
    ctx.save();
    ctx.globalCompositeOperation = 'destination-out';
    fill('#000', 1, () => coverShape(ctx, cover));
    ctx.restore();
  }

  // The brand sits under the artist, or for TikTok along the bottom.
  const room = bx + bw - title.x - 32;
  ctx.textBaseline = 'middle';
  ctx.fillStyle = scheme.onPrimaryContainer;
  font(ctx, 800, title.size);
  const named = fitted(ctx, song.title, room - (song.explicit ? 60 : 0));
  const level = song.artist ? title.y : cover.y + cover.size / 2;
  ctx.fillText(named, title.x, level);
  const after = title.x + ctx.measureText(named).width + 16;
  font(ctx, 500, artist.size);
  ctx.globalAlpha = 0.8;
  ctx.fillText(fitted(ctx, song.artist, room), title.x, artist.y);
  ctx.globalAlpha = 1;
  if (song.explicit) {
    fill(scheme.onPrimaryContainer, 0.75, () => ctx.roundRect(after, level - 17, 34, 34, 10));
    ctx.fillStyle = scheme.primaryContainer;
    font(ctx, 800, 24);
    ctx.fillText('E', after + 10, level + 2);
  }
  if (song.mark) {
    const [x, y] = top ? [cover.x, 1558] : look === 'card' ? [title.x, 1520] : [title.x, 1412];
    const w = 232, h = 46;
    fill(scheme.primary, 1, () => ctx.roundRect(x - 2, y, w, h, h / 2));
    // The logo is white, so it is tinted to read on the pill.
    const tinted = canvas(30, 30);
    const t = tinted.getContext('2d');
    t.drawImage(song.mark, 0, 0, 30, 30);
    t.globalCompositeOperation = 'source-in';
    t.fillStyle = scheme.onPrimary;
    t.fillRect(0, 0, 30, 30);
    ctx.drawImage(tinted, x + 14, y + 8);
    ctx.fillStyle = scheme.onPrimary;
    font(ctx, 800, 28);
    ctx.fillText('AlignLyrics', x + 54, y + h / 2 + 1);
  }

  return {
    base,
    ink: { lit: scheme.primary, plain: scheme.onSurface },
    below(to, t) {
      if (overVideo) return;
      to.fillStyle = scheme.surface;
      to.beginPath();
      to.rect(0, 0, width, height);
      // Left open where a moving cover is put under the picture.
      if (motion === 'apple') coverShape(to, cover);
      to.fill('evenodd');
      for (const shape of parts.shapes) {
        to.fillStyle = scheme[shape.role];
        to.beginPath();
        cookie(to, shape.x, shape.y, shape.r, shape.waves, shape.depth, t * shape.spin);
        to.fill();
      }
    },
    above(to, t) {
      const [from, end, y] = parts.wave;
      const done = from + (end - from) * Math.min(1, Math.max(0, (t - clip.from) / (clip.to - clip.from)));
      to.save();
      to.lineWidth = 12;
      to.lineCap = 'round';
      to.lineJoin = 'round';
      to.strokeStyle = scheme.primary;
      to.beginPath();
      for (let x = from; x < done; x += 4) to[x === from ? 'moveTo' : 'lineTo'](x, y + 8 * Math.sin((x / 56 - t * 1.6) * Math.PI * 2));
      to.stroke();
      // The part still to come is a flat track, a small gap after the wave.
      if (done + 24 < end) {
        to.strokeStyle = scheme.secondaryContainer;
        to.beginPath();
        to.moveTo(done + 24, y);
        to.lineTo(end, y);
        to.stroke();
      }
      to.restore();
    },
  };
}
