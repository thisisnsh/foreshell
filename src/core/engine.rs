//! What to offer: the tree of what's usually run decides, and the AI only writes commit messages.
use crate::config::{Cfg, Home};
use crate::sources::cache::Here;
use crate::links::{self, Links, Writer};
use crate::providers::{self, Provider};
use crate::store::{self, is_usable, Event, Store, Usage};
use crate::tree::{Step, Tree};
use crate::util::{self, lock, log, now};
use crate::commands::git::commit as msggen;
use crate::{shellparse as sp, starters};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub const US: char = '\x1f';
pub const RS: char = '\x1e';
const BACK: usize = 3; // commands that decide what's next
const OPTIONS: usize = 5; // to choose from, at a time
const SCROLL: usize = 20; // in zsh, where the list can scroll
const AGAIN: Duration = Duration::from_secs(60); // before the AI is asked something it had no answer to

#[derive(Default)]
struct Session {
    agents: HashMap<(String, String), String>,
    history: VecDeque<Event>, // without those that don't exist
    last_rid: String,
    // About the current line, to measure whether we helped.
    first: Option<String>, // the first thing offered
    visible: Vec<String>,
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
    exit: Option<i64>,
    git: Option<msggen::Staged>,
    sid: String,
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
    ask: Option<Ask>,       // a message the AI should write for one of them
    pub show: bool,
}

/// A message for the AI to write.
struct Ask {
    key: String,
    cwd: String,
    how: String,
    command: Option<String>, // if it says more than the message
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
    written: HashMap<String, (Instant, Option<String>)>, // by the AI, for exactly these changes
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
    prompts: std::sync::mpsc::SyncSender<(String, String)>,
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
    history_tree(home, links, events, &[])
}

fn history_tree(home: &Home, links: &Links, events: &[Event], usage: &[Usage]) -> Tree {
    // Reuse the privacy-filtered usage log. Pairwise comparisons stay in memory.
    let feedback: HashMap<_, _> = usage.iter().rev().take(600).map(|u| (u.ts.to_bits(), u)).collect();
    let mut t = Tree::new(starters::follow_ups(home), links.items.clone(), links.removed.clone());
    t.set_exclusions(crate::never::load(home));
    t.here = Some(Here::default());
    let mut tabs: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut exits = HashMap::new();
    for e in events.iter().filter(|e| ran(e) && is_usable(&e.cmd)) {
        let before = tabs.entry(&e.session).or_default();
        let exit = exits.insert(&e.session, e.exit).flatten();
        t.observe(before, e.cwd.as_deref(), &e.cmd, e.ts, exit, e.source == "live");
        if let Some(u) = feedback.get(&e.ts.to_bits()).filter(|_| e.source == "live") {
            let prev = before.last().copied();
            if u.accepted { t.feedback(prev, &e.cmd, 0.15); }
            if let Some(c) = u.dismissed.as_deref().filter(|c| *c != e.cmd) { t.feedback(prev, c, -1.0); }
        }
        if before.len() == BACK {
            before.remove(0);
        }
        before.push(&e.cmd);
    }
    t
}

/// Replay without the AI or live folder checks. Optionally apply today's rules from the start.
pub struct Replay(State);

impl Replay {
    pub fn new(home: &Home, with_taught: bool) -> Result<Replay, String> {
        let links = if with_taught { Links::open(&home.links()) } else { Links::default() };
        if let Some(error) = links.error {
            return Err(error);
        }
        let mut tree = Tree::new(starters::follow_ups(home), links.items.clone(), links.removed.clone());
        tree.set_exclusions(crate::never::load(home));
        Ok(Replay(State { tree, sessions: HashMap::new(), links, written: HashMap::new() }))
    }
}

fn last<'a>(before: impl DoubleEndedIterator<Item = &'a Event>) -> Vec<String> {
    let mut v: Vec<String> = before.rev().take(BACK).map(|e| e.cmd.clone()).collect();
    v.reverse();
    v
}

