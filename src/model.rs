//! The fast predictor: statistics about what follows what, and a ranker that learns online.
//!
//! 1. Statistics, updated on every command: exact transitions, transitions written relative to
//!    the previous command (`mkdir X` -> `cd X`), and frequency per folder, recency and failures.
//! 2. A linear ranker over those features. Every time a command runs, the candidates that were
//!    offered are re-weighted towards it. There are separate weights for the next command (empty
//!    prompt) and for completing what's being typed.
use crate::store::{is_usable, Event};
use crate::{msggen, shellparse as sp, util};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::ops::Bound;
use std::path::Path;

pub const FEATURES: [&str; 18] = [
    "p_exact1",      // P(c | previous command)
    "n_exact1",      // evidence: log #times prev -> c was seen
    "trans_recency", // how recently prev -> c last happened
    "p_exact2",      // P(c | two previous commands)
    "p_rule",        // P(template(c) | head(previous)), with arguments bound to it
    "n_rule",        // evidence: log #times the rule fired
    "log_freq",      // how often c was run
    "p_cwd",         // share of the commands in this folder that were c
    "recency",       // exponential decay on the time since c was last run
    "recent_rank",   // 1 / commands since it was last run
    "in_session",    // c already ran in this shell session
    "is_prev",       // c == previous command
    "rerun_failed",  // ... and that one failed
    "fail_rate",     // share of the runs of c that failed
    "synth_msg",     // c contains a commit message we wrote
    "llm",           // c was proposed by the AI model
    "llm_lp",        // unused since 0.2, kept so that learned weights still load
    "len_left",      // characters left to type
];
pub const NF: usize = FEATURES.len();
const P_EXACT1: usize = 0;
const N_EXACT1: usize = 1;
const TRANS_RECENCY: usize = 2;
const P_EXACT2: usize = 3;
const P_RULE: usize = 4;
const N_RULE: usize = 5;
const LOG_FREQ: usize = 6;
const P_CWD: usize = 7;
const RECENCY: usize = 8;
const RECENT_RANK: usize = 9;
const IN_SESSION: usize = 10;
const IS_PREV: usize = 11;
const RERUN_FAILED: usize = 12;
const FAIL_RATE: usize = 13;
const SYNTH_MSG: usize = 14;
pub const LLM: usize = 15;
const LEN_LEFT: usize = 17;

const PRIOR_NEXT: [f64; NF] = [3.0, 0.5, 0.5, 3.0, 2.5, 0.3, 0.4, 2.0, 0.5, 1.0, 0.3, -0.5, 1.0, -1.0, 0.0, 0.8, 0.5, 0.0];
const PRIOR_PREFIX: [f64; NF] = [3.0, 0.5, 0.5, 3.0, 2.5, 0.3, 0.8, 2.0, 0.5, 0.5, 0.3, -0.5, 1.0, -1.0, 0.0, 0.8, 0.5, -0.1];
// The confidence head: P(the top suggestion is what runs) from the shape of the ranking.
const NC: usize = 10;
const CONF_PRIOR: [f64; NC] = [-2.0, 0.2, 0.8, 2.0, 1.0, 0.5, 0.5, 0.5, 0.3, -0.2];

/// An empty prompt, or a line being typed.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Next,
    Prefix,
}

impl Mode {
    pub fn of(buffer: &str) -> Mode {
        if buffer.is_empty() { Mode::Next } else { Mode::Prefix }
    }
}

/// Counts that remember the order things were first seen in, which breaks ties.
#[derive(Default, Clone)]
pub struct Counter {
    pub map: IndexMap<String, u32>,
    pub total: u32,
}

impl Counter {
    pub fn add(&mut self, key: &str, n: u32) {
        self.total += n;
        match self.map.get_mut(key) {
            Some(x) => *x += n,
            None => {
                self.map.insert(key.to_owned(), n);
            }
        }
    }
    pub fn get(&self, key: &str) -> u32 {
        self.map.get(key).copied().unwrap_or(0)
    }
    pub fn most_common(&self, n: usize) -> Vec<(&str, u32)> {
        let mut v: Vec<_> = self.map.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(n);
        v
    }
}

#[derive(Clone, Default)]
pub struct Context {
    pub history: Vec<Event>, // this session's last commands, oldest first
    pub cwd: Option<String>,
    pub buffer: String,
    pub now: f64,
    pub use_git: bool, // may ask git for the staged files
}

