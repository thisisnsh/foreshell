//! Measuring: replay a real history in order, as if it was typed again.
//!
//! Each command is typed letter by letter, with only what came before it known, and learned from
//! afterwards. That's what happens live, so the numbers are honest.
use crate::store::{is_usable, Event};
use crate::{shellparse as sp, util};
use indexmap::IndexMap;
use std::collections::HashMap;
use std::time::Instant;

const MAX_TYPED: usize = 3;

/// What's being measured.
pub trait Guess {
    /// The grey text after `typed`, when `before` is what ran in this tab.
    fn first(&mut self, before: &[Event], cwd: Option<&str>, typed: &str) -> Option<String>;
    fn learn(&mut self, before: &[Event], ev: &Event);
}

#[derive(Default)]
struct Score {
    commands: usize,
    offered: usize,
    first_exact: usize,
    partial: usize,
    after: [(usize, usize); MAX_TYPED], // characters typed: (tried, right)
    chars: usize,
    keys: usize,
    wrong: usize,
    took: Vec<f64>, // milliseconds for each letter
}

impl Score {
    /// Type `cmd`, and take what's offered as soon as it's right, which is one key. Enter is one too.
    fn command(&mut self, guess: &mut dyn Guess, before: &[Event], cwd: Option<&str>, cmd: &str) {
        let n = util::len(cmd);
        self.commands += 1;
        self.chars += n;
        self.keys += 1;
        let (mut typed, mut last) = (1, None);
        for t in 1..n {
            if t > MAX_TYPED && t < typed {
                continue;
            }
            let start = Instant::now();
            // A message is theirs to write, so a commit is right up to there.
            let got = guess.first(before, cwd, util::head(cmd, t)).map(|c| sp::bare(&c));
            self.took.push(start.elapsed().as_secs_f64() * 1000.0);
            if t == 1 {
                if let Some(first) = &got {
                    self.offered += 1;
                    if first == &sp::bare(cmd) {
                        self.first_exact += 1;
                    } else if part_of(first, cmd) {
                        self.partial += 1;
                    }
                }
            }
            if t <= MAX_TYPED {
                let right = got.as_ref() == Some(&sp::bare(cmd));
                self.after[t - 1] = (self.after[t - 1].0 + 1, self.after[t - 1].1 + right as usize);
            }
            if t < typed {
                continue; // it was taken already
            }
            self.keys += 1;
            typed = t + 1;
            match got {
                Some(c) if part_of(&c, cmd) => typed = util::len(&c).max(typed),
                got if got != last => {
                    self.wrong += got.is_some() as usize;
                    last = got;
                }
                _ => {}
            }
        }
    }
}

/// Is it all of the command, or its first words?
fn part_of(c: &str, cmd: &str) -> bool {
    cmd.strip_prefix(c).is_some_and(|rest| rest.is_empty() || rest.starts_with(' ') || c.ends_with(['"', ' ']))
}

/// Learn from everything, and score the newest `holdout` share of it.
pub fn evaluate(events: &[Event], holdout: f64, guess: &mut dyn Guess) -> IndexMap<String, f64> {
    let from = (events.len() as f64 * (1.0 - holdout)) as usize;
    let mut s = Score::default();
    let mut tabs: HashMap<&str, Vec<Event>> = HashMap::new();
    for (i, ev) in events.iter().enumerate().filter(|(_, e)| is_usable(&e.cmd)) {
        let before = tabs.entry(&ev.session).or_default();
        if i >= from {
            s.command(guess, before, ev.cwd.as_deref(), &ev.cmd);
        }
        guess.learn(before, ev);
        before.push(ev.clone());
        if before.len() > 64 {
            before.drain(..32);
        }
    }
    let pct = |a: usize, b: usize| if b == 0 { 0.0 } else { util::round(100.0 * a as f64 / b as f64, 1) };
    let mut d: IndexMap<String, f64> = IndexMap::new();
    d.insert("commands scored".into(), s.commands as f64);
    d.insert("typing saved, %".into(), pct(s.chars.saturating_sub(s.keys), s.chars));
    for (t, (tried, right)) in s.after.iter().enumerate() {
        d.insert(format!("right after typing {}, %", t + 1), pct(*right, *tried));
    }
    d.insert("first letter coverage, %".into(), pct(s.offered, s.after[0].0));
    d.insert("right among first letter suggestions, %".into(), pct(s.first_exact, s.offered));
    d.insert("useful partial after one letter, %".into(), pct(s.partial, s.after[0].0));
    d.insert("wrong suggestions for each command".into(), util::round(s.wrong as f64 / s.commands.max(1) as f64, 2));
    s.took.sort_by(f64::total_cmp);
    let at = |share: f64| s.took.get((s.took.len() as f64 * share) as usize).map_or(0.0, |x| util::round(*x, 3));
    d.insert("milliseconds for each letter, half are below".into(), at(0.5));
    d.insert("and 99% are below".into(), at(0.99));
    d
}
