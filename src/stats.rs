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

/// Commands are the same whatever spaces are left at the end.
fn name(e: &Event) -> &str {
    e.cmd.trim_end()
}

/// Typed in full at least twice, though the first suggestion was something else or there was none.
/// With the command that usually came before, if there is one, to make a connection from.
fn missed(live: &[(&Event, Option<&Usage>)], top: usize) -> Vec<(String, u32, Option<String>)> {
    let mut last: HashMap<&str, &str> = HashMap::new();
    let mut misses: IndexMap<&str, (u32, Counter)> = IndexMap::new();
    for (e, u) in live {
        let prev = last.insert(&e.session, name(e));
        if u.is_some_and(|u| u.typed == Some(true) && !u.accepted && !u.right) && util::len(name(e)) >= 5 {
            let m = misses.entry(name(e)).or_default();
            m.0 += 1;
            if let Some(p) = prev {
                m.1.add(p, 1);
            }
        }
    }
    let mut out: Vec<_> = misses.into_iter().filter(|(_, m)| m.0 >= 2).collect();
    out.sort_by_key(|(c, m)| std::cmp::Reverse(m.0 as usize * util::len(c)));
    let usual = |n: u32, prevs: &Counter| prevs.most_common(1).into_iter().find(|p| p.1 >= 2 && p.1 * 2 >= n).map(|p| p.0.to_owned());
    out.into_iter().take(top).map(|(c, (n, prevs))| (c.to_owned(), n, usual(n, &prevs))).collect()
}

/// Typing saved in the `len` days that end `ago` days before today, if enough ran to say.
fn saved_pct(usage: &[Usage], today: i64, ago: i64, len: i64) -> Option<f64> {
    let days = today - ago - len + 1..=today - ago;
    let us: Vec<_> = usage.iter().filter(|u| days.contains(&util::local(u.ts).0)).collect();
    (us.len() >= 20).then(|| pct(us.iter().map(|u| u.saved).sum(), us.iter().map(|u| u.cmd_len).sum()))
}

