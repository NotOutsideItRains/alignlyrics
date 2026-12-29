// The video maker: part of a song's lyrics as a Story or a Card, saved as a picture or a video.
import { only, stage, stepper } from './stage.js';
import { fromTtml } from './editor.js';
import { seedOf } from './colors.js';
import { THEMES, expressive } from './themes.js';
import { LANGUAGES, listsFor, mask, maskTtml, swears } from './censor.js';
import { cleanSound, familyOn, soundChoice, spansOf } from './family.js';
import { STARRED, placeStickers, sticker, useStickers, writtenAs } from './stickers.js';
import { askKaraokeVideo, karaokeLines } from './record.js';
import logoSvg from './logo.svg';

const FPS = 30, LONGEST = 90;
const FADE_IN = 0.35, FADE_OUT = 0.6;
// Times a second the light moves along a word: smooth enough, at half the pictures to draw and send.
const WIPE = 30; // one step for every frame of the video
const FONT = "'Flex', system-ui, sans-serif";

const FORMATS = {
  story: {
    label: 'Story', width: 1080, height: 1920,
    card: { x: 160, y: 440, w: 760, h: 1040, r: 44, footer: 1272 },
    text: { x: 212, w: 660, top: 488, bottom: 1248, size: 58, gap: 32 },
    cover: { x: 212, y: 1312, size: 128, r: 14 },
    title: { x: 368, y: 1343, size: 35, max: 512 },
    artist: { y: 1387, size: 34, alpha: 0.9 },
  },
  card: {
    label: 'Card', width: 1080, height: 1632,
    text: { x: 74, w: 940, top: 200, bottom: 1310, size: 92, gap: 54 },
    cover: { x: 72, y: 1376, size: 160, r: 18 },
    title: { x: 268, y: 1434, size: 48, max: 740 },
    artist: { y: 1494, size: 40, alpha: 0.6 },
  },
  // Card laid out for TikTok: the song at the top, and the words clear of the buttons down the right side.
  tiktok: {
    label: 'Card', width: 1080, height: 1632, top: true,
    text: { x: 80, w: 840, top: 310, bottom: 1540, size: 88, gap: 54 },
    cover: { x: 80, y: 80, size: 150, r: 18 },
    title: { x: 260, y: 132, size: 46, max: 640 },
    artist: { y: 188, size: 38, alpha: 0.65 },
  },
};

/** A soft square of the cover's colours, large enough to turn behind the whole frame. */
function glowOf(cover) {
  const few = canvasOf(5, 5), soft = canvasOf(480, 480);
  const small = few.getContext('2d');
  if (cover) {
    const side = Math.min(cover.naturalWidth, cover.naturalHeight);
    small.drawImage(cover, (cover.naturalWidth - side) / 2, (cover.naturalHeight - side) / 2, side, side, 0, 0, 5, 5);
  } else {
    ['#5d4152', '#8a5a74', '#3c2a40', '#6d4b68', '#4a3350'].forEach((colour, i) => { small.fillStyle = colour; small.fillRect((i * 2) % 5, i, 3, 2); });
  }
  const ctx = soft.getContext('2d');
  ctx.imageSmoothingQuality = 'high';
  ctx.drawImage(few, 0, 0, 480, 480);
  return soft;
}

/** The slowly moving background at `t` seconds: two copies of the colours turning against each other. */
function drawGlow(ctx, glow, width, height, t) {
  const side = Math.ceil(Math.hypot(width, height)) + 200;
  const layer = (turn, alpha, dx, dy) => {
    ctx.save();
    ctx.globalAlpha = alpha;
    ctx.translate(width / 2 + dx, height / 2 + dy);
    ctx.rotate(turn);
    ctx.drawImage(glow, -side / 2, -side / 2, side, side);
    ctx.restore();
  };
  layer(t * 0.16, 1, 0, 0);
  layer(2 - t * 0.23, 0.5, 90 * Math.sin(t * 0.31), 90 * Math.cos(t * 0.27));
  ctx.fillStyle = 'rgba(16,10,18,.3)';
  ctx.fillRect(0, 0, width, height);
}

/** Everything under the lyrics at `t` seconds: the moving picture or colours, then what stays still. */
function behind(ctx, format, base, under, glow, t, deco) {
  ctx.clearRect(0, 0, format.width, format.height);
  deco?.below(ctx, t);
  if (glow) drawGlow(ctx, glow, format.width, format.height, t);
  if (under?.video.videoWidth) {
    const [x, y, w, h] = under.at, { video } = under;
    const scale = Math.max(w / video.videoWidth, h / video.videoHeight);
    ctx.drawImage(video, (video.videoWidth - w / scale) / 2, (video.videoHeight - h / scale) / 2, w / scale, h / scale, x, y, w, h);
  }
  ctx.drawImage(base, 0, 0);
  deco?.above(ctx, t);
}

const clamp = (v, low = 0, high = 1) => Math.min(high, Math.max(low, v));
const ease = (p) => p * p * (3 - 2 * p);

/** Lines with their times, from the TTML the player shows. */
function linesOf(text, said) {
  const model = fromTtml(text);
  if (!model) throw new Error("This TTML can't be read.");
  const join = (words) => words.map((w) => w.text + (w.space ? ' ' : '')).join('').trim();
  // Where each word sits in the text as joined, so the light can follow it.
  const parts = (words) => {
    let at = 0;
    return words.map((w) => {
      const from = at;
      at += w.text.length + (w.space ? 1 : 0);
      return { from, to: from + w.text.length, begin: w.begin, end: w.end };
    }).filter((p) => Number.isFinite(p.begin) && Number.isFinite(p.end));
  };
  // A line-timed file has its time shared out evenly among the words; lighting those one by one would be made up.
  const even = (words) => words.length > 1 && words.every((w, i) =>
    Math.abs(w.end - w.begin - (words[0].end - words[0].begin)) < 1e-6 && (!i || Math.abs(w.begin - words[i - 1].end) < 1e-6));
  return model.lines.map((line, n) => {
    const all = [...line.words, ...line.back].filter((w) => Number.isFinite(w.begin) && Number.isFinite(w.end));
    if (!all.length) return null;
    const main = join(line.words), back = join(line.back).replace(/^\(|\)$/g, '');
    const timed = !even(line.words);
    // Brackets taken off the front of the backing vocals move its words back by one.
    const shift = join(line.back).startsWith('(') ? 1 : 0;
    const backing = parts(line.back).map((p) => ({ ...p, from: Math.max(0, p.from - shift), to: p.to - shift }));
    return {
      parts: timed ? (main ? parts(line.words) : backing) : [],
      // The bracket added back in front of the backing row.
      backParts: timed && main && back ? backing.map((p) => ({ ...p, from: p.from + 1, to: p.to + 1 })) : [],
      text: main || back,
      // A line that is the same in both languages is not said twice.
      said: said?.[n] && said[n].toLowerCase() !== (main || back).toLowerCase() ? said[n] : '',
      back: main && back ? `(${back})` : '',
      begin: Math.min(...all.map((w) => w.begin)),
      end: Math.max(...all.map((w) => w.end)),
    };
  }).filter(Boolean).sort((a, b) => a.begin - b.begin);
}

function picture(source) {
  const image = new Image();
  image.src = source;
  return image.decode().then(() => image);
}