impl crate::eval::Guess for Replay {
    fn first(&mut self, before: &[Event], cwd: Option<&str>, typed: &str) -> Option<String> {
        let exit = before.iter().rev().find(|e| ran(e)).and_then(|e| e.exit);
        let before = last(before.iter().filter(|e| ran(e)));
        self.0.decide(&Context { before, cwd: cwd.map(str::to_owned), buffer: typed.into(), exit, git: None, sid: String::new() }).top()
    }
    fn learn(&mut self, before: &[Event], ev: &Event) {
        if ran(ev) {
            let exit = before.iter().rev().find(|e| ran(e)).and_then(|e| e.exit);
            let before = last(before.iter().filter(|e| ran(e)));
            self.0.tree.observe(&refs(&before), ev.cwd.as_deref(), &ev.cmd, ev.ts, exit, ev.source == "live");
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
            let exit = self.session(&ev.session).history.back().and_then(|e| e.exit);
            self.tree.observe(&refs(&before), ev.cwd.as_deref(), &ev.cmd, ev.ts, exit, ev.source == "live");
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
    }

    /// What fits what's typed, in the order of the tree, or programs on this computer if nothing
    /// does. Nothing is shown before anything is typed.
    fn decide(&mut self, ctx: &Context) -> Decision {
        let buf = ctx.buffer.as_str();
        if buf.starts_with(' ') || buf.contains('\n') {
            return Decision::default();
        }
        let (cwd, prev) = (ctx.cwd.as_deref(), ctx.before.last().map(String::as_str));
        let lower = self.tree.lower();
        let mut staged: Option<Option<String>> = None;
        let mut signals = ctx.git.as_ref().map(|s| s.signals).unwrap_or_default();
        signals.exit = ctx.exit;
        let found = self.tree.predict(&refs(&ctx.before), cwd, buf, signals);
        let yours = found.first().and_then(|f| f.yours);
        let (mut cands, mut ask): (Vec<Cand>, Option<Ask>) = (vec![], None);
        let fits = |c: &str| c.starts_with(buf) && c != buf && is_usable(c)
            && self.tree.allowed(c);
        for f in found {
            let source = match f.step {
                _ if f.yours.is_some() => "yours",
                Step::Here if f.runs == 0 => "here",
                Step::Rest if f.runs == 0 => "common",
                Step::Rest | Step::Recent | Step::Here => "history",
                _ => "next",
            };
            let mut texts: Vec<(String, &'static str)> = vec![];
            let scope = msggen::scope(&f.cmd);
            for form in &f.forms {
                let mut source = source;
                let text = match links::writer(&form.then) {
                    None => Some(String::new()), // it's all the person's words
                    Some(Writer::Files) => scope.and_then(|s| msggen::commit_message(ctx.git.as_ref(), s, lower)),
                    // It sees what's staged, so it can't tell about anything else.
                    Some(Writer::Ai(_)) if scope != Some(msggen::Scope::Staged) => None,
                    Some(Writer::Ai(how)) => {
                        source = "ai";
                        let id = staged.get_or_insert_with(|| ctx.git.as_ref().and_then(msggen::Staged::id)).clone();
                        let (Some(id), Some(cwd), Some(command)) = (id, cwd, form.fill(prev, "____")) else { continue };
                        let key = [cwd, &command, how, &id].join("\0");
                        match self.written.get(&key) {
                            Some((_, Some(text))) => Some(text.clone()),
                            Some((t, None)) if t.elapsed() < AGAIN => None,
                            _ => {
                                // Not for something that's far down the list.
                                if ask.is_none() && cands.len() + texts.len() < OPTIONS && (f.cmd.starts_with(buf) || buf.starts_with(&f.cmd)) {
                                    let command = Some(command).filter(|c| *c != format!("{}____\"", f.cmd));
                                    ask = Some(Ask { key, cwd: cwd.into(), how: how.into(), command });
                                }
                                None
                            }
                        }
                    }
                };
                texts.extend(text.and_then(|t| form.fill(prev, &t)).filter(|t| fits(t)).map(|t| (t, source)));
            }
            if texts.is_empty() {
                texts.push((f.cmd, source)); // a message that nobody could write is the person's
            }
            for (cmd, source) in texts.into_iter().filter(|t| fits(&t.0)) {
                if !cands.iter().any(|c| c.cmd == cmd) {
                    cands.push(Cand { cmd, source, step: f.step, share: f.share });
                }
            }
        }
        if cands.is_empty() && !buf.is_empty() && !self.tree.here.as_ref().is_some_and(Here::needs_checks) {
            let more = starters::programs(buf).into_iter().filter(|c| self.tree.allowed(c)).take(5);
            cands.extend(more.map(|cmd| Cand { cmd, source: "program", step: Step::Rest, share: 0.0 }));
        }
        Decision { yours, show: !buf.is_empty() && !cands.is_empty(), cands, ask }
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
        st.visible = cands.iter().take(SCROLL).map(|c| c.cmd.clone()).collect();
        for c in cands.iter().take(SCROLL).rev() {
            st.sources.retain(|s| s.0 != c.cmd);
            st.sources.push((c.cmd.clone(), c.source));
        }
    }
}

fn reply_fields(cfg: &Cfg, rid: &str, d: &Decision, top: Option<&str>, options: usize) -> Vec<String> {
    let list = if cfg.always && d.show { "list" } else { "" };
    let mut f = vec!["S".into(), rid.into(), top.unwrap_or("").into(), list.into()];
    f.extend(d.cands.iter().take(options).map(|c| c.cmd.clone()));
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
        let start = ai && cfg.llm.enabled && providers::agreed(&cfg.llm);
        let mut tree = history_tree(&home, &links, &events, &store.usage()?);
        tree.ai = start;
        let mut st = State { tree, sessions: HashMap::new(), links, written: HashMap::new() };
        for e in events.iter().rev().take(2000).rev() {
            st.remember(e);
        }
        if ai {
            log(&format!("loaded {} commands in {:.2}s", events.len(), t.elapsed().as_secs_f64()));
        }
        let (prompts, rx) = std::sync::mpsc::sync_channel(8);
        let eng = Arc::new(Engine { home, cfg, store, st: Mutex::new(st), worker: Mutex::new(None), prompts });
        if ai {
            // One bounded worker for all tabs. Idle work never queues behind typing.
            let engine = Arc::downgrade(&eng);
            std::thread::spawn(move || {
                for (sid, cwd) in rx {
                    let Some(e) = engine.upgrade() else { break };
                    e.prepare(&sid, &cwd);
                }
            });
        }
        if start {
            let w = Arc::new(Worker::default());
            *lock(&eng.worker) = Some(w.clone());
            let e = eng.clone();
            std::thread::spawn(move || w.run(e));
        }
        Ok(eng)
    }

    /// Is there an AI model, or could there be once it has started?
    fn ai_there(&self) -> bool {
        lock(&self.worker).is_some()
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
                    Ok(events) => {
                        let ai = st.tree.ai;
                        st.tree = history_tree(&self.home, &st.links, &events, &self.store.usage().unwrap_or_default());
                        st.tree.ai = ai;
                    }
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
        if raw.starts_with("claude") || raw.starts_with("codex") {
            crate::sources::sessions::invalidate();
        }
        let s = st.session(sid);
        let visible = std::mem::take(&mut s.visible);
        let previous = s.history.back().map(|e| e.cmd.clone());
        let (shown, sources, accepts) = (s.first.take(), std::mem::take(&mut s.sources), std::mem::take(&mut s.accepts));
        let (start, dismissed) = (std::mem::take(&mut s.start), s.dismissed.take());
        for ev in &evs {
            st.learn(ev);
        }
        if let [ev] = evs.as_slice() {
            if ran(ev) {
                let kept = accepts.iter().any(|(_, c)| c == &ev.cmd);
                let prev = previous.as_deref();
                if kept {
                    let other = visible.first().filter(|c| **c != ev.cmd && visible.contains(&ev.cmd));
                    if let Some(loser) = other { st.tree.feedback(prev, loser, -0.5); }
                    st.tree.feedback(prev, &ev.cmd, if other.is_some() { 0.75 } else { 0.15 });
                }
                if !kept && accepts.iter().any(|(_, c)| ev.cmd.starts_with(c)) {
                    // An accepted prefix followed by an edit reinforces the final arguments.
                    st.tree.feedback(prev, &ev.cmd, 0.1);
                }
                if let Some(c) = dismissed.as_deref().filter(|c| *c != ev.cmd) {
                    st.tree.feedback(prev, c, -1.0);
                }
            }
        }
        // A commit is probably next, so have its message ready.
        if let Some(ev) = evs.last().filter(|e| e.exit == Some(0) && sp::head(&e.cmd) == "git add") {
            let before = last(st.session(sid).history.iter());
            self.write(Job { to: None, sid: sid.into(), ctx: Context { before, cwd: ev.cwd.clone(), buffer: "git commit -m".into(), exit: ev.exit, git: None, sid: sid.into() } });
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
        if is_usable(text) && crate::commands::sessions::literal(text).is_none() {
            lock(&self.st).session(sid).dismissed = Some(text.to_owned());
        }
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

    /// Run file probes outside the lock on a cache miss. A concurrent command may
    /// change the candidates, so score the current tree again after merging.
    fn checked<'a>(&'a self, mut st: MutexGuard<'a, State>, ctx: &Context) -> (MutexGuard<'a, State>, Decision) {
        if let Some(request) = ctx
            .cwd
            .as_deref()
            .and_then(|cwd| crate::commands::override_for(&ctx.buffer, cwd))
        {
            let tab = st
                .sessions
                .get(&ctx.sid)
                .and_then(|s| s.agents.get(&request.key))
                .cloned();
            drop(st);
            let resolved = (request.resolve)(tab.as_deref());
            st = self.state();
            if let Some(mut lines) = resolved {
                st.tree
                    .apply_preferences(ctx.before.last().map(String::as_str), &mut lines);
                let cands: Vec<_> = lines
                    .into_iter()
                    .filter(|cmd| {
                        cmd.starts_with(&ctx.buffer)
                            && cmd != &ctx.buffer
                            && is_usable(cmd)
                            && st.tree.allowed(cmd)
                    })
                    .map(|cmd| Cand {
                        cmd,
                        source: request.source,
                        step: Step::Here,
                        share: 0.0,
                    })
                    .collect();
                return (
                    st,
                    Decision {
                        show: !cands.is_empty(),
                        cands,
                        ..Default::default()
                    },
                );
            }
        }
        if let Some(h) = &mut st.tree.here {
            h.defer();
        }
        let d = st.decide(ctx);
        let checks = st.tree.here.as_mut().and_then(Here::take_checks);
        let Some(checks) = checks else { return (st, d) };
        drop(st);
        let results = checks.resolve(ctx.cwd.as_deref().unwrap_or_default(), &self.cfg.live);
        let mut st = self.state();
        if let Some(h) = &mut st.tree.here {
            h.merge(results);
        }
        let d = st.decide(ctx);
        (st, d)
    }

    pub fn prompt(&self, sid: &str, cwd: &str) {
        let _ = self.prompts.try_send((sid.to_owned(), cwd.to_owned()));
    }

    fn prepare(&self, sid: &str, cwd: &str) {
        let (before, exit, initials) = {
            let Ok(mut st) = self.st.try_lock() else { return };
            let s = st.session(sid);
            let before = last(s.history.iter());
            let exit = s.history.back().and_then(|e| e.exit);
            let initials = st.tree.initials(before.last().map_or("", String::as_str));
            (before, exit, initials)
        };
        for initial in initials {
            let git = (initial == "g").then(|| msggen::staged(cwd));
            let Ok(mut st) = self.st.try_lock() else { return };
            if last(st.session(sid).history.iter()) != before { return; }
            let ctx = Context { before: before.clone(), cwd: Some(cwd.into()), buffer: initial, exit, git, sid: sid.into() };
            drop(self.checked(st, &ctx));
        }
    }

    // ------------------------------------------------------------- predict
    pub fn predict(&self, sid: &str, rid: &str, cwd: &str, buffer: &str) -> (Decision, Context) {
        let git = crate::commands::git::snapshot(cwd, buffer);
        let mut st = self.state();
        let s = st.session(sid);
        s.last_rid = rid.into();
        let ctx = Context {
            before: last(s.history.iter()),
            cwd: Some(cwd.to_owned()).filter(|c| !c.is_empty()),
            buffer: buffer.into(),
            exit: s.history.back().and_then(|e| e.exit),
            git,
            sid: sid.into(),
        };
        let (mut st, d) = self.checked(st, &ctx);
        st.offered(sid, buffer, d.top().as_deref(), &d.cands);
        (d, ctx)
    }

    /// `kind` is P (zsh: more may follow, once the AI has written something) or p (once).
    pub fn answer(self: &Arc<Self>, to: &Arc<Shell>, sid: &str, rid: &str, cwd: &str, buffer: &str, kind: &str) {
        let (d, ctx) = self.predict(sid, rid, cwd, buffer);
        let mut top = d.top();
        if buffer.is_empty() && kind == "p" {
            top = d.cands.first().map(|c| c.cmd.clone()); // bash 3.2 can't see what's typed, so this is all it gets
        }
        to.send(&reply_fields(
            &self.cfg,
            rid,
            &d,
            top.as_deref(),
            if kind == "P" { SCROLL } else { OPTIONS },
        ));
        if kind == "P" && !self.cfg.live.is_empty() && !buffer.starts_with(' ') {
            if let Some(key) = crate::commands::completion::remote(buffer, cwd).filter(|key| {
                key.0
                    .setting()
                    .is_some_and(|name| self.cfg.live.iter().any(|v| v == name))
            }) {
                let eng = Arc::downgrade(self);
                let shell = Arc::downgrade(to);
                let req = rid.to_owned();
                let request = ctx.clone();
                crate::sources::tools::subscribe(
                    &key.clone(),
                    sid,
                    Box::new(move || {
                        let (Some(eng), Some(shell)) = (eng.upgrade(), shell.upgrade()) else {
                            return;
                        };
                        let mut st = eng.state();
                        if st.session(&request.sid).last_rid != req {
                            return;
                        }
                        if let Some(here) = &mut st.tree.here {
                            here.expire_tool(&key);
                        }
                        let (mut st, updated) = eng.checked(st, &request);
                        if st.session(&request.sid).last_rid != req {
                            return;
                        }
                        let top = updated.top();
                        st.offered(&request.sid, &request.buffer, top.as_deref(), &updated.cands);
                        drop(st);
                        shell.send(&reply_fields(&eng.cfg, &req, &updated, top.as_deref(), SCROLL));
                    }),
                );
            }
        }
        if kind == "P" && ctx.git.is_none() && crate::commands::git::may_commit(buffer) && crate::sources::cache::roots(cwd)[1].is_some() {
            return self.when_staged_is_known(to, rid, ctx);
        }
        if d.ask.is_some() && !buffer.is_empty() {
            self.write(Job {
                to: (kind == "P").then(|| (to.clone(), rid.into())),
                sid: sid.into(),
                ctx,
            });
        }
    }

    /// Git needs longer than someone who's typing should wait. Until it's done the message is
    /// left open, as one that's about something else is worse than none.
    fn when_staged_is_known(self: &Arc<Self>, to: &Arc<Shell>, rid: &str, mut ctx: Context) {
        let (eng, shell, rid) = (Arc::downgrade(self), Arc::downgrade(to), rid.to_owned());
        std::thread::spawn(move || {
            ctx.git = ctx.cwd.as_deref().map(msggen::staged);
            let (Some(eng), Some(shell)) = (eng.upgrade(), shell.upgrade()) else { return };
            let mut st = eng.state();
            if st.session(&ctx.sid).last_rid != rid {
                return;
            }
            let (mut st, d) = eng.checked(st, &ctx);
            if st.session(&ctx.sid).last_rid != rid {
                return;
            }
            let top = d.top();
            st.offered(&ctx.sid, &ctx.buffer, top.as_deref(), &d.cands);
            drop(st);
            shell.send(&reply_fields(&eng.cfg, &rid, &d, top.as_deref(), SCROLL));
            if d.ask.is_some() {
                eng.write(Job { to: Some((shell, rid)), sid: ctx.sid.clone(), ctx });
            }
        });
    }

    fn write(&self, job: Job) {
        if let Some(w) = lock(&self.worker).as_ref() {
            w.submit(job);
        }
    }

    /// For the command line and its menus: what would be offered, and why.
    pub fn query(&self, q: &Value) -> Value {
        if q["reload_never"] == true {
            let rules = crate::never::load(&self.home);
            self.state().tree.set_exclusions(rules);
            return json!(true);
        }
        if let (Some(tool @ ("claude" | "codex")), Some(sid), Some(cwd), Some(id)) = (
            q["agent"].as_str(),
            q["sid"].as_str(),
            q["cwd"].as_str(),
            q["id"].as_str(),
        ) {
            if crate::sources::sessions::uuid(id) && !sid.is_empty() {
                self.state()
                    .session(sid)
                    .agents
                    .insert((tool.into(), cwd.into()), id.into());
                crate::sources::sessions::invalidate();
                return json!(true);
            }
            return json!(false);
        }
        let end = Instant::now() + Duration::from_secs_f64(q["wait"].as_f64().unwrap_or(0.0));
        let mut asked = false;
        loop {
            let (answer, job) = self.look(q);
            match job.filter(|_| Instant::now() < end && self.ai_there()) {
                None => return answer,
                Some(job) if !asked => self.write(job),
                _ => std::thread::sleep(Duration::from_millis(30)),
            }
            asked = true;
        }
    }

    /// The answer, and what the AI still has to write for it.
    fn look(&self, q: &Value) -> (Value, Option<Job>) {
        let git = crate::commands::git::snapshot(q["cwd"].as_str().unwrap_or_default(), q["buffer"].as_str().unwrap_or_default());
        let mut guard = self.state();
        let st = &mut *guard;
        if q["suggestions"] == true {
            return (json!({"suggestions": st.tree.table()}), None);
        }
        let known = q["sid"].as_str().and_then(|s| st.sessions.get(s)).map(|s| last(s.history.iter()));
        let before = known.unwrap_or_else(|| q["history"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect());
        let before = before[before.len().saturating_sub(BACK)..].to_vec();
        let exit = q["sid"].as_str().and_then(|id| st.sessions.get(id)?.history.back()?.exit);
        let ctx = Context { before, exit, git, sid:q["sid"].as_str().unwrap_or_default().into(), cwd: q["cwd"].as_str().map(str::to_owned), buffer: q["buffer"].as_str().unwrap_or("").to_owned() };
        let (guard, d) = self.checked(guard, &ctx);
        drop(guard);
        let cands: Vec<_> = d.cands.iter().take(q["k"].as_u64().unwrap_or(5) as usize).map(|c| {
            let handler = if matches!(c.source, "session" | "here") {
                let tokens = sp::lex(&c.cmd);
                let start = tokens.iter().rposition(|t| t.op).map_or(0, |i| i + 1);
                sp::without_prefix(&tokens[start..]).first().map(|t| t.value.clone())
            } else { None };
            json!({"handler":handler,"cmd": c.cmd, "share": (c.share * 100.0).round() as i64, "source": c.source, "why": c.step.words()})
        }).collect();
        let answer = json!({
            "shown": d.show,
            "ai": self.ai_ready(),
            "ai_error": lock(&self.worker).as_ref().map(|w| lock(&w.error).clone()).filter(|e| !e.is_empty()),
            "yours": d.yours,
            "history": ctx.before,
            "candidates": cands,
        });
        (answer, d.ask.is_some().then(|| Job { to: None, sid: "?".into(), ctx }))
    }
}

// ---------------------------------------------------------------- the AI model
// Runs apart from the requests. What it writes is kept for as long as the same changes are staged.
struct Job {
    to: Option<(Arc<Shell>, String)>, // who is typing, and their request
    sid: String,
    ctx: Context,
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
                lock(&eng.st).tree.ai = false;
                *lock(&eng.worker) = None;
                return;
            }
        };
        if lc.provider == "apple" {
            // The first answer is the slowest; have it happen before anyone needs one.
            let _ = model.ask("Files: a.txt (new)");
        }
        self.ready.store(true, Ordering::Relaxed);
        log(&format!("AI ready: {} ({:.1}s)", providers::describe(lc), t.elapsed().as_secs_f64()));
        loop {
            let job = self.next();
            let new = Self::handle(&eng, &mut model, job).err().map_or(String::new(), |e| e.0);
            let mut old = lock(&self.error);
            if !new.is_empty() && new != *old {
                log(&format!("AI: {new}")); // a server that's down shouldn't fill the log
            }
            *old = new;
        }
    }