pub fn compute(events: &[Event], usage: &[Usage], now: f64, top: usize) -> Value {
    let today = util::local(now).0;
    let evs: Vec<&Event> = events.iter().filter(|e| e.ts <= now + 60.0 && is_usable(&e.cmd)).collect();
    let by_ts: HashMap<u64, &Usage> = usage.iter().map(|u| (u.ts.to_bits(), u)).collect();
    let live: Vec<_> = evs.iter().filter(|e| e.source == "live").map(|e| (*e, by_ts.get(&e.ts.to_bits()).copied())).collect();
    let (mut count, mut tools, mut dirs, mut saved_on) = (Counter::default(), Counter::default(), Counter::default(), Counter::default());
    let mut per_day: HashMap<i64, i64> = HashMap::new();
    for e in &evs {
        let head = shellparse::head(&e.cmd);
        count.add(name(e), 1);
        tools.add(if head.is_empty() { name(e) } else { &head }, 1);
        *per_day.entry(util::local(e.ts).0).or_default() += 1;
    }
    let mut ran: IndexMap<(&str, &str), (i64, i64)> = IndexMap::new(); // command, folder: failures, runs
    for (e, u) in &live {
        let dir = e.cwd.as_deref().unwrap_or("");
        if let Some(x) = e.exit {
            let r = ran.entry((name(e), dir)).or_default();
            *r = (r.0 + (x != 0 && !INTERRUPTED.contains(&x)) as i64, r.1 + 1);
        }
        if !dir.is_empty() {
            dirs.add(dir, 1);
        }
        if let Some(u) = u {
            saved_on.add(name(e), u.saved as u32);
        }
    }
    let mut failing: Vec<_> = ran.into_iter().filter(|(_, r)| r.0 >= 2 && r.0 * 2 >= r.1).map(|((c, d), r)| (c, r.0, r.1, d)).collect();
    failing.sort_by_key(|f| std::cmp::Reverse(f.1));
    failing.truncate(top);
    let span = || (0..30).rev().map(|i| today - i);

    let sum = |f: &dyn Fn(&Usage) -> i64| usage.iter().map(f).sum::<i64>();
    let (typed, saved, accepted) = (sum(&|u| u.cmd_len), sum(&|u| u.saved), sum(&|u| u.accepted as i64));
    // Only for lines we saw being typed: what's offered on one from ↑ comes too late to be right.
    let first: Vec<_> = usage.iter().filter(|u| u.typed == Some(true) && u.shown).collect();
    let right = first.iter().filter(|u| u.right).count() as i64;
    let ignored = first.iter().filter(|u| u.right && !u.accepted).count();
    let (mut by_source, mut dismissed) = (Counter::default(), Counter::default());
    let mut saved_day: HashMap<i64, i64> = HashMap::new();
    for u in usage {
        if let Some(s) = u.source.as_ref().filter(|_| u.accepted) {
            by_source.add(s, 1);
        }
        if let Some(d) = &u.dismissed {
            dismissed.add(d, 1);
        }
        *saved_day.entry(util::local(u.ts).0).or_default() += u.saved;
    }
    let days = |of: &HashMap<i64, i64>| span().map(|d| json!([util::iso(d), of.get(&d).unwrap_or(&0)])).collect::<Vec<_>>();
    json!({
        "commands": evs.len(),
        "unique": count.map.len(),
        "since": evs.first().map(|e| util::iso(util::local(e.ts).0)),
        "per_day": days(&per_day),
        "top_commands": count.most_common(top).into_iter().map(|(c, n)| json!([c, n, saved_on.get(&c)])).collect::<Vec<_>>(),
        "top_tools": tools.most_common(top),
        "failing": failing,
        "dirs": dirs.most_common(top),
        "help": {
            "since": usage.first().map(|u| util::iso(util::local(u.ts).0)),
            "commands": usage.len(),
            "chars_total": typed,
            "chars_saved": saved,
            "saved_pct": pct(saved, typed),
            "saved_pct_week": saved_pct(usage, today, 0, 7),
            "saved_pct_week_before": saved_pct(usage, today, 7, 7),
            "accepted": accepted,
            "accepted_pct": pct(accepted, usage.len() as i64),
            "offered": first.len(),
            "offered_right": right,
            "offered_right_pct": pct(right, first.len() as i64),
            "right_but_typed": ignored,
            "dismissed": dismissed.map.values().sum::<u32>(),
            "most_dismissed": dismissed.most_common(top),
            "missed": missed(&live, top),
            "by_source": by_source.most_common(usize::MAX),
            "saved_per_day": days(&saved_day),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f64 = 86400.0;
    const NOW: f64 = 1_800_000_000.0;

    fn ev(ts: f64, cmd: &str, exit: i64) -> Event {
        Event { ts, session: "s".into(), cwd: Some("/w".into()), cmd: cmd.into(), exit: Some(exit), duration_ms: None, source: "live".into() }
    }

    #[test]
    fn numbers() {
        let mut evs: Vec<_> = (0..3).rev().map(|i| ev(NOW - i as f64 * DAY, "git status", 0)).collect();
        evs.extend([1, 2, 130].map(|x| ev(NOW + 1.0, "make test", x)));
        evs.push(ev(NOW + 2.0, "git status ", 1)); // failed once: no pattern
        let hit = Usage { ts: NOW, cmd_len: 10, shown: true, right: true, accepted: true, saved: 9, source: Some("history".into()), typed: Some(true), ..Default::default() };
        let ignored = Usage { accepted: false, saved: 0, source: None, dismissed: Some("ls".into()), ..hit.clone() };
        let miss = Usage { right: false, ..ignored.clone() };
        let recalled = Usage { typed: Some(false), ..miss.clone() };
        let old = Usage { typed: None, dismissed: None, ..miss.clone() }; // `shown` meant something else then
        let d = compute(&evs, &[ignored, miss, recalled, old, hit], NOW, 10);
        assert_eq!((&d["commands"], &d["unique"]), (&json!(7), &json!(2)));
        assert_eq!(d["top_commands"], json!([["git status", 4, 9], ["make test", 3, 0]]));
        assert_eq!(d["failing"], json!([["make test", 2, 3, "/w"]])); // Ctrl-C isn't a failure
        assert_eq!(d["per_day"].as_array().unwrap().len(), 30);
        let h = &d["help"];
        assert_eq!(json!([h["saved_pct"], h["accepted_pct"], h["by_source"]]), json!([18.0, 20.0, [["history", 1]]]));
        assert_eq!(json!([h["offered"], h["offered_right"], h["right_but_typed"]]), json!([3, 2, 1]));
        assert_eq!(json!([h["dismissed"], h["most_dismissed"]]), json!([3, [["ls", 3]]]));
        assert_eq!(compute(&[], &[], NOW, 10)["help"]["saved_pct"], json!(0.0));
    }

    #[test]
    fn what_it_misses() {
        let (mut evs, mut usage) = (vec![], vec![]);
        let mut run = |cmd: &str, typed, right, accepted| {
            let ts = NOW + evs.len() as f64;
            evs.push(ev(ts, cmd, 0));
            usage.push(Usage { ts, typed: Some(typed), right, accepted, ..Default::default() });
        };
        for _ in 0..3 {
            run("git add .", false, false, false); // from ↑
            run("npm run build", true, false, false);
            run("make all", true, false, true);
            run("cargo test", true, true, false);
        }
        run("just once", true, false, false);
        assert_eq!(compute(&evs, &usage, NOW + 60.0, 5)["help"]["missed"], json!([["npm run build", 3, "git add ."]]));
    }

    #[test]
    fn the_trend_needs_enough_commands() {
        let week = |ago: f64, n, saved| vec![Usage { ts: NOW - ago * DAY, cmd_len: 10, saved, ..Default::default() }; n];
        let pcts = |u: Vec<Usage>| { let h = compute(&[], &u, NOW, 5)["help"].take(); json!([h["saved_pct_week"], h["saved_pct_week_before"]]) };
        assert_eq!(pcts([week(9.0, 20, 2), week(1.0, 20, 5)].concat()), json!([50.0, 20.0]));
        assert_eq!(pcts([week(9.0, 19, 2), week(1.0, 20, 5)].concat()), json!([50.0, null]));
    }
}
