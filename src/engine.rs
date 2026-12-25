//! What to offer: the ranker, the connections and the AI model, put together.
use crate::config::{Cfg, Home};
use crate::links::{self, Links};
use crate::model::{Cand, Context, Model, Weights, LLM};
use crate::providers::{self, Provider, Question};
use crate::store::{self, is_sensitive, is_usable, Event, Store, Usage};
use crate::util::{self, lock, log, now};
use crate::follow::{self, Follow};
use crate::{msggen, starters};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const US: char = '\x1f';
pub const RS: char = '\x1e';
const CTX_LEN: usize = 8;
const OPTIONS: usize = 5; // to choose from
const KEEP: usize = 5; // connections, for each command
const PAUSE: Duration = Duration::from_millis(120); // in typing, before the AI is asked
const BASH_WAIT: Duration = Duration::from_secs(3); // how long the right arrow may wait for it

/// The candidates shown for one state of the line, to learn from once it runs.
struct Point {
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
    first: Option<String>, // the first thing offered
    sources: Vec<(String, &'static str)>,
    accepts: Vec<(usize, String)>,
    start: String, // the line as we first saw it
    dismissed: Option<String>,
}

fn last_n(h: &VecDeque<Event>, n: usize) -> Vec<Event> {
    h.range(h.len().saturating_sub(n)..).cloned().collect()
}

/// What to offer, the first one as grey text.
#[derive(Default)]
pub struct Decision {
    pub cands: Vec<Cand>,
    pub conf: f64,
    pub link: Option<i64>, // set when one of the person's connections won
    pub show: bool,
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
    follow: Follow,
    since: f64, // connections are learned from what ran after this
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

/// 127: there's no such command, so it's a typo or something not installed.
fn follow_up(f: &mut Follow, since: f64, prev: &str, ev: &Event, chosen: bool) {
    if ev.ts >= since && ev.exit != Some(127) {
        f.observe(prev, &ev.cmd, ev.ts, chosen);
    }
}

/// Connections as they are after all of these commands.
pub fn connections(home: &Home, cfg: &Cfg, links: &Links, events: &[Event], since: f64, chosen: &HashSet<u64>) -> Follow {
    let templates = if cfg.starters { starters::templates(home) } else { vec![] };
    let mut f = Follow::new(templates, links.items.iter().chain(&links.removed).cloned().collect(), KEEP);
    let mut last: HashMap<&str, &str> = HashMap::new();
    for e in events {
        if let Some(prev) = last.insert(&e.session, &e.cmd) {
            follow_up(&mut f, since, prev, e, chosen.contains(&e.ts.to_bits()));
        }
    }
    f
}

/// When the AI's ideas were taken: they count as connections from the first time.
fn from_ai(store: &Store) -> HashSet<u64> {
    let all = store.usage().unwrap_or_default();
    all.into_iter().filter(|u| u.accepted && u.source.as_deref() == Some("ai")).map(|u| u.ts.to_bits()).collect()
}

impl State {
    fn session(&mut self, id: &str) -> &mut Session {
        self.sessions.entry(id.to_owned()).or_default()
    }

    /// `chosen`: this was the AI's idea.
    fn learn(&mut self, ev: &Event, chosen: bool) {
        if let Some(prev) = self.sessions.get(&ev.session).and_then(|s| s.history.back()) {
            follow_up(&mut self.follow, self.since, &prev.cmd, ev, chosen);
        }
        self.learn_ranking(ev);
    }

