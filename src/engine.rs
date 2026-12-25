//! What to offer: the ranker, the connections and the AI model, put together.
use crate::config::{Cfg, Home};
use crate::links::{self, Links};
use crate::model::{Cand, Context, Mode, Model, Weights, LLM};
use crate::providers::{self, Provider, Question};
use crate::store::{self, is_sensitive, is_usable, Event, Store, Usage};
use crate::util::{self, lock, log, now};
use crate::starters::Templates;
use crate::{msggen, starters};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const US: char = '\x1f';
pub const RS: char = '\x1e';
const CTX_LEN: usize = 8;

/// The candidates shown for one state of the line, to learn from once it runs.
struct Point {
    mode: Mode,
    cands: Vec<Cand>,
    has_prev: bool,
}

#[derive(Default)]
struct Session {
    history: VecDeque<Event>,
    last_rid: String,
    tmux: Option<(String, String)>,
    // About the current line, to learn from it and to measure whether we helped.
    points: IndexMap<String, Point>,
    shown_next: Option<String>,
    sources: Vec<(String, &'static str)>,
    accepts: Vec<(usize, String)>,
}

fn last_n(h: &VecDeque<Event>, n: usize) -> Vec<Event> {
    h.range(h.len().saturating_sub(n)..).cloned().collect()
}

/// Ranked options, after connections and starters had their say.
#[derive(Default)]
pub struct Decision {
    pub cands: Vec<Cand>,
    pub conf: f64,
    pub link: Option<i64>, // set when one of the person's connections won
    pub show: bool,
    typing: bool,
}

impl Decision {
    pub fn top(&self) -> Option<String> {
        self.cands.first().filter(|_| self.show).map(|c| c.cmd.clone())
    }
}

struct State {
    model: Model,
    sessions: HashMap<String, Session>,
    links: Links,
    templates: Templates,
    timeline: VecDeque<Event>, // every tab, in order
    dirty: u32,
}

/// Where an answer goes.
#[derive(Clone)]
pub enum Reply {
    Shell(Arc<Shell>),
    Waiting(mpsc::Sender<Vec<String>>), // someone waits for it; dropping this means "nothing"
}

pub struct Shell {
    out: Mutex<Box<dyn Write + Send>>,
    pub alive: AtomicBool,
}

impl Shell {
    pub fn new(out: Box<dyn Write + Send>) -> Arc<Shell> {
        Arc::new(Shell { out: Mutex::new(out), alive: AtomicBool::new(true) })
    }
    pub fn send(&self, fields: &[String]) {
        let line: Vec<_> = fields.iter().map(|f| f.replace('\n', &RS.to_string()).replace(US, " ")).collect();
        let line = line.join(&US.to_string()) + "\n";
        let mut out = lock(&self.out);
        if out.write_all(line.as_bytes()).and_then(|_| out.flush()).is_err() {
            self.alive.store(false, Ordering::Relaxed);
        }
    }
}

pub struct Engine {
    pub home: Home,
    pub cfg: Cfg,
    pub store: Store,
    st: Mutex<State>,
    worker: Mutex<Option<Arc<Worker>>>,
}

fn source_name(s: &str) -> &'static str {
    match s {
        "rule" => "pattern",
        "llm" => "ai",
        "connection" => "connection",
        "starter" => "starter",
        _ => "history",
    }
}

fn warn<T>(what: &str, r: rusqlite::Result<T>) {
    if let Err(e) = r {
        log(&format!("{what}: {e}"));
    }
}

impl State {
    fn session(&mut self, id: &str) -> &mut Session {
        self.sessions.entry(id.to_owned()).or_default()
    }

    fn learn(&mut self, ev: Event) {
        let st = self.sessions.entry(ev.session.clone()).or_default();
        if let Some(prev) = st.history.back() {
            self.templates.observe(&prev.cmd, &ev.cmd);
        }
        self.model.observe(&ev, &last_n(&st.history, CTX_LEN));
        st.history.push_back(ev.clone());
        if st.history.len() > 64 {
            st.history.pop_front();
        }
        self.timeline.push_back(ev);
        if self.timeline.len() > 500 {
            self.timeline.pop_front();
        }
    }

    /// The commands leading up to this prompt. A new tab continues from the other tabs: the
    /// last thing done in this folder today, or anywhere in the last half hour.
    fn before(&mut self, sid: &str, cwd: &str) -> Vec<Event> {
        let own = &self.session(sid).history;
        if !own.is_empty() {
            return last_n(own, CTX_LEN);
        }
        let (now, mut last) = (now(), None);
        for e in self.timeline.iter().rev().take_while(|e| now - e.ts <= 12.0 * 3600.0) {
            if !cwd.is_empty() && e.cwd.as_deref() == Some(cwd) {
                last = Some(e);
                break;
            }
            if last.is_none() && now - e.ts < 1800.0 {
                last = Some(e);
            }
        }
        let Some(last) = last else { return vec![] };
        let mut out: Vec<Event> =
            self.timeline.iter().rev().filter(|e| e.session == last.session && e.ts <= last.ts).take(CTX_LEN).cloned().collect();
        out.reverse();
        out
    }