#[derive(Clone, Default, Debug)]
pub struct Cand {
    pub cmd: String,
    pub v: [f64; NF],
    pub score: f64,
    pub prob: f64,
    pub source: &'static str,
    pub last: f64,   // 0-100, after connections and starters: the number that decides
    pub bound: bool, // reuses an argument of the previous command
}

#[derive(Default)]
struct Sparse {
    v: [f64; NF],
    source: &'static str,
    bound: bool,
}

#[derive(Clone)]
pub struct Weights {
    next: [f64; NF],
    prefix: [f64; NF],
    conf_next: [f64; NC],
    conf_prefix: [f64; NC],
}

impl Default for Weights {
    fn default() -> Self {
        Weights { next: PRIOR_NEXT, prefix: PRIOR_PREFIX, conf_next: CONF_PRIOR, conf_prefix: CONF_PRIOR }
    }
}

impl Weights {
    pub fn load(path: &Path) -> Weights {
        let mut w = Weights::default();
        let data: Value = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if data["features"] != json!(FEATURES) {
            return w; // other features: start from the priors
        }
        fn fill(to: &mut [f64], from: &Value) {
            let v: Vec<f64> = from.as_array().into_iter().flatten().filter_map(Value::as_f64).collect();
            if v.len() == to.len() {
                to.copy_from_slice(&v);
            }
        }
        let from = &data["weights"];
        fill(&mut w.next, &from["next"]);
        fill(&mut w.prefix, &from["prefix"]);
        fill(&mut w.conf_next, &from["conf_next"]);
        fill(&mut w.conf_prefix, &from["conf_prefix"]);
        w
    }
}

