// The change between the two sides of the app: the page is covered from the logo that was pressed,
// one mark turns into the other in the middle, and it flies to where that side's logo sits.

const POINTS = 180;

/** `d` as evenly spaced points, after moving it by `shift`. */
function sample(d, shift) {
  const path = document.createElementNS('http://www.w3.org/2000/svg', 'path');
  path.setAttribute('d', d);
  const length = path.getTotalLength();
  return Array.from({ length: POINTS }, (_, i) => {
    const p = path.getPointAtLength((i / POINTS) * length);
    return [p.x + shift[0], p.y + shift[1]];
  });
}

/** `to`, started where each point has the least far to go. */
function lineUp(from, to) {
  let best = to, least = Infinity;
  for (const points of [to, [...to].reverse()]) {
    for (let start = 0; start < POINTS; start++) {
      let sum = 0;
      for (let i = 0; i < POINTS && sum < least; i++) {
        const q = points[(start + i) % POINTS];
        sum += (from[i][0] - q[0]) ** 2 + (from[i][1] - q[1]) ** 2;
      }
      if (sum < least) { least = sum; best = [...points.slice(start), ...points.slice(0, start)]; }
    }
  }
  return best;
}

const draw = (points) => `M${points.map((p) => `${p[0].toFixed(1)} ${p[1].toFixed(1)}`).join('L')}Z`;
// Goes a little past the end and settles, as the rest of the app's motion does.
const spring = (t) => 1 + 2.2 * (t - 1) ** 3 + 1.2 * (t - 1) ** 2;

function run(ms, step) {
  return new Promise((done) => {
    const start = performance.now();
    let over = false;
    const finish = () => { if (over) return; over = true; step(1); done(); };
    const tick = (now) => {
      if (over) return;
      const t = Math.min(1, (now - start) / ms);
      if (t === 1) return finish();
      step(t);
      requestAnimationFrame(tick);
    };
    requestAnimationFrame(tick);
    // A hidden tab draws no frames; the change still has to happen.
    setTimeout(finish, ms + 300);
  });
}

const visible = (nodes) => [...nodes].find((n) => n.getClientRects().length);
const centre = (node) => {
  const r = node.getBoundingClientRect();
  return [r.left + r.width / 2, r.top + r.height / 2, r.width];
};

let busy = false;

/**
 * `from` and `to` are marks `{ d, shift }` on a 256 square; `swap` changes the page under the cover;
 * `origin` is the logo that was pressed and `target` finds the logos of the side being opened.
 */
export async function morph({ from, to, swap, origin, target, ground, ink }) {
  if (busy) return;
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) return swap();
  busy = true;
  const [ox, oy, size] = origin?.getClientRects().length ? centre(origin) : [innerWidth / 2, innerHeight / 2, 36];
  const big = Math.min(220, innerWidth * 0.5);
  const cover = document.createElement('div');
  cover.className = 'morph';
  cover.style.background = ground;
  cover.innerHTML = `<svg viewBox="0 0 256 256" aria-hidden="true"><path fill="${ink}"/></svg>`;
  const svg = cover.firstChild, path = svg.firstChild;
  const a = sample(from.d, from.shift), b = lineUp(a, sample(to.d, to.shift));
  path.setAttribute('d', draw(a));
  const place = (x, y, w) => Object.assign(svg.style, { left: `${x - w / 2}px`, top: `${y - w / 2}px`, width: `${w}px`, height: `${w}px` });
  place(ox, oy, size);
  document.body.append(cover);
  const reach = Math.hypot(Math.max(ox, innerWidth - ox), Math.max(oy, innerHeight - oy));
  const mix = (x, y, t) => x + (y - x) * t;
  try {
    await run(380, (t) => {
      const e = 1 - (1 - t) ** 3;
      cover.style.clipPath = `circle(${mix(size / 2, reach, e)}px at ${ox}px ${oy}px)`;
      place(mix(ox, innerWidth / 2, e), mix(oy, innerHeight / 2, e), mix(size, big, e));
    });
    await swap();
    await run(520, (t) => {
      const e = spring(t);
      path.setAttribute('d', draw(a.map((p, i) => [mix(p[0], b[i][0], e), mix(p[1], b[i][1], e)])));
      svg.style.rotate = `${mix(-14, 0, e)}deg`;
    });
    const landing = visible(target());
    const [tx, ty, tw] = landing ? centre(landing) : [innerWidth / 2, innerHeight / 2, big * 1.6];
    cover.style.clipPath = 'none';
    await run(420, (t) => {
      const e = t * t * (3 - 2 * t);
      place(mix(innerWidth / 2, tx, e), mix(innerHeight / 2, ty, e), mix(big, tw, e));
      cover.style.background = `color-mix(in srgb, ${ground} ${(1 - e) * 100}%, transparent)`;
      path.style.opacity = landing ? 1 - Math.max(0, t - 0.8) * 5 : 1 - e;
    });
  } finally {
    cover.remove();
    busy = false;
  }
}