    /// Give every option its final score (0-100) and put the highest first.
    ///
    /// * learned: foreshell's confidence in its best idea, and proportionally less for the rest
    /// * starters: how often they are right, from a first guess to what this person does
    /// * the person's connections: exactly the score they set; 0 removes the option
    fn decide(&mut self, cfg: &Cfg, ctx: &Context, cands: Vec<Cand>) -> Decision {
        let buf = ctx.buffer.as_str();
        // The confidence was calibrated on thousands of commands. Someone's first few dozen say
        // little yet, however clear they look.
        let n = self.model.n as f64;
        let conf = self.model.confidence(&cands, Mode::of(buf), !ctx.history.is_empty()).min((n + 1.0) / (n + 6.0));
        let mut all: IndexMap<String, Cand> = IndexMap::new();
        let best_score = cands.first().map_or(0.0, |c| c.score);
        for mut c in cands {
            c.last = 100.0 * conf * (c.score - best_score).max(-50.0).exp();
            all.insert(c.cmd.clone(), c);
        }
        let fits = |cmd: &str| cmd.starts_with(buf) && cmd != buf;
        let new = |cmd: &str, source| Cand { cmd: cmd.to_owned(), source, ..Default::default() };

        let prev = ctx.history.iter().rev().map(|e| e.cmd.clone()).find(|c| is_usable(c));
        let lower = self.model.lower();
        let mut written: Option<Option<String>> = None;
        let mut msg = || {
            let cwd = ctx.cwd.as_deref().filter(|_| ctx.use_git);
            written.get_or_insert_with(|| msggen::commit_message(cwd, prev.as_deref(), lower)).clone()
        };
        if cfg.starters {
            if let Some(prev) = &prev {
                for (cmd, score) in self.templates.after(prev, &mut msg) {
                    if fits(&cmd) {
                        let c = all.entry(cmd).or_insert_with_key(|k| new(k, "starter"));
                        if score > c.last {
                            (c.last, c.source) = (score, "starter");
                        }
                    }
                }
            }
            if !buf.is_empty() {
                for (n, cmd) in starters::complete(buf).into_iter().enumerate() {
                    // Below anything known about this person.
                    all.entry(cmd.into()).or_insert_with_key(|k| Cand { last: 1.0 - n as f64 / 10.0, ..new(k, "starter") });
                }
            }
        }
        self.links.refresh();
        let mut best: IndexMap<String, (i64, i64)> = IndexMap::new(); // command: score, connection
        for link in &self.links.items {
            let Some(env) = prev.as_ref().and_then(|p| links::matches(&link.when, p, false)) else { continue };
            // Without staged files there's no message to write. Someone who asked for this command
            // still gets it, up to the message.
            let filled = links::fill(&link.then, &env, &mut msg).or_else(|| {
                let cut = links::fill(&link.then, &env, &mut || Some("\u{1}".into())).filter(|_| link.score > 0)?;
                cut.split_once('\u{1}').map(|(start, _)| start.to_owned())
            });
            if let Some(cmd) = links::usable(filled) {
                let b = best.entry(cmd).or_insert((link.score, link.id));
                if b.0 < link.score {
                    *b = (link.score, link.id);
                }
            }
            if link.score == 0 || link.then.contains("{message}") {
                // The same command with another message counts as the same option.
                if let Some(same) = links::fill(&link.then, &env, &mut || Some("{message}".into())) {
                    for c in all.values_mut().filter(|c| links::matches(&same, &c.cmd, true).is_some()) {
                        c.last = c.last.min(link.score as f64);
                    }
                }
            }
        }
        for (cmd, (score, _)) in best.iter().filter(|b| fits(b.0)) {
            let c = all.entry(cmd.clone()).or_insert_with_key(|k| new(k, "connection"));
            (c.last, c.source) = (*score as f64, "connection");
        }
        let mut ranked: Vec<Cand> = all.into_values().filter(|c| c.last > 0.0).collect();
        ranked.sort_by(|a, b| b.last.total_cmp(&a.last));
        let typing = !buf.is_empty();
        let Some(top) = ranked.first() else { return Decision { typing, ..Default::default() } };
        let link = best.get(&top.cmd).map(|b| b.1);
        let bar = match typing {
            true => cfg.min_prefix,
            false if link.is_none() && top.bound => cfg.min_next.min(cfg.min_bound),
            false => cfg.min_next,
        };
        let conf = top.last / 100.0;
        Decision { conf, link, show: conf >= bar && (typing || cfg.next), typing, cands: ranked }
    }

    /// Remember what's on screen, and where each option came from.
    fn offered(&mut self, cfg: &Cfg, sid: &str, buffer: &str, top: Option<&str>, cands: &[Cand]) {
        let names: Vec<_> = cands
            .iter()
            .take(cfg.count)
            .rev()
            .map(|c| {
                let ai = c.v[LLM] != 0.0 && self.model.count.get(&c.cmd) == 0;
                (c.cmd.clone(), source_name(if ai { "llm" } else { c.source }))
            })
            .collect();
        let st = self.session(sid);
        if buffer.is_empty() {
            st.shown_next = top.map(str::to_owned);
        }
        for (cmd, source) in names {
            st.sources.retain(|s| s.0 != cmd);
            st.sources.push((cmd, source));
        }
    }
}

fn reply_fields(cfg: &Cfg, rid: &str, d: &Decision, top: Option<&str>) -> Vec<String> {
    let mut opts: Vec<String> = d.cands.iter().take(cfg.count).map(|c| c.cmd.clone()).collect();
    if let Some(t) = top.filter(|t| !opts.iter().any(|o| o == t)) {
        opts.truncate(cfg.count - 1);
        opts.insert(0, t.to_owned());
    }
    let list = if cfg.always && (d.typing || cfg.next) { "list" } else { "" };
    let mut f = vec!["S".into(), rid.into(), top.unwrap_or("").into(), list.into()];
    f.extend(opts);
    f
}

