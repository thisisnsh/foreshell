//! What to offer: the tree of what's usually run, common commands and the AI model, put together.
use crate::config::{Cfg, Home};
use crate::here::Here;
use crate::links::{self, Links};
use crate::providers::{self, Provider, Question};
use crate::store::{self, is_sensitive, is_usable, Event, Store, Usage};
use crate::tree::{Step, Tree};
use crate::util::{self, lock, log, now};
use crate::{msggen, shellparse as sp, starters};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const US: char = '\x1f';
pub const RS: char = '\x1e';
const BACK: usize = 3; // commands that decide what's next
const OPTIONS: usize = 5; // to choose from
const MOST: usize = 40; // that are worked out
const PAUSE: Duration = Duration::from_millis(120); // in typing, before the AI is asked
const BASH_WAIT: Duration = Duration::from_secs(3); // how long the right arrow may wait for it

#[derive(Default)]
struct Session {
    history: VecDeque<Event>, // without those that don't exist
    last_rid: String,
    tmux: Option<(String, String)>,
    // About the current line, to measure whether we helped.
    first: Option<String>, // the first thing offered
    sources: Vec<(String, &'static str)>,
    accepts: Vec<(usize, String)>,
    start: String, // the line as we first saw it
    dismissed: Option<String>,
}

/// Where someone is: what ran before, the folder and what's typed.
#[derive(Clone, Default)]
pub struct Context {
    pub before: Vec<String>,
    pub cwd: Option<String>,
    pub buffer: String,
}

pub struct Cand {
    pub cmd: String,
    pub source: &'static str,
    pub step: Step,
    pub share: f64,
}

/// What to offer, the first one as grey text.
#[derive(Default)]
pub struct Decision {
    pub cands: Vec<Cand>,
    pub yours: Option<i64>, // set when the first is something the person set
    pub show: bool,
}

impl Decision {
    pub fn top(&self) -> Option<String> {
        self.cands.first().filter(|_| self.show).map(|c| c.cmd.clone())
    }
}

struct State {
    tree: Tree,
    sessions: HashMap<String, Session>,
    links: Links,
    timeline: VecDeque<Event>, // every tab, in order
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

fn warn<T>(what: &str, r: rusqlite::Result<T>) {
    if let Err(e) = r {
        log(&format!("{what}: {e}"));
    }
}

/// 127: there's no such command, so it's a typo or something not installed.
fn ran(ev: &Event) -> bool {
    ev.exit != Some(127)
}

/// The tree as it is after all of these commands.
pub fn tree(home: &Home, links: &Links, events: &[Event]) -> Tree {
    let mut t = Tree::new(starters::follow_ups(home), links.items.clone(), links.removed.clone());
    let mut tabs: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in events.iter().filter(|e| ran(e) && is_usable(&e.cmd)) {
        let before = tabs.entry(&e.session).or_default();
        t.learn(before, e.cwd.as_deref(), &e.cmd, e.ts);
        if before.len() == BACK {
            before.remove(0);
        }
        before.push(&e.cmd);
    }
    t.here = Some(Here::default());
    t
}

/// The engine as `foreshell eval` runs it: from nothing, without the AI, and without looking at
/// folders, which have changed since.
pub struct Replay(State);

impl Replay {
    pub fn new(home: &Home) -> Replay {
        let links = Links::open(&home.dir().join("none"));
        let tree = Tree::new(starters::follow_ups(home), vec![], vec![]);
        Replay(State { tree, sessions: HashMap::new(), links, timeline: VecDeque::new() })
    }
}

fn last<'a>(before: impl DoubleEndedIterator<Item = &'a Event>) -> Vec<String> {
    let mut v: Vec<String> = before.rev().take(BACK).map(|e| e.cmd.clone()).collect();
    v.reverse();
    v
}

impl crate::eval::Guess for Replay {
    fn first(&mut self, before: &[Event], cwd: Option<&str>, typed: &str) -> Option<String> {
        let before = last(before.iter().filter(|e| ran(e)));
        self.0.decide(&Context { before, cwd: cwd.map(str::to_owned), buffer: typed.into() }, None).top()
    }
    fn learn(&mut self, before: &[Event], ev: &Event) {
        if ran(ev) {
            let before = last(before.iter().filter(|e| ran(e)));
            self.0.tree.learn(&refs(&before), ev.cwd.as_deref(), &ev.cmd, ev.ts);
        }
    }
}

fn refs(v: &[String]) -> Vec<&str> {
    v.iter().map(String::as_str).collect()
}

impl State {
    fn session(&mut self, id: &str) -> &mut Session {
        self.sessions.entry(id.to_owned()).or_default()
    }