    fn next(&self) -> Job {
        let mut j = lock(&self.jobs);
        while j.0.is_empty() {
            j = self.wake.wait(j).unwrap_or_else(|e| e.into_inner());
        }
        j.0.remove(0)
    }

    fn handle(eng: &Engine, model: &mut Provider, mut job: Job) -> Result<(), links::Problem> {
        job.ctx.git = job.ctx.cwd.as_deref().map(msggen::staged);
        for round in 0..OPTIONS {
            let mut st = eng.state();
            if let Some((shell, rid)) = &job.to {
                if st.session(&job.sid).last_rid != *rid || !shell.alive.load(Ordering::Relaxed) {
                    return Ok(()); // something else was typed already
                }
            }
            let (mut st, d) = eng.checked(st, &job.ctx);
            if let Some((_, rid)) = &job.to {
                if st.session(&job.sid).last_rid != *rid { return Ok(()); }
            }
            if let (Some((shell, rid)), true) = (&job.to, round > 0 || d.ask.is_none()) {
                let top = d.top();
                st.offered(&job.sid, &job.ctx.buffer, top.as_deref(), &d.cands);
                shell.send(&reply_fields(&eng.cfg, rid, &d, top.as_deref(), SCROLL));
            }
            drop(st);
            let Some(ask) = d.ask else { return Ok(()) };
            let t = Instant::now();
            let answer = match msggen::staged_changes(&ask.cwd) {
                Some(changes) => model.ask(&providers::question(&changes, &ask.how, ask.command.as_deref())),
                None => Ok(None),
            };
            log(&format!("ai {}ms -> {}", t.elapsed().as_millis(), if matches!(answer, Ok(Some(_))) { "a message" } else { "nothing" }));
            let mut st = lock(&eng.st);
            if st.written.len() > 100 {
                st.written.clear();
            }
            let failed = answer.as_ref().err().cloned();
            st.written.insert(ask.key, (Instant::now(), answer.ok().flatten()));
            if let Some(e) = failed {
                return Err(e);
            }
        }
        Ok(())
    }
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
    fn agent_history_and_exclusions_survive_reload() {
        let d = Dir::new();
        let cwd = d.path().to_str().unwrap();
        let claude = "claude --dangerously-skip-permissions";
        let codex = "codex --dangerously-bypass-approvals-and-sandbox";
        let e = engine(&d, json!({}));
        for _ in 0..6 {
            run(&e, "train", cwd, &[codex, claude, claude]);
        }
        let e = engine(&d, json!({}));
        assert_eq!(first(&e, "", "c"), claude);
        assert_eq!(first(&e, "", "co"), codex);
        let mut cfg = d.home().load();
        cfg["never"] = json!([claude, "codex ..."]);
        d.home().save(&cfg).unwrap();
        e.query(&json!({"reload_never": true}));
        for instance in [&e, &engine(&d, json!({}))] {
            let (commands, _) = after(instance, "", "c");
            assert!(!commands.contains(&claude.to_string()));
            assert!(!commands.contains(&codex.to_string()));
        }
        cfg["never"] = json!([]);
        d.home().save(&cfg).unwrap();
        e.query(&json!({"reload_never": true}));
        assert_eq!(first(&e, "", "c"), claude);
        assert_eq!(first(&e, "", "co"), codex);
    }