impl Engine {
    pub fn open(home: Home, cfg: Cfg, ai: bool) -> Result<Arc<Engine>, rusqlite::Error> {
        let store = Store::open(&home.db())?;
        let t = Instant::now();
        let purged = store.purge_sensitive()?;
        if purged > 0 {
            log(&format!("removed {purged} stored commands that look like they contain a secret"));
        }
        let mut st = State {
            model: Model::new(Weights::load(&home.weights())),
            sessions: HashMap::new(),
            links: Links::open(&home.links()),
            templates: Templates::open(&home),
            timeline: VecDeque::new(),
            dirty: 0,
        };
        let events = store.all()?;
        let n = events.len();
        for e in events {
            st.learn(e);
        }
        if ai {
            log(&format!("loaded {n} commands in {:.2}s", t.elapsed().as_secs_f64()));
        }
        let start = ai && cfg.llm.enabled;
        let eng = Arc::new(Engine { home, cfg, store, st: Mutex::new(st), worker: Mutex::new(None) });
        if start {
            let w = Arc::new(Worker::default());
            *lock(&eng.worker) = Some(w.clone());
            let e = eng.clone();
            std::thread::spawn(move || w.run(e));
        }
        Ok(eng)
    }

    /// Is the AI model there and answering?
    pub fn ai_ready(&self) -> bool {
        lock(&self.worker).as_ref().is_some_and(|w| w.ready.load(Ordering::Relaxed))
    }

    // -------------------------------------------------------------- record
    pub fn record(&self, sid: &str, exit: &str, ms: &str, cwd: &str, cmd: &str) {
        let cmd = cmd.trim_end_matches('\n');
        let int = |s: &str| s.parse::<f64>().ok().map(|x| x as i64);
        let ev = Event {
            ts: now(),
            session: sid.into(),
            cwd: Some(cwd.to_owned()).filter(|c| !c.is_empty()),
            cmd: cmd.into(),
            exit: int(exit),
            duration_ms: int(ms),
            source: "live".into(),
        };
        msggen::forget_staged();
        let mut st = lock(&self.st);
        let s = st.session(sid);
        let (points, shown) = (std::mem::take(&mut s.points), s.shown_next.take());
        let (sources, accepts) = (std::mem::take(&mut s.sources), std::mem::take(&mut s.accepts));
        if !is_usable(cmd) {
            return; // secret, private (leading space) or several lines: never stored
        }
        for p in points.values() {
            st.model.learn(&p.cands, cmd, p.mode, p.has_prev, false);
        }
        st.learn(ev.clone());
        st.dirty += 1;
        let save = st.dirty >= 20;
        drop(st);
        if let Some(ms) = ev.duration_ms.filter(|ms| *ms > 50_000) {
            warn("history", self.store.drop_from_file(cmd, ev.ts - ms as f64 / 1000.0));
        }
        warn("could not store a command", self.store.add_many(std::slice::from_ref(&ev)));
        let kept: Vec<_> = accepts.iter().filter(|a| cmd.starts_with(&a.1)).collect();
        let size = util::len(cmd);
        let filled = (0..size).filter(|i| kept.iter().any(|(from, text)| *from <= *i && *i < util::len(text))).count();
        let source = kept.last().and_then(|k| sources.iter().rev().find(|s| s.0.starts_with(&k.1)));
        let usage = Usage {
            ts: ev.ts,
            cmd_len: size as i64,
            shown: shown.is_some(),
            right: shown.as_deref() == Some(cmd),
            accepted: !kept.is_empty(),
            saved: filled.saturating_sub(kept.len()) as i64,
            source: source.map(|s| s.1.to_owned()),
        };
        warn("could not store a command", self.store.add_usage(&usage));
        if save {
            self.save();
        }
    }

    pub fn save(&self) {
        let mut st = lock(&self.st);
        st.dirty = 0;
        if let Err(e) = st.model.save_weights(&self.home.weights()) {
            log(&format!("could not save weights: {e}"));
        }
    }

    pub fn accepted(&self, sid: &str, typed: &str, text: &str) {
        let mut st = lock(&self.st);
        let s = st.session(sid);
        if s.accepts.len() < 50 {
            s.accepts.push((typed.parse().unwrap_or(0), text.to_owned()));
        }
    }

    pub fn tmux(&self, sid: &str, socket: &str, pane: &str) {
        lock(&self.st).session(sid).tmux = Some((socket.into(), pane.into()));
    }

    /// Pick up what's run in tabs and shells where foreshell isn't loaded.
    pub fn follow_history_files(&self, files: &[(&str, std::path::PathBuf)]) {
        let new = match store::new_in_files(&self.store, files, now()) {
            Ok(n) if n.is_empty() => return,
            Ok(n) => n,
            Err(e) => return log(&format!("reading the history files failed: {e}")),
        };
        warn("could not store commands", self.store.add_many(&new));
        log(&format!("picked up {} commands from other shells", new.len()));
        let mut st = lock(&self.st);
        for e in new {
            st.learn(e);
        }
    }

    // ------------------------------------------------------------- predict
    pub fn predict(&self, sid: &str, rid: &str, cwd: &str, buffer: &str) -> (Decision, Context) {
        let mut st = lock(&self.st);
        let history = st.before(sid, cwd);
        st.session(sid).last_rid = rid.into();
        let cwd = Some(cwd.to_owned()).filter(|c| !c.is_empty());
        let ctx = Context { history, cwd, buffer: buffer.into(), now: now(), use_git: true };
        let cands = st.model.rank(&ctx, None);
        let s = st.session(sid);
        if !cands.is_empty() && s.points.len() < 10 && !s.points.contains_key(buffer) {
            s.points.insert(buffer.into(), Point::of(&ctx, &cands));
        }
        let d = if buffer.starts_with(' ') { Decision { typing: true, ..Default::default() } } else { st.decide(&self.cfg, &ctx, cands) };
        st.offered(&self.cfg, sid, buffer, d.top().as_deref(), &d.cands);
        (d, ctx)
    }

