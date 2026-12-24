//! Everything foreshell might offer after each kind of command, with the final scores.
//!
//! One group per kind of command. Its options come from the person, from what was learned and
//! from the starters. Each has the score that really decides, and the highest is offered.
use crate::links::{self, Learned, Link};
use crate::{shellparse, starters};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Asks the daemon for the final scores after each of these commands.
pub type Finals<'a> = &'a dyn Fn(&[String]) -> Option<Vec<Value>>;

/// A command that WHEN matches: 'cp {a} {b}' -> 'cp one two'
pub fn example(when: &str) -> String {
    let mut words = "one two three four five six seven eight nine ten".split(' ');
    let mut names: HashMap<&str, &str> = HashMap::new();
    let (mut out, mut last) = (String::new(), 0);
    for v in links::vars(when) {
        out.push_str(&when[last..v.start]);
        if v.literal {
            out.push_str(&format!("{{{}}}", v.name));
        } else {
            out.push_str(names.entry(v.name).or_insert_with(|| words.next().unwrap_or("more")));
        }
        last = v.end;
    }
    out.push_str(&when[last..]);
    out.split(' ').map(|w| if w == links::ANY { "x" } else { w }).collect::<Vec<_>>().join(" ")
}

struct Row {
    when: String,
    then: String,
    kind: &'static str,
    id: Option<i64>,
    count: u32,
    score: i64,
    example: String,
}

struct Group {
    when: String,
    example: String,
    options: Vec<Row>,
}

pub fn build(learned: &[Learned], mine: &[Link], use_starters: bool, finals: Finals) -> Vec<Value> {
    let own = |x: &Link, kind, id| Row {
        when: x.when.clone(),
        then: x.then.clone(),
        kind,
        id,
        count: 0,
        score: x.score,
        example: example(&x.when),
    };
    let mut rows: Vec<Row> = mine.iter().map(|x| own(x, "yours", Some(x.id))).collect();
    let mut have: HashSet<(String, String)> = mine.iter().map(|x| (x.when.clone(), x.then.clone())).collect();
    for l in learned {
        if have.insert((l.when.clone(), l.then.clone())) {
            let (when, then, example) = (l.when.clone(), l.then.clone(), l.example.clone());
            rows.push(Row { when, then, kind: "learned", id: None, count: l.count, score: l.score, example });
        }
    }
    if use_starters {
        rows.extend(starters::CONNECTIONS.iter().filter(|x| !have.contains(&(x.when.clone(), x.then.clone()))).map(|x| own(x, "starter", None)));
    }
    // Two templates that match each other's example describe the same kind of command.
    let mut groups: Vec<Group> = vec![];
    let mut by_head: HashMap<String, Vec<usize>> = HashMap::new();
    for r in rows {
        let near = by_head.entry(shellparse::head(&r.example)).or_default();
        let same = |g: &Group| {
            g.when == r.when || (links::matches(&g.when, &r.example, false).is_some() && links::matches(&r.when, &g.example, false).is_some())
        };
        match near.iter().find(|&&i| same(&groups[i])) {
            Some(&i) => groups[i].options.push(r),
            None => {
                near.push(groups.len());
                groups.push(Group { when: r.when.clone(), example: r.example.clone(), options: vec![r] });
            }
        }
    }
    let (mut known, only_starters): (Vec<_>, Vec<_>) = groups.into_iter().partition(|g| g.options.iter().any(|o| o.kind != "starter"));
    known.truncate(150);
    known.extend(only_starters);
    let scores = finals(&known.iter().map(|g| g.example.clone()).collect::<Vec<_>>()).unwrap_or_default();
    const MESSAGE: &str = "MESSAGE"; // stands for whatever was written this time
    let mut out = vec![];
    for (i, g) in known.iter().enumerate() {
        let empty = Value::Null;
        let s = scores.get(i).unwrap_or(&empty);
        let (mut seen, mut options) = (HashSet::new(), vec![]);
        for o in &g.options {
            let Some(cmd) = links::suggest(&o.when, &o.then, &g.example, &mut || Some(MESSAGE.into())) else { continue };
            if !seen.insert(cmd.clone()) {
                continue;
            }
            let same = |c: &str| c == cmd || cmd.split_once(MESSAGE).is_some_and(|(a, b)| c.starts_with(a) && c.ends_with(b));
            let best = s["finals"].as_object().into_iter().flatten().filter(|(c, _)| same(c)).filter_map(|(_, x)| x.as_f64()).fold(0.0, f64::max);
            let score = if o.kind == "yours" { o.score } else { best.round_ties_even() as i64 };
            let offered = s["top"].as_str().is_some_and(same);
            options.push((offered, score, o));
        }
        options.sort_by_key(|(offered, score, o)| (!offered, -score, std::cmp::Reverse(o.count)));
        if !options.is_empty() {
            let options: Vec<_> = options
                .iter()
                .map(|(offered, score, o)| {
                    json!({"when": o.when, "then": o.then, "kind": o.kind, "id": o.id, "count": o.count, "score": score, "offered": offered})
                })
                .collect();
            out.push(json!({"when": g.when, "options": options}));
        }
    }
    out
}