    fn learn_ranking(&mut self, ev: &Event) {
        let st = self.sessions.entry(ev.session.clone()).or_default();
        self.model.observe(ev, &last_n(&st.history, CTX_LEN));
        st.history.push_back(ev.clone());
        if st.history.len() > 64 {
            st.history.pop_front();
        }
        self.timeline.push_back(ev.clone());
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

    /// Put everything that fits in order:
    ///
    /// 1. connections, the likeliest first
    /// 2. the AI's idea, if a connection is what's offered
    /// 3. the best matches from the history, among them the AI's idea if there's no connection
    /// 4. common commands, and programs on this computer
    ///
    /// So something is offered whenever anything fits. Nothing is, before anything is typed.
    fn decide(&mut self, cfg: &Cfg, ctx: &Context, cands: Vec<Cand>) -> Decision {
        let buf = ctx.buffer.as_str();
        let fits = |cmd: &str| cmd.starts_with(buf) && cmd != buf;
        let prev = ctx.history.iter().rev().map(|e| e.cmd.clone()).find(|c| is_usable(c));
        let lower = self.model.lower();
        let mut written: Option<Option<String>> = None;
        let mut msg = || {
            let cwd = ctx.cwd.as_deref().filter(|_| ctx.use_git);
            written.get_or_insert_with(|| msggen::commit_message(cwd, prev.as_deref(), lower)).clone()
        };
        let mut all: IndexMap<String, Cand> = IndexMap::new();
        let mut link = None;
        for n in prev.as_ref().map_or(vec![], |p| self.follow.after(p, &mut msg)).into_iter().filter(|n| fits(&n.cmd)) {
            if all.is_empty() {
                link = n.yours;
            }
            // Keep what the ranker knows about it, to learn from.
            let c = cands.iter().find(|c| c.cmd == n.cmd).cloned().unwrap_or_default();
            all.insert(n.cmd.clone(), Cand { cmd: n.cmd, source: "connection", share: Some(n.share), ..c });
        }
        if buf.is_empty() {
            return Decision { cands: all.into_values().collect(), link, ..Default::default() };
        }
        let n = self.model.n as f64;
        let conf = match all.values().next().and_then(|c| c.share) {
            Some(share) => share,
            // Calibrated on thousands of commands. Someone's first few dozen say little yet.
            None => self.model.confidence(&cands, !ctx.history.is_empty()).min((n + 1.0) / (n + 6.0)),
        };
        let never = prev.as_ref().map_or(vec![], |p| self.follow.never(p));
        let mut rest = cands;
        if !all.is_empty() {
            rest.sort_by_key(|c| c.v[LLM] == 0.0); // stable, so only the AI's idea moves
        }
        for c in rest.into_iter().filter(|c| !never.iter().any(|x| follow::rules_out(x, &c.cmd))) {
            all.entry(c.cmd.clone()).or_insert(c);
        }
        let more = if cfg.starters { starters::complete(buf) } else { vec![] };
        let programs = if cfg.starters && all.is_empty() && more.is_empty() { starters::programs(buf) } else { vec![] };
        for cmd in more.into_iter().map(str::to_owned).chain(programs) {
            if !never.iter().any(|x| follow::rules_out(x, &cmd)) {
                all.entry(cmd.clone()).or_insert(Cand { cmd, source: "starter", ..Default::default() });
            }
        }
        Decision { conf: if all.is_empty() { 0.0 } else { conf }, link, show: !all.is_empty(), cands: all.into_values().collect() }
    }

    /// Remember what's on screen, and where each option came from.
    fn offered(&mut self, sid: &str, buffer: &str, top: Option<&str>, cands: &[Cand]) {
        let names: Vec<_> = cands
            .iter()
            .take(OPTIONS)
            .rev()
            .map(|c| {
                let ai = c.v[LLM] != 0.0 && self.model.count.get(&c.cmd) == 0;
                (c.cmd.clone(), source_name(if ai { "llm" } else { c.source }))
            })
            .collect();
        let st = self.session(sid);
        if !buffer.is_empty() && (st.start.is_empty() || !buffer.starts_with(&st.start)) {
            st.start = buffer.to_owned();
        }
        if st.first.is_none() && !buffer.is_empty() {
            st.first = top.map(str::to_owned);
        }
        for (cmd, source) in names {
            st.sources.retain(|s| s.0 != cmd);
            st.sources.push((cmd, source));
        }
    }
}

fn reply_fields(cfg: &Cfg, rid: &str, d: &Decision, top: Option<&str>) -> Vec<String> {
    // The AI's idea is one of the options, however many others there are.
    let ai = d.cands.iter().position(|c| c.v[LLM] != 0.0).filter(|&i| i >= OPTIONS);
    let mut opts: Vec<String> = d.cands.iter().take(OPTIONS).map(|c| c.cmd.clone()).collect();
    if let Some(i) = ai {
        opts[OPTIONS - 1] = d.cands[i].cmd.clone();
    }
    if let Some(t) = top.filter(|t| !opts.iter().any(|o| o == t)) {
        opts.truncate(OPTIONS - 1);
        opts.insert(0, t.to_owned());
    }
    let list = if cfg.always && d.show { "list" } else { "" };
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
            follow: Follow::default(),
            since: store.since_mark()?.unwrap_or(0.0),
            timeline: VecDeque::new(),
            dirty: 0,
        };
        let events = store.all()?;
        let n = events.len();
        let chosen = from_ai(&store);
        for e in &events {
            st.learn_ranking(e);
        }
        st.follow = connections(&home, &cfg, &st.links, &events, st.since, &chosen);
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