    /// `kind` is P (zsh: more may follow), p (once) or w (once, and may wait for the AI model).
    pub fn answer(&self, to: &Arc<Shell>, sid: &str, rid: &str, cwd: &str, buffer: &str, kind: &str) {
        let (d, ctx) = self.predict(sid, rid, cwd, buffer);
        let worker = lock(&self.worker).clone().filter(|_| !buffer.starts_with(' '));
        let mut top = d.top();
        if kind == "w" && top.is_none() {
            top = d.cands.first().map(|c| c.cmd.clone()); // a key was pressed for this, so being unsure is fine
            if let (None, Some(w)) = (&top, &worker) {
                let (tx, rx) = mpsc::channel();
                w.submit(Job { to: Reply::Waiting(tx), sid: sid.into(), rid: rid.into(), ctx, first: None });
                let got = rx.recv_timeout(Duration::from_millis(self.cfg.llm.wait_ms)).ok();
                return to.send(&got.unwrap_or_else(|| vec!["S".into(), rid.into(), String::new(), String::new()]));
            }
        }
        to.send(&reply_fields(&self.cfg, rid, &d, top.as_deref()));
        let wanted = !buffer.trim().is_empty() || (self.cfg.llm.suggest_next && self.cfg.next);
        if let Some(w) = worker.filter(|_| kind == "P" && d.conf < self.cfg.llm.threshold && wanted) {
            w.submit(Job { to: Reply::Shell(to.clone()), sid: sid.into(), rid: rid.into(), ctx, first: top });
        }
    }

    /// For the command line and its menus: what would be offered, and why.
    pub fn query(&self, q: &Value) -> Value {
        let mut guard = lock(&self.st);
        let st = &mut *guard;
        let texts = |v: &Value| -> Vec<Event> {
            let one = |c: &str| Event { cmd: c.into(), ..Default::default() };
            v.as_array().into_iter().flatten().filter_map(Value::as_str).map(one).collect()
        };
        if q["after"].is_array() {
            // The final scores after each of these commands.
            let mut out = vec![];
            for prev in texts(&q["after"]) {
                let ctx = Context { history: vec![prev], now: now(), ..Default::default() };
                let cands = st.model.rank(&ctx, None);
                let d = st.decide(&self.cfg, &ctx, cands);
                let finals: serde_json::Map<_, _> = d.cands.iter().take(60).map(|c| (c.cmd.clone(), json!(util::round(c.last, 1)))).collect();
                out.push(json!({"top": d.top(), "finals": finals}));
            }
            return json!({"after": out});
        }
        let buffer = q["buffer"].as_str().unwrap_or("").to_owned();
        let known = q["sid"].as_str().and_then(|s| st.sessions.get(s));
        let history = known.map_or_else(|| texts(&q["history"]), |s| last_n(&s.history, CTX_LEN));
        let ctx = Context { history, cwd: q["cwd"].as_str().map(str::to_owned), buffer, now: now(), use_git: true };
        let cands = st.model.rank(&ctx, None);
        let d = st.decide(&self.cfg, &ctx, cands);
        let cands: Vec<_> = d.cands.iter().take(q["k"].as_u64().unwrap_or(5) as usize).map(|c| {
            let why: Vec<_> = st.model.explain(c, Mode::of(&ctx.buffer)).into_iter().take(4).map(|(f, x)| (f, util::round(x, 2))).collect();
            json!({"cmd": c.cmd, "score": c.last.round_ties_even() as i64, "source": source_name(c.source), "why": why})
        }).collect();
        json!({
            "confidence": d.conf,
            "shown": d.show,
            "ai": self.ai_ready(),
            "connection": d.link,
            "history": ctx.history.iter().map(|e| &e.cmd).collect::<Vec<_>>(),
            "candidates": cands,
        })
    }

    /// What the AI gets to see: this tab from the start, topped up from the other tabs.
    fn for_ai(&self, sid: &str) -> Vec<Event> {
        let mut st = lock(&self.st);
        let own: Vec<Event> = st.session(sid).history.iter().cloned().collect();
        match self.cfg.llm.context.as_str() {
            "none" => return vec![],
            "recent" => return own[own.len().saturating_sub(10)..].to_vec(),
            _ => {}
        }
        let others = st.timeline.iter().rev().filter(|e| e.session != sid).take(50usize.saturating_sub(own.len()));
        let mut room = 8000; // characters: Apple's model holds about 4,000 tokens
        let mut out: Vec<Event> = own.iter().rev().chain(others).take_while(|e| {
            room -= util::len(&e.cmd) as i64 + 12;
            room >= 0
        }).cloned().collect();
        out.reverse();
        out
    }
}

impl Point {
    fn of(ctx: &Context, cands: &[Cand]) -> Point {
        Point { mode: Mode::of(&ctx.buffer), cands: cands.iter().take(20).cloned().collect(), has_prev: !ctx.history.is_empty() }
    }
}

// ---------------------------------------------------------------- the AI model
// Runs apart from the requests, and only replies when it beats the ranker.
struct Job {
    to: Reply,
    sid: String,
    rid: String,
    ctx: Context,
    first: Option<String>, // what the ranker offered
}

impl Job {
    /// A key was pressed for this: answer even when unsure.
    fn asked(&self) -> bool {
        matches!(self.to, Reply::Waiting(_))
    }
}

#[derive(Default)]
struct Worker {
    jobs: Mutex<(Vec<Job>, bool)>, // and whether the model turned out not to work
    wake: Condvar,
    ready: AtomicBool,
}

impl Worker {
    fn submit(&self, job: Job) {
        let mut j = lock(&self.jobs);
        if j.1 {
            return;
        }
        j.0.retain(|x| x.sid != job.sid); // only the newest request of each shell matters
        j.0.push(job);
        self.wake.notify_one();
    }