    #[test]
    fn learned_paths_survive_reload_and_stay_in_their_tab() {
        let d = Dir::new();
        let cwd = d.path().to_str().unwrap();
        for file in ["a", "b", "first tab", "second"] {
            std::fs::write(d.path().join(file), "").unwrap();
        }
        let e = engine(&d, json!({}));
        run(&e, "train", cwd, &["touch a", "cat a", "touch b", "cat b"]);
        run(&e, "left", cwd, &["touch 'first tab'", "ls"]);
        run(&e, "right", cwd, &["touch second", "ls"]);
        for instance in [&e, &engine(&d, json!({}))] {
            let guess = |sid| instance.predict(sid, "1", cwd, "cat ").0.top().unwrap();
            assert_eq!(guess("left"), "cat 'first tab'");
            assert_eq!(guess("right"), "cat second");
            assert!(instance.predict("right", "2", cwd, "touch ").0.top().is_none());
        }
        let exported = crate::know::export(&d.home()).unwrap();
        assert!(exported["learned"].as_array().unwrap().iter().any(|x|
            x["when"] == "touch {file}" && x["then"] == "cat {file}"
        ), "{exported}");
    }

    #[test]
    fn replay_can_compare_the_same_history_with_and_without_current_rules() {
        use crate::eval::Guess;
        let d = Dir::new();
        let mut mine = Links::open(&d.home().links());
        mine.teach("make {target}", "echo built {target}", None).unwrap();
        mine.prefer("make {target}", Some("echo preferred {target}")).unwrap();
        mine.remove("mkdir {dir}", "cd {dir}").unwrap();
        let first = |with_taught, prev: &str, typed| {
            let before = [Event { cmd: prev.into(), ..Default::default() }];
            Replay::new(&d.home(), with_taught).unwrap().first(&before, None, typed)
        };
        assert_eq!(first(false, "mkdir demo", "c").as_deref(), Some("cd demo"));
        assert_ne!(first(true, "mkdir demo", "c").as_deref(), Some("cd demo"));
        assert_ne!(first(false, "make demo", "e").as_deref(), Some("echo preferred demo"));
        assert_eq!(first(true, "make demo", "e").as_deref(), Some("echo preferred demo"));
        assert_eq!(first(true, "make demo", "echo b").as_deref(), Some("echo built demo"));
        std::fs::write(d.home().links(), "invalid").unwrap();
        assert!(Replay::new(&d.home(), true).is_err());
        assert!(Replay::new(&d.home(), false).is_ok());
    }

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
    fn diffs_are_of_files_that_changed() {
        let (d, r) = (Dir::new(), Dir::new());
        let e = engine(&d, json!({}));
        let cwd = r.path().to_str().unwrap();
        git(&r, &["init", "-q"]);
        for f in ["a.py", "b.py", "c.py"] {
            std::fs::write(r.path().join(f), "1\n").unwrap();
        }
        git(&r, &["add", "."]);
        git(&r, &["-c", "user.name=a", "-c", "user.email=a@b", "commit", "-qm", "x"]);
        run(&e, "s", cwd, &["git diff a.py", "git diff b.py", "git diff a.py", "git diff b.py", "git diff a.py", "git diff b.py"]);
        std::fs::write(r.path().join("c.py"), "2\n").unwrap();
        run(&e, "s", cwd, &["ls"]);
        let offered = |buffer: &str| -> Vec<String> { e.predict("s", "1", cwd, buffer).0.cands.into_iter().map(|c| c.cmd).filter(|c| c.contains(".py")).collect() };
        assert_eq!(offered("git diff "), ["git diff c.py"]);
        assert!(e.predict("s", "1", cwd, "git diff").0.cands.iter().all(|c| c.cmd != "git diff --cached")); // nothing is staged
        assert_eq!(e.predict("s", "1", cwd, "git diff ").0.top().unwrap(), "git diff c.py");
        git(&r, &["add", "c.py"]);
        run(&e, "s", cwd, &["git add c.py"]);
        assert!(offered("git diff").iter().all(|c| c == "git diff --cached c.py"), "{:?}", offered("git diff"));
        assert!(offered("git diff ").is_empty());
    }

