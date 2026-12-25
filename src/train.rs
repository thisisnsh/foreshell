//! Training and measuring, by replaying history in order.
//!
//! Each command is predicted from only what came before it, then learned from. That's exactly
//! what happens live, so the numbers are honest, and the same loop trains the weights.
use crate::follow::Follow;
use crate::model::{Context, Model, Weights};
use crate::store::{is_usable, Event};
use crate::util;
use indexmap::IndexMap;
use std::collections::HashMap;

const CTX: usize = 8;
const MAX_TYPED: usize = 3;

#[derive(Default)]
struct Metrics {
    commands: u32,
    after: [(u32, u32); MAX_TYPED], // characters typed: (tried, right)
    linked: (u32, u32),             // from a connection, after one character
    chars: usize,
    saved: usize,
    saved_plain: usize,
}

/// `follow` is only needed for scoring, from the event `score_from` on.
fn replay(events: &[Event], model: &mut Model, mut follow: Option<&mut Follow>, score_from: usize) -> Metrics {
    let mut m = Metrics::default();
    let mut sessions: HashMap<&str, Vec<Event>> = HashMap::new();
    let mut latest: HashMap<String, usize> = HashMap::new(); // plain history completion: prefix -> newest command
    for (i, ev) in events.iter().enumerate() {
        let hist = sessions.entry(&ev.session).or_default();
        let tail = &hist[hist.len().saturating_sub(CTX)..];
        if is_usable(&ev.cmd) {
            let (cmd, n) = (ev.cmd.as_str(), util::len(&ev.cmd));
            let mut ctx = Context { history: tail.to_vec(), cwd: ev.cwd.clone(), now: ev.ts, ..Default::default() };
            let prev = tail.last().map(|p| p.cmd.as_str());
            let scoring = i >= score_from;
            for typed in [1, 3].into_iter().filter(|t| n > *t) {
                ctx.buffer = util::head(cmd, typed).to_owned();
                let r = model.rank(&ctx, None);
                model.learn(&r, cmd, !tail.is_empty(), ev.source == "import");
            }
            if let Some(follow) = follow.as_deref_mut() {
                if scoring {
                    let next = prev.map_or(vec![], |p| follow.after(p, &mut || None));
                    // What's offered after `t` characters: is it from a connection, and is it right?
                    // A commit is right up to its message, which is theirs to write.
                    let mut offered = |t: usize| -> (bool, usize) {
                        let typed = util::head(cmd, t);
                        let link = next.iter().map(|x| x.cmd.as_str()).find(|c| c.starts_with(typed) && *c != typed);
                        let right = |c: &str| if c == cmd || (c.ends_with('"') && cmd.starts_with(c)) { util::len(c) - t } else { 0 };
                        if let Some(c) = link {
                            return (true, right(c));
                        }
                        ctx.buffer = typed.to_owned();
                        (false, model.rank(&ctx, None).first().map_or(0, |c| right(&c.cmd)))
                    };
                    m.commands += 1;
                    for t in 1..=MAX_TYPED.min(n.saturating_sub(1)) {
                        let (link, right) = offered(t);
                        m.after[t - 1] = (m.after[t - 1].0 + 1, m.after[t - 1].1 + (right > 0) as u32);
                        if t == 1 && link {
                            m.linked = (m.linked.0 + 1, m.linked.1 + (right > 0) as u32);
                        }
                    }
                    // Type it, and accept (one key) as soon as the suggestion is right.
                    m.chars += n;
                    if let Some(t) = (1..n).find(|t| latest.get(util::head(cmd, *t)).is_some_and(|&j| events[j].cmd == cmd)) {
                        m.saved_plain += n - t - 1;
                    }
                    m.saved += (1..n).map(|t| offered(t).1).find(|x| *x > 0).map_or(0, |x| x - 1);
                }
                if let Some(p) = prev {
                    follow.observe(p, cmd, ev.ts, false);
                }
                for t in 1..=n.min(80) {
                    latest.insert(util::head(cmd, t).to_owned(), i);
                }
            }
            model.observe(ev, tail);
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
        replay(events, &mut model, None, events.len());
    }
    model
}

/// Learn from the older commands and score on the newest `holdout` share of them.
pub fn evaluate(events: &[Event], holdout: f64, mut follow: Follow) -> IndexMap<String, f64> {
    let from = (events.len() as f64 * (1.0 - holdout)) as usize;
    let m = replay(events, &mut Model::new(Weights::default()), Some(&mut follow), from);
    let pct = |a: f64, b: f64| if b == 0.0 { 0.0 } else { util::round(100.0 * a / b, 1) };
    let mut d: IndexMap<String, f64> = IndexMap::new();
    d.insert("commands scored".into(), m.commands as f64);
    for (t, (tried, right)) in m.after.iter().enumerate() {
        d.insert(format!("right after typing {}, %", t + 1), pct(*right as f64, *tried as f64));
    }
    d.insert("from a connection after typing 1, %".into(), pct(m.linked.0 as f64, m.after[0].0 as f64));
    d.insert("those that were right, %".into(), pct(m.linked.1 as f64, m.linked.0 as f64));
    d.insert("typing saved, %".into(), pct(m.saved as f64, m.chars as f64));
    d.insert("typing saved by plain history completion, %".into(), pct(m.saved_plain as f64, m.chars as f64));
    d
}