    fn learn(&mut self, ev: &Event) {
        if ran(ev) {
            let before = last(self.session(&ev.session).history.iter());
            self.tree.learn(&refs(&before), ev.cwd.as_deref(), &ev.cmd, ev.ts);
        }
        self.remember(ev);
    }

    fn remember(&mut self, ev: &Event) {
        if ran(ev) {
            let h = &mut self.session(&ev.session).history;
            h.push_back(ev.clone());
            if h.len() > 64 {
                h.pop_front();
            }
        }
        self.timeline.push_back(ev.clone());
        if self.timeline.len() > 500 {
            self.timeline.pop_front();
        }
    }

    /// What fits what's typed, in the order of the tree. If nothing does, programs on this
    /// computer, and then the AI's idea. Nothing is shown before anything is typed.
    fn decide(&mut self, ctx: &Context, ai: Option<&str>) -> Decision {
        let buf = ctx.buffer.as_str();
        if buf.starts_with(' ') || buf.contains('\n') {
            return Decision::default();
        }
        let mut written: Option<Option<String>> = None;
        let lower = self.tree.lower();
        let mut message = || {
            let prev = ctx.before.last().map(String::as_str);
            written.get_or_insert_with(|| msggen::commit_message(ctx.cwd.as_deref(), prev, lower)).clone()
        };
        let found = self.tree.rank(&refs(&ctx.before), ctx.cwd.as_deref(), buf);
        let yours = found.first().and_then(|f| f.yours);
        let mut cands: Vec<Cand> = vec![];
        let fits = |c: &str| c.starts_with(buf) && c != buf && is_usable(c);
        for f in found.into_iter().take(MOST) {
            let mut texts = vec![];
            if f.cmd.ends_with('"') && sp::head(&f.cmd) == "git commit" {
                // The person's own words, then what the files say. If there's neither, that part is theirs.
                texts.extend(f.own);
                texts.extend(message().map(|m| format!("{}{}\"", f.cmd, sp::escape_dq(&m))));
                texts.retain(|t| fits(t));
            }
            if texts.is_empty() {
                texts.push(f.cmd);
            }
            let source = match f.step {
                _ if f.yours.is_some() => "yours",
                Step::Rest if f.runs == 0 => "common",
                Step::Rest | Step::Recent => "history",
                _ => "next",
            };
            for cmd in texts.into_iter().filter(|t| fits(t)) {
                if !cands.iter().any(|c| c.cmd == cmd) {
                    cands.push(Cand { cmd, source, step: f.step, share: f.share });
                }
            }
        }
        if cands.is_empty() && !buf.is_empty() {
            let more = starters::programs(buf).into_iter().filter(|c| !providers::is_destructive(c)).map(|c| (c, "program"));
            let ai = ai.filter(|c| fits(c)).map(|c| (c.to_owned(), "ai"));
            cands.extend(more.chain(ai).map(|(cmd, source)| Cand { cmd, source, step: Step::Rest, share: 0.0 }));
        }
        Decision { yours, show: !buf.is_empty() && !cands.is_empty(), cands }
    }

