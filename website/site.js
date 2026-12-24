{
const $ = (q, el = document) => el.querySelector(q), all = (q, el = document) => [...el.querySelectorAll(q)];
const still = matchMedia('(prefers-reduced-motion: reduce)');

// ---- the shell: a nautilus in 1-bit pixels, still for 3 seconds, then one sudden full turn. Its last chamber is only a ghost.
const N = 168, PAUSE = 3000, TURN = 600, T = 2 * Math.PI, B = Math.log(3) / T, STEP = T / 15, CHAMBERS = 41;
const BAYER = [0,32,8,40,2,34,10,42,48,16,56,24,50,18,58,26,12,44,4,36,14,46,6,38,60,28,52,20,62,30,54,22,3,35,11,43,1,33,9,41,51,19,59,27,49,17,57,25,15,47,7,39,13,45,5,37,63,31,55,23,61,29,53,21];
function draw(g, turn) {
  const img = g.createImageData(N, N), d = img.data, end = CHAMBERS * STEP, R = Math.log(N * .5);
  for (let y = 0; y < N; y++) for (let x = 0; x < N; x++) {
    const dx = x - N * .5, dy = y - N * .5, r = Math.hypot(dx, dy) || .1, a = Math.atan2(dy, dx) - turn;
    const low = (Math.log(r) - R) / B + end, phi = a + T * Math.ceil((low - a) / T);
    if (phi > end) continue;
    const u = (phi - low) / T, wall = r * (Math.exp(B * T * u) - 1), s = (phi + .5 * Math.sin(Math.PI * u)) / STEP, k = Math.floor(s), f = s - k;
    let v = 0;
    if (k < CHAMBERS - 1) v = wall < 2 ? 1 : f * STEP * r < 1.8 ? 0 : .06 + .94 * Math.pow(f, 1.5) * (1 - .45 * u);
    else if (k === CHAMBERS - 1) v = wall < 2 || f * STEP * r < 2 ? .5 : .14;
    if (v * 64 > BAYER[(y & 7) * 8 + (x & 7)] + .5) d.fill(255, (y * N + x) * 4, (y * N + x) * 4 + 4);
  }
  g.putImageData(img, 0, 0);
}
const shells = all('canvas.shell').map(c => { c.width = c.height = N; const g = c.getContext('2d'); draw(g, 0); return [c, g]; });
let shown = 0;
const spin = now => {
  const p = Math.max(0, now % (PAUSE + TURN) - PAUSE) / TURN;      // 0 while it rests
  const turn = still.matches ? 0 : T * (1 - Math.pow(1 - p, 3));   // starts at full speed, then settles
  if (turn !== shown) { shown = turn; for (const [c, g] of shells) if (c.offsetParent) draw(g, turn); }
  requestAnimationFrame(spin);
};
requestAnimationFrame(spin);

// ---- the demo: what foreshell really suggests after each of these commands
const term = $('.term');
if (term) {
  const STEPS = [
    ['', ['cd shop']], ['git i', ['git init']], ['', ['git add .']],
    ['', ['git commit -m "add readme"', 'git status']], ['', ['git push', 'git status']],
    ['npm in', ['npm install']], ['', ['npm run dev']],
  ];
  const screen = $('.screen', term), [bA, bM, bR] = all('button', term);
  let i, pick, open, full, log, timer;
  const el = (cls, text) => { const s = document.createElement('span'); s.className = cls; s.textContent = text; return s; };
  const where = n => n < 1 ? '~ $ ' : '~/shop $ ';
  function show() {
    screen.textContent = '';
    for (const l of log.slice(-6)) { const p = document.createElement('div'); p.textContent = l; screen.append(p); }
    const p = document.createElement('div'), done = i >= STEPS.length; p.append(where(i));
    if (done) p.append(el('cur', ' '));
    else {
      const [typed, opts] = STEPS[i], cmd = opts[pick];
      if (full) p.append(cmd, el('cur', ' '));
      else p.append(typed, el('cur', cmd[typed.length]), el('g', cmd.slice(typed.length + 1)));
      if (open && !full) opts.forEach((o, n) => p.append('\n', el(n === pick ? '' : 'g', (n === pick ? '  › ' : '    ') + o)));
    }
    screen.append(p);
    bA.disabled = done || full; bM.disabled = done || full || STEPS[i][1].length < 2; bR.disabled = !done && !full;
    bA.classList.toggle('on', !bA.disabled); bR.classList.toggle('on', !bR.disabled);
    bR.textContent = done ? '↺ Start over' : '↵ Run';
  }
  function start() { i = pick = 0; open = full = false; log = ['~ $ mkdir shop']; show(); }
  function accept() { if (i < STEPS.length && !full) { full = true; show(); } }
  function more() { if (i < STEPS.length && !full && STEPS[i][1].length > 1) { pick = (pick + 1) % STEPS[i][1].length; open = true; show(); } }
  function run() {
    if (i >= STEPS.length) return start();
    if (!full) return;
    log.push(where(i) + STEPS[i][1][pick]); i++; pick = 0; open = full = false; show();
  }
  const mine = f => () => { clearInterval(timer); f(); };
  bA.onclick = mine(accept); bM.onclick = mine(more); bR.onclick = mine(run);
  document.addEventListener('keydown', e => {
    const f = document.activeElement, inTerm = term.contains(f), box = term.getBoundingClientRect();
    if (e.metaKey || e.ctrlKey || e.altKey || !(inTerm || f === document.body && box.height && box.bottom > 0 && box.top < innerHeight)) return;
    const act = { ArrowRight: accept, ArrowDown: inTerm && more, Enter: f.tagName !== 'BUTTON' && run }[e.key];
    if (act) { e.preventDefault(); mine(act)(); }
  });
  start();
  if (!still.matches) timer = setInterval(() => { if (i >= STEPS.length) return clearInterval(timer); if (term.offsetParent) full ? run() : accept(); }, 1500);
}

// ---- copy buttons, table labels on phones
for (const b of all('.code button')) b.onclick = async () => {
  try { await navigator.clipboard.writeText($('pre', b.parentNode).textContent.trim()); b.textContent = 'Copied'; }
  catch { getSelection().selectAllChildren($('pre', b.parentNode)); b.textContent = 'Selected'; }
  setTimeout(() => b.textContent = 'Copy', 1600);
};
for (const c of all('.stack td:not(:first-child)')) { const t = c.closest('table').rows[0].cells[c.cellIndex].textContent; if (t) c.dataset.l = t; }
}