    #[test]
    fn the_message_is_about_everything_staged() {
        let (d, r) = (Dir::new(), Dir::new());
        let e = engine(&d, json!({}));
        let cwd = r.path().to_str().unwrap();
        let top = |buffer: &str| e.predict("s", "1", cwd, buffer).0.cands.into_iter().map(|c| c.cmd).find(|c| c.starts_with("git commit -m")).unwrap_or_default();
        git(&r, &["init", "-q"]);
        for f in ["a.py", "b.py"] {
            std::fs::write(r.path().join(f), "1\n").unwrap();
            git(&r, &["add", f]);
            run(&e, "s", cwd, &[&format!("git add {f}")]);
        }
        for buffer in ["g", "gi", "git ", "git c", "git commit -m", "git commit -m \""] {
            msggen::forget_staged(); // as if it was typed a while later
            assert_eq!(top(buffer), "git commit -m \"add a.py and b.py\"", "{buffer}");
        }
        std::fs::write(r.path().join("c.py"), "1\n").unwrap();
        git(&r, &["add", "."]);
        run(&e, "s", cwd, &["git add ."]);
        assert_eq!(top("g"), "git commit -m \"add a.py, b.py and c.py\"");
        git(&r, &["reset", "-q", "a.py", "c.py"]);
        run(&e, "s", cwd, &["git reset a.py c.py"]);
        assert_eq!(top("git commit -m"), "git commit -m \"add b.py\"");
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
            reply_fields(&e.cfg, "1", &p, p.top().as_deref(), OPTIONS)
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
        let e = engine(d, json!({"llm.provider": "server", "llm.url": srv.url}));
        wait(|| e.ai_ready());
        e
    }
    /// A repository where a file with this in it is staged.
    fn repo(text: &str) -> Dir {
        let d = Dir::new();
        git(&d, &["init", "-q"]);
        stage(&d, text);
        d
    }
    fn git(d: &Dir, args: &[&str]) {
        assert!(std::process::Command::new("git").arg("-C").arg(d.path()).args(args).output().unwrap().status.success());
    }
    fn stage(d: &Dir, text: &str) {
        std::fs::write(d.path().join("a.py"), text).unwrap();
        git(d, &["add", "."]);
    }
    const AI: &str = "git commit -m \"Fixed the login redirect\"";
    const FILES: &str = "git commit -m \"add a.py\"";

