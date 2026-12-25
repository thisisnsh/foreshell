//! Whether foreshell helps, in a few numbers.
use crate::model::Counter;
use crate::store::{Event, Usage};
use crate::util;
use serde_json::{json, Value};
use std::collections::HashMap;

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

    let (mut sources, mut dismissed) = (Counter::default(), Counter::default());
    let mut days: HashMap<i64, i64> = HashMap::new();
    for u in usage {
        if let Some(s) = u.source.as_ref().filter(|_| u.accepted) {
            sources.add(s, 1);
        }
        if let Some(d) = &u.dismissed {
            dismissed.add(d, 1);
        }
        *days.entry(util::local(u.ts).0).or_default() += u.saved;
    }
    // None if nothing ran in those seven days.
    let week = |ago: i64| {
        let of: Vec<_> = (ago..ago + 7).filter_map(|i| days.get(&(today - i))).collect();
        (!of.is_empty()).then(|| of.into_iter().sum::<i64>())
    };

    // What ran is only in the events. They have the same time.
    let ran: HashMap<u64, &str> = events.iter().filter(|e| e.source == "live").map(|e| (e.ts.to_bits(), e.cmd.trim_end())).collect();
    let (mut saves, mut missed) = (Counter::default(), Counter::default());
    for u in usage {
        let Some(cmd) = ran.get(&u.ts.to_bits()) else { continue };
        if u.saved > 0 {
            saves.add(cmd, u.saved as u32);
        }
        if u.typed == Some(true) && !u.accepted && !u.right && util::len(cmd) >= 5 {
            missed.add(cmd, 1);
        }
    }
    let mut missed: Vec<_> = missed.most_common(usize::MAX).into_iter().filter(|m| m.1 >= 2).collect();
    missed.sort_by_key(|(cmd, n)| std::cmp::Reverse(*n as usize * util::len(cmd))); // the most typing first
    missed.truncate(top);
    json!({
        "since": usage.first().map(|u| util::iso(util::local(u.ts).0)),
        "commands": usage.len(),
        "characters": sum(&|u| u.cmd_len),
        "saved": saved,
        "saved_this_week": week(0),
        "saved_last_week": week(7),
        "finished": finished,
        "finished_pct": pct(finished, usage.len() as i64),
        "first_suggestions": first.len(),
        "first_right": right,
        "first_right_pct": pct(right, first.len() as i64),
        "right_but_typed": typed_anyway,
        "saves_most": saves.most_common(top),
        "still_typed": missed,
        "dismissed": dismissed.most_common(top),
        "came_from": sources.most_common(usize::MAX),
    })
}

/// What people see. `c` adds a color: (code, text).
pub fn page(d: &Value, c: &dyn Fn(&str, &str) -> String) -> String {
    let int = |k: &str| d[k].as_i64().unwrap_or(0);
    let num = |k: &str| util::commas(int(k));
    if int("commands") == 0 {
        return "Nothing to show yet. Use foreshell in a new tab for a while.\n".into();
    }
    let s = if int("saved") == 1 { "" } else { "s" };
    let mut out = c("1;32", &format!("{} keystroke{s} saved", num("saved"))) + "\n";
    out += &format!("{}% of commands finished by foreshell ({} of {})\n", int("finished_pct"), num("finished"), num("commands"));
    if int("first_suggestions") > 0 {
        out += &format!("{}% of first suggestions were right ({} of {})\n", int("first_right_pct"), num("first_right"), num("first_suggestions"));
    }
    if !d["saved_last_week"].is_null() {
        let most = int("saved_this_week").max(int("saved_last_week")).max(1) as f64;
        out += "\n";
        for (name, k) in [("This week", "saved_this_week"), ("Last week", "saved_last_week")] {
            let bar = "█".repeat((14.0 * int(k) as f64 / most).round() as usize);
            out += &format!("{name}   {}  {}\n", c("34", &format!("{bar:<14}")), num(k));
        }
    }
    let mut list = |title: &str, k: &str, sign: &str| {
        let rows: Vec<_> = d[k].as_array().into_iter().flatten().map(|r| (util::head(r[0].as_str().unwrap_or(""), 60), r[1].as_i64().unwrap_or(0))).collect();
        let wide = rows.iter().map(|r| util::len(r.0)).max().unwrap_or(0);
        if !rows.is_empty() {
            out += &format!("\n{}\n", c("1", title));
        }
        for (cmd, n) in &rows {
            out += &format!("  {cmd:<wide$}   {}{sign}\n", util::commas(*n));
        }
        !rows.is_empty()
    };
    list("Saves you most", "saves_most", "");
    if list("You still type these", "still_typed", "×") {
        out += &format!("  {}\n", c("2", "→ teach it: foreshell connections"));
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
            (-1.0, "cargo test", 0, typed(false)), // once is no habit
        ]);
        assert_eq!(plain(&d), "\
14 keystrokes saved
33% of commands finished by foreshell (2 of 6)
50% of first suggestions were right (3 of 6)

This week   ██████████████  7
Last week   ██████████████  7

Saves you most
  git status   14

You still type these
  npm run build   2×
  → teach it: foreshell connections
");
        assert_eq!((&d["right_but_typed"], &d["dismissed"]), (&json!(1), &json!([["npm test", 1]])));
    }

    #[test]
    fn what_has_no_data_is_left_out() {
        assert_eq!(plain(&stats(&[])), "Nothing to show yet. Use foreshell in a new tab for a while.\n");
        // From ↑, and from before the first suggestion was counted like this.
        let old = Usage { typed: None, shown: true, ..Default::default() };
        let d = stats(&[(0.0, "make all", 1, Usage { typed: Some(false), ..old.clone() }), (1.0, "make all", 0, old.clone()), (2.0, "make all", 0, old)]);
        assert_eq!(plain(&d), "1 keystroke saved\n33% of commands finished by foreshell (1 of 3)\n\nSaves you most\n  make all   1\n");
    }

    #[test]
    fn most_first_and_only_a_few() {
        let ran: Vec<_> = [("aaaaa", 1), ("bbbbb", 9), ("ccccc", 4), ("ddddd", 5)].iter().enumerate().map(|(i, (c, n))| (i as f64, *c, *n, typed(true))).collect();
        assert_eq!(stats(&ran)["saves_most"], json!([["bbbbb", 9], ["ddddd", 5], ["ccccc", 4]]));
        let long = "x".repeat(20);
        let ran: Vec<_> = ["short", "short", "short", &long, &long].iter().enumerate().map(|(i, c)| (i as f64, *c, 0, typed(false))).collect();
        assert_eq!(stats(&ran)["still_typed"], json!([[long, 2], ["short", 3]]));
    }
}