    /// Remember what's on screen, and where each option came from.
    fn offered(&mut self, sid: &str, buffer: &str, top: Option<&str>, cands: &[Cand]) {
        let st = self.session(sid);
        if !buffer.is_empty() && (st.start.is_empty() || !buffer.starts_with(&st.start)) {
            st.start = buffer.to_owned();
        }
        if st.first.is_none() && !buffer.is_empty() {
            st.first = top.map(str::to_owned);
        }
        for c in cands.iter().take(OPTIONS).rev() {
            st.sources.retain(|s| s.0 != c.cmd);
            st.sources.push((c.cmd.clone(), c.source));
        }
    }
}

fn reply_fields(cfg: &Cfg, rid: &str, d: &Decision, top: Option<&str>) -> Vec<String> {
    let list = if cfg.always && d.show { "list" } else { "" };
    let mut f = vec!["S".into(), rid.into(), top.unwrap_or("").into(), list.into()];
    f.extend(d.cands.iter().take(OPTIONS).map(|c| c.cmd.clone()));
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
        let events = store.all()?;
        let links = Links::open(&home.links());
        let mut st = State { tree: tree(&home, &links, &events), sessions: HashMap::new(), links, timeline: VecDeque::new() };
        for e in events.iter().rev().take(2000).rev() {
            st.remember(e);
        }
        if ai {
            log(&format!("loaded {} commands in {:.2}s", events.len(), t.elapsed().as_secs_f64()));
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

    /// Everything known, including what the person changed in their suggestions just now.
    fn state(&self) -> MutexGuard<'_, State> {
        let mut st = lock(&self.st);
        if st.links.refresh() {
            if st.links.removed == st.tree.removed() {
                let set = st.links.items.clone();
                st.tree.change(set);
            } else {
                match self.store.all() {
                    Ok(events) => st.tree = tree(&self.home, &st.links, &events),
                    Err(e) => log(&format!("could not read the history: {e}")),
                }
            }
        }
        st
    }

    // -------------------------------------------------------------- record
    pub fn record(&self, sid: &str, exit: &str, ms: &str, cwd: &str, raw: &str) {
        let int = |s: &str| s.parse::<f64>().ok().map(|x| x as i64);
        // Several can be pasted at once. How it ended is about the last one.
        let cmds: Vec<String> = sp::commands(raw).into_iter().filter(|c| is_usable(c)).collect();
        let (now, n) = (now(), cmds.len());
        let evs: Vec<Event> = cmds.into_iter().enumerate().map(|(i, cmd)| Event {
            ts: now - (n - 1 - i) as f64 / 1000.0,
            session: sid.into(),
            cwd: Some(cwd.to_owned()).filter(|c| !c.is_empty()),
            cmd,
            exit: int(exit).filter(|_| i + 1 == n),
            duration_ms: int(ms).filter(|_| i + 1 == n),
            source: "live".into(),
        }).collect();
        msggen::forget_staged();
        let mut st = self.state();
        let s = st.session(sid);
        let (shown, sources, accepts) = (s.first.take(), std::mem::take(&mut s.sources), std::mem::take(&mut s.accepts));
        let (start, dismissed) = (std::mem::take(&mut s.start), s.dismissed.take());
        for ev in &evs {
            st.learn(ev);
        }
        drop(st);
        let Some(ev) = evs.last() else { return }; // secret, or private (leading space): never stored
        if let Some(ms) = ev.duration_ms.filter(|ms| *ms > 50_000) {
            warn("history", self.store.drop_from_file(&ev.cmd, ev.ts - ms as f64 / 1000.0));
        }
        warn("could not store a command", self.store.add_many(&evs));
        if n > 1 {
            return; // pasted, so there was nothing to help with
        }
        let cmd = ev.cmd.as_str();
        let kept: Vec<_> = accepts.iter().filter(|a| cmd.starts_with(&a.1)).collect();
        let source = kept.last().and_then(|k| sources.iter().rev().find(|s| s.0.starts_with(&k.1)));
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
            st.learn(e);
        }
    }

    // ------------------------------------------------------------- predict
    pub fn predict(&self, sid: &str, rid: &str, cwd: &str, buffer: &str) -> (Decision, Context) {
        let mut st = self.state();
        let s = st.session(sid);
        s.last_rid = rid.into();
        let ctx = Context { before: last(s.history.iter()), cwd: Some(cwd.to_owned()).filter(|c| !c.is_empty()), buffer: buffer.into() };
        let d = st.decide(&ctx, None);
        st.offered(sid, buffer, d.top().as_deref(), &d.cands);
        (d, ctx)
    }