    #[test]
    fn the_ai_writes_the_message_before_its_needed() {
        let (d, srv, w, r) = (Dir::new(), fake_server(), Wire::default(), repo("def login(): pass\n"));
        let (e, shell, cwd) = (with_ai(&d, &srv), w.shell(), r.path().to_str().unwrap());
        let seen = || lock(&srv.seen).len();
        run(&e, "s", cwd, &["ls"]);
        e.answer(&shell, "s", "1", cwd, "l", "P");
        assert_eq!(seen(), 0); // nothing to do with a commit
        run(&e, "s", cwd, &["git add x", "make", "git add x", "make", "git add ."]); // whatever usually comes next
        wait(|| !lock(&e.st).written.is_empty());
        let asked = lock(&srv.seen)[0].1["messages"][1]["content"].as_str().unwrap().to_owned();
        assert!(asked.contains("+ def login(): pass") && asked.contains("past tense verb") && !asked.contains("____"), "{asked}");
        e.answer(&shell, "s", "2", cwd, "git c", "P");
        assert_eq!(w.all().pop().unwrap()[2..6], [AI, "", AI, FILES]); // at once, and the other one is the next option
        e.accepted("s", "1", AI);
        run(&e, "s", cwd, &[AI]);
        assert_eq!(e.store.usage().unwrap().pop().unwrap().source.unwrap(), "ai");
        assert_eq!(seen(), 1); // the same changes are only asked about once
    }