    fn run(&self, eng: Arc<Engine>) {
        let lc = &eng.cfg.llm;
        let t = Instant::now();
        let mut model = match Provider::load(&eng.home, lc) {
            Ok(m) => m,
            Err(e) => {
                log(&format!("AI off: {e}"));
                *lock(&self.jobs) = (vec![], true);
                *lock(&eng.worker) = None;
                return;
            }
        };
        if lc.provider == "apple" {
            // The first answer is the slowest; have it happen before anyone waits.
            let _ = model.ask(&Question { buffer: "ls ".into(), max_tokens: 8, ..Default::default() });
        }
        self.ready.store(true, Ordering::Relaxed);
        log(&format!("AI ready: {} ({:.1}s)", providers::describe(lc), t.elapsed().as_secs_f64()));
        let mut last_error = String::new();
        loop {
            let job = self.next(Duration::from_millis(lc.debounce_ms));
            match Self::handle(&eng, &mut model, job) {
                Ok(()) => last_error.clear(),
                Err(e) if e.0 != last_error => {
                    log(&format!("AI: {e}")); // a server that's down shouldn't fill the log
                    last_error = e.0;
                }
                Err(_) => {}
            }
        }
    }

    fn next(&self, pause: Duration) -> Job {
        let mut j = lock(&self.jobs);
        while j.0.is_empty() {
            j = self.wake.wait(j).unwrap_or_else(|e| e.into_inner());
        }
        // Typing: wait for a pause, so that a burst of keys is one question, not ten.
        while !j.0.iter().any(Job::asked) {
            let (g, t) = self.wake.wait_timeout(j, pause).unwrap_or_else(|e| e.into_inner());
            j = g;
            if t.timed_out() {
                break;
            }
        }
        let i = j.0.iter().position(Job::asked).unwrap_or(0);
        j.0.remove(i)
    }

    fn handle(eng: &Engine, model: &mut Provider, job: Job) -> Result<(), links::Problem> {
        let (lc, buffer) = (&eng.cfg.llm, job.ctx.buffer.as_str());
        let alive = if let Reply::Shell(s) = &job.to { s.alive.load(Ordering::Relaxed) } else { true };
        let pane = {
            let mut st = lock(&eng.st);
            let s = st.session(&job.sid);
            if s.last_rid != job.rid || !alive || providers::is_destructive(buffer) {
                return Ok(()); // something else was typed already
            }
            s.tmux.clone()
        };
        let t = Instant::now();
        let q = Question {
            history: eng.for_ai(&job.sid),
            cwd: job.ctx.cwd.clone(),
            git: job.ctx.cwd.as_deref().and_then(msggen::git_summary),
            buffer: buffer.into(),
            screen: if lc.screen { screen(pane.as_ref()) } else { String::new() },
            max_tokens: lc.max_tokens,
        };
        let Some(cmd) = model.ask(&q)?.filter(|c| is_usable(c) && !providers::is_destructive(c)) else { return Ok(()) };
        let took = t.elapsed().as_millis();
        let mut st = lock(&eng.st);
        if st.session(&job.sid).last_rid != job.rid {
            return Ok(());
        }
        let cands = st.model.rank(&job.ctx, Some(&cmd));
        let s = st.session(&job.sid);
        if s.points.contains_key(buffer) || s.points.len() < 10 {
            s.points.insert(buffer.into(), Point::of(&job.ctx, &cands));
        }
        let d = st.decide(&eng.cfg, &job.ctx, cands);
        let mut top = d.top();
        // Nothing else to offer on an empty prompt: show its idea if that was asked for.
        if top.is_none() && buffer.is_empty() && (job.asked() || lc.suggest_next) && d.cands.iter().any(|c| c.cmd == cmd) {
            top = Some(cmd.clone());
        }
        st.offered(&eng.cfg, &job.sid, buffer, top.as_deref(), &d.cands);
        drop(st);
        let fields = reply_fields(&eng.cfg, &job.rid, &d, top.as_deref());
        let changed = top != job.first;
        if top.is_some() && (changed || fields[4..].contains(&cmd)) {
            match &job.to {
                Reply::Shell(s) => s.send(&fields),
                Reply::Waiting(tx) => drop(tx.send(fields)),
            }
        }
        log(&format!("ai {took}ms buffer={}ch -> {}", util::len(buffer), if changed { "replaced" } else { "kept" }));
        Ok(())
    }
}

