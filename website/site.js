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

// ---- the demo: what foreshell suggests after each of these commands, and why
const demo = $('.demo');
if (demo) {
  const STEPS = [
    { typed: 'c', opts: [['cd shop', 99]], why: 'You just cloned it, so it fills in the folder name.' },
    { typed: 'vim l', opts: [['vim login.js', 99]], why: 'You never typed this name. The file is in the folder.' },
    { typed: 'git a', opts: [['git add .', 85]], why: 'It finishes what you started typing.' },
    { typed: 'g', opts: [['git commit -m "Fixed the login redirect"', 80], ['git status', 20]], why: 'AI read the change you staged and wrote the message.', out: '[main] Fixed the login redirect' },
    { typed: 'g', opts: [['git push', 60], ['git status', 40]], why: 'Pushing often follows a commit, but not always, so it is less sure.' },
    { typed: 'npm in', opts: [['npm install', 85]], why: 'It finishes what you started typing.' },
    { typed: 'n', opts: [['npm run dev', 99]], why: 'The packages are in place, so the app can start.' },
  ];
  const screen = $('.screen', demo), list = $('.mind ol', demo), why = $('.why', demo), [bA, bM, bR] = all('button', demo);
  let i, pick, full, log, auto = !still.matches, wait = 0;
  const el = (tag, cls, ...kids) => { const e = document.createElement(tag); e.className = cls; e.append(...kids); return e; };
  const where = n => n < 1 ? '~ $ ' : '~/shop $ ', over = () => i >= STEPS.length;
  function show() {
    const now = el('div', '', where(i)), step = STEPS[i];
    if (over()) now.append(el('i', 'cur', ' '));
    else {
      const typed = step.typed || '', cmd = step.opts[pick][0];
      full ? now.append(cmd, el('i', 'cur', ' ')) : now.append(typed, el('i', 'cur', cmd[typed.length]), el('span', 'g', cmd.slice(typed.length + 1)));
    }
    screen.replaceChildren(...log.map(([t, c]) => el('div', c, t)), now);
    while (screen.scrollHeight > screen.clientHeight && screen.children.length > 1) screen.firstChild.remove();
    list.replaceChildren(...(over() ? [] : step.opts.map(([c, n], k) => {
      const bar = el('span', 'bar'); bar.style.width = n + '%'; bar.style.width = `round(down, ${n}%, 12px)`;
      return el('li', k === pick ? 'on' : '', c, bar);
    })));
    why.textContent = over() ? 'That was a whole session, and you barely had to type.' : pick ? 'Not its first choice. If you run it, foreshell learns from that.' : step.why;
    bA.disabled = over() || full; bM.disabled = over() || full || step.opts.length < 2; bR.disabled = !over() && !full;
    bA.classList.toggle('on', !bA.disabled); bR.classList.toggle('on', !bR.disabled);
    bR.lastChild.textContent = over() ? 'Start over' : 'Run';
  }
  const start = (from = 0) => {
    i = pick = 0; full = false; log = [['~ $ git clone git@github.com:you/shop.git', '']];
    while (i < from) { log.push([where(i) + STEPS[i].opts[0][0], '']); if (STEPS[i].out) log.push([STEPS[i].out, 'g']); i++; }
    show();
  };
  const accept = () => { if (!over() && !full) { full = true; show(); } };
  const more = () => { if (!over() && !full && STEPS[i].opts.length > 1) { pick = (pick + 1) % STEPS[i].opts.length; show(); } };
  const run = () => {
    if (over()) return start();
    if (!full) return;
    log.push([where(i) + STEPS[i].opts[pick][0], '']);
    if (!pick) { if (STEPS[i].out) log.push([STEPS[i].out, 'g']); i++; }   // after another option, this step is still to do
    pick = 0; full = false; show();
  };
  const mine = f => () => { auto = false; f(); };
  bA.onclick = mine(accept); bM.onclick = mine(more); bR.onclick = mine(run);
  document.addEventListener('keydown', e => {
    const f = document.activeElement, inside = demo.contains(f);
    if (e.metaKey || e.ctrlKey || e.altKey || e.shiftKey || !(inside || f === document.body)) return;
    if (!inside && e.key === 'ArrowRight' && seen(hero) && !hero.classList.contains('took')) { hero.classList.add('took'); return; }
    if (!inside && !seen(demo)) return;
    const act = { ArrowRight: accept, ArrowDown: inside && more, Enter: f.tagName !== 'BUTTON' && run }[e.key];
    if (act) { e.preventDefault(); mine(act)(); }
  });
  start(3);  // open in the middle of a session
  // plays by itself once, while you can see it, until you take over
  setInterval(() => { if (auto && !over() && seen(demo) && ++wait > 1) full ? (run(), wait = 0) : accept(); }, 1100);
}

// ---- copy buttons, table labels on phones, where you are on the page
const copy = async (b, node) => {
  const was = b.textContent;
  try { await navigator.clipboard.writeText(node.textContent.trim()); b.textContent = 'Copied'; }
  catch { getSelection().selectAllChildren(node); b.textContent = 'Selected'; }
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