    #[test]
    fn until_then_its_made_from_the_files() {
        let (d, srv, w, r) = (Dir::new(), fake_server(), Wire::default(), repo("one\n"));
        let (e, shell, cwd) = (with_ai(&d, &srv), w.shell(), r.path().to_str().unwrap());
        for (i, b) in ["git c", "git co", "git com"].iter().enumerate() {
            e.answer(&shell, "s", &i.to_string(), cwd, b, "P");
        }
        wait(|| w.lines().last().is_some_and(|l| l[1..] == ["2", AI]));
        assert!(w.lines().iter().any(|l| l[1..] == ["0", FILES]) && lock(&srv.seen).len() == 1, "{:?}", w.lines());
        // Other changes need another message.
        *lock(&srv.answer) = "Added \"two\" $(reboot)!".into();
        stage(&r, "two\n");
        msggen::forget_staged();
        let got = e.query(&json!({"cwd": cwd, "buffer": "git c", "wait": 5}));
        assert_eq!(got["candidates"][0]["cmd"], "git commit -m \"Added \\\"two\\\" \\$(reboot)\""); // it can't run anything
        assert_eq!(got["candidates"][0]["source"], "ai");
        // One that's broken isn't asked again and again.
        (*lock(&srv.status), *lock(&srv.answer)) = (500, "no".into());
        stage(&r, "three\n");
        msggen::forget_staged();
        for _ in 0..3 {
            assert_eq!(e.query(&json!({"cwd": cwd, "buffer": "git c", "wait": 5}))["candidates"][0]["cmd"], FILES);
        }
        assert_eq!(lock(&srv.seen).len(), 3);
    }

