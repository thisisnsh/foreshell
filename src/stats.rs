//! Whether foreshell helps, and what you do in the shell, in a few numbers.
use crate::store::{is_usable, Event, Usage};
use crate::util;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::collections::HashMap;

/// Counts that remember the order things were first seen in, which breaks ties.
#[derive(Default)]
struct Counter(IndexMap<String, u32>);

impl Counter {
    fn add(&mut self, key: &str) {
        *self.0.entry(key.to_owned()).or_default() += 1;
    }
    fn most_common(&self, n: usize) -> Vec<(&str, u32)> {
        let mut v: Vec<_> = self.0.iter().map(|(k, n)| (k.as_str(), *n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v.truncate(n);
        v
    }
}

fn pct(a: i64, b: i64) -> i64 {
    if b == 0 { 0 } else { (100.0 * a as f64 / b as f64).round() as i64 }
}

pub fn compute(events: &[Event], usage: &[Usage], now: f64, top: usize) -> Value {
    let today = util::local(now).0;
    let sum = |f: &dyn Fn(&Usage) -> i64| usage.iter().map(f).sum::<i64>();
    let (saved, finished) = (sum(&|u| u.saved), sum(&|u| u.accepted as i64));
    // Only for lines we saw being typed: what's offered on one from ↑ comes too late to be right.
    let first: Vec<_> = usage.iter().filter(|u| u.typed == Some(true) && u.shown).collect();
    let right = first.iter().filter(|u| u.right).count() as i64;
    let typed_anyway = first.iter().filter(|u| u.right && !u.accepted).count();

    // Out of the same lines, so that it compares with how many were right.
    let waved = first.iter().filter(|u| u.dismissed.is_some()).count() as i64;
    let (mut sources, mut dismissed) = (Counter::default(), Counter::default());
    for u in usage {
        if let Some(s) = u.source.as_ref().filter(|_| u.accepted) {
            sources.add(s);
        }
        if let Some(d) = &u.dismissed {
            dismissed.add(d);
        }
    }

    let events: Vec<_> = events.iter().filter(|e| e.ts <= now + 60.0 && is_usable(&e.cmd)).collect();
    // What ran is only in the events. They have the same time.
    let ran: HashMap<u64, &str> = events.iter().filter(|e| e.source == "live").map(|e| (e.ts.to_bits(), e.cmd.trim_end())).collect();
    let (mut taken, mut missed) = (Counter::default(), Counter::default());
    for u in usage {
        let Some(cmd) = ran.get(&u.ts.to_bits()) else { continue };
        if u.accepted {
            taken.add(cmd);
        } else if u.typed == Some(true) && !u.right && util::len(cmd) >= 5 {
            missed.add(cmd);
        }
    }
    let mut missed: Vec<_> = missed.most_common(usize::MAX).into_iter().filter(|m| m.1 >= 2).collect();
    missed.sort_by_key(|(cmd, n)| std::cmp::Reverse(*n as usize * util::len(cmd))); // the most typing first
    missed.truncate(top);

    let mut used = Counter::default();
    let (mut days, mut hours): (HashMap<i64, i64>, _) = (HashMap::new(), [0; 24]);
    for e in &events {
        let (day, hour) = util::local(e.ts);
        used.add(e.cmd.trim_end());
        *days.entry(day).or_default() += 1;
        hours[hour.min(23)] += 1;
    }
    let on = |ago: i64| days.get(&(today - ago)).copied().unwrap_or(0);
    let start = (on(0) == 0) as i64; // today isn't over
    let streak = (start..).take_while(|i| on(*i) > 0).count();
    let busiest = (0..24).rev().max_by_key(|h| hours[*h]).filter(|h| hours[*h] > 0);
    json!({
        "since": usage.first().map(|u| util::iso(util::local(u.ts).0)),
        "commands": usage.len(),
        "characters": sum(&|u| u.cmd_len),
        "saved": saved,
        "finished": finished,
        "finished_pct": pct(finished, usage.len() as i64),
        "first_suggestions": first.len(),
        "first_right": right,
        "first_right_pct": pct(right, first.len() as i64),
        "right_but_typed": typed_anyway,
        "dismissed": waved,
        "dismissed_pct": pct(waved, first.len() as i64),
        "came_from": sources.most_common(usize::MAX),
        "most_accepted": taken.most_common(top),
        "most_dismissed": dismissed.most_common(top),
        "still_typed": missed,
        "shell": {
            "commands": events.len(),
            "different": used.0.len(),
            "last_7_days": (0..7).map(on).sum::<i64>(),
            "week_before": (7..14).map(on).sum::<i64>(),
            "streak": streak,
            "busiest_hour": busiest,
            "most_used": used.most_common(top),
        },
    })
}

/// What people see. `c` adds a color: (code, text).
pub fn page(d: &Value, c: &dyn Fn(&str, &str) -> String) -> String {
    const WIDE: usize = 37; // the longest command in a list
    let int = |v: &Value| v.as_i64().unwrap_or(0);
    let num = |v: &Value| util::commas(int(v));
    let line = |name: &str, value: String| format!("  {name:<31}  {value}\n");
    let of = |pct: &str, n: &str, all: &str| format!("{}% ({} of {})", int(&d[pct]), num(&d[n]), num(&d[all]));
    let mut out = c("1", "General") + "\n";
    if int(&d["commands"]) > 0 {
        out += &line("keystrokes saved", c("1;32", &num(&d["saved"])));
        out += &line("commands finished by foreshell", of("finished_pct", "finished", "commands"));
        if int(&d["first_suggestions"]) > 0 {
            out += &line("correct first suggestions", of("first_right_pct", "first_right", "first_suggestions"));
        }
        if int(&d["dismissed"]) > 0 {
            out += &line("suggestions dismissed", of("dismissed_pct", "dismissed", "first_suggestions"));
        }
    } else {
        out += "  nothing yet, use foreshell in a new tab for a while\n";
    }
    let shell = &d["shell"];
    if int(&shell["commands"]) > 0 {
        out += &format!("\n{}\n", c("1", "Your shell"));
        out += &line("commands", format!("{} ({} different)", num(&shell["commands"]), num(&shell["different"])));
        let before = if int(&shell["week_before"]) > 0 { format!(" ({} the week before)", num(&shell["week_before"])) } else { String::new() };
        out += &line("last 7 days", num(&shell["last_7_days"]) + &before);
        if int(&shell["streak"]) > 0 {
            out += &line("streak", format!("{} day{}", num(&shell["streak"]), if int(&shell["streak"]) == 1 { "" } else { "s" }));
        }
        out += &line("busiest hour", format!("{:02}:00", int(&shell["busiest_hour"])));
    }
    for (title, rows) in [("Most accepted", &d["most_accepted"]), ("Teach foreshell", &d["still_typed"]), ("Most used", &shell["most_used"])] {
        let rows = rows.as_array().map_or(&[][..], |r| r);
        if rows.is_empty() {
            continue;
        }
        out += &format!("\n{}\n", c("1", title));
        for r in rows {
            let cmd = r[0].as_str().unwrap_or("");
            let cmd = if util::len(cmd) > WIDE { util::head(cmd, WIDE - 1).to_owned() + "…" } else { cmd.to_owned() };
            out += &format!("  {cmd:<WIDE$}   {}×\n", num(&r[1]));
        }
        if title == "Teach foreshell" {
            out += &format!("  {}\n", c("2", "→ add them: foreshell suggestions"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: f64 = 86400.0;
    const NOW: f64 = 1_800_000_000.0;

    /// One command each: seconds from now, the command, characters saved, and how it went.
    fn stats(ran: &[(f64, &str, i64, Usage)]) -> Value {
        let event = |ts, cmd: &str| Event { ts, cmd: cmd.into(), source: "live".into(), ..Default::default() };
        let (events, usage): (Vec<_>, Vec<_>) = ran.iter().map(|(at, cmd, saved, u)| {
            let ts = NOW + at;
            (event(ts, cmd), Usage { ts, cmd_len: util::len(cmd) as i64, saved: *saved, accepted: *saved > 0, ..u.clone() })
        }).unzip();
        compute(&events, &usage, NOW, 3)
    }
    fn typed(right: bool) -> Usage {
        Usage { shown: true, typed: Some(true), right, ..Default::default() }
    }
    fn plain(d: &Value) -> String {
        page(d, &|_, s| s.into())
    }

    #[test]
    fn the_whole_page() {
        let build = "npm run build";
        let d = stats(&[
            (-8.0 * DAY, "git status", 7, typed(true)),
            (-5.0, "git status ", 7, typed(true)), // the same command
            (-4.0, "git push", 0, typed(true)), // typed, but right all the same
            (-3.0, build, 0, typed(false)),
            (-2.0, build, 0, Usage { dismissed: Some("npm test".into()), ..typed(false) }),
            (-1.0, "cargo test --workspace --all-features --locked", 0, typed(false)), // once is no habit
        ]);
        let hour = util::local(NOW - 5.0).1; // depends on the time zone
        assert_eq!(plain(&d), format!("\
General
  keystrokes saved                 14
  commands finished by foreshell   33% (2 of 6)
  correct first suggestions        50% (3 of 6)
  suggestions dismissed            17% (1 of 6)

Your shell
  commands                         6 (4 different)
  last 7 days                      5 (1 the week before)
  streak                           1 day
  busiest hour                     {hour:02}:00

Most accepted
  git status                              2×

Teach foreshell
  npm run build                           2×
  → add them: foreshell suggestions

Most used
  git status                              2×
  npm run build                           2×
  git push                                1×
"));
        assert_eq!((&d["right_but_typed"], &d["most_dismissed"]), (&json!(1), &json!([["npm test", 1]])));
    }

    #[test]
    fn what_has_no_data_is_left_out() {
        assert_eq!(plain(&stats(&[])), "General\n  nothing yet, use foreshell in a new tab for a while\n");
        // From ↑, and from before the first suggestion was counted like this.
        let old = Usage { typed: None, shown: true, ..Default::default() };
        let up = Usage { typed: Some(false), dismissed: Some("make".into()), ..old.clone() };
        let page = plain(&stats(&[(0.0, "make all", 1, up), (1.0, "make all", 0, old.clone()), (2.0, "make all", 0, old)]));
        assert!(page.contains("33% (1 of 3)") && page.contains("Most used"), "{page}");
        assert!(!["correct", "dismissed", "Teach", "week before"].iter().any(|s| page.contains(s)), "{page}");
    }

    #[test]
    fn most_first_and_only_a_few() {
        let row = |cmds: &[&str], saved| stats(&cmds.iter().enumerate().map(|(i, c)| (i as f64, *c, saved, typed(false))).collect::<Vec<_>>());
        assert_eq!(row(&["a", "b", "b", "c", "c", "c", "d", "d"], 1)["most_accepted"], json!([["c", 3], ["b", 2], ["d", 2]]));
        let long = "x".repeat(50);
        let d = row(&["short", "short", "short", &long, &long], 0);
        assert_eq!(d["still_typed"], json!([[long, 2], ["short", 3]]));
        assert!(plain(&d).contains(&format!("  {}…   2×\n", "x".repeat(36))));
    }

    #[test]
    fn a_streak_lasts_until_the_day_is_over() {
        let days = |ago: &[f64]| stats(&ago.iter().map(|d| (-d * DAY, "ls", 0, typed(true))).collect::<Vec<_>>())["shell"]["streak"].take();
        assert_eq!([days(&[2.0, 1.0, 0.0]), days(&[2.0, 1.0]), days(&[3.0, 2.0]), days(&[3.0, 0.0])], [json!(3), json!(2), json!(0), json!(1)]);
    }
}