    /// Everything known, including what the person changed in their connections just now.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut st = lock(&self.st);
        if st.links.refresh() {
            match self.store.all() {
                Ok(events) => st.follow = connections(&self.home, &self.cfg, &st.links, &events, st.since, &from_ai(&self.store)),
                Err(e) => log(&format!("could not read the history: {e}")),
            }
        }
        st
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
        let mut st = self.state();
        let s = st.session(sid);
        let (points, shown) = (std::mem::take(&mut s.points), s.first.take());
        let (sources, accepts) = (std::mem::take(&mut s.sources), std::mem::take(&mut s.accepts));
        let (start, dismissed) = (std::mem::take(&mut s.start), s.dismissed.take());
        if !is_usable(cmd) {
            return; // secret, private (leading space) or several lines: never stored
        }
        for p in points.values() {
            st.model.learn(&p.cands, cmd, p.has_prev, false);
        }
        let kept: Vec<_> = accepts.iter().filter(|a| cmd.starts_with(&a.1)).collect();
        let source = kept.last().and_then(|k| sources.iter().rev().find(|s| s.0.starts_with(&k.1)));
        st.learn(&ev, source.is_some_and(|s| s.1 == "ai"));
        st.dirty += 1;
        let save = st.dirty >= 20;
        drop(st);
        if let Some(ms) = ev.duration_ms.filter(|ms| *ms > 50_000) {
            warn("history", self.store.drop_from_file(cmd, ev.ts - ms as f64 / 1000.0));
        }
        warn("could not store a command", self.store.add_many(std::slice::from_ref(&ev)));
        let size = util::len(cmd);
        let filled = (0..size).filter(|i| kept.iter().any(|(from, text)| *from <= *i && *i < util::len(text))).count();
        let usage = Usage {
            ts: ev.ts,
            cmd_len: size as i64,
            shown: shown.is_some(),
            right: shown.as_deref() == Some(cmd),
            accepted: !kept.is_empty(),
            saved: filled.saturating_sub(kept.len()) as i64,
            source: source.map(|s| s.1.to_owned()),
            typed: Some(!start.is_empty() && start != cmd && cmd.starts_with(&start)),
            dismissed,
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

    pub fn dismissed(&self, sid: &str, text: &str) {
        if is_usable(text) {
            lock(&self.st).session(sid).dismissed = Some(text.to_owned());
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
        for e in &new {
            st.learn(e, false);
        }
    }

    // ------------------------------------------------------------- predict
    pub fn predict(&self, sid: &str, rid: &str, cwd: &str, buffer: &str) -> (Decision, Context) {
        let mut st = self.state();
        let history = st.before(sid, cwd);
        st.session(sid).last_rid = rid.into();
        let cwd = Some(cwd.to_owned()).filter(|c| !c.is_empty());
        let ctx = Context { history, cwd, buffer: buffer.into(), now: now(), use_git: true };
        let cands = st.model.rank(&ctx, None);
        let s = st.session(sid);
        if !cands.is_empty() && s.points.len() < 10 && !s.points.contains_key(buffer) {
            s.points.insert(buffer.into(), Point::of(&ctx, &cands));
        }
        let d = if buffer.starts_with(' ') { Decision::default() } else { st.decide(&self.cfg, &ctx, cands) };
        st.offered(sid, buffer, d.top().as_deref(), &d.cands);
        (d, ctx)
    }

    /// `kind` is P (zsh: more may follow), p (once) or w (once, and may wait for the AI model).
    pub fn answer(&self, to: &Arc<Shell>, sid: &str, rid: &str, cwd: &str, buffer: &str, kind: &str) {
        let (d, ctx) = self.predict(sid, rid, cwd, buffer);
        let worker = lock(&self.worker).clone().filter(|_| !buffer.trim().is_empty() && !buffer.starts_with(' '));
        let mut top = d.top();
        if buffer.is_empty() && kind == "p" {
            top = d.cands.first().map(|c| c.cmd.clone()); // bash 3.2 can't see what's typed, so this is all it gets
        }
        if let (true, None, Some(w)) = (kind == "w", &top, &worker) {
            let (tx, rx) = mpsc::channel();
            w.submit(Job { to: Reply::Waiting(tx), sid: sid.into(), rid: rid.into(), ctx, first: None });
            let got = rx.recv_timeout(BASH_WAIT).ok();
            return to.send(&got.unwrap_or_else(|| vec!["S".into(), rid.into(), String::new(), String::new()]));
        }
        to.send(&reply_fields(&self.cfg, rid, &d, top.as_deref()));
        if let Some(w) = worker.filter(|_| kind == "P" && d.conf < self.cfg.llm.threshold) {
            w.submit(Job { to: Reply::Shell(to.clone()), sid: sid.into(), rid: rid.into(), ctx, first: top });
        }
    }

    /// For the command line and its menus: what would be offered, and why.
    pub fn query(&self, q: &Value) -> Value {
        let mut guard = self.state();
        let st = &mut *guard;
        if q["connections"] == true {
            return json!({"connections": st.follow.table()});
        }
        let texts = |v: &Value| -> Vec<Event> {
            let one = |c: &str| Event { cmd: c.into(), ..Default::default() };
            v.as_array().into_iter().flatten().filter_map(Value::as_str).map(one).collect()
        };
        let buffer = q["buffer"].as_str().unwrap_or("").to_owned();
        let known = q["sid"].as_str().and_then(|s| st.sessions.get(s));
        let history = known.map_or_else(|| texts(&q["history"]), |s| last_n(&s.history, CTX_LEN));
        let ctx = Context { history, cwd: q["cwd"].as_str().map(str::to_owned), buffer, now: now(), use_git: true };
        let cands = st.model.rank(&ctx, None);
        let d = st.decide(&self.cfg, &ctx, cands);
        let cands: Vec<_> = d.cands.iter().take(q["k"].as_u64().unwrap_or(5) as usize).map(|c| {
            let why: Vec<_> = st.model.explain(c).into_iter().take(4).map(|(f, x)| (f, util::round(x, 2))).collect();
            json!({"cmd": c.cmd, "share": c.share.map(|s| (s * 100.0).round() as i64), "source": source_name(c.source), "why": why})
        }).collect();
        json!({
            "confidence": d.conf,
            "shown": d.show,
            "ai": self.ai_ready(),
            "ai_error": lock(&self.worker).as_ref().map(|w| lock(&w.error).clone()).filter(|e| !e.is_empty()),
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
        Point { cands: cands.iter().take(20).cloned().collect(), has_prev: !ctx.history.is_empty() }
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
    error: Mutex<String>, // why the last question had no answer, if it failed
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
        loop {
            let job = self.next(PAUSE);
            let new = Self::handle(&eng, &mut model, job).err().map_or(String::new(), |e| e.0);
            let mut old = lock(&self.error);
            if !new.is_empty() && new != *old {
                log(&format!("AI: {new}")); // a server that's down shouldn't fill the log
            }
            *old = new;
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
            screen: if lc.context == "screen" { screen(pane.as_ref()) } else { String::new() },
            max_tokens: providers::MAX_TOKENS,
        };
        let Some(cmd) = model.ask(&q)?.filter(|c| is_usable(c) && !providers::is_destructive(c)) else { return Ok(()) };
        let took = t.elapsed().as_millis();
        let mut st = eng.state();
        if st.session(&job.sid).last_rid != job.rid {
            return Ok(());
        }
        let cands = st.model.rank(&job.ctx, Some(&cmd));
        let s = st.session(&job.sid);
        if s.points.contains_key(buffer) || s.points.len() < 10 {
            s.points.insert(buffer.into(), Point::of(&job.ctx, &cands));
        }
        let d = st.decide(&eng.cfg, &job.ctx, cands);
        let top = d.top();
        st.offered(&job.sid, buffer, top.as_deref(), &d.cands);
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
    use crate::config;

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
        let c = r["candidates"].as_array().unwrap().iter().map(|c| (c["cmd"].as_str().unwrap().into(), c["share"].as_i64().unwrap_or(0))).collect();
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

    // ---------------------------------------------------- what is suggested
    #[test]
    fn something_is_offered_once_you_type_and_nothing_before() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        let shown = |prev: &str, buffer: &str| {
            let r = after(&e, prev, buffer).1;
            if r["shown"] == true { r["candidates"][0]["cmd"].as_str().unwrap().to_owned() } else { String::new() }
        };
        assert_eq!(shown("mkdir photos", ""), "");
        assert_eq!(shown("mkdir photos", "c"), "cd photos"); // follows from what just ran
        assert_eq!(shown("git clone https://github.com/me/app.git", "c"), "cd app");
        assert_eq!(shown("pwd", "g"), "git status"); // nothing follows pwd, so the best match
        assert_eq!(shown("mkdir photos", "g"), "git status");
        assert!(shown("pwd", "mkdi").starts_with("mkdir"));
        assert_eq!(shown("pwd", "qqqq"), "");
        run(&e, "s", "/w", &["git stash list"]);
        assert_eq!(shown("pwd", "git st"), "git stash list"); // your own commands come before common ones
    }

    #[test]
    fn connections_come_first_and_then_the_best_match() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        run(&e, "t", "/w", &["make", "gh pr list", "make", "gh pr list", "make", "gh pr list"]);
        for _ in 0..8 {
            run(&e, "s", "/w", &["gcloud info", "ls", "gcloud info", "ls"]);
        }
        assert_eq!(first(&e, "make", "g"), "gh pr list"); // rarer, but it's what follows make
        assert_eq!(first(&e, "date", "g"), "gcloud info");
        assert_eq!(first(&e, "make", "gc"), "gcloud info");
    }

    #[test]
    fn typing_something_else_again_and_again_changes_what_is_offered() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        let next = || first(&e, "git add x.py", "git ");
        assert!(next().starts_with("git commit"));
        run(&e, "s", "/w", &["git add a.py", "git diff --staged"]);
        assert!(next().starts_with("git commit")); // once isn't a habit
        for _ in 0..8 {
            run(&e, "s", "/w", &["git add a.py", "git diff --staged"]);
        }
        assert_eq!(next(), "git diff --staged");
        // The same after a restart.
        let again = engine(&d, json!({}));
        assert_eq!(after(&e, "git add x.py", "").0, after(&again, "git add x.py", "").0);
    }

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
            let r = e.query(&json!({"sid": "t", "cwd": cwd, "buffer": "g"}));
            assert!(r["shown"] == true && r["candidates"][0]["share"].as_i64() > Some(60), "{r}");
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
    fn what_you_set_and_what_you_never_want() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        pushes(&e);
        assert_eq!(first(&e, "git add z.py", "git p"), "git push");
        let id = put(&d, "git add {f}", "git diff --cached {f}", 80); // noticed at once
        let (c, r) = after(&e, "git add z.py", "");
        assert!(c[0] == ("git diff --cached z.py".into(), 80) && r["connection"] == id && r["shown"] == false);
        assert_eq!(c.iter().map(|c| c.1).sum::<i64>(), 100);
        assert_eq!(first(&e, "git add z.py", "git p"), "git push"); // typing something else rules it out
        put(&d, "git add ...", "git push", 0);
        let has = |prev| after(&e, prev, "git p").0.iter().any(|c| c.0 == "git push");
        assert!(!has("git add z.py") && has("ls"));
        run(&e, "s", "/w", &["git add d.py", "git commit -m \"my words\""]);
        put(&d, "git add ...", "git commit -m \"{message}\"", 0); // whatever the message is
        assert!(!after(&e, "git add d.py", "git c").0.iter().any(|c| c.0.starts_with("git commit -m")));
        Links::open(&d.home().links()).remove("git add {f}", "git diff --cached {f}").unwrap();
        assert!(!after(&e, "git add z.py", "").0.iter().any(|c| c.0.contains("--cached")));
    }

    #[test]
    fn options_reach_the_shell_in_order() {
        let d = Dir::new();
        for (n, s) in [(1, 10), (2, 30), (3, 20), (4, 15), (5, 15), (6, 10)] {
            put(&d, "make", &format!("echo {n}"), s);
        }
        let reply = |over: Value, buffer: &str| {
            let e = engine(&d, over);
            run(&e, "s", "/w", &["make"]);
            let p = e.predict("s", "1", "/w", buffer).0;
            reply_fields(&e.cfg, "1", &p, p.top().as_deref())
        };
        let always = json!({"suggestions.list": "always"});
        let r = reply(always.clone(), "e");
        assert!(r[..4] == ["S", "1", r[4].as_str(), "list"] && r.len() == 4 + OPTIONS && r[4..8].iter().all(|c| c.starts_with("echo ")), "{r:?}");
        assert_eq!(reply(always, "")[2..4], ["", ""]);
        assert_eq!(reply(json!({}), "e")[3], "");
    }

    #[test]
    fn usage_is_measured() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        pushes(&e);
        run(&e, "s", "/w", &["git add q.py"]);
        assert_eq!(e.predict("s", "1", "/w", "git p").0.top().unwrap(), "git push");
        e.accepted("s", "5", "git push");
        run(&e, "s", "/w", &["git push"]);
        let u = e.store.usage().unwrap().pop().unwrap();
        assert_eq!((u.cmd_len, u.shown, u.right, u.accepted, u.saved), (8, true, true, true, 2));
        assert_eq!(u.source.unwrap(), "connection");
        e.predict("s", "2", "/w", "g");
        e.accepted("s", "0", "something else"); // accepted, then changed their mind
        run(&e, "s", "/w", &["ls"]);
        let u = e.store.usage().unwrap().pop().unwrap();
        assert_eq!((u.accepted, u.saved, u.typed, u.dismissed), (false, 0, Some(false), None));
        e.predict("s", "3", "/w", "l");
        e.dismissed("s", "ls -la");
        run(&e, "s", "/w", &["ls"]);
        e.predict("s", "4", "/w", "ls"); // ↑ puts all of it on the line at once
        run(&e, "s", "/w", &["ls"]);
        let all = e.store.usage().unwrap();
        let [.., typed, recalled] = &all[..] else { panic!() };
        assert_eq!((typed.typed, typed.dismissed.as_deref()), (Some(true), Some("ls -la")));
        assert_eq!((recalled.typed, recalled.dismissed.as_deref()), (Some(false), None));
        e.store.forget("ls -la").unwrap();
        assert!(e.store.usage().unwrap().iter().all(|u| u.dismissed.is_none()));
    }