    /// `kind` is P (zsh: more may follow), p (once) or w (once, and may wait for the AI model).
    /// The AI is only asked when nothing at all fits.
    pub fn answer(&self, to: &Arc<Shell>, sid: &str, rid: &str, cwd: &str, buffer: &str, kind: &str) {
        let (d, ctx) = self.predict(sid, rid, cwd, buffer);
        let worker = lock(&self.worker).clone().filter(|_| d.cands.is_empty() && !buffer.trim().is_empty() && !buffer.starts_with(' ') && !buffer.contains('\n'));
        let mut top = d.top();
        if buffer.is_empty() && kind == "p" {
            top = d.cands.first().map(|c| c.cmd.clone()); // bash 3.2 can't see what's typed, so this is all it gets
        }
        if let (true, Some(w)) = (kind == "w", &worker) {
            let (tx, rx) = mpsc::channel();
            w.submit(Job { to: Reply::Waiting(tx), sid: sid.into(), rid: rid.into(), ctx });
            let got = rx.recv_timeout(BASH_WAIT).ok();
            return to.send(&got.unwrap_or_else(|| vec!["S".into(), rid.into(), String::new(), String::new()]));
        }
        to.send(&reply_fields(&self.cfg, rid, &d, top.as_deref()));
        if let Some(w) = worker.filter(|_| kind == "P") {
            w.submit(Job { to: Reply::Shell(to.clone()), sid: sid.into(), rid: rid.into(), ctx });
        }
    }

