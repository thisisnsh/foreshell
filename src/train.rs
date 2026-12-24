//! Training and measuring, by replaying history in order.
//!
//! Each command is predicted from only what came before it, then learned from. That's exactly
//! what happens live, so the numbers are honest, and the same loop trains the weights.
use crate::model::{Cand, Context, Mode, Model, Weights};
use crate::store::{is_usable, Event};
use crate::util;
use indexmap::IndexMap;
use std::collections::{BTreeMap, HashMap};

#[derive(Default)]
struct Metrics {
    next: u32,
    top1: u32,
    top3: u32,
    shown: u32,
    shown_right: u32,
    after: BTreeMap<usize, (u32, u32)>, // characters typed: (tried, right)
    chars: usize,
    saved: usize,
    saved_plain: usize,
}

const CTX: usize = 8;

fn replay(events: &[Event], model: &mut Model, score_from: usize, bar_next: f64, bar_bound: f64) -> Metrics {
    let mut m = Metrics::default();
    let mut sessions: HashMap<&str, Vec<Event>> = HashMap::new();
    let mut latest: HashMap<String, usize> = HashMap::new(); // plain history completion: prefix -> newest command
    for (i, ev) in events.iter().enumerate() {
        let hist = sessions.entry(&ev.session).or_default();
        let tail = &hist[hist.len().saturating_sub(CTX)..];
        if is_usable(&ev.cmd) {
            let cmd = ev.cmd.as_str();
            let mut ctx = Context { history: tail.to_vec(), cwd: ev.cwd.clone(), now: ev.ts, ..Default::default() };
            let (scoring, imported, has_prev) = (i >= score_from, ev.source == "import", !tail.is_empty());
            let ranked = model.rank(&ctx, None);
            let conf = model.confidence(&ranked, Mode::Next, has_prev);
            model.learn(&ranked, cmd, Mode::Next, has_prev, imported);
            let bar = if ranked.first().is_some_and(|c| c.bound) { bar_next.min(bar_bound) } else { bar_next };
            let shown = ranked.first().filter(|_| conf >= bar);
            let right = |c: &Cand| c.cmd == cmd;
            if scoring {
                m.next += 1;
                m.top1 += ranked.first().is_some_and(right) as u32;
                m.top3 += ranked.iter().take(3).any(right) as u32;
                m.shown += shown.is_some() as u32;
                m.shown_right += shown.is_some_and(right) as u32;
            }
            let n = util::len(cmd);
            for typed in [1, 3].into_iter().filter(|t| n > *t) {
                ctx.buffer = util::head(cmd, typed).to_owned();
                let r = model.rank(&ctx, None);
                model.learn(&r, cmd, Mode::Prefix, has_prev, imported);
                if scoring {
                    let a = m.after.entry(typed).or_default();
                    *a = (a.0 + 1, a.1 + r.first().is_some_and(right) as u32);
                }
            }
            if scoring {
                // Type it, and accept (one key) as soon as the suggestion is exactly right.
                m.chars += n;
                if let Some(t) = (1..n).find(|t| latest.get(util::head(cmd, *t)).is_some_and(|&j| events[j].cmd == cmd)) {
                    m.saved_plain += n - t - 1;
                }
                let first = if shown.is_some_and(right) { Some(0) } else { None };
                let typed = first.or_else(|| {
                    (1..n).find(|t| {
                        ctx.buffer = util::head(cmd, *t).to_owned();
                        model.rank(&ctx, None).first().is_some_and(right)
                    })
                });
                m.saved += typed.map_or(0, |t| (n - t).saturating_sub(1));
            }
            model.observe(ev, tail);
            if score_from < events.len() {
                for t in 1..=n.min(80) {
                    latest.insert(util::head(cmd, t).to_owned(), i);
                }
            }
        }
        hist.push(ev.clone());
        if hist.len() > 64 {
            hist.drain(..hist.len() - 32);
        }
    }
    m
}

/// Learn the ranking from scratch. Statistics are rebuilt each pass, weights carry over.
pub fn train(events: &[Event], passes: u32) -> Model {
    let mut model = Model::new(Weights::default());
    for _ in 0..passes.max(1) {
        model = Model::new(model.w.clone());
        replay(events, &mut model, events.len(), 1.0, 1.0);
    }
    model
}

/// Learn from the older commands and score on the newest `holdout` share of them.
pub fn evaluate(events: &[Event], holdout: f64, bar_next: f64, bar_bound: f64) -> IndexMap<String, f64> {
    let from = (events.len() as f64 * (1.0 - holdout)) as usize;
    let m = replay(events, &mut Model::new(Weights::default()), from, bar_next, bar_bound);
    let pct = |a: f64, b: f64| if b == 0.0 { 0.0 } else { util::round(100.0 * a / b, 1) };
    let n = m.next as f64;
    let mut d: IndexMap<String, f64> = IndexMap::new();
    d.insert("commands scored".into(), n);
    d.insert("next command right, %".into(), pct(m.top1 as f64, n));
    d.insert("next command in the first three, %".into(), pct(m.top3 as f64, n));
    d.insert("next command offered, %".into(), pct(m.shown as f64, n));
    d.insert("next command right when offered, %".into(), pct(m.shown_right as f64, m.shown as f64));
    for (t, (tried, right)) in &m.after {
        d.insert(format!("completion right after typing {t}, %"), pct(*right as f64, *tried as f64));
    }
    d.insert("typing saved, %".into(), pct(m.saved as f64, m.chars as f64));
    d.insert("typing saved by plain history completion, %".into(), pct(m.saved_plain as f64, m.chars as f64));
    d
}