    #[test]
    fn usage_from_older_versions_is_kept() {
        let d = Dir::new();
        let path = d.home().db();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        rusqlite::Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE usage(id INTEGER PRIMARY KEY, ts REAL NOT NULL, cmd_len INTEGER NOT NULL, shown INTEGER NOT NULL,
                was_right INTEGER NOT NULL, accepted INTEGER NOT NULL, saved INTEGER NOT NULL, source TEXT);
             INSERT INTO usage VALUES (1, 5.0, 10, 1, 0, 1, 9, 'history');").unwrap();
        for _ in 0..2 {
            let u = Store::open(&path).unwrap().usage().unwrap();
            assert!(u.len() == 1 && u[0].saved == 9 && u[0].typed.is_none() && u[0].dismissed.is_none());
        }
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

    // ------------------------------------------------------------ all tabs
    #[test]
    fn a_new_tab_continues_from_the_others() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        run(&e, "one", "/w", &["mkdir photos"]);
        run(&e, "two", "/elsewhere", &["ls"]);
        assert_eq!(e.predict("new", "1", "/w", "c").0.top().unwrap(), "cd photos"); // the same folder wins over the latest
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
        assert_eq!(engine(&d, json!({"llm.context": "screen"})).for_ai("one").len(), 60);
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
    struct Wire(Arc<Mutex<Vec<Vec<String>>>>); // the lines sent
    impl Write for Wire {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let f: Vec<_> = std::str::from_utf8(b).unwrap().trim_end().split(US).map(str::to_owned).collect();
            assert!(f[2].is_empty() || f[4..].contains(&f[2]));
            lock(&self.0).push(f);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Wire {
        fn all(&self) -> Vec<Vec<String>> {
            lock(&self.0).clone()
        }
        fn lines(&self) -> Vec<Vec<String>> {
            self.all().into_iter().map(|l| l[..3].to_vec()).collect()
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
    fn with_ai(d: &Dir, srv: &Fake) -> Arc<Engine> {
        let e = engine(d, json!({"llm.provider": "server", "llm.url": srv.url, "suggestions.starters": false}));
        wait(|| e.ai_ready());
        e
    }
    const TAR: &str = "tar -czf backup.tgz backup";

    #[test]
    fn zsh_gets_the_ai_answer_later_and_bursts_ask_once() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let (e, shell) = (with_ai(&d, &srv), w.shell());
        for (i, b) in ["t", "ta", "tar", "tar "].iter().enumerate() {
            e.answer(&shell, "s", &(i + 1).to_string(), "/w", b, "P");
        }
        wait(|| w.lines().contains(&vec!["S".into(), "4".into(), TAR.into()]));
        assert!(w.lines()[..4].iter().all(|l| l[2].is_empty()) && lock(&srv.seen).len() == 1);
    }

    #[test]
    fn a_connection_goes_before_the_ai_and_becomes_one_when_taken() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        put(&d, "make", "tar -tf old.tgz", 50);
        put(&d, "make", "ls", 60);
        let (e, shell) = (with_ai(&d, &srv), w.shell());
        e.answer(&shell, "s", "1", "/w", "", "P"); // never on an empty line
        std::thread::sleep(Duration::from_millis(150));
        assert!(lock(&srv.seen).is_empty() && w.lines()[0][2].is_empty());
        run(&e, "s", "/w", &["make"]);
        e.answer(&shell, "s", "2", "/w", "tar ", "P");
        wait(|| w.all().iter().filter(|l| l[1] == "2").count() == 2);
        let last = w.all().pop().unwrap();
        assert_eq!(last[2..], ["tar -tf old.tgz", "", "tar -tf old.tgz", TAR]); // offered, and one more to choose from
        e.accepted("s", "4", TAR);
        run(&e, "s", "/w", &[TAR]);
        let has = |e: &Engine| after(e, "make", "").0.iter().any(|c| c.0 == TAR && c.1 > 0);
        assert!(has(&e) && has(&engine(&d, json!({"suggestions.starters": false}))));
    }

    #[test]
    fn bash_key_press_waits_for_the_ai_but_the_prompt_never_does() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let e = with_ai(&d, &srv);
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