    /// For the command line and its menus: what would be offered, and why.
    pub fn query(&self, q: &Value) -> Value {
        let mut guard = self.state();
        let st = &mut *guard;
        if q["suggestions"] == true {
            return json!({"suggestions": st.tree.table()});
        }
        let known = q["sid"].as_str().and_then(|s| st.sessions.get(s)).map(|s| last(s.history.iter()));
        let before = known.unwrap_or_else(|| q["history"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect());
        let before = before[before.len().saturating_sub(BACK)..].to_vec();
        let ctx = Context { before, cwd: q["cwd"].as_str().map(str::to_owned), buffer: q["buffer"].as_str().unwrap_or("").to_owned() };
        let d = st.decide(&ctx, None);
        let cands: Vec<_> = d.cands.iter().take(q["k"].as_u64().unwrap_or(5) as usize).map(|c| {
            json!({"cmd": c.cmd, "share": (c.share * 100.0).round() as i64, "source": c.source, "why": c.step.words()})
        }).collect();
        json!({
            "shown": d.show,
            "ai": self.ai_ready(),
            "ai_error": lock(&self.worker).as_ref().map(|w| lock(&w.error).clone()).filter(|e| !e.is_empty()),
            "yours": d.yours,
            "history": ctx.before,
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

// ---------------------------------------------------------------- the AI model
// Runs apart from the requests, for when nothing that's known fits.
struct Job {
    to: Reply,
    sid: String,
    rid: String,
    ctx: Context,
}

impl Job {
    /// A key was pressed for this, and waits.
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
        let d = st.decide(&job.ctx, Some(&cmd));
        let top = d.top();
        st.offered(&job.sid, buffer, top.as_deref(), &d.cands);
        drop(st);
        if top.is_some() {
            let fields = reply_fields(&eng.cfg, &job.rid, &d, top.as_deref());
            match &job.to {
                Reply::Shell(s) => s.send(&fields),
                Reply::Waiting(tx) => drop(tx.send(fields)),
            }
        }
        log(&format!("ai {took}ms buffer={}ch -> {}", util::len(buffer), if top.is_some() { "offered" } else { "doesn't fit" }));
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
    fn after(e: &Engine, prev: &str, buffer: &str) -> (Vec<String>, Value) {
        let r = e.query(&json!({"history": [prev], "buffer": buffer, "k": 30}));
        let c = r["candidates"].as_array().unwrap().iter().map(|c| c["cmd"].as_str().unwrap().into()).collect();
        (c, r)
    }
    fn first(e: &Engine, prev: &str, buffer: &str) -> String {
        after(e, prev, buffer).0.first().cloned().unwrap_or_default()
    }
    fn put(d: &Dir, when: &str, then: &str, count: i64) -> i64 {
        Links::open(&d.home().links()).put(&json!(when), &json!(then), &json!(count), None).unwrap().id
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
        assert_eq!(shown("pwd", "git st"), "git status"); // once could be chance
        run(&e, "s", "/w", &["git stash list"]);
        assert_eq!(shown("pwd", "git st"), "git stash list"); // a habit comes before common ones
    }

    #[test]
    fn what_follows_comes_first_and_then_the_best_match() {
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
        for _ in 0..3 {
            run(&e, "s", "/w", &["git add a.py", "git diff --staged"]);
        }
        assert_eq!(next(), "git diff --staged");
        // The same after a restart.
        let again = engine(&d, json!({}));
        assert_eq!(after(&e, "git add x.py", "").0, after(&again, "git add x.py", "").0);
    }

    #[test]
    fn several_lines_are_one_command_or_each_their_own() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        for _ in 0..2 {
            run(&e, "s", "/w", &["qq api x |\n  jq '.a |\n .b'"]);
        }
        assert_eq!(first(&e, "ls", "q"), "qq api x | jq '.a |\n .b'");
        std::thread::sleep(Duration::from_millis(5)); // they get times just before now
        e.record("p", "1", "5", "/w", "qmake one\nqmake two");
        let all = e.store.all().unwrap();
        let [.., a, b] = &all[..] else { panic!() };
        assert_eq!((a.cmd.as_str(), a.exit, b.cmd.as_str(), b.exit), ("qmake one", None, "qmake two", Some(1)));
        run(&e, "p", "/w", &["for i in 1 2\ndo ls\ndone"]);
        assert_eq!(e.store.count(None).unwrap(), 4);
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
            assert!(r["shown"] == true && r["candidates"][0]["source"] == "yours", "{r}");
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
    fn what_you_set_and_what_you_remove() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        pushes(&e);
        assert_eq!(first(&e, "git add z.py", "git p"), "git push");
        let id = put(&d, "git add {f}", "git diff --cached {f}", 80); // noticed at once
        let (c, r) = after(&e, "git add z.py", "");
        assert!(c[0] == "git diff --cached z.py" && r["yours"] == id && r["shown"] == false);
        assert_eq!(first(&e, "git add z.py", "git p"), "git push"); // typing something else rules it out
        let remove = |when: &str, then: &str| Links::open(&d.home().links()).remove(when, then).unwrap();
        remove("git add ...", "git push");
        let has = |prev, typed| after(&e, prev, typed).0.iter().any(|c| c == "git push");
        assert!(!has("git add z.py", "git p") && has("ls", "git p"));
        run(&e, "s", "/w", &["git add z.py", "git push"]);
        assert!(!has("git add z.py", "git p"));
        run(&e, "s", "/w", &["git add z.py", "git push"]);
        assert!(has("git add z.py", "git p")); // run twice again, so it's back
        remove("git add {f}", "git diff --cached {f}");
        assert!(!after(&e, "git add z.py", "").0.iter().any(|c| c.contains("--cached")));
        run(&e, "s", "/w", &["git add d.py", "git commit -m \"my words\""]);
        remove("git add ...", "git commit -m \"{message}\""); // whatever the message is
        assert!(!after(&e, "git add d.py", "git c").0.iter().any(|c| c.starts_with("git commit -m")));
    }

    #[test]
    fn options_reach_the_shell_in_order() {
        let d = Dir::new();
        for (n, s) in [(1, 10), (2, 30), (3, 20), (4, 15), (5, 14), (6, 9)] {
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
        assert_eq!(u.source.unwrap(), "next");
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
        assert_eq!(first(&e, "ls", "mysql -p"), "");
        for f in std::fs::read_dir(d.path()).unwrap().flatten() {
            assert!(!std::fs::read(f.path()).unwrap().windows(7).any(|w| w == b"hunter2"), "{:?}", f.path());
        }
    }

    // ------------------------------------------------------------ all tabs
    #[test]
    fn a_new_tab_has_habits_of_its_own() {
        let d = Dir::new();
        let e = engine(&d, json!({}));
        run(&e, "one", "/w", &["git log", "git log", "git log"]);
        for tab in ["a", "b", "c"] {
            run(&e, tab, "/w", &["git fetch"]);
        }
        assert_eq!(e.predict("new", "1", "/w", "g").0.top().unwrap(), "git fetch");
        e.record("one", "127", "1", "/w", "gti fetch"); // there's no such command, so nothing follows it
        assert_eq!(e.predict("one", "2", "/w", "g").1.before, ["git log", "git log", "git log"]);
        assert!(!after(&e, "ls", "gt").0.contains(&"gti fetch".into()));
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
        assert_eq!(first(&e, "ls", "make o"), "make other");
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
        *lock(&srv.answer) = IDEA.into();
        let e = engine(d, json!({"llm.provider": "server", "llm.url": srv.url}));
        wait(|| e.ai_ready());
        e
    }
    const IDEA: &str = "qz -czf backup.tgz backup"; // nothing else starts with this

    #[test]
    fn zsh_gets_the_ai_answer_later_and_bursts_ask_once() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let (e, shell) = (with_ai(&d, &srv), w.shell());
        for (i, b) in ["q", "qz", "qz ", "qz -"].iter().enumerate() {
            e.answer(&shell, "s", &(i + 1).to_string(), "/w", b, "P");
        }
        wait(|| w.lines().contains(&vec!["S".into(), "4".into(), IDEA.into()]));
        assert!(w.lines()[..4].iter().all(|l| l[2].is_empty()) && lock(&srv.seen).len() == 1);
    }

    #[test]
    fn the_ai_is_only_asked_when_nothing_fits() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        put(&d, "make", "qz -tf old.tgz", 50);
        let (e, shell) = (with_ai(&d, &srv), w.shell());
        let seen = lock(&srv.seen).len();
        e.answer(&shell, "s", "1", "/w", "", "P"); // never on an empty line
        run(&e, "s", "/w", &["make"]);
        e.answer(&shell, "s", "2", "/w", "qz ", "P");
        e.answer(&shell, "s", "3", "/w", "git ", "P");
        std::thread::sleep(Duration::from_millis(250));
        assert!(lock(&srv.seen).len() == seen && w.all().len() == 3);
        assert_eq!(w.all()[1][2..], ["qz -tf old.tgz", "", "qz -tf old.tgz"]);
        e.answer(&shell, "s", "4", "/w", "qz -c", "P");
        wait(|| w.all().len() == 5);
        assert_eq!(w.all()[4][2..], [IDEA, "", IDEA]);
        e.accepted("s", "5", IDEA);
        run(&e, "s", "/w", &[IDEA]);
        assert_eq!(e.store.usage().unwrap().pop().unwrap().source.unwrap(), "ai");
        assert_eq!(first(&e, "ls", "qz -c"), IDEA); // from now on it's known
    }

    #[test]
    fn bash_key_press_waits_for_the_ai_but_the_prompt_never_does() {
        let (d, srv, w) = (Dir::new(), fake_server(), Wire::default());
        let e = with_ai(&d, &srv);
        let ask = |rid: &str, buffer: &str, kind: &str| {
            e.answer(&w.shell(), "s", rid, "/w", buffer, kind);
            w.lines().pop().unwrap()[2].clone()
        };
        assert_eq!(ask("1", "qz ", "p"), "");
        assert_eq!(ask("2", "qz ", "w"), IDEA);
        *lock(&srv.status) = 500;
        let t = Instant::now();
        assert_eq!(ask("3", "qzip ", "w"), ""); // a broken model answers empty, promptly
        assert!(t.elapsed().as_secs() < 2);
        *lock(&srv.status) = 200;
        for (typed, answer) in [("qsql ", "qsql --password=hunter2"), ("qz r", "qz r && rm -rf x")] {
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