/// The end of what's on screen, minus lines that look like they hold a secret.
fn screen(pane: Option<&(String, String)>) -> String {
    let Some((socket, pane)) = pane else { return String::new() };
    if !pane.strip_prefix('%').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
        return String::new();
    }
    let exe = util::which("tmux").unwrap_or_else(|| "/opt/homebrew/bin/tmux".into());
    let text = util::output(&exe.to_string_lossy(), &["-S", socket, "capture-pane", "-p", "-J", "-S", "-100", "-t", pane], 1.0);
    let lines: Vec<_> = text.lines().map(str::trim_end).filter(|l| !l.is_empty() && !is_sensitive(l)).collect();
    let text = lines.join("\n");
    let skip = util::len(&text).saturating_sub(3000);
    text.chars().skip(skip).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fake_server, Dir, Fake};
    use crate::{board, config};

    fn engine(d: &Dir, over: Value) -> Arc<Engine> {
        let mut v = d.home().load();
        for (k, x) in over.as_object().unwrap() {
            config::set(&mut v, k, x.clone());
        }
        let ai = over["llm.url"].is_string();
        Engine::open(d.home(), Cfg::of(&v), ai).unwrap()
    }
    fn run(e: &Engine, sid: &str, cwd: &str, cmds: &[&str]) {
        for c in cmds {
            e.record(sid, "0", "1", cwd, c);
        }
    }
    fn after(e: &Engine, prev: &str, buffer: &str) -> (Vec<(String, i64)>, Value) {
        let r = e.query(&json!({"history": [prev], "buffer": buffer, "k": 30}));
        let c = r["candidates"].as_array().unwrap().iter().map(|c| (c["cmd"].as_str().unwrap().into(), c["score"].as_i64().unwrap())).collect();
        (c, r)
    }
    fn first(e: &Engine, prev: &str, buffer: &str) -> String {
        after(e, prev, buffer).0.first().map_or(String::new(), |c| c.0.clone())
    }
    fn put(d: &Dir, when: &str, then: &str, score: i64) -> i64 {
        Links::open(&d.home().links()).put(&json!(when), &json!(then), &json!(score), None).unwrap().id
    }
    fn pushes(e: &Engine) {
        run(e, "s", "/w", &["git add a.py", "git push", "git add b.py", "git push", "git add c.py", "git push"]);
    }

    // ------------------------------------------------------------ starters
    #[test]
    fn day_one() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        assert!(first(&e, "mkdir photos", "") == "cd photos" && after(&e, "mkdir photos", "").1["shown"] == true);
        assert_eq!(first(&e, "git clone https://github.com/me/app.git", ""), "cd app");
        assert_eq!(first(&e, "git clone https://github.com/me/app", ""), "cd app");
        assert_eq!(first(&e, "pwd", "git s"), "git status");
        assert!(after(&engine(&d, json!({"suggestions.starters": false})), "mkdir photos", "").0.is_empty());
        run(&e, "s", "/w", &["git stash list"]);
        assert_eq!(first(&e, "pwd", "git st"), "git stash list"); // your own commands come first
    }

    #[test]
    fn starters_fade_as_habits_form() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        assert_eq!(after(&e, "mkdir x", "").0[0], ("cd x".into(), 85));
        for i in 0..40 {
            run(&e, "s", "/w", &[&format!("mkdir d{i}"), "code ."]);
        }
        assert_eq!(first(&e, "mkdir x", ""), "code .");
    }

    // -------------------------------------------------------- final scores
    #[test]
    fn your_commit_is_offered_with_or_without_staged_files() {
        let (d, repo) = (Dir::new(), Dir::new());
        let e = engine(&d, json!({}));
        run(&e, "s", "/w", &["git add .", "git status", "git add .", "git status", "git add .", "git status"]);
        put(&d, "git add ...", "git commit -m \"{message}\"", 100);
        let cwd = repo.path().to_str().unwrap();
        let git = |args: &[&str]| assert!(std::process::Command::new("git").arg("-C").arg(cwd).args(args).output().unwrap().status.success());
        let offered = || {
            e.record("t", "0", "1", cwd, "git add .");
            let r = e.query(&json!({"sid": "t", "cwd": cwd}));
            assert!(r["shown"] == true && r["candidates"][0]["score"] == 100);
            r["candidates"][0]["cmd"].as_str().unwrap().to_owned()
        };
        git(&["init", "-q"]);
        assert_eq!(offered(), "git commit -m \""); // nothing to write about, so that part is yours
        std::fs::write(repo.path().join("a.py"), "").unwrap();
        git(&["add", "."]);
        assert_eq!(offered().to_lowercase(), "git commit -m \"add a.py\"");
        std::fs::write(repo.path().join("b.py"), "").unwrap();
        git(&["add", "."]); // right after, so not from what was remembered
        assert_eq!(offered().to_lowercase(), "git commit -m \"add a.py and b.py\"");
    }

    #[test]
    fn the_number_you_set_is_the_number_that_counts() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        for _ in 0..5 {
            run(&e, "s", "/w", &["make", "make test"]);
        }
        put(&d, "make", "make install", 70);
        let id = put(&d, "make", "make docs", 71);
        put(&d, "make", "make test", 5); // learned, but turned down
        let (c, r) = after(&e, "make", "");
        assert_eq!(c[..2], [("make docs".into(), 71), ("make install".into(), 70)]);
        assert!(c.contains(&("make test".into(), 5)) && r["confidence"] == 0.71 && r["connection"] == id);
    }

    #[test]
    fn highest_score_wins_and_zero_means_never_there() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        pushes(&e);
        assert_eq!(first(&e, "git add z.py", ""), "git push");
        put(&d, "git add {f}", "git diff --cached {f}", 100);
        assert_eq!(first(&e, "git add z.py", ""), "git diff --cached z.py");
        assert_eq!(first(&e, "git add z.py", "git p"), "git push"); // typing something else rules it out
        put(&d, "git add {f}", "git diff --cached {f}", 1);
        assert_eq!(first(&e, "git add z.py", ""), "git push");
        put(&d, "git add ...", "git push", 0);
        let has = |prev| after(&e, prev, "").0.iter().any(|c| c.0 == "git push");
        assert!(!has("git add z.py") && has("ls"));
        run(&e, "s", "/w", &["git add d.py", "git commit -m \"my words\""]);
        put(&d, "git add ...", "git commit -m \"{message}\"", 0); // whatever the message is
        assert!(!after(&e, "git add d.py", "").0.iter().any(|c| c.0.contains("commit")));
    }

    #[test]
    fn reused_arguments_get_a_lower_bar() {
        let d = Dir::new();
        let e = engine(&d, json!({"suggestions.starters": false}));
        run(&e, "s", "/w", &["mkdir aa", "cd aa", "ls", "mkdir bb", "cd bb", "ls", "mkdir cc"]);
        assert_eq!(e.predict("s", "1", "/w", "").0.top().unwrap(), "cd cc");
        let strict = engine(&d, json!({"min_confidence_next": 1.0, "min_confidence_bound": 1.0, "suggestions.starters": false}));
        assert_eq!(strict.predict("s", "1", "/w", "").0.top(), None);
    }

    #[test]
    fn options_reach_the_shell_in_order() {
        let d = Dir::new();
        for (n, s) in [(1, 40), (2, 90), (3, 60), (4, 50)] {
            put(&d, "make", &format!("echo {n}"), s);
        }
        let reply = |over: Value, buffer: &str| {
            let e = engine(&d, over);
            run(&e, "s", "/w", &["make"]);
            let p = e.predict("s", "1", "/w", buffer).0;
            reply_fields(&e.cfg, "1", &p, p.top().as_deref())
        };
        let always = |next: bool| json!({"suggestions.count": 3, "suggestions.list": "always", "suggestions.next": next});
        assert_eq!(reply(always(true), ""), ["S", "1", "echo 2", "list", "echo 2", "echo 3", "echo 4"]);
        // `next` off: nothing appears before you type, not even the list
        assert_eq!(reply(always(false), ""), ["S", "1", "", "", "echo 2", "echo 3", "echo 4"]);
        assert_eq!(reply(always(false), "echo")[3], "list");
    }

    #[test]
    fn usage_is_measured() {
        let d = Dir::new();
        let e = engine(&d, json!({"min_confidence_next": 0.0, "suggestions.starters": false}));
        pushes(&e);
        run(&e, "s", "/w", &["git add q.py"]);
        assert_eq!(e.predict("s", "1", "/w", "").0.top().unwrap(), "git push");
        e.accepted("s", "0", "git push");
        run(&e, "s", "/w", &["git push"]);
        let u = e.store.usage().unwrap().pop().unwrap();
        assert_eq!((u.cmd_len, u.shown, u.right, u.accepted, u.saved), (8, true, true, true, 7));
        assert!(["history", "pattern"].contains(&u.source.unwrap().as_str()));
        e.predict("s", "2", "/w", "");
        e.accepted("s", "0", "something else"); // accepted, then changed their mind
        run(&e, "s", "/w", &["ls"]);
        let u = e.store.usage().unwrap().pop().unwrap();
        assert_eq!((u.accepted, u.saved), (false, 0));
    }

    #[test]
    fn stored_secrets_are_removed() {
        let d = Dir::new();
        let ev = |c: &str| Event { ts: 1.0, session: "s".into(), cmd: c.into(), source: "live".into(), ..Default::default() };
        Store::open(&d.home().db()).unwrap().add_many(&["ls", "mysql -phunter2", "pwd"].map(ev)).unwrap();
        let e = engine(&d, json!({}));
        assert_eq!(e.store.all().unwrap().iter().map(|e| e.cmd.as_str()).collect::<Vec<_>>(), ["ls", "pwd"]);
        assert_eq!(lock(&e.st).model.count.get("mysql -phunter2"), 0);
        for f in std::fs::read_dir(d.path()).unwrap().flatten() {
            assert!(!std::fs::read(f.path()).unwrap().windows(7).any(|w| w == b"hunter2"), "{:?}", f.path());
        }
    }

    // --------------------------------------------------------------- board
    #[test]
    fn board_groups_every_source_with_real_scores() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        run(&e, "s", "/w", &["git add a.py", "git commit -m \"x\"", "git add b.py", "git push", "git add c.py", "git push"]);
        put(&d, "git add {f}", "git diff --cached {f}", 77);
        let t = |a: &str, b: &str, k| (a.to_owned(), b.to_owned(), k);
        let rows = links::learned(&[t("git add a.py", "git commit -m \"x\"", 1), t("git add b.py", "git push", 2)], 1);
        let finals = |c: &[String]| e.query(&json!({"after": c}))["after"].as_array().cloned();
        let groups = board::build(&rows, &Links::open(&d.home().links()).items, &Templates::open(&d.home()).all, &finals);
        // `git add {f}` and `git add ...` are the same kind of command
        let add: Vec<_> = groups.iter().filter(|g| g["when"].as_str().unwrap().starts_with("git add")).collect();
        assert_eq!(add.len(), 1);
        let opts = add[0]["options"].as_array().unwrap();
        let opt = |then: &str| opts.iter().find(|o| o["then"] == then).unwrap();
        assert_eq!(opt("git diff --cached {f}")["score"], 77);
        assert!(opt("git push")["kind"] == "learned" && opt("git status")["kind"] == "starter");
        assert!(opt("git commit -m \"{message}\"")["score"].as_i64().unwrap() > 0);
        assert!(opts[0]["offered"] == true && opts.iter().filter(|o| o["offered"] == true).count() == 1);
        assert_eq!(opts[0]["score"], *opts.iter().map(|o| &o["score"]).max_by_key(|s| s.as_i64()).unwrap());
    }

    // ------------------------------------------------------------ all tabs
    #[test]
    fn a_new_tab_continues_from_the_others() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        run(&e, "one", "/w", &["mkdir photos"]);
        run(&e, "two", "/elsewhere", &["ls"]);
        assert_eq!(e.predict("new", "1", "/w", "").0.top().unwrap(), "cd photos"); // the same folder wins over the latest
        run(&e, "new", "/w", &["pwd"]);
        let h = e.predict("new", "2", "/w", "").1.history;
        assert!(h.len() == 1 && h[0].cmd == "pwd"); // then it's on its own
    }

    #[test]
    fn ai_sees_this_tab_topped_up_from_the_others() {
        let d = Dir::new();
        let fill = |e: &Engine| {
            (0..60).for_each(|i| run(e, "one", "/w", &[&format!("echo {i}")]));
            run(e, "two", "/w", &["make"]);
        };
        let e = engine(&d, json!({}));
        fill(&e);
        let seen: Vec<_> = e.for_ai("two").into_iter().map(|e| e.cmd).collect();
        assert_eq!((seen.len(), seen[49].as_str(), seen[48].as_str()), (50, "make", "echo 59"));
        assert_eq!(e.for_ai("one").len(), 60);
        assert_eq!(engine(&d, json!({"llm.context": "recent"})).for_ai("one").len(), 10);
        assert!(engine(&d, json!({"llm.context": "none"})).for_ai("one").is_empty());
    }

    #[test]
    fn commands_from_shells_without_foreshell() {
        let d = Dir::new();
        let hist = d.path().join("hist");
        let files = [("zsh", hist.clone())];
        let now = now();
        let line = |ago: f64, cmd: &str| format!(": {}:0;{cmd}\n", (now - ago) as i64);
        let e = engine(&d, json!({}));
        let cmds = || {
            let mut c: Vec<_> = e.store.all().unwrap().into_iter().map(|e| e.cmd).collect();
            c.sort();
            c
        };
        std::fs::write(&hist, line(900.0, "before foreshell")).unwrap();
        e.follow_history_files(&files); // the first look only sets the starting point
        assert!(cmds().is_empty());
        e.store.set_mark(now - 800.0).unwrap();
        let seen = Event { ts: now - 295.0, session: "s".into(), cmd: "seen here".into(), duration_ms: Some(5000), source: "live".into(), ..Default::default() };
        e.store.add_many(&[seen]).unwrap();
        let more = [(700.0, "make other"), (300.0, "seen here"), (200.0, "export API_KEY=abc"), (5.0, "still running")];
        std::fs::write(&hist, line(900.0, "before foreshell") + &more.map(|m| line(m.0, m.1)).concat()).unwrap();
        e.follow_history_files(&files);
        assert_eq!(cmds(), ["make other", "seen here"]);
        assert_eq!(lock(&e.st).model.count.get("make other"), 1);
        e.store.forget("make other").unwrap();
        e.follow_history_files(&files);
        assert_eq!(cmds(), ["seen here"]); // forgotten stays forgotten
    }

    // ---------------------------------------------------------- the AI model
    #[derive(Clone, Default)]
    struct Wire(Arc<Mutex<Vec<Vec<String>>>>);
    impl Write for Wire {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let f: Vec<_> = std::str::from_utf8(b).unwrap().trim_end().split(US).map(str::to_owned).collect();
            assert!(f[2].is_empty() || f[4..].contains(&f[2]));
            lock(&self.0).push(f[..3].to_vec());
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Wire {
        fn lines(&self) -> Vec<Vec<String>> {
            lock(&self.0).clone()
        }
        fn shell(&self) -> Arc<Shell> {
            Shell::new(Box::new(self.clone()))
        }
    }
    fn wait(what: impl Fn() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !what() {
            assert!(Instant::now() < end, "waited too long");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn with_ai(d: &Dir, srv: &Fake, next: bool) -> Arc<Engine> {
        let e = engine(d, json!({"llm.provider": "server", "llm.url": srv.url, "llm.debounce_ms": 40, "llm.suggest_next": next,
                                 "suggestions.starters": false}));
        wait(|| e.ai_ready());
        e
    }
    const TAR: &str = "tar -czf backup.tgz backup";

    #[test]
    fn zsh_gets_the_ai_answer_later_and_bursts_ask_once() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let (e, shell) = (with_ai(&d, &srv, false), w.shell());
        for (i, b) in ["t", "ta", "tar", "tar "].iter().enumerate() {
            e.answer(&shell, "s", &(i + 1).to_string(), "/w", b, "P");
        }
        wait(|| w.lines().contains(&vec!["S".into(), "4".into(), TAR.into()]));
        assert!(w.lines()[..4].iter().all(|l| l[2].is_empty()) && lock(&srv.seen).len() == 1);
    }

    #[test]
    fn empty_prompt_is_only_guessed_when_wanted() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        with_ai(&d, &srv, false).answer(&w.shell(), "s", "1", "/w", "", "P");
        std::thread::sleep(Duration::from_millis(200));
        assert!(lock(&srv.seen).is_empty());
        let e = with_ai(&d, &srv, true);
        e.answer(&w.shell(), "s", "1", "/w", "", "P");
        wait(|| w.lines().last().unwrap()[2] == TAR);
    }

    #[test]
    fn bash_key_press_waits_for_the_ai_but_the_prompt_never_does() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let e = with_ai(&d, &srv, false);
        let ask = |rid: &str, buffer: &str, kind: &str| {
            e.answer(&w.shell(), "s", rid, "/w", buffer, kind);
            w.lines().pop().unwrap()[2].clone()
        };
        assert_eq!(ask("1", "tar ", "p"), "");
        assert_eq!(ask("2", "tar ", "w"), TAR);
        *lock(&srv.status) = 500;
        let t = Instant::now();
        assert_eq!(ask("3", "zip ", "w"), ""); // a broken model answers empty, promptly
        assert!(t.elapsed().as_secs() < 2);
        *lock(&srv.status) = 200;
        for (typed, answer) in [("mysql ", "mysql -phunter2"), ("git r", "git reset --hard")] {
            *lock(&srv.answer) = answer.into();
            assert_eq!(ask("4", typed, "w"), "", "never a secret or something destructive");
        }
    }

    #[test]
    fn the_screen_is_read_from_tmux_without_secrets() {
        assert!(screen(None).is_empty() && ["", "%1; rm x", "0", "%"].iter().all(|p| screen(Some(&("/tmp/s".into(), p.to_string()))).is_empty()));
        let Some(tmux) = util::which("tmux") else { return };
        let d = Dir::new();
        let sock = d.path().join("s").to_string_lossy().into_owned();
        let tm = |args: &[&str]| util::output(&tmux.to_string_lossy(), &[&["-f", "/dev/null", "-S", &sock], args].concat(), 5.0);
        tm(&["new-session", "-d", "-x", "80", "-y", "20", "printf 'error: no module x\\nAPI_KEY=abcdef123456\\n'; sleep 20"]);
        let at = (sock.clone(), tm(&["list-panes", "-F", "#{pane_id}"]));
        let ok = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            screen(Some(&at)).contains("no module x")
        });
        let text = screen(Some(&at));
        tm(&["kill-server"]);
        assert!(ok && !text.contains("abcdef"), "{text}");
    }
}