/** The logo in white. */
function logo() {
  const svg = logoSvg.replace('<svg ', '<svg width="256" height="256" ').replaceAll('currentColor', '#fff').replace('fill="#fff"', 'fill="#fff" color="#fff"');
  return picture(`data:image/svg+xml,${encodeURIComponent(svg)}`);
}

function rounded(ctx, x, y, w, h, r) {
  ctx.beginPath();
  ctx.roundRect(x, y, w, h, r);
}

function canvasOf(width, height) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  return canvas;
}

/** The cover smeared into soft patches of its own colours, dark enough for white words. */
function backdrop(ctx, cover, width, height) {
  if (cover) {
    const side = Math.min(cover.naturalWidth, cover.naturalHeight);
    const tiny = canvasOf(4, 6), soft = canvasOf(64, 96);
    const t = tiny.getContext('2d');
    t.drawImage(cover, (cover.naturalWidth - side) / 2, (cover.naturalHeight - side) / 2, side, side, 0, 0, 4, 6);
    const s = soft.getContext('2d');
    s.imageSmoothingQuality = 'high';
    s.drawImage(tiny, 0, 0, 64, 96);
    ctx.imageSmoothingQuality = 'high';
    // Drawn a little large, so the flat rim of the smear falls outside.
    ctx.drawImage(soft, -width * 0.12, -height * 0.08, width * 1.24, height * 1.16);
    const { data } = s.getImageData(0, 0, 64, 96);
    let light = 0;
    for (let i = 0; i < data.length; i += 4) light += 0.2126 * data[i] + 0.7152 * data[i + 1] + 0.0722 * data[i + 2];
    light /= (data.length / 4) * 255;
    ctx.fillStyle = `rgba(20, 16, 14, ${clamp(1 - 0.34 / Math.max(light, 0.01), 0.22, 0.65)})`;
  } else {
    ctx.fillStyle = '#5d4152';
  }
  ctx.fillRect(0, 0, width, height);
}

/** `text`, cut short with an ellipsis if it is wider than `max`. */
function fitted(ctx, text, max) {
  if (ctx.measureText(text).width <= max) return text;
  const letters = [...text];
  while (letters.length && ctx.measureText(`${letters.join('')}…`).width > max) letters.pop();
  return `${letters.join('').trimEnd()}…`;
}

function wrap(ctx, text, max) {
  const rows = [];
  let row = '';
  for (const word of text.split(/\s+/)) {
    const next = row ? `${row} ${word}` : word;
    if (ctx.measureText(next).width <= max) { row = next; continue; }
    if (row) rows.push(row);
    row = word;
    // A word wider than the whole line, as in languages written without spaces.
    while (ctx.measureText(row).width > max) {
      const letters = [...row];
      // Halved down to the longest that fits, as a word can be thousands of letters.
      let n = 1, most = letters.length - 1;
      while (n < most) {
        const half = Math.ceil((n + most) / 2);
        if (ctx.measureText(letters.slice(0, half).join('')).width > max) most = half - 1;
        else n = half;
      }
      rows.push(letters.slice(0, n).join(''));
      row = letters.slice(n).join('');
    }
  }
  if (row) rows.push(row);
  return rows;
}

const font = (ctx, weight, size) => {
  ctx.font = `${weight} ${size}px ${FONT}`;
  if ('letterSpacing' in ctx) ctx.letterSpacing = `${weight >= 800 ? -size * 0.018 : 0}px`;
};

/** Where each line goes at one text size. */
function arrange(ctx, lines, area, scale) {
  const size = area.size * scale, step = size * 1.26, gap = area.gap * scale, small = size * 0.66;
  let y = 0;
  const placed = lines.map((line) => {
    font(ctx, 850, size);
    const rowsOf = (whole, parts) => {
      let from = 0;
      return wrap(ctx, whole, area.w).map((text) => {
        const at = Math.max(from, whole.indexOf(text, from));
        from = at + text.length;
        return { text, at, parts };
      });
    };
    const rows = rowsOf(line.text, line.parts).map((row, i) => ({ ...row, size, y: i * step }));
    let height = rows.length * step;
    if (line.back) {
      font(ctx, 800, small);
      for (const row of rowsOf(line.back, line.backParts)) {
        rows.push({ ...row, size: small, y: height });
        height += small * 1.3;
      }
    }
    if (line.said) {
      const under = size * 0.58;
      font(ctx, 700, under);
      for (const row of rowsOf(line.said, [])) {
        rows.push({ ...row, size: under, y: height + under * 0.2, said: true });
        height += under * 1.28;
      }
      height += under * 0.2;
    }
    const here = { rows, y, height };
    y += height + gap;
    return here;
  });
  return { placed, total: y - gap };
}

/**
 * The largest text that shows every line at once. A video may scroll instead of shrinking far;
 * a picture cannot, so null means too many lines.
 */
function layout(ctx, lines, area, moving) {
  const room = area.bottom - area.top;
  for (let scale = 1; scale >= (moving ? 0.82 : 0.5); scale -= 0.02) {
    const made = arrange(ctx, lines, area, scale);
    if (made.total <= room) return made;
  }
  return moving ? arrange(ctx, lines, area, 0.9) : null;
}

/** What is on screen at `t` seconds into the song. */
function stateAt(lines, made, area, t) {
  let active = 0;
  while (active + 1 < lines.length && lines[active + 1].begin <= t) active++;
  const since = active ? t - lines[active].begin : Infinity;
  const step = (length) => Math.round(clamp(since / length) * length * FPS) / (length * FPS);
  const room = area.bottom - area.top;
  const scroll = (i) => clamp(made.placed[i].y - room * 0.3, 0, Math.max(0, made.total - room));
  const moved = ease(clamp(since / FADE_OUT));
  const from = scroll(Math.max(0, active - 1));
  // The moment the words are lit up to. It only moves while one is being sung, so silences add no pictures.
  const near = [lines[active - 1], lines[active]].filter(Boolean).flatMap((l) => [...l.parts, ...l.backParts]);
  const sung = near.some((p) => t > p.begin && t < p.end) ? Math.round(t * WIPE) / WIPE
    : Math.max(0, ...near.map((p) => p.end).filter((end) => end <= t));
  return { sung, active, fadeIn: ease(step(FADE_IN)), fadeOut: ease(step(FADE_OUT)), scroll: Math.round(from + (scroll(active) - from) * moved) };
}