    #[test]
    fn your_words_with_a_part_by_the_ai() {
        let (d, srv, r) = (Dir::new(), fake_server(), repo("one\n"));
        put(&d, "git add {f}", "git commit -m \"{f}: {ai: why it matters}\"", 90);
        let (e, cwd) = (with_ai(&d, &srv), r.path().to_str().unwrap());
        let ask = |prev: &str| e.query(&json!({"history": [prev], "cwd": cwd, "buffer": "g", "wait": 5}))["candidates"].clone();
        let c = ask("git add a.py");
        assert!(c[0]["cmd"] == "git commit -m \"a.py: Fixed the login redirect\"" && c[1]["cmd"] == FILES, "{c}");
        let asked = lock(&srv.seen)[0].1["messages"][1]["content"].as_str().unwrap().to_owned();
        assert!(asked.contains("why it matters") && asked.contains("git commit -m \"a.py: ____\""), "{asked}");
    }

    #[test]
    fn without_ai_nothing_of_it_is_left() {
        let (d, r) = (Dir::new(), repo("one\n"));
        put(&d, "git add {f}", "git commit -m \"{f}: {ai: why it matters}\"", 90);
        let cwd = r.path().to_str().unwrap();
        let gone = |e: &Engine| {
            let q = e.query(&json!({"history": ["git add a.py"], "cwd": cwd, "buffer": "g", "wait": 1, "k": 30}));
            q["candidates"][0]["cmd"] == FILES && !e.query(&json!({"suggestions": true})).to_string().contains("{ai:")
        };
        assert!(gone(&engine(&d, json!({}))));
        assert!(gone(&engine(&d, json!({"llm.url": "x", "llm.enabled": false}))));
        assert!(gone(&engine(&d, json!({"llm.url": "https://ai.example.com/v1", "llm.provider": "server"})))); // they didn't agree to this
        let e = engine(&d, json!({"llm.url": "http://127.0.0.1:9/v1", "llm.provider": "server"}));
        wait(|| !e.ai_there()); // it isn't there
        assert!(gone(&e));
        let srv = fake_server();
        assert!(!gone(&with_ai(&d, &srv)));
    }
}
