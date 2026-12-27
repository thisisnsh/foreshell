{
const $ = (q, el = document) => el.querySelector(q), all = (q, el = document) => [...el.querySelectorAll(q)];
const still = matchMedia('(prefers-reduced-motion: reduce)');

const seen = el => { const b = el && el.offsetParent && el.getBoundingClientRect(); return b && b.bottom > 80 && b.top < innerHeight - 80; };

// ---- the shell: a nautilus in 1-bit pixels. It stays put and breathes, and its open end burns like a flame.
const N = 168, FPS = 24, BREATH = 4.5, T = 2 * Math.PI, B = Math.log(3) / T, STEP = T / 15, CHAMBERS = 41;
const BAYER = [0,32,8,40,2,34,10,42,48,16,56,24,50,18,58,26,12,44,4,36,14,46,6,38,60,28,52,20,62,30,54,22,3,35,11,43,1,33,9,41,51,19,59,27,49,17,57,25,15,47,7,39,13,45,5,37,63,31,55,23,61,29,53,21];
function draw(g, t) {   // t in seconds
  const img = g.createImageData(N, N), d = img.data, end = CHAMBERS * STEP, sin = Math.sin;
  const breath = .5 - .5 * Math.cos(T * t / BREATH), R = Math.log(N * (.535 + .022 * breath));
  const tip = end + STEP * (.55 + .35 * breath + .16 * sin(t * 5.3) + .1 * sin(t * 8.9 + 1));   // the flame licks out and back
  for (let y = 0; y < N; y++) {
    const dy = y - N * .63, h = Math.max(0, -dy / (N * .5)), lean = h * h * (5 * sin(t * 2.1 - h * 4) + 2.2 * sin(t * 4.7 - h * 9));
    for (let x = 0; x < N; x++) {
      const dx = x - N * .58 - lean, r = Math.hypot(dx, dy) || .1, a = Math.atan2(dy, dx) + .3;   // tilted, so the tip points up
      const low = (Math.log(r) - R) / B + end, phi = a + T * Math.ceil((low - a) / T);
      const u = (phi - low) / T, left = tip - phi - .95 * sin(Math.PI * Math.min(1, u * 1.15)) - .09 * sin(u * 11 + t * 7) * u;   // how far inside the flame's edge
      if (left < 0) continue;
      const wall = r * (Math.exp(B * T * u) - 1), s = (phi + .5 * sin(Math.PI * u)) / STEP, k = Math.floor(s), f = s - k;
      const heat = sin(y * .13 + x * .04 + t * 4.2) * sin(x * .09 - y * .03 - t * 1.3);      // light rising through it
      let v;
      if (k < CHAMBERS - 1) v = wall < 2 ? 1 : f * STEP * r < 1.8 ? 0 : (.05 + .95 * Math.pow(f, 1.5) * (1 - .45 * u)) * (.72 + .42 * breath + .34 * heat);
      else v = wall < 2 ? .7 : (.2 + .16 * breath + .26 * heat) * Math.min(1, .25 + left * 2.4);
      if (v * 64 > BAYER[(y & 7) * 8 + (x & 7)] + .5) d.fill(255, (y * N + x) * 4, (y * N + x) * 4 + 4);
    }
  }
  for (let i = 0; i < 7; i++) {   // sparks
    const p = (t * (.22 + .05 * (i % 3)) + i * .37) % 1, x = Math.round(N * (.6 + .035 * i) + 7 * sin(t * 1.6 + i * 2.1) * p), y = Math.round(N * (.36 - .34 * p)), big = p < .45 ? 2 : 1;
    if (p < .9) for (let a = 0; a < big; a++) for (let b = 0; b < big; b++) d.fill(255, ((y + a) * N + x + b) * 4, ((y + a) * N + x + b) * 4 + 4);
  }
  g.putImageData(img, 0, 0);
}
const shells = all('canvas.shell').map(c => { c.width = c.height = N; const g = c.getContext('2d'); draw(g, BREATH / 2); return [c, g]; });
let frame = -1;
const live = now => {
  const n = Math.floor(now * FPS / 1000);
  if (n !== frame && !still.matches) { frame = n; for (const [c, g] of shells) if (seen(c)) draw(g, n / FPS); }
  requestAnimationFrame(live);
};
requestAnimationFrame(live);

// ---- the headline is a suggestion too: → takes it
const hero = $('.hero h1');
if (hero) document.addEventListener('keydown', e => {
  if (e.key !== 'ArrowRight' || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || document.activeElement !== document.body || !seen(hero) || hero.classList.contains('took')) return;
  e.preventDefault(); hero.classList.add('took');
});

// ---- under it, one letter after another command: what ran, what is typed, what foreshell adds
const up = $('.next-up');
if (up) {
  const PAIRS = [['docker build -t shop .', 'docker run --rm -it shop'], ['git add .', 'git commit -m "Fixed the login redirect"'],
    ['git clone git@github.com:you/shop.git', 'cd shop'], ['kubectl rollout restart deploy/api', 'kubectl rollout status deploy/api']];
  const [ran, next] = up.children, put = (tag, cls, text) => { const e = document.createElement(tag); e.className = cls; e.textContent = text; return e; };
  let n = 0, step = 30;   // starts with the first one complete
  setInterval(() => {
    if (still.matches || document.hidden || !seen(up)) return;
    if (++step > 75) { step = 0; n = (n + 1) % PAIRS.length; }
    const [a, b] = PAIRS[n], shown = Math.max(0, step - 14) * 2;   // the letter first, then the rest lights up
    ran.textContent = '$ ' + a;
    next.replaceChildren('$ ' + (step > 7 ? b[0] : ''), put('i', 'cur', shown ? b[1] : ' '), put('span', 'g', b.slice(2, 1 + shown)));
  }, 60);
}

// ---- copy buttons, table labels on phones, where you are on the page
const copy = async (b, node) => {
  const was = b.textContent;
  try { await navigator.clipboard.writeText(node.textContent.trim()); b.textContent = 'Copied'; }
  catch { node.hidden = false; getSelection().selectAllChildren(node); b.textContent = 'Selected'; }
  setTimeout(() => b.textContent = was, 1600);
};
for (const b of all('.code button')) b.onclick = () => copy(b, $('pre', b.parentNode));
for (const b of all('[data-copy]')) b.onclick = () => copy(b, document.getElementById(b.dataset.copy));
for (const c of all('.stack td:not(:first-child)')) { const t = c.closest('table').rows[0].cells[c.cellIndex].textContent; if (t) c.dataset.l = t; }
for (const toc of all('.toc')) {
  const links = all('a', toc), secs = links.map(a => document.getElementById(a.hash.slice(1)));
  const mark = () => { if (!toc.offsetParent) return; let n = 0; secs.forEach((s, k) => { if (s.getBoundingClientRect().top < 160) n = k; }); if (innerHeight + scrollY > document.body.scrollHeight - 40) n = secs.length - 1; links.forEach((a, k) => a.classList.toggle('on', k === n)); };
  addEventListener('scroll', mark, { passive: true }); addEventListener('hashchange', () => setTimeout(mark, 50)); mark();
}
}