/** Everything that stays still: the background, the card, the song and the brand. */
function still(format, song, moving, motion) {
  const { width, height, card, cover, title, artist } = format;
  const canvas = canvasOf(width, height);
  const ctx = canvas.getContext('2d');
  // A Canvas fills the frame under everything; an animated cover sits where the still one would.
  if (motion === 'canvas' || motion === 'video') {
    ctx.fillStyle = `rgba(0,0,0,${motion === 'video' ? 0.55 : 0.4})`;
    ctx.fillRect(0, 0, width, height);
  } else if (!format.top) backdrop(ctx, song.image, width, height); // Laid out for TikTok, the colours behind move.

  if (card) {
    // Bitchord's picture is frosted glass with a lighter foot; its video is smoked glass.
    ctx.save();
    ctx.shadowColor = 'rgba(0,0,0,.22)';
    ctx.shadowBlur = 40;
    rounded(ctx, card.x, card.y, card.w, card.h, card.r);
    ctx.fillStyle = moving ? 'rgba(0,0,0,.17)' : 'rgba(255,255,255,.06)';
    ctx.fill();
    ctx.restore();
    rounded(ctx, card.x, card.y, card.w, card.h, card.r);
    ctx.save();
    ctx.clip();
    if (!moving) {
      ctx.fillStyle = 'rgba(255,255,255,.08)';
      ctx.fillRect(card.x, card.footer, card.w, card.y + card.h - card.footer);
    }
    ctx.restore();
    if (!moving) {
      rounded(ctx, card.x, card.y, card.w, card.h, card.r);
      ctx.strokeStyle = 'rgba(255,255,255,.1)';
      ctx.lineWidth = 3;
      ctx.stroke();
    }
  }

  ctx.save();
  rounded(ctx, cover.x, cover.y, cover.size, cover.size, cover.r);
  ctx.clip();
  if (song.image) {
    const side = Math.min(song.image.naturalWidth, song.image.naturalHeight);
    ctx.imageSmoothingQuality = 'high';
    ctx.drawImage(song.image, (song.image.naturalWidth - side) / 2, (song.image.naturalHeight - side) / 2, side, side, cover.x, cover.y, cover.size, cover.size);
  } else {
    ctx.fillStyle = 'rgba(255,255,255,.14)';
    ctx.fillRect(cover.x, cover.y, cover.size, cover.size);
  }
  ctx.restore();
  if (motion === 'apple') {
    // A hole for the moving cover to show through.
    ctx.save();
    ctx.globalCompositeOperation = 'destination-out';
    rounded(ctx, cover.x, cover.y, cover.size, cover.size, cover.r);
    ctx.fill();
    ctx.restore();
  }

  ctx.textBaseline = 'middle';
  ctx.fillStyle = '#fff';
  font(ctx, 650, title.size);
  // Without an artist the title sits level with the middle of the cover.
  ctx.fillText(fitted(ctx, song.title, title.max), title.x, song.artist ? title.y : cover.y + cover.size / 2);
  font(ctx, 450, artist.size);
  ctx.globalAlpha = artist.alpha;
  ctx.fillText(fitted(ctx, song.artist, title.max), title.x, artist.y);
  ctx.globalAlpha = 1;
  if (format.top && song.explicit) {
    font(ctx, 650, title.size);
    const x = title.x + ctx.measureText(fitted(ctx, song.title, title.max)).width + 16;
    const y = (song.artist ? title.y : cover.y + cover.size / 2) - 17;
    ctx.globalAlpha = 0.6;
    rounded(ctx, x, y, 34, 34, 7);
    ctx.fill();
    ctx.globalAlpha = 1;
    ctx.fillStyle = '#2a1a2a';
    font(ctx, 800, 24);
    ctx.fillText('E', x + 10, y + 19);
    ctx.fillStyle = '#fff';
  }

  if (song.mark && format.top) {
    // Bottom left, away from the buttons.
    ctx.globalAlpha = 0.62;
    ctx.drawImage(song.mark, cover.x, 1567, 34, 34);
    font(ctx, 700, 30);
    ctx.fillText('AlignLyrics', cover.x + 44, 1586);
    ctx.globalAlpha = 1;
  } else if (song.mark) {
    ctx.globalAlpha = card ? 0.62 : 0.92;
    if (card) {
      // Under the artist.
      ctx.drawImage(song.mark, title.x - 2, 1412, 34, 34);
      font(ctx, 700, 30);
      ctx.fillText('AlignLyrics', title.x + 42, 1431);
    } else {
      // Top right.
      font(ctx, 750, 44);
      const x = 1008 - ctx.measureText('AlignLyrics').width;
      ctx.fillText('AlignLyrics', x, 117);
      ctx.drawImage(song.mark, x - 74, 84, 58, 58);
    }
    ctx.globalAlpha = 1;
  }
  return canvas;
}

/** How far along a row the singing has got, in pixels. */
function lightTo(ctx, row, t) {
  const width = (end) => ctx.measureText(row.text.slice(0, Math.max(0, Math.min(row.text.length, end - row.at)))).width;
  let x = 0;
  for (const p of row.parts) {
    if (t <= p.begin || p.to <= row.at) continue;
    const done = t >= p.end ? 1 : (t - p.begin) / (p.end - p.begin);
    x = Math.max(x, width(p.from) + (width(p.to) - width(p.from)) * done);
  }
  return x;
}

/** Draws one moment. With no `state` every line is lit, as in a saved picture. */
function paint(ctx, format, base, made, state, under, glow, t = 0, deco) {
  const { text: area, card } = format;
  behind(ctx, format, base, under, glow, t, deco);
  const ink = deco?.ink ?? { lit: '#fff', plain: '#fff' };
  ctx.save();
  ctx.beginPath();
  ctx.rect(0, area.top - 24, format.width, area.bottom - area.top + 36);
  ctx.clip();
  ctx.textBaseline = 'middle';
  ctx.fillStyle = ink.plain;
  const room = area.bottom - area.top;
  made.placed.forEach((line, i) => {
    const y = area.top + line.y - (state?.scroll ?? 0);
    if (y + line.height < area.top - 40 || y > area.bottom + 40) return;
    let alpha = 1, lit = 0;
    if (state) {
      const away = Math.abs(i - state.active);
      // In a Story, lines fade further the further they are from the one being sung.
      const idle = card ? clamp(0.19 - away * 0.035, 0.05, 1) : 0.13;
      if (i === state.active) lit = state.fadeIn;
      else if (i === state.active - 1) lit = 1 - state.fadeOut;
      // Over a moving background, and on a theme's flat dark, the faint lines need more to be seen at all.
      const dim = deco || (under && under.at[2] === format.width) ? idle + 0.14 : idle;
      alpha = dim + (1 - dim) * lit;
      // Lines scrolled partly out of the space fade away.
      const out = Math.max(area.top - y, y + line.height - (area.top + room), 0);
      alpha *= clamp(1 - out / 60);
    }
    ctx.globalAlpha = alpha;
    ctx.shadowColor = `rgba(0,0,0,${0.35 * lit})`;
    ctx.shadowBlur = lit ? 22 : 0;
    for (const row of line.rows) {
      font(ctx, row.size < area.size * 0.5 ? 750 : 850, row.size);
      const top = y + row.y, at = top + row.size * 0.63;
      const covered = covers(ctx, row, area.x, top);
      // The picture is drawn each time its word is, so it is as faint and fills the same way.
      const put = () => {
        if (!covered.length) return ctx.fillText(row.text, area.x, at);
        ctx.save();
        // Nothing of a covered word is drawn, so it can't show through a see-through picture.
        const around = new Path2D();
        around.rect(0, 0, format.width, format.height);
        for (const c of covered) around.rect(...c);
        ctx.clip(around, 'evenodd');
        ctx.fillText(row.text, area.x, at);
        ctx.restore();
        ctx.save();
        ctx.shadowColor = 'transparent';
        for (const c of covered) ctx.drawImage(sticker(), ...c);
        ctx.restore();
      };
      write();
      function write() {
      if (row.said) {
        ctx.globalAlpha = alpha * 0.72;
        ctx.fillStyle = ink.plain;
        put();
        ctx.globalAlpha = alpha;
        return;
      }
      // The line being sung takes the accent colour where the theme has one.
      ctx.fillStyle = lit === 1 ? ink.lit : ink.plain;
      if (!lit || !row.parts.length) { put(); return; }
      ctx.fillStyle = ink.plain;
      // The words still to come stay faint, and the sung part is drawn over them.
      ctx.globalAlpha = alpha * (1 - 0.62 * lit);
      put();
      const x = lightTo(ctx, row, state.sung);
      if (x > 0) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(area.x - 30, top - row.size * 0.2, x + 30, row.size * 1.6);
        ctx.clip();
        ctx.globalAlpha = alpha;
        ctx.fillStyle = ink.lit;
        put();
        ctx.restore();
      }
      ctx.globalAlpha = alpha;
      }
      ctx.globalAlpha = alpha;
    }
  });
  ctx.restore();
}