fn dot(a: &[f64], b: &[f64]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

#[derive(Default)]
pub struct Model {
    pub w: Weights,
    pub updates: u64,
    pub n: u64,
    pub count: Counter,
    fail: HashMap<String, u32>,
    last: HashMap<String, (f64, u64)>, // when each command last ran: time and position
    cwd_count: HashMap<String, Counter>,
    exact1: HashMap<String, Counter>,
    exact1_ts: HashMap<String, HashMap<String, f64>>,
    exact2: HashMap<String, Counter>,
    pub rules: HashMap<String, Counter>,
    sorted: BTreeSet<String>,
    recent: VecDeque<String>,
    top: Vec<String>,
    top_dirty: u32,
    msg_case: [u32; 2], // votes: lowercase, Capitalized
}

impl Model {
    pub fn new(w: Weights) -> Model {
        Model { w, msg_case: [1, 0], ..Default::default() }
    }

    /// Does this person start commit messages in lowercase?
    pub fn lower(&self) -> bool {
        self.msg_case[0] >= self.msg_case[1]
    }

    // ---------------------------------------------------------------- learn
    pub fn observe(&mut self, ev: &Event, prev: &[Event]) {
        let cmd = ev.cmd.as_str();
        if !is_usable(cmd) || ev.exit == Some(127) {
            return; // 127: there's no such command, so it's a typo or something not installed
        }
        self.n += 1;
        self.sorted.insert(cmd.to_owned());
        self.count.add(cmd, 1);
        if ev.failed() {
            *self.fail.entry(cmd.to_owned()).or_default() += 1;
        }
        self.last.insert(cmd.to_owned(), (ev.ts, self.n));
        self.recent.push_back(cmd.to_owned());
        if self.recent.len() > 25 {
            self.recent.pop_front();
        }
        if let Some(cwd) = &ev.cwd {
            self.cwd_count.entry(cwd.clone()).or_default().add(cmd, 1);
        }
        let p: Vec<&str> = prev.iter().map(|e| e.cmd.as_str()).filter(|c| is_usable(c)).collect();
        if let Some(p1) = p.last() {
            self.exact1.entry(p1.to_string()).or_default().add(cmd, 1);
            self.exact1_ts.entry(p1.to_string()).or_default().insert(cmd.to_owned(), ev.ts);
            self.rules.entry(sp::head(p1)).or_default().add(&sp::abstracted(cmd, p1), 1);
            if p.len() >= 2 {
                self.exact2.entry(format!("{}\0{p1}", p[p.len() - 2])).or_default().add(cmd, 1);
            }
        }
        for t in sp::message_tokens(cmd) {
            if let Some(c) = t.value.chars().next().filter(|c| c.is_alphabetic()) {
                self.msg_case[!c.is_lowercase() as usize] += 1;
            }
        }
        self.top_dirty += 1;
    }

    /// Push `actual` above the candidates that beat it, and teach the confidence head whether
    /// the top candidate was right. `imported` history can't teach repeats: zsh leaves them out
    /// of its history file, so "run it again" looks impossible there.
    pub fn learn(&mut self, cands: &[Cand], actual: &str, mode: Mode, has_prev: bool, imported: bool) {
        const RATE: f64 = 0.05;
        if cands.is_empty() {
            return;
        }
        self.learn_conf(cands, mode, cands[0].cmd == actual, has_prev);
        let Some(pos) = cands.iter().find(|c| c.cmd == actual) else { return };
        let w = if mode == Mode::Next { &mut self.w.next } else { &mut self.w.prefix };
        for neg in cands.iter().filter(|c| c.cmd != actual).take(5) {
            let margin: f64 = (0..NF).map(|i| w[i] * (pos.v[i] - neg.v[i])).sum();
            let g = 1.0 / (1.0 + margin.min(30.0).exp());
            for i in 0..NF {
                if !(imported && (i == IS_PREV || i == RERUN_FAILED)) {
                    w[i] += RATE * (g * (pos.v[i] - neg.v[i]) - 1e-4 * w[i]);
                }
            }
        }
        self.updates += 1;
    }

    fn conf_x(cands: &[Cand], has_prev: bool) -> [f64; NC] {
        let top = &cands[0];
        let gap = cands.get(1).map_or(3.0, |c| top.score - c.score);
        [
            1.0,
            top.score / 5.0,
            gap.min(5.0),
            top.prob,
            top.v[P_EXACT1],
            top.v[N_EXACT1],
            top.v[P_RULE],
            top.v[RECENT_RANK],
            has_prev as u8 as f64,
            (cands.len() as f64).ln() / 4.0,
        ]
    }

    /// P(the top candidate is exactly what will be run).
    pub fn confidence(&self, cands: &[Cand], mode: Mode, has_prev: bool) -> f64 {
        if cands.is_empty() {
            return 0.0;
        }
        let w = if mode == Mode::Next { &self.w.conf_next } else { &self.w.conf_prefix };
        1.0 / (1.0 + (-dot(w, &Self::conf_x(cands, has_prev)).clamp(-30.0, 30.0)).exp())
    }

    fn learn_conf(&mut self, cands: &[Cand], mode: Mode, correct: bool, has_prev: bool) {
        let x = Self::conf_x(cands, has_prev);
        let g = correct as u8 as f64 - self.confidence(cands, mode, has_prev);
        let w = if mode == Mode::Next { &mut self.w.conf_next } else { &mut self.w.conf_prefix };
        for i in 0..NC {
            w[i] += 0.05 * (g * x[i] - 1e-4 * w[i]);
        }
    }

    // -------------------------------------------------------------- predict
    fn gather(&mut self, ctx: &Context) -> IndexMap<String, Sparse> {
        if self.top_dirty > 50 || self.top.is_empty() {
            self.top = self.count.most_common(25).into_iter().map(|c| c.0.to_owned()).collect();
            self.top_dirty = 0;
        }
        let mut cands: IndexMap<String, Sparse> = IndexMap::new();
        fn add<'a>(cands: &'a mut IndexMap<String, Sparse>, cmd: &str, source: &'static str) -> &'a mut Sparse {
            cands.entry(cmd.to_owned()).or_insert_with(|| Sparse { source, ..Default::default() })
        }
        let hist: Vec<&str> = ctx.history.iter().map(|e| e.cmd.as_str()).filter(|c| is_usable(c)).collect();
        if let Some(p1) = hist.last().copied() {
            if let Some(c1) = self.exact1.get(p1) {
                let total = c1.total as f64;
                for (cmd, k) in c1.most_common(30) {
                    let v = &mut add(&mut cands, cmd, "transition").v;
                    v[P_EXACT1] = k as f64 / (total + 1.0);
                    v[N_EXACT1] = (k as f64).ln_1p() / 3.0;
                    if let Some(ts) = self.exact1_ts.get(p1).and_then(|m| m.get(cmd)).filter(|_| ctx.now != 0.0) {
                        v[TRANS_RECENCY] = (-(ctx.now - ts).max(0.0) / (7.0 * 86400.0)).exp();
                    }
                }
            }
            if hist.len() >= 2 {
                if let Some(c2) = self.exact2.get(&format!("{}\0{p1}", hist[hist.len() - 2])) {
                    let total = c2.total as f64;
                    for (cmd, k) in c2.most_common(20) {
                        add(&mut cands, cmd, "transition2").v[P_EXACT2] = k as f64 / (total + 1.0);
                    }
                }
            }
            if let Some(rules) = self.rules.get(&sp::head(p1)) {
                let total = rules.total as f64;
                let mut cached: Option<Option<String>> = None;
                let mut msg = || {
                    let cwd = ctx.cwd.as_deref().filter(|_| ctx.use_git);
                    cached.get_or_insert_with(|| msggen::commit_message(cwd, Some(p1), self.lower())).clone()
                };
                for (tmpl, k) in rules.most_common(30) {
                    let Some(cmd) = sp::instantiate(tmpl, p1, &mut msg).filter(|c| !c.is_empty() && !c.contains('\n')) else {
                        continue;
                    };
                    let s = add(&mut cands, &cmd, "rule");
                    s.v[P_RULE] += k as f64 / (total + 1.0);
                    s.v[N_RULE] = s.v[N_RULE].max((k as f64).ln_1p() / 3.0);
                    for slot in sp::slots(tmpl) {
                        if slot.starts_with("msg") {
                            s.v[SYNTH_MSG] = 1.0;
                        } else {
                            s.bound = true;
                        }
                    }
                }
            }
        }
        for cmd in &self.recent {
            add(&mut cands, cmd, "recent");
        }
        if let Some(c) = ctx.cwd.as_ref().and_then(|d| self.cwd_count.get(d)) {
            for (cmd, _) in c.most_common(25) {
                add(&mut cands, cmd, "cwd");
            }
        }
        for cmd in &self.top {
            add(&mut cands, cmd, "frequent");
        }
        let buf = ctx.buffer.as_str();
        if !buf.is_empty() {
            cands.retain(|c, _| c.starts_with(buf) && c != buf);
            // Everything in the history that starts with what was typed; keep the most promising.
            let from = (Bound::Excluded(buf), Bound::Unbounded);
            let mut matches: Vec<&String> = self.sorted.range::<str, _>(from).take_while(|c| c.starts_with(buf)).collect();
            if matches.len() > 80 {
                let key = |c: &String| (self.count.get(c) as f64).ln_1p() + 3.0 / (1 + self.n - self.last[c].1) as f64;
                matches.sort_by(|a, b| key(b).total_cmp(&key(a)));
                matches.truncate(80);
            }
            for c in matches {
                add(&mut cands, c, "history");
            }
        }
        cands
    }

    fn featurize(&self, cmd: &str, v: &mut [f64; NF], ctx: &Context) {
        let k = self.count.get(cmd) as f64;
        v[LOG_FREQ] = k.ln_1p() / 5.0;
        if let Some(c) = ctx.cwd.as_ref().and_then(|d| self.cwd_count.get(d)) {
            v[P_CWD] = c.get(cmd) as f64 / (c.total as f64 + 5.0);
        }
        if let Some((ts, i)) = self.last.get(cmd) {
            if ctx.now != 0.0 {
                v[RECENCY] = (-(ctx.now - ts).max(0.0) / 86400.0).exp();
            }
            v[RECENT_RANK] = 1.0 / (self.n - i + 1) as f64;
        }
        if ctx.history.iter().rev().take(20).any(|e| e.cmd == cmd) {
            v[IN_SESSION] = 1.0;
        }
        if let Some(last) = ctx.history.last().filter(|e| e.cmd == cmd) {
            v[IS_PREV] = 1.0;
            v[RERUN_FAILED] = last.failed() as u8 as f64;
        }
        if k > 0.0 {
            v[FAIL_RATE] = self.fail.get(cmd).copied().unwrap_or(0) as f64 / k;
        }
        if !ctx.buffer.is_empty() {
            v[LEN_LEFT] = (util::len(cmd) as f64 - util::len(&ctx.buffer) as f64) / 20.0;
        }
    }

    /// Rank everything that could come next. `ai` is the AI model's proposal, if there is one.
    pub fn rank(&mut self, ctx: &Context, ai: Option<&str>) -> Vec<Cand> {
        if ctx.buffer.contains('\n') || ctx.buffer.starts_with(' ') {
            return vec![];
        }
        let mut cands = self.gather(ctx);
        if let Some(cmd) = ai.filter(|c| !c.is_empty() && *c != ctx.buffer && c.starts_with(&ctx.buffer) && !c.contains('\n')) {
            cands.entry(cmd.to_owned()).or_insert_with(|| Sparse { source: "llm", ..Default::default() }).v[LLM] = 1.0;
        }
        let w = if Mode::of(&ctx.buffer) == Mode::Next { &self.w.next } else { &self.w.prefix };
        let mut out: Vec<Cand> = cands
            .into_iter()
            .map(|(cmd, mut s)| {
                self.featurize(&cmd, &mut s.v, ctx);
                Cand { score: dot(w, &s.v), v: s.v, source: s.source, bound: s.bound, cmd, ..Default::default() }
            })
            .collect();
        out.sort_by(|a, b| b.score.total_cmp(&a.score));
        if let Some(m) = out.first().map(|c| c.score) {
            let z: f64 = out.iter().map(|c| (c.score - m).exp()).sum();
            for c in &mut out {
                c.prob = (c.score - m).exp() / z;
            }
        }
        out
    }

    // ---------------------------------------------------------- persistence
    pub fn save_weights(&self, path: &Path) -> std::io::Result<()> {
        let w = &self.w;
        let weights = json!({"next": w.next, "prefix": w.prefix, "conf_next": w.conf_next, "conf_prefix": w.conf_prefix});
        let data = json!({"features": FEATURES, "weights": weights, "updates": self.updates});
        util::replace_file(path, &serde_json::to_string_pretty(&data).unwrap(), 0o600)
    }

    /// The features that mattered most for a candidate.
    pub fn explain(&self, c: &Cand, mode: Mode) -> Vec<(&'static str, f64)> {
        let w = if mode == Mode::Next { &self.w.next } else { &self.w.prefix };
        let mut parts: Vec<_> = (0..NF).filter(|&i| c.v[i] != 0.0).map(|i| (FEATURES[i], w[i] * c.v[i])).collect();
        parts.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()));
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(m: &mut Model, cmds: &[&str], t0: f64) -> Vec<Event> {
        let mut hist: Vec<Event> = vec![];
        for (i, c) in cmds.iter().enumerate() {
            let e = Event { ts: t0 + i as f64, cwd: Some("/w".into()), cmd: c.to_string(), exit: Some(0), ..Default::default() };
            m.observe(&e, &hist[hist.len().saturating_sub(8)..]);
            hist.push(e);
        }
        hist
    }

    fn ctx(hist: &[Event], buffer: &str) -> Context {
        let now = hist.last().map_or(0.0, |e| e.ts + 1.0);
        Context { history: hist[hist.len().saturating_sub(8)..].to_vec(), cwd: Some("/w".into()), buffer: buffer.into(), now, use_git: false }
    }

    fn predict(m: &mut Model, hist: &[Event], buffer: &str) -> String {
        m.rank(&ctx(hist, buffer), None)[0].cmd.clone()
    }

    #[test]
    fn commit_message_is_written_after_git_add() {
        let mut m = Model::new(Weights::default());
        feed(&mut m, &["git status", "git add app.py", "git commit -m \"update app.py\"", "git push", "git add docs.md",
            "git commit -m \"update docs\"", "git push"], 1000.0);
        let h = feed(&mut m, &["git add README.md"], 2000.0);
        assert_eq!(predict(&mut m, &h, ""), "git commit -m \"update readme\"");
    }

    #[test]
    fn habits_carry_over_to_new_arguments() {
        let mut m = Model::new(Weights::default());
        feed(&mut m, &["mkdir api", "cd api", "ls", "mkdir web", "cd web", "ls"], 1000.0);
        let h = feed(&mut m, &["mkdir brand-new"], 2000.0);
        assert_eq!(predict(&mut m, &h, ""), "cd brand-new");
    }

    #[test]
    fn completion_prefers_what_fits_here() {
        let mut m = Model::new(Weights::default());
        feed(&mut m, &["git push", "git push", "git push", "git add x", "git commit -m 'x'", "ls", "git add y", "git commit -m 'y'", "ls"], 1000.0);
        let h = feed(&mut m, &["git add z"], 3000.0);
        assert_eq!(predict(&mut m, &h, "git "), "git commit -m 'update z'");
    }

    #[test]
    fn learning_moves_weights_and_confidence_is_a_probability() {
        let mut m = Model::new(Weights::default());
        let h = feed(&mut m, &["make build", "make test", "make build", "make lint"], 1000.0);
        let r = m.rank(&ctx(&h[..1], ""), None);
        let c = m.confidence(&r, Mode::Next, true);
        assert!(0.0 < c && c < 1.0);
        m.learn(&r, "make lint", Mode::Next, true, false);
        assert_ne!(m.w.next, PRIOR_NEXT);
        assert!(m.w.conf_next != CONF_PRIOR && m.updates == 1);
    }
}
