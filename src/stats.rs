//! Numbers for people: what you do in the shell, and whether foreshell helps.
use crate::model::Counter;
use crate::store::{is_usable, Event, Usage};
use crate::{shellparse, util};
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::HashMap;

const INTERRUPTED: [i64; 3] = [130, 146, 148]; // Ctrl-C and Ctrl-Z aren't failures

fn pct(a: i64, b: i64) -> f64 {
    if b == 0 { 0.0 } else { util::round(100.0 * a as f64 / b as f64, 1) }
}

pub fn compute(events: &[Event], usage: &[Usage], now: f64, days: i64, top: usize) -> Value {
    let today = util::local(now).0;
    let evs: Vec<&Event> = events.iter().filter(|e| e.ts <= now + 60.0 && is_usable(&e.cmd)).collect();
    let (mut count, mut tools, mut runs, mut fails, mut dirs) =
        (Counter::default(), Counter::default(), Counter::default(), Counter::default(), Counter::default());
    let mut per_day: HashMap<i64, i64> = HashMap::new();
    let mut hours = [0; 24];
    let mut spent: IndexMap<&str, f64> = IndexMap::new();
    for e in &evs {
        let (day, hour) = util::local(e.ts);
        let head = shellparse::head(&e.cmd);
        count.add(&e.cmd, 1);
        tools.add(if head.is_empty() { &e.cmd } else { &head }, 1);
        *per_day.entry(day).or_default() += 1;
        hours[hour.min(23)] += 1;
        if e.source == "live" {
            if let Some(x) = e.exit {
                runs.add(&e.cmd, 1);
                fails.add(&e.cmd, (x != 0 && !INTERRUPTED.contains(&x)) as u32);
            }
            if let Some(d) = &e.cwd {
                dirs.add(d, 1);
            }
        }
        if let Some(ms) = e.duration_ms.filter(|m| *m != 0) {
            *spent.entry(&e.cmd).or_default() += ms as f64 / 1000.0;
        }
    }
    let on = |d: i64| per_day.get(&d).copied().unwrap_or(0);
    let start = if on(today) > 0 { today } else { today - 1 };
    let streak = (0..).take_while(|i| on(start - i) > 0).count();
    let span: Vec<i64> = (0..days).rev().map(|i| today - i).collect();
    let mut alias: Vec<(&String, u32, i64)> =
        count.map.iter().filter(|(c, k)| util::len(c) >= 15 && **k >= 5).map(|(c, k)| (c, *k, *k as i64 * util::len(c) as i64)).collect();
    alias.sort_by_key(|a| -a.2);
    alias.truncate(top);
    let mut failing: Vec<_> = fails.map.iter().filter(|(_, n)| **n >= 2).map(|(c, n)| (c, *n, runs.get(c))).collect();
    failing.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    failing.truncate(top);
    let mut slow: Vec<_> = spent.into_iter().filter(|s| s.1 >= 1.0).collect();
    slow.sort_by(|a, b| b.1.total_cmp(&a.1));
    let slow: Vec<_> = slow.into_iter().take(top).map(|(c, s)| (c, s.round_ties_even() as i64)).collect();

    let sum = |f: &dyn Fn(&Usage) -> i64| usage.iter().map(f).sum::<i64>();
    let (typed, saved) = (sum(&|u| u.cmd_len), sum(&|u| u.saved));
    let (shown, right, accepted) = (sum(&|u| u.shown as i64), sum(&|u| u.right as i64), sum(&|u| u.accepted as i64));
    let mut by_source = Counter::default();
    let mut saved_day: HashMap<i64, i64> = HashMap::new();
    for u in usage {
        if let Some(s) = u.source.as_ref().filter(|_| u.accepted) {
            by_source.add(s, 1);
        }
        *saved_day.entry(util::local(u.ts).0).or_default() += u.saved;
    }
    json!({
        "commands": evs.len(),
        "unique": count.map.len(),
        "since": evs.first().map(|e| util::iso(util::local(e.ts).0)),
        "today": on(today),
        "week": (0..7).map(|i| on(today - i)).sum::<i64>(),
        "week_before": (7..14).map(|i| on(today - i)).sum::<i64>(),
        "streak": streak,
        "per_day": span.iter().map(|d| json!([util::iso(*d), on(*d)])).collect::<Vec<_>>(),
        "by_hour": hours,
        "top_commands": count.most_common(top),
        "top_tools": tools.most_common(top),
        "failing": failing,
        "slow": slow,
        "dirs": dirs.most_common(top),
        "alias_ideas": alias,
        "help": {
            "since": usage.first().map(|u| util::iso(util::local(u.ts).0)),
            "commands": usage.len(),
            "chars_total": typed,
            "chars_saved": saved,
            "saved_pct": pct(saved, typed),
            "accepted": accepted,
            "accepted_pct": pct(accepted, usage.len() as i64),
            "offered": shown,
            "offered_right_pct": pct(right, shown),
            "by_source": by_source.most_common(usize::MAX),
            "saved_per_day": span.iter().map(|d| json!([util::iso(*d), saved_day.get(d).unwrap_or(&0)])).collect::<Vec<_>>(),
        },
    })
}

/// How often each command followed each other one, in the same tab.
pub fn transitions(events: &[Event]) -> Vec<(String, String, u32)> {
    let mut last: HashMap<&str, &str> = HashMap::new();
    let mut pairs: IndexMap<(&str, &str), u32> = IndexMap::new();
    for e in events.iter().filter(|e| is_usable(&e.cmd)) {
        if let Some(prev) = last.insert(&e.session, &e.cmd) {
            *pairs.entry((prev, &e.cmd)).or_default() += 1;
        }
    }
    pairs.into_iter().map(|((a, b), k)| (a.to_owned(), b.to_owned(), k)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers() {
        const DAY: f64 = 86400.0;
        const NOW: f64 = 1_800_000_000.0;
        let ev = |ts, cmd: &str, exit, ms| Event {
            ts, session: "s".into(), cwd: Some("/w".into()), cmd: cmd.into(), exit: Some(exit), duration_ms: ms, source: "live".into(),
        };
        let mut evs: Vec<_> = (0..3).rev().map(|i| ev(NOW - i as f64 * DAY, "git status", 0, Some(2000))).collect();
        evs.extend([1, 2, 130].map(|x| ev(NOW, "make test", x, None)));
        let hit = Usage { ts: NOW, cmd_len: 10, shown: true, right: true, accepted: true, saved: 9, source: Some("history".into()) };
        let miss = Usage { ts: NOW, cmd_len: 10, shown: true, ..Default::default() };
        let d = compute(&evs, &[hit, miss], NOW, 30, 10);
        assert_eq!((&d["commands"], &d["unique"], &d["today"], &d["streak"], &d["week"]), (&json!(6), &json!(2), &json!(4), &json!(3), &json!(6)));
        assert_eq!(d["failing"], json!([["make test", 2, 3]])); // Ctrl-C isn't a failure
        assert_eq!(d["slow"], json!([["git status", 6]]));
        assert_eq!(d["per_day"].as_array().unwrap().len(), 30);
        let h = &d["help"];
        assert_eq!(json!([h["saved_pct"], h["accepted_pct"], h["offered_right_pct"], h["by_source"]]), json!([45.0, 50.0, 50.0, [["history", 1]]]));
        assert_eq!(compute(&[], &[], NOW, 30, 10)["help"]["saved_pct"], json!(0.0));
    }
}