/** Where the person's picture goes over the starred words of a row: x, y, width and height of each. */
function covers(ctx, row, x, top) {
  if (!sticker()) return [];
  return [...row.text.matchAll(STARRED)].map((m) => [
    x + ctx.measureText(row.text.slice(0, m.index)).width, top + row.size * 0.08,
    ctx.measureText(m[0]).width, row.size * 1.12,
  ]);
}

const blobOf = (canvas, type, quality) => new Promise((done, failed) =>
  canvas.toBlob((blob) => (blob ? done(blob) : failed(new Error('The browser could not draw the picture.'))), type, quality));

function download(blob, name) {
  const link = document.createElement('a');
  link.href = URL.createObjectURL(blob);
  link.download = name.replace(/[<>:"/\\|?*]/g, '_');
  document.body.append(link);
  link.click();
  link.remove();
  setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
}

/** The part of the song that the lines from `first` to `last` take, in seconds. */
function clipOf(lines, first, last) {
  const chosen = lines.slice(first, last + 1);
  const from = Math.max(0, chosen[0].begin - 0.3);
  const after = lines[last + 1]?.begin ?? Infinity;
  return { from, to: Math.min(Math.max(...chosen.map((l) => l.end)) + 0.8, Math.max(after, lines[last].end)) };
}

/** Everything a picture or video needs, or null when the lines don't fit a picture. */
function sceneOf(ctx, shape, lines, facts, motion, moving, video, theme, clip) {
  const format = FORMATS[shape];
  const made = layout(ctx, lines, format.text, moving);
  if (!made) return null;
  let under = null;
  if (motion) {
    const { cover, width, height } = format;
    under = { video, at: motion === 'apple' ? [cover.x, cover.y, cover.size, cover.size] : [0, 0, width, height] };
  }
  if (theme === 'm3e') {
    const deco = expressive({ look: shape, format, song: facts, motion, clip, canvas: canvasOf, fitted, font });
    return { format, made, base: deco.base, under, glow: null, deco };
  }
  return { format, made, base: still(format, facts, moving, motion), under, glow: format.top && !motion ? glowOf(facts.image) : null };
}

const STYLES = { braccato: 'Braccato', 'am-lyrics': 'am-lyrics', classic: 'Classic' };

const sourceOf = (song) => (song.ttml ? 'own' : 'generated');

async function gather(call, url, song, lang) {
  const into = lang ? `?lang=${encodeURIComponent(lang)}` : '';
  const text = await (await call(`${url(song, song.ttml ? 'ttml' : 'generated')}${into}`)).text();
  const said = lang ? (await (await call(`${url(song, `translations/${lang}`)}?source=${sourceOf(song)}`)).json()).map((l) => l.translation ?? '') : null;
  const cover = song.cover ? await picture(url(song, 'art')).catch(() => null) : null;
  await Promise.all([450, 650, 850].map((w) => document.fonts.load(`${w} 40px Flex`))).catch(() => {});
  // null is a black-and-white cover, and undefined no cover at all.
  const seed = cover ? await seedOf(url(song, 'art')).catch(() => undefined) : undefined;
  return { text, lines: linesOf(text, said), cover, seed, mark: await logo() };
}

/** The lines with the chosen words starred out. Lengths stay, so the timing of the letters does too. */
const censored = (lines, words) => (words.size ? lines.map((l) => ({ ...l, text: mask(l.text, words), back: mask(l.back, words), said: mask(l.said, words) })) : lines);

/** Run by the hidden browser on the computer: draws one video's pictures and sends them back. */
export async function renderJob(id, { call, url, names }) {
  const send = (what, body) => call(`/api/exports/${id}/${what}`, { method: 'POST', body });
  try {
    const job = await (await call(`/api/exports/${id}`)).json();
    const songs = await (await call('/api/songs')).json();
    const song = songs.find((s) => s.file === job.song);
    if (!song) throw new Error('That song is no longer in the library.');
    const got = await gather(call, url, song, job.lang);
    const words = new Set(job.mask);
    await useStickers(job.picture);
    const { cover, mark } = got;
    const lines = censored(got.lines, words), text = maskTtml(got.text, words);
    if (job.last >= lines.length) throw new Error('The lyrics changed. Choose the lines again.');
    const { from, to } = clipOf(lines, job.first, job.last);
    if (to - from > LONGEST) throw new Error(`Videos can be ${LONGEST} seconds at most.`);
    const picked = lines.slice(job.first, job.last + 1);
    // Starred words are silenced in the video's sound too.
    const mute = words.size ? spansOf(got.text, words) : [];
    const measure = canvasOf(8, 8).getContext('2d');
    const look = job.tiktok && job.format === 'card' ? 'tiktok' : job.format;
    const facts = { ...names(song), explicit: song.explicit, image: cover, seed: got.seed, mark: job.brand ? mark : null };
    const moving = sceneOf(measure, look, picked, facts, job.motion, true, document.createElement('video'), job.theme, { from, to });
    const under = moving.under && { kind: job.motion, at: moving.under.at, size: [moving.format.width, moving.format.height], offset: job.motion === 'video' ? song.video + song.video_nudge : 0 };
    if (job.style && job.style !== 'classic') return await hold({ job, text, picked, scene: moving, from, to, under, mute });
    const out = canvasOf(moving.format.width, moving.format.height);
    const paper = out.getContext('2d');
    const frames = [], counts = [];
    const total = Math.ceil((to - from) * FPS);
    let previous = '', told = 0;
    // Only the frames that differ are drawn and sent; the rest say how long to hold them.
    for (let n = 0; n < total; n++) {
      const state = stateAt(picked, moving.made, moving.format.text, from + n / FPS);
      // Moving colours make every frame different.
      const key = moving.glow || moving.deco ? n : Object.values(state).join();
      if (key === previous) { counts[counts.length - 1]++; continue; }
      previous = key;
      // With a moving picture these stay see-through, and ffmpeg puts it under them.
      paint(paper, moving.format, moving.base, moving.made, state, moving.under, moving.glow, from + n / FPS, moving.deco);
      frames.push(await blobOf(out, job.motion ? 'image/png' : 'image/jpeg', 0.92));
      counts.push(1);
      if (Date.now() - told > 700) {
        told = Date.now();
        await send('progress', String(Math.round((n / total) * 100)));
      }
    }
    const head = new TextEncoder().encode(JSON.stringify({ start: from, fps: FPS, silent: job.silent, motion: under, mute, frames: frames.map((f, i) => [f.size, counts[i]]) }));
    const size = new Uint8Array(4);
    new DataView(size.buffer).setUint32(0, head.length, true);
    await send('frames', new Blob([size, head, ...frames]));
  } catch (error) {
    await send('failed', error.message).catch(() => {});
  }
}

/** Lays the frame out as the whole page, for the computer to film one frame at a time. */
async function hold({ job, text, picked, scene: made, from, to, under, mute }) {
  const { format, base, glow, deco } = made;
  // Before anything is animated, so that every animation is started by the stepped clock.
  const sync = stepper(job.style);
  const scene = stage({ format, style: job.style, base, lang: job.lang, ink: deco?.ink, ttml: only(text, picked[0].begin, picked.at(-1).begin) });
  document.body.replaceChildren(scene.node);
  document.documentElement.classList.add('mk-filming');
  await scene.ready;
  await document.fonts.ready;
  window.alignStage = {
    head: { start: from, fps: FPS, silent: job.silent, motion: under, mute, total: Math.ceil((to - from) * FPS) },
    at: (n) => {
      // The moving cover itself is put under by ffmpeg, so only the colours are drawn here.
      if (glow || deco) behind(scene.back.getContext('2d'), format, base, null, glow, from + n / FPS, deco);
      scene.show(from + n / FPS, true);
    },
    sync: () => {
      const fresh = sync();
      placeStickers();
      return fresh;
    },
  };
}

/** Fills `root` with the maker. Call close() on the result when the page is left. */
export function maker({ root, el, guard, toast, call, url, names, songs, ask, openVideos }) {
  const ready = songs.filter((s) => s.audio && (s.ttml || s.aligned)).sort((a, b) => a.name.localeCompare(b.name));
  if (!ready.length) {
    root.replaceChildren(el('h1', {}, 'Create a video'),
      el('div', { class: 'empty' }, el('h2', {}, 'No timed songs yet'), el('p', {}, 'Time the words of a song, or add your TTML for one, then come back.')));
    return { close() {} };
  }

  const keep = (key, value) => localStorage.setItem(`alignlyrics-maker-${key}`, value);
  const kept = (key) => localStorage.getItem(`alignlyrics-maker-${key}`);
  let shape = FORMATS[kept('format')] ? kept('format') : 'story';
  let brand = kept('brand') !== 'off';
  let tiktok = kept('tiktok') === 'on', silent = kept('silent') === 'on';
  /** The layout in use. */
  const look = () => (shape === 'card' && tiktok ? 'tiktok' : shape);
  let theme = THEMES[kept('theme')] ? kept('theme') : 'glass', seed;
  let song = null, plain = [], lines = [], first = 0, last = 0, anchor = null, asked = 0;
  let style = STYLES[kept('style')] ? kept('style') : 'braccato';
  let text = '', shown = '', live = null;
  // The translation under each line, and the words starred out.
  let lang = kept('lang') ?? '', censor = kept('censor') === 'on' || familyOn(), languages = null;
  const remembered = (key) => new Set(JSON.parse(kept(key) ?? '[]'));
  const added = remembered('mask-add'), spared = remembered('mask-keep'), extra = remembered('mask-lists');
  const remember = (key, set) => keep(key, JSON.stringify([...set]));
  let hidden = new Set();
  let art = null, mark = null, busy = false, closed = false, ticking = 0;

  // The moving picture in use: '', 'apple', 'canvas' or 'video' (the song's music video). `video` plays it for the preview.
  let motion = '', allowed = { apple: false, spotify: false, cookie: false }, saved = { apple: false, canvas: false };
  const video = document.createElement('video');
  video.muted = video.loop = video.playsInline = true;
  video.preload = 'auto';
  const audio = new Audio();
  audio.preload = 'none';
  const canvas = canvasOf(FORMATS[shape].width, FORMATS[shape].height);
  canvas.className = 'mk-canvas';
  canvas.setAttribute('role', 'img');
  canvas.setAttribute('aria-label', 'Preview');
  const ctx = canvas.getContext('2d');

  // The live renderers are laid over this box at full size and shrunk to fit it.
  const holder = el('div', { class: 'mk-live', hidden: true, role: 'img', 'aria-label': 'Preview' });
  const fit = () => { if (live) live.node.style.transform = `scale(${holder.clientWidth / FORMATS[look()].width})`; };
  const sized = new ResizeObserver(fit);
  sized.observe(holder);
  const styles = el('div', { class: 'mk-options', role: 'radiogroup', 'aria-label': 'Lyrics' }, el('span', {}, 'Lyrics'), Object.entries(STYLES).map(([value, label]) => {
    const radio = el('input', { type: 'radio', name: 'mk-style', checked: style === value });
    radio.addEventListener('change', () => { style = value; keep('style', value); if (!busy) draw(); });
    return el('label', { class: 'check' }, radio, label);
  }));

  const themes = el('div', { class: 'mk-options', role: 'radiogroup', 'aria-label': 'Theme' }, el('span', {}, 'Theme'), Object.entries(THEMES).map(([value, label]) => {
    const radio = el('input', { type: 'radio', name: 'mk-theme', checked: theme === value });
    radio.addEventListener('change', () => { theme = value; keep('theme', value); if (!busy) draw(); });
    return el('label', { class: 'check' }, radio, label);
  }));

  const tick = (label, on, set) => {
    const box = el('input', { type: 'checkbox', checked: on });
    box.addEventListener('change', () => { set(box.checked); if (!busy) draw(); });
    return el('label', { class: 'check' }, box, label);
  };
  const forTiktok = tick('Make room for TikTok', tiktok, (on) => { tiktok = on; keep('tiktok', on ? 'on' : 'off'); });
  const noSound = tick('Leave the song out, to add TikTok’s own sound', silent, (on) => { silent = on; keep('silent', on ? 'on' : 'off'); });

  const translation = el('select', { class: 'field', 'aria-label': 'Translation' });
  const another = el('div', { class: 'mk-options', hidden: true });
  const words = el('div', { class: 'mk-words-panel' });
  const censoring = tick('Censor swears', censor, (on) => { censor = on; keep('censor', on ? 'on' : 'off'); });

  const picker = el('select', { class: 'mk-song', 'aria-label': 'Song' }, ready.map((s) => el('option', { value: s.file }, s.name)));
  const formats = el('m-button-group', { kind: 'connected', selection: 'single', required: true, variant: 'tonal', 'aria-label': 'Format' },
    Object.entries(FORMATS).map(([value, f]) => el('m-button-group-item', { value, selected: value === shape }, f.label)));
  const branding = el('input', { type: 'checkbox', checked: brand });
  const list = el('ol', { class: 'mk-lines' });
  const length = el('p', { class: 'mk-length' });
  const status = el('p', { class: 'mk-status', role: 'status' });
  const covers = el('div', { class: 'mk-covers' });
  const play = el('m-button', { variant: 'tonal', size: 'm' }, 'Play preview');
  const asPicture = el('m-button', { variant: 'outlined', size: 'm' }, 'Save image');
  const asVideo = el('m-button', { variant: 'filled', size: 'm' }, 'Make video');

  // The whole song without its vocals, the words filling as they go: made by the computer, not drawn here.
  const sing = el('m-button', { variant: 'tonal', size: 'm' }, 'Make karaoke video');
  const singShape = el('select', { class: 'field', 'aria-label': 'Karaoke video shape' },
    el('option', { value: 'wide' }, 'Wide, for a screen'), el('option', { value: 'tall' }, 'Tall, for a phone'));
  sing.addEventListener('click', guard(async () => {
    const of = song;
    stop();
    sing.setAttribute('disabled', '');
    try {
      const response = await call(url(of, 'karaoke'), { method: 'POST' });
      if (response.status === 202) {
        status.textContent = 'Separating the vocals first. This takes a couple of minutes.';
        const about = `/api/job?song=${encodeURIComponent(of.file)}&karaoke=true`;
        for (;;) {
          await new Promise((r) => setTimeout(r, 1000));
          const job = await (await call(about)).json();
          if (closed) return;
          if (job.song !== of.file) throw new Error('Separating was stopped.');
          if (job.stage === 'failed') throw new Error(job.error);
          if (job.stage === 'done') break;
        }
      }
      // The words starred out above are starred here too; the song's sound has no vocals to censor.
      const stars = hidden;
      await askKaraokeVideo(call, { file: of.file, shape: singShape.value, lines: karaokeLines(text, (word) => (stars.size ? mask(word, stars) : word)) });
      status.textContent = 'Your computer is making the karaoke video. You can leave this page.';
      seeVideos.hidden = false;
    } catch (error) {
      status.textContent = error.message;
    } finally {
      sing.removeAttribute('disabled');
    }
  }));

  const seeVideos = el('m-button', { variant: 'text', size: 's', hidden: true, onclick: guard(openVideos) }, 'Open Videos');

  root.replaceChildren(
    el('h1', {}, 'Create a video'),
    el('div', { class: 'mk' },
      el('div', { class: 'mk-pick' },
        picker,
        el('div', { class: 'mk-options' }, formats, el('label', { class: 'check' }, branding, 'AlignLyrics name and logo')),
        themes,
        styles,
        el('div', { class: 'mk-options' }, forTiktok, noSound),
        el('div', { class: 'mk-options' }, el('span', {}, 'Translation'), translation),
        another,
        el('div', { class: 'mk-options' }, censoring),
        words,
        covers,
        el('p', {}, 'Tap the first line you want, then the last.'),
        list),
      el('div', { class: 'mk-show' },
        canvas, holder, length,
        el('div', { class: 'actions' }, play, asPicture, asVideo),
        el('div', { class: 'mk-sing' }, el('b', {}, 'Karaoke video'), el('p', {}, 'The whole song without its vocals. To sing on it yourself, open the song, press Karaoke, then Record.'),
          el('div', { class: 'actions' }, singShape, sing)),
        status, seeVideos)));

  const chosen = () => lines.slice(first, last + 1);
  const clip = () => clipOf(lines, first, last);
  const songFacts = () => ({ ...names(song), explicit: song.explicit, image: art, seed, mark: brand ? mark : null });
  const scene = (moving) => sceneOf(ctx, look(), censored(chosen(), hidden), songFacts(), motion, moving, video, theme, clip());

  let preview = null;
  /** Seconds to add to a time in the song to get the same moment in its music video. */
  const offset = () => song.video + song.video_nudge;
  /** Keeps a music video at the same moment as the song at `at` seconds. */
  function follow(at, slack) {
    if (motion !== 'video' || !video.duration) return;
    const to = Math.min(Math.max(0, at + offset()), video.duration - 0.05);
    if (!video.seeking && Math.abs(video.currentTime - to) > slack) video.currentTime = to;
  }

  /** Shows the picture that Save image would save. */
  function draw() {
    stop();
    if (!lines.length) return;
    drawWords();
    shown = maskTtml(text, hidden);
    canvas.width = FORMATS[look()].width;
    canvas.height = FORMATS[look()].height;
    forTiktok.hidden = shape !== 'card';
    const still = scene(false);
    asPicture.toggleAttribute('disabled', !still || busy);
    preview = still ?? scene(true);
    paint(ctx, preview.format, preview.base, preview.made, still ? null : stateAt(chosen(), preview.made, preview.format.text, chosen()[0].begin + 1), preview.under, preview.glow, chosen()[0].begin, preview.deco);
    const { from, to } = clip();
    const long = to - from > LONGEST;
    showLive(still ?? preview);
    // The picture shows the music video as it is at the first chosen line.
    follow(chosen()[0].begin, 0.05);
    const missed = motion === 'video' && video.duration && (from + offset() >= video.duration || to + offset() <= 0);
    asVideo.toggleAttribute('disabled', long || missed || busy);
    length.textContent = `${chosen().length} ${chosen().length === 1 ? 'line' : 'lines'}, ${Math.round(to - from)} seconds`
      + (long ? `. Videos can be ${LONGEST} seconds at most.` : missed ? ". The music video doesn't reach this part."
      : still ? '' : '. Too many lines for one image; the video scrolls.');
  }

  /** Braccato or am-lyrics in place of the drawing, when one of them is chosen. */
  function showLive(made) {
    const on = style !== 'classic';
    canvas.hidden = on;
    holder.hidden = !on;
    live = null;
    holder.replaceChildren();
    if (!on) return;
    const picked = chosen();
    live = stage({ format: made.format, style, base: made.base, lang, ink: made.deco?.ink, ttml: only(shown, picked[0].begin, picked.at(-1).begin) });
    holder.style.aspectRatio = `${made.format.width} / ${made.format.height}`;
    // As large as the drawn preview would be.
    holder.style.width = `min(100%, ${(62 * made.format.width) / made.format.height}vh)`;
    holder.replaceChildren(live.node);
    under(made);
    fit();
    const mine = live;
    mine.ready.then(() => { if (live === mine && audio.paused) mine.show(picked[0].begin + 1, false); });
  }

  /** The moving picture or colours and everything else behind the live lyrics. */
  function under(made, t = chosen()[0].begin) {
    if (made.under || made.glow || made.deco) behind(live.back.getContext('2d'), made.format, made.base, made.under, made.glow, t, made.deco);
  }

  function stop() {
    cancelAnimationFrame(ticking);
    audio.pause();
    video.pause();
    play.textContent = 'Play preview';
  }

  async function start() {
    if (!audio.paused) return draw();
    const moving = scene(true), { from, to } = clip();
    const taken = hidden.size ? spansOf(text, hidden) : [];
    audio.src = taken.length ? await cleanSound(call, { file: song.file }, taken) : url(song, 'audio');
    if (closed) return;
    audio.currentTime = from;
    await audio.play();
    follow(from, 0.02);
    if (motion) await video.play();
    play.textContent = 'Stop';
    const tick = () => {
      if (closed || audio.paused) return;
      if (audio.currentTime >= to) return draw();
      follow(audio.currentTime, 0.25);
      if (live) {
        live.show(audio.currentTime, true);
        under(moving, audio.currentTime);
      } else paint(ctx, moving.format, moving.base, moving.made, stateAt(chosen(), moving.made, moving.format.text, audio.currentTime), moving.under, moving.glow, audio.currentTime, moving.deco);
      ticking = requestAnimationFrame(tick);
    };
    tick();
  }

  function mine() {
    const { title } = names(song);
    return `${title} (${FORMATS[look()].label.toLowerCase()})`;
  }

  async function savePicture() {
    stop();
    const made = scene(false);
    if (!made) return;
    const out = canvasOf(made.format.width, made.format.height);
    const { from, to } = clip();
    paint(out.getContext('2d'), made.format, made.base, made.made, null, made.under, made.glow, made.deco ? from + (to - from) * 0.4 : chosen()[0].begin, made.deco);
    download(await blobOf(out, 'image/png'), `${mine()}.png`);
  }

  /** Asks the computer to make it. It carries on there whatever happens to this page. */
  async function makeVideo() {
    stop();
    asVideo.toggleAttribute('disabled', true);
    try {
      await sendJson('/api/exports', 'POST', { song: song.file, format: shape, first, last, motion, brand, style, theme, tiktok, silent, lang, mask: [...hidden], sound: soundChoice(), picture: censor && writtenAs() === 'image', title: names(song).title });
      status.textContent = 'Your computer is making it. You can leave this page or turn the screen off.';
      seeVideos.hidden = false;
    } finally {
      // Held back a moment, so one tap asks for one video.
      setTimeout(() => { if (!closed) draw(); }, 2000);
    }
  }

  const sendJson = (path, method, body) => call(path, { method, headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });

  /** Loads the chosen moving cover, then redraws. */
  async function use(kind) {
    stop();
    motion = kind;
    keep('motion', kind);
    if (kind) {
      video.loop = kind !== 'video';
      video.src = `${url(song, kind === 'video' ? 'video' : `motion/${kind}`)}?v=${Date.now()}`;
      await new Promise((done, failed) => {
        video.addEventListener('loadeddata', done, { once: true });
        video.addEventListener('error', () => failed(new Error("The moving cover can't be played here.")), { once: true });
      }).catch((e) => { motion = ''; toast(e.message); });
    } else video.removeAttribute('src');
    drawCovers();
    if (!closed && !busy) draw();
  }

  async function refreshCovers(wanted = kept('motion')) {
    const request = asked;
    allowed = await (await call('/api/motion')).json();
    saved = await (await call(url(song, 'motion'))).json();
    if (request !== asked || closed) return;
    // The music video is one the song already has, so choosing it fetches nothing.
    const usable = { apple: allowed.apple && saved.apple, canvas: allowed.spotify && saved.canvas, video: song.video !== null };
    await use(usable[wanted] ? wanted : '');
  }

  async function get(kind, link) {
    if (busy) return;
    status.textContent = 'Getting the moving cover…';
    const target = url(song, `motion/${kind}`);
    try {
      await call(target, { method: 'POST', body: link });
    } catch (error) {
      status.textContent = error.message;
      return;
    }
    status.textContent = '';
    await refreshCovers(kind);
  }

  async function allow(which, on) {
    allowed[which] = on;
    await sendJson('/api/motion', 'PUT', { apple: allowed.apple, spotify: allowed.spotify });
    await refreshCovers(on ? (which === 'apple' ? 'apple' : 'canvas') : motion);
  }

  function source(which, title, sent, ...controls) {
    const box = el('input', { type: 'checkbox', checked: allowed[which] });
    box.addEventListener('change', guard(() => allow(which, box.checked)));
    return el('div', { class: 'mk-source' }, el('label', { class: 'check' }, box, title), el('p', {}, sent), allowed[which] && controls);
  }

  const action = (label, work) => el('m-button', { variant: 'tonal', size: 's', onclick: guard(work) }, label);
  const field = (placeholder, type = 'url') => el('input', { type, placeholder, class: 'mk-field', autocomplete: 'off', 'aria-label': placeholder });

  function drawCovers() {
    const open = covers.firstChild?.open ?? false;
    const appleLink = field('Apple Music link (only if Find misses)'), spotifyLink = field("The song's Spotify link"), cookie = field('sp_dc cookie', 'password');
    const wording = field('Search words, if the first try misses', 'search');
    wording.addEventListener('keydown', guard(async (e) => { if (e.key === 'Enter') await find(wording.value); }));
    const found = el('ul', { class: 'mk-matches' });
    /** Shows what Spotify has by that name. Nothing is fetched until one is chosen. */
    async function find(typed) {
      const of = song;
      status.textContent = 'Searching Spotify…';
      let matches;
      try { matches = await (await call(url(of, 'spotify-matches'), { method: 'POST', body: typed.trim() })).json(); }
      catch (error) { status.textContent = error.message; return; }
      if (closed || song !== of) return;
      status.textContent = matches.length ? 'Check it is the right one, then get its Canvas.' : 'Spotify found nothing. Try other words, or paste the link.';
      const length = (s) => `${Math.floor(s / 60)}:${String(s % 60).padStart(2, '0')}`;
      found.replaceChildren(...matches.map((m) => el('li', {},
        el('div', {}, el('strong', {}, m.title), el('span', {}, [m.artists, m.album, length(m.seconds)].filter(Boolean).join(' · '))),
        action('Get Canvas', () => get('canvas', `spotify:track:${m.id}`)))));
    }
    const choices = [['', 'Still cover'], allowed.apple && saved.apple && ['apple', 'Apple animated'], allowed.spotify && saved.canvas && ['canvas', 'Spotify Canvas'], song.video !== null && ['video', 'Music video behind']].filter(Boolean);
    const pickOne = choices.length > 1 && el('div', { class: 'mk-options' }, choices.map(([value, label]) => {
      const radio = el('input', { type: 'radio', name: 'mk-motion', checked: motion === value });
      radio.addEventListener('change', guard(() => use(value)));
      return el('label', { class: 'check' }, radio, label);
    }));
    covers.replaceChildren(el('details', { open }, el('summary', {}, 'Moving covers (optional)'),
      source('apple', "Apple Music animated covers",
        "Finding one sends this song's artist, album and title, or the link you paste, to artwork.m8tec.top, a site someone else runs. The clip then downloads from Apple.",
        appleLink, action('Find', () => get('apple', appleLink.value.trim()))),
      source('spotify', 'Spotify Canvas',
        'Sends your Spotify cookie to Spotify, signing in as you, with the search words or the track, and downloads a sign-in key from a list on GitHub. Spotify does not allow this, so your account could be restricted.',
        el('p', {}, allowed.cookie ? 'A cookie is saved on the computer running AlignLyrics.' : 'Cookie: on open.spotify.com, signed in, press F12, then Application, Cookies, sp_dc. Enter it on that computer, not over Wi-Fi.'),
        cookie,
        el('div', { class: 'actions' },
          action('Save cookie', async () => {
            if (!cookie.value.trim()) return;
            await call('/api/spotify-cookie', { method: 'PUT', body: cookie.value });
            await refreshCovers(motion);
          }),
          allowed.cookie && action('Forget it', async () => {
            if (!(await ask('Forget the cookie?', 'It is deleted from the computer.', 'Forget'))) return;
            await call('/api/spotify-cookie', { method: 'PUT', body: '' });
            await refreshCovers(motion);
          })),
        ...(allowed.cookie ? [el('div', { class: 'actions' }, action('Find on Spotify', () => find(wording.value))), wording, found] : []),
        el('p', {}, "Or paste the song's link."),
        spotifyLink, action('Get Canvas', () => get('canvas', spotifyLink.value.trim())))),
      pickOne || '');
  }

  const nameOf = (code) => { try { return new Intl.DisplayNames(['en'], { type: 'language' }).of(code); } catch { return code; } };

  /** Works out which words to star out in the chosen lines, and lists them to be checked. */
  function drawWords() {
    hidden = new Set();
    words.hidden = !censor;
    if (!censor) return;
    const texts = chosen().flatMap((l) => [l.text, l.back, l.said]);
    const lists = listsFor(text, [lang, ...extra]);
    const present = new Set(texts.flatMap((t) => t.match(/[\p{L}\p{M}]+(?:['’][\p{L}\p{M}]+)*/gu) ?? []).map((w) => w.normalize('NFC').toLowerCase()));
    const found = [...new Set([...swears(texts, lists), ...[...added].filter((w) => present.has(w))])];
    hidden = new Set(found.filter((w) => !spared.has(w)));
    const chips = found.map((word) => el('button', { class: 'mk-word', 'aria-pressed': String(hidden.has(word)), onclick: () => {
      if (hidden.has(word)) { spared.add(word); added.delete(word); } else spared.delete(word);
      remember('mask-keep', spared);
      remember('mask-add', added);
      if (!busy) draw();
    } }, word));
    const one = el('input', { class: 'mk-field', placeholder: 'More words to star out', 'aria-label': 'More words to star out', autocomplete: 'off' });
    const put = () => {
      const typed = one.value.normalize('NFC').toLowerCase().split(/[\s,]+/).filter(Boolean);
      const missing = typed.filter((word) => !present.has(word));
      if (missing.length) toast(`Not in the chosen lines: ${missing.join(', ')}`);
      if (missing.length === typed.length) return;
      for (const word of typed.filter((w) => present.has(w))) {
        added.add(word);
        spared.delete(word);
      }
      remember('mask-add', added);
      remember('mask-keep', spared);
      draw();
    };
    one.addEventListener('keydown', (e) => { if (e.key === 'Enter') put(); });
    const more = el('select', { class: 'field', 'aria-label': 'Add a swear list' }, el('option', { value: '' }, 'Add a list…'),
      Object.entries(LANGUAGES).filter(([code]) => !lists.includes(code)).map(([code, name]) => el('option', { value: code }, name)));
    more.addEventListener('change', () => { extra.add(more.value); remember('mask-lists', extra); draw(); });
    words.replaceChildren(
      el('p', {}, found.length ? 'Starred out in these lines. Tap a word to leave it as it is.' : 'No swear words found in these lines.'),
      el('div', { class: 'mk-options' }, chips),
      el('div', { class: 'mk-options' }, one, el('m-button', { variant: 'tonal', size: 's', onclick: put }, 'Add')),
      el('div', { class: 'mk-options' }, el('span', {}, `Lists used: ${lists.map((c) => LANGUAGES[c]).join(', ')}`), more),
      el('p', {}, 'Lists can miss words or catch innocent ones, so check this. English and Polish are matched with their word endings; most others only as written. There is no list for Chinese, Japanese, Korean or Thai.'));
  }

  /** The translations this song has, and the way to a new one. */
  async function drawTranslations(request) {
    const have = await (await call(`${url(song, 'translations')}?source=${sourceOf(song)}`)).json();
    if (request !== asked || closed) return;
    lang = have.find((code) => code.toLowerCase() === lang.toLowerCase()) ?? '';
    another.hidden = true;
    translation.replaceChildren(el('option', { value: '' }, 'No translation'),
      ...have.map((code) => el('option', { value: code }, nameOf(code.toLowerCase()))), el('option', { value: '+' }, 'Translate into another language…'));
    translation.value = lang;
  }

  /** Has the translator chosen in Settings make a translation. */
  async function offerLanguages() {
    const { service } = await (await call('/api/settings')).json();
    languages ??= await (await call('/api/languages')).json();
    const to = el('select', { class: 'field', 'aria-label': 'New language' }, languages.map((l) => el('option', { value: l.code }, l.name)));
    const by = { google: 'Google', ollama: 'Ollama', libretranslate: 'LibreTranslate', deepl: 'DeepL' }[service] ?? service;
    const go = el('m-button', { variant: 'tonal', size: 's', onclick: guard(async () => {
      const code = to.value, of = song;
      go.toggleAttribute('disabled', true);
      status.textContent = 'Translating…';
      try { await call(`${url(of, `translations/${code}`)}?source=${sourceOf(of)}`, { method: 'POST' }); }
      finally { status.textContent = ''; go.toggleAttribute('disabled', false); }
      if (closed || song !== of) return;
      lang = code;
      keep('lang', lang);
      await load(true);
    }) }, 'Translate');
    another.replaceChildren(to, go, el('p', {}, `${by}, as chosen in Settings, gets the lines of this song to translate.`));
    another.hidden = false;
  }

  function markChosen() {
    [...list.children].forEach((item, i) => item.firstChild.setAttribute('aria-pressed', i >= first && i <= last));
  }

  function choose(i) {
    if (busy) return;
    if (anchor === null) { anchor = i; first = last = i; }
    else { first = Math.min(anchor, i); last = Math.max(anchor, i); anchor = null; }
    markChosen();
    status.textContent = '';
    draw();
  }

  async function load(sameLines) {
    const request = ++asked;
    const was = sameLines === true ? { first, last } : null;
    stop();
    lines = [];
    motion = '';
    video.removeAttribute('src');
    covers.replaceChildren();
    list.replaceChildren();
    ctx.clearRect(0, 0, canvas.width, canvas.height);
    length.textContent = status.textContent = '';
    for (const node of [asVideo, asPicture, play]) node.toggleAttribute('disabled', true);
    song = ready.find((s) => s.file === picker.value);
    keep('song', song.file);
    await drawTranslations(request);
    if (request !== asked || closed) return;
    const got = await gather(call, url, song, lang);
    if (request !== asked || closed) return;
    art = got.cover;
    seed = got.seed;
    mark = got.mark;
    text = got.text;
    lines = got.lines;
    if (!lines.length) throw new Error('This song has no timed lines.');
    first = Math.min(was?.first ?? 0, lines.length - 1);
    last = Math.min(lines.length - 1, was?.last ?? 4);
    anchor = null;
    const clock = (s) => `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
    list.replaceChildren(...lines.map((line, i) => el('li', {},
      el('button', { onclick: () => choose(i) }, el('time', {}, clock(line.begin)), el('span', {}, [line.text, line.back].filter(Boolean).join(' '))))));
    markChosen();
    play.toggleAttribute('disabled', false);
    draw();
    await refreshCovers();
  }

  // A seek lands after the picture that asked for it was drawn.
  video.addEventListener('seeked', () => { if (audio.paused && !busy && !closed) draw(); });
  if (ready.some((s) => s.file === kept('song'))) picker.value = kept('song');
  picker.addEventListener('change', guard(() => load()));
  translation.addEventListener('change', guard(async () => {
    if (translation.value === '+') return offerLanguages();
    lang = translation.value;
    keep('lang', lang);
    await load(true);
  }));
  formats.addEventListener('change', (e) => { shape = [e.detail.value].flat()[0]; keep('format', shape); if (!busy) draw(); });
  branding.addEventListener('change', () => { brand = branding.checked; keep('brand', brand ? 'on' : 'off'); if (!busy) draw(); });
  play.addEventListener('click', guard(start));
  asPicture.addEventListener('click', guard(savePicture));
  asVideo.addEventListener('click', guard(makeVideo));
  audio.addEventListener('error', () => { if (audio.getAttribute('src')) toast("The browser can't play this audio file."); });
  guard(() => load())();

  return { close() { closed = true; stop(); sized.disconnect(); audio.removeAttribute('src'); video.removeAttribute('src'); } };
}
