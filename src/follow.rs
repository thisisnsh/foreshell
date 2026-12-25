//! Connections: how likely each command is to come after another, as probabilities.
//!
//! For each kind of command ("git add", "git commit -m") this keeps the commands that followed
//! it, each with a weight. Every time one follows, that's one observation:
//!
//! * the one that ran gains a weight of 1, whether it was suggested or typed instead;
//! * all the weights are first scaled down, so that together they never exceed `MEMORY`.
//!
//! So a probability moves by at most 1/MEMORY at a time. One odd command, or one suggestion that
//! was passed over, hardly matters. Doing it again and again compounds: after k times in a row
//! the others are left with (1 - 1/MEMORY)^k of what they had. Statistically these are the
//! expected probabilities of a Dirichlet distribution whose older evidence fades. Templates are
//! its prior: what we believe before seeing anything, worth up to MEMORY observations.
//!
//! What's shown are the likeliest few, scaled to add up to 1. Each stays between 0.01, below
//! which it's dropped, and 0.99, because nothing is certain.
//!
//! MEMORY and ENOUGH were chosen by replaying a real history (see `foreshell eval`).
use crate::links::{self, Link};
use crate::{shellparse as sp, starters, store::is_usable};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const MEMORY: f64 = 12.0;
/// Seen about twice lately. Once could be chance.
const ENOUGH: f64 = 1.5;
const LEAST: f64 = 0.01;
const MOST: f64 = 0.99;
const MESSAGE: &str = "{message}";

#[derive(Clone, Copy, PartialEq, Debug)]
enum Origin {
    Template,
    Learned,
    Yours(i64),
}

struct Opt {
    origin: Origin,
    when: String, // empty for learned ones, whose `then` is written relative to the command before
    then: String,
    weight: f64,
    count: u32,
    known: bool, // a connection by now, not just something that happened
    never: bool,
}

type Message<'a> = &'a mut dyn FnMut() -> Option<String>;

impl Opt {
    fn fill(&self, prev: &str, msg: Message) -> Option<String> {
        let cmd = match self.origin {
            Origin::Learned => sp::instantiate(&self.then, prev, msg),
            _ => links::suggest(&self.when, &self.then, prev, msg),
        };
        cmd.filter(|c| !c.is_empty() && !c.contains('\n'))
    }

    /// With "{message}" where the message goes. None if it can't follow this command.
    fn after(&self, prev: &str) -> Option<String> {
        self.fill(prev, &mut || Some(MESSAGE.into()))
    }

    /// What to suggest. With nothing to write a message about, the command up to there.
    fn suggest(&self, prev: &str, msg: Message) -> Option<String> {
        self.fill(prev, msg).or_else(|| {
            let cut = self.fill(prev, &mut || Some("\u{1}".into()))?;
            cut.split_once('\u{1}').map(|(start, _)| start.to_owned())
        })
    }
}

/// Is it this command, whatever its message says?
pub fn same(pattern: &str, cmd: &str) -> bool {
    pattern == cmd || (pattern.contains(MESSAGE) && links::matches(pattern, cmd, true).is_some())
}

/// Does this pattern rule it out? Also as far as its message, if it has one.
pub fn rules_out(pattern: &str, cmd: &str) -> bool {
    let bare = |s: &str| s.trim_end_matches(['"', '\'', ' ']).to_owned();
    same(pattern, cmd) || pattern.split_once(MESSAGE).is_some_and(|(start, _)| bare(start) == bare(cmd))
}

#[derive(Default)]
struct Group {
    options: Vec<Opt>,
    example: String,
    count: u32,
    templates: HashSet<i64>, // those that have been added
    edits: HashSet<i64>,
    removed: HashSet<String>, // the first command, and the second after a line break
}

impl Group {
    /// Someone removed `then` after `when`, or everything. It has to be learned again from there.
    /// `seen`: commands of this kind, because some patterns only say the same for one of them.
    fn remove(&mut self, seen: &[&str], link: &Link) {
        let words = |s: String| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let seen: Vec<_> = seen.iter().filter(|p| links::matches(&link.when, p, false).is_some()).collect();
        let hit = |o: &Opt| {
            seen.iter().any(|p| {
                let Some(cmd) = o.after(p) else { return false };
                let then = links::suggest(&link.when, &link.then, p, &mut || Some(MESSAGE.into()));
                link.then.is_empty() || then.is_some_and(|t| words(t) == words(cmd))
            })
        };
        self.options.retain(|o| o.origin != Origin::Learned || !hit(o));
        for o in self.options.iter_mut().filter(|o| hit(o)) {
            (o.weight, o.count, o.known, o.never) = (0.0, 0, false, false);
        }
    }

    /// Those that can follow `prev`, and the commands they stand for. Of two templates that say
    /// the same, like for "…/{repo}.git" and "…/{repo}", the closer one counts.
    fn possible(&self, prev: &str) -> Vec<(usize, String)> {
        let all: Vec<(usize, String)> = self.options.iter().enumerate().filter_map(|(i, o)| Some((i, o.after(prev)?))).collect();
        let rank = |i: usize| (matches!(self.options[i].origin, Origin::Yours(_)), self.options[i].when.len());
        let closer = |a: usize, b: usize| {
            let (x, y) = (&self.options[a], &self.options[b]);
            a != b && x.origin != Origin::Learned && y.origin != Origin::Learned && x.then == y.then && rank(a) > rank(b)
        };
        all.iter().filter(|(i, _)| !all.iter().any(|(j, _)| closer(*j, *i))).cloned().collect()
    }

    /// The connections after `prev` with their probabilities, the likeliest first.
    fn shares(&self, prev: &str, keep: usize) -> Vec<(usize, f64)> {
        let mut v: Vec<(usize, f64)> = vec![];
        for (i, cmd) in self.possible(prev) {
            let o = &self.options[i];
            if o.known && !o.never && (o.origin == Origin::Learned || starters::runnable(&cmd)) {
                v.push((i, o.weight));
            }
        }
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v.truncate(keep);
        loop {
            let sum: f64 = v.iter().map(|x| x.1).sum();
            match v.last() {
                Some(x) if v.len() > 1 && x.1 / sum < LEAST => v.pop(),
                _ => break v.into_iter().map(|(i, w)| (i, (w / sum).min(MOST))).collect(),
            };
        }
    }

    fn scale(&mut self, which: &[usize], by: f64) {
        which.iter().for_each(|&i| self.options[i].weight *= by);
    }

    /// Someone said how likely this one is: the others share the rest, as they did before.
    fn set(&mut self, prev: &str, link: &Link, keep: usize) {
        let new = Opt { origin: Origin::Yours(link.id), when: link.when.clone(), then: link.then.clone(), weight: 0.0, count: 0, known: true, never: false };
        let Some(cmd) = new.after(prev) else { return };
        let i = match self.options.iter().position(|o| o.after(prev).as_ref() == Some(&cmd)) {
            Some(i) => {
                let old = &mut self.options[i];
                *old = Opt { count: old.count, ..new };
                i
            }
            None => {
                self.options.push(new);
                self.options.len() - 1
            }
        };
        if link.score == 0 {
            self.options[i].never = true;
            return;
        }
        let share = (link.score as f64 / 100.0).clamp(LEAST, MOST);
        self.options[i].weight = MEMORY; // so that it's one of those that are kept
        let shown: f64 = self.shares(prev, keep).iter().filter(|s| s.0 != i).map(|s| self.options[s.0].weight).sum();
        let others: Vec<usize> = (0..self.options.len()).filter(|&o| o != i && self.options[o].after(prev).is_some()).collect();
        if shown > 0.0 {
            self.scale(&others, (1.0 - share) * MEMORY / shown);
        }
        self.options[i].weight = share * MEMORY;
    }
}

/// The same kind of command: the program, its sub-command and its flags, but not its arguments.
fn kind(cmd: &str) -> String {
    let mut k = sp::head(cmd);
    for t in sp::lex(cmd).iter().filter(|t| t.op || t.value.starts_with('-')) {
        k.push(' ');
        k += &t.value;
    }
    k
}

/// A suggestion, with its probability.
#[derive(Clone, Debug, PartialEq)]
pub struct Next {
    pub cmd: String,
    pub share: f64,
    pub yours: Option<i64>,
}

#[derive(Default)]
pub struct Follow {
    groups: HashMap<String, Group>,
    templates: Vec<Link>,
    edits: Vec<Link>, // the person's own, oldest first
    keep: usize,
}

impl Follow {
    pub fn new(templates: Vec<Link>, mut edits: Vec<Link>, keep: usize) -> Follow {
        edits.sort_by(|a, b| a.ts.total_cmp(&b.ts));
        Follow { groups: HashMap::new(), templates, edits, keep }
    }

    /// The group for `prev`, with the templates that fit it and what the person set by `ts`.
    fn group(&mut self, prev: &str, ts: f64) -> &mut Group {
        let g = self.groups.entry(kind(prev)).or_default();
        let program = |when: &str| prev.strip_prefix(when.split(' ').next().unwrap_or("")).is_some_and(|r| r.is_empty() || r.starts_with(' '));
        for t in self.templates.iter().filter(|t| program(&t.when)) {
            if g.templates.contains(&t.id) || links::matches(&t.when, prev, false).is_none() {
                continue;
            }
            g.templates.insert(t.id);
            let mut new = Opt {
                origin: Origin::Template, when: t.when.clone(), then: t.then.clone(),
                weight: t.score as f64 / 100.0 * MEMORY, count: 0, known: true, never: false,
            };
            let cmd = new.after(prev);
            let gone = |e: &Link| e.score == links::REMOVED && e.then.is_empty() && g.removed.contains(&e.when);
            if self.edits.iter().any(|e| gone(e) && links::matches(&e.when, prev, false).is_some()) {
                (new.weight, new.known) = (0.0, false);
            }
            if cmd.is_some() && !g.options.iter().any(|o| o.after(prev) == cmd) {
                g.options.push(new);
            }
        }
        for e in self.edits.iter().filter(|e| e.ts <= ts) {
            if e.score == links::REMOVED {
                let key = if e.then.is_empty() { e.when.clone() } else { format!("{}\n{}", e.when, e.then) };
                let last = g.example.clone();
                let fits = |p: &str| links::matches(&e.when, p, false).is_some();
                if !g.removed.contains(&key) && (fits(prev) || fits(&last)) {
                    g.removed.insert(key);
                    g.remove(&[&last, prev, &example(&e.when)], e);
                }
                continue;
            }
            if !g.edits.contains(&e.id) && links::matches(&e.when, prev, false).is_some() {
                g.edits.insert(e.id);
                g.set(prev, e, self.keep);
            }
        }
        g
    }

    /// `cmd` ran right after `prev`. `chosen`: it was the AI's idea, and the person took it.
    pub fn observe(&mut self, prev: &str, cmd: &str, ts: f64, chosen: bool) {
        if !is_usable(prev) || !is_usable(cmd) {
            return;
        }
        let (prev, cmd) = (prev.trim(), cmd.trim());
        let g = self.group(prev, ts);
        let (mut possible, mut hit) = (vec![], None);
        for (i, c) in g.possible(prev) { // this says nothing about those that had no chance
            if hit.is_none() && same(&c, cmd) {
                hit = Some(i);
            }
            if !g.options[i].never {
                possible.push(i);
            }
        }
        if hit.is_some_and(|i| g.options[i].never) {
            return;
        }
        let sum: f64 = possible.iter().map(|&i| g.options[i].weight).sum();
        if sum > MEMORY - 1.0 {
            g.scale(&possible, (MEMORY - 1.0) / sum);
        }
        let i = hit.unwrap_or_else(|| {
            let then = sp::abstracted(cmd, prev);
            g.options.push(Opt { origin: Origin::Learned, when: String::new(), then, weight: 0.0, count: 0, known: false, never: false });
            g.options.len() - 1
        });
        let o = &mut g.options[i];
        o.weight += 1.0;
        o.count += 1;
        if chosen {
            o.weight = o.weight.max(ENOUGH);
        }
        for o in g.options.iter_mut() {
            o.known = o.weight >= ENOUGH || (o.known && o.weight >= LEAST * MEMORY);
        }
        g.options.retain(|o| o.origin != Origin::Learned || o.weight > 0.05);
        g.count += 1;
        g.example = prev.to_owned();
    }

    /// What may follow `prev`, the likeliest first.
    pub fn after(&mut self, prev: &str, msg: Message) -> Vec<Next> {
        let keep = self.keep;
        let g = self.group(prev, f64::MAX);
        let mut out: Vec<Next> = vec![];
        for (i, share) in g.shares(prev, keep) {
            let o = &g.options[i];
            let Some(cmd) = o.suggest(prev, msg).filter(|c| is_usable(c)) else { continue };
            match out.iter_mut().find(|n| n.cmd == cmd) {
                Some(n) => n.share += share,
                None => out.push(Next { cmd, share, yours: if let Origin::Yours(id) = o.origin { Some(id) } else { None } }),
            }
        }
        out
    }

    /// What should never follow `prev`, as patterns for `rules_out`.
    pub fn never(&mut self, prev: &str) -> Vec<String> {
        self.group(prev, f64::MAX).options.iter().filter(|o| o.never).filter_map(|o| o.after(prev)).collect()
    }

    /// Everything, for people: what can follow each kind of command, in percent.
    pub fn table(&mut self) -> Vec<Value> {
        let mut seen: Vec<(u32, String, Option<String>)> =
            self.groups.values().filter(|g| g.count > 0).map(|g| (g.count, g.example.clone(), None)).collect();
        seen.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let from = |l: &Link| (0, example(&l.when), Some(l.when.clone()));
        let all: Vec<_> = self.edits.iter().filter(|e| e.score != links::REMOVED).map(from).chain(seen).chain(self.templates.iter().map(from)).collect();
        let runs: HashMap<String, u32> = self.groups.iter().map(|(k, g)| (k.clone(), g.count)).collect();
        let keep = self.keep;
        let mut had: HashMap<String, Vec<HashSet<usize>>> = HashMap::new();
        let mut out = vec![];
        for (_, prev, when) in all {
            let k = kind(&prev);
            let g = self.group(&prev, f64::MAX);
            let shares = g.shares(&prev, keep);
            let never = g.options.iter().enumerate().filter(|(_, o)| o.never && o.after(&prev).is_some()).map(|(i, _)| (i, 0.0));
            let rows: Vec<(usize, f64)> = shares.iter().copied().chain(never).collect();
            let ids: HashSet<usize> = rows.iter().map(|r| r.0).collect();
            let known = had.entry(k.clone()).or_default();
            if rows.is_empty() || known.iter().any(|h| ids.is_subset(h)) {
                continue;
            }
            known.push(ids);
            let shown: Vec<(String, String)> =
                rows.iter().map(|r| links::generalize(&prev, &g.options[r.0].after(&prev).unwrap_or_default())).collect();
            // "git sttaus", then "git status": worth suggesting, but not a habit to show.
            let next = g.options[rows[0].0].after(&prev).map_or(String::new(), |c| kind(&c));
            let often = |k: &str| runs.get(k).copied().unwrap_or(0);
            if when.is_none() && slip(&k, &next) && often(&k) <= 5 && often(&next) >= 10 * often(&k) {
                continue;
            }
            let when_given = when.is_some();
            let when = when.unwrap_or_else(|| shown.iter().map(|s| &s.0).find(|w| w.contains('{')).unwrap_or(&shown[0].0).clone());
            let percent = whole(&rows.iter().map(|r| r.1).collect::<Vec<_>>());
            let options: Vec<_> = rows
                .iter()
                .zip(&shown)
                .zip(percent)
                .map(|((&(i, _), (w, t)), score)| {
                    let o = &g.options[i];
                    let (kind, id) = match o.origin {
                        Origin::Template => ("starter", None),
                        Origin::Learned => ("learned", None),
                        Origin::Yours(id) => ("yours", Some(id)),
                    };
                    // A template that was used is shown with the same names as the rest.
                    let own = o.origin != Origin::Learned && (when_given || o.origin != Origin::Template || !t.contains('{'));
                    let (w, t) = if own { (&o.when, &o.then) } else { (w, t) };
                    json!({"when": w, "then": t, "kind": kind, "id": id, "count": o.count, "score": score, "first": i == rows[0].0 && score > 0})
                })
                .collect();
            out.push(json!({"when": when, "options": options}));
        }
        out
    }
}

/// In whole percents that still add up to 100. One alone has 99.
fn whole(shares: &[f64]) -> Vec<i64> {
    let mut out: Vec<i64> = shares.iter().map(|s| (s * 100.0).floor() as i64).collect();
    let mut left = (shares.iter().sum::<f64>() * 100.0).round() as i64 - out.iter().sum::<i64>();
    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|&a, &b| (shares[b] * 100.0).fract().total_cmp(&(shares[a] * 100.0).fract()));
    for i in order {
        if left > 0 {
            out[i] += 1;
            left -= 1;
        }
    }
    out
}

/// Is one a single slip of the finger away from the other?
fn slip(a: &str, b: &str) -> bool {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let (x, y) = (&a[same..], &b[same..]);
    a != b && a.len().min(b.len()) > 3
        && (x.get(1..) == y.get(1..) && !x.is_empty() || x.get(1..) == Some(y) || Some(x) == y.get(1..)
            || (x.len() > 1 && y.len() > 1 && x[0] == y[1] && x[1] == y[0] && x[2..] == y[2..]))
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: i64, when: &str, then: &str, score: i64, ts: f64) -> Link {
        Link { id, when: when.into(), then: then.into(), score, ts }
    }
    fn after(f: &mut Follow, prev: &str) -> Vec<(String, i64)> {
        let n = f.after(prev, &mut || Some("words".into()));
        let p = whole(&n.iter().map(|n| n.share).collect::<Vec<_>>());
        n.into_iter().map(|n| n.cmd).zip(p).collect()
    }
    fn share(f: &mut Follow, prev: &str, cmd: &str) -> i64 {
        after(f, prev).iter().find(|c| c.0 == cmd).map_or(0, |c| c.1)
    }
    fn times(f: &mut Follow, n: usize, prev: &str, cmd: &str) {
        (0..n).for_each(|_| f.observe(prev, cmd, 1.0, false));
    }
    fn templates() -> Follow {
        Follow::new(vec![link(-1, "ls", "pwd", 60, 0.0), link(-2, "ls", "cd ..", 20, 0.0)], vec![], 5)
    }

    #[test]
    fn once_is_chance_and_a_habit_takes_over() {
        let mut f = templates();
        assert_eq!(after(&mut f, "ls"), [("pwd".into(), 75), ("cd ..".into(), 25)]);
        times(&mut f, 1, "ls", "date");
        assert!(share(&mut f, "ls", "date") == 0 && share(&mut f, "ls", "pwd") == 75); // not a connection yet
        times(&mut f, 1, "ls", "date");
        let two = share(&mut f, "ls", "date");
        assert!((10..25).contains(&two) && after(&mut f, "ls")[0].0 == "pwd", "{two}");
        let mut before = two;
        for _ in 0..8 {
            times(&mut f, 1, "ls", "date");
            let now = share(&mut f, "ls", "date");
            assert!(now > before && now - before <= 10, "{before} {now}"); // it grows each time, never in a leap
            before = now;
        }
        assert_eq!(after(&mut f, "ls")[0].0, "date");
        times(&mut f, 1, "ls", "pwd"); // and one exception doesn't undo it
        assert_eq!(after(&mut f, "ls")[0].0, "date");
        times(&mut f, 200, "ls", "date");
        assert_eq!(after(&mut f, "ls"), [("date".into(), 99)]); // the others were dropped, and nothing is certain
    }

    #[test]
    fn they_always_add_up() {
        for keep in 3..=10 {
            let mut f = Follow::new(templates().templates, vec![link(1, "ls", "echo 3", 40, 50.0)], keep);
            let mut x = 7u32;
            for n in 0..400 {
                x = x.wrapping_mul(1103515245).wrapping_add(12345);
                f.observe("ls", &format!("echo {}", (x >> 16) % 12), n as f64, n % 7 == 0);
                let a = f.after("ls", &mut || None);
                assert!(a.len() <= keep && a.iter().all(|n| (LEAST..=MOST).contains(&n.share)), "{a:?}");
                let sum: f64 = a.iter().map(|n| n.share).sum();
                assert!((sum - 1.0).abs() < 1e-9, "{sum}");
                assert_eq!(whole(&a.iter().map(|n| n.share).collect::<Vec<_>>()).iter().sum::<i64>(), 100);
            }
            assert_eq!(f.after("ls", &mut || None).len(), keep);
        }
    }

    #[test]
    fn what_you_set_counts_from_then_on() {
        let mine = |score| Follow::new(templates().templates, vec![link(1, "ls", "date", score, 5.0)], 5);
        let mut f = mine(80);
        f.observe("ls", "pwd", 4.0, false); // before it was set
        assert_eq!(after(&mut f, "ls")[0], ("date".into(), 80));
        times(&mut f, 2, "ls", "pwd");
        assert_eq!(after(&mut f, "ls")[0].0, "date");
        times(&mut f, 9, "ls", "pwd"); // it still learns
        assert_eq!(after(&mut f, "ls")[0].0, "pwd");
        let mut f = mine(100);
        assert_eq!(after(&mut f, "ls")[0], ("date".into(), 99));
        let mut f = mine(1);
        assert_eq!(share(&mut f, "ls", "date"), 1);
        let mut f = mine(0);
        times(&mut f, 9, "ls", "date");
        assert!(share(&mut f, "ls", "date") == 0 && f.never("ls") == ["date"] && f.never("pwd").is_empty());
    }

    #[test]
    fn arguments_and_messages_carry_over() {
        let mut f = Follow::new(vec![link(-1, "git add ...", "git commit -m \"{message}\"", 85, 0.0), link(-2, "git checkout main", "git pull", 45, 0.0)], vec![], 5);
        times(&mut f, 3, "git add a.py", "git commit -m 'first words'"); // the same, whatever it says
        assert_eq!(after(&mut f, "git add b.py"), [("git commit -m \"words\"".into(), 99)]);
        assert_eq!(f.after("git add b.py", &mut || None)[0].cmd, "git commit -m \"");
        for d in ["aa", "bb", "cc"] {
            f.observe(&format!("mkdir {d}"), &format!("cd {d}"), 1.0, false);
        }
        assert_eq!(after(&mut f, "mkdir new"), [("cd new".into(), 99)]);
        f.observe("mkdir dd ", "cd dd ", 1.0, false); // the same with a space
        assert_eq!(after(&mut f, "mkdir new").len(), 1);
        assert!(after(&mut f, "mkdir -p x").is_empty()); // other flags, another kind of command
        times(&mut f, 9, "git checkout dev", "git log"); // says nothing about main
        assert!(after(&mut f, "git checkout main").iter().any(|c| c.0 == "git pull"));
        assert!(!after(&mut f, "git checkout dev").iter().any(|c| c.0 == "git pull"));
        f.observe("tar x", "tar -czf a b", 1.0, true); // the AI's idea, taken once
        assert_eq!(after(&mut f, "tar x"), [("tar -czf a b".into(), 99)]);
    }

    #[test]
    fn removed_ones_are_gone_until_learned_again() {
        let gone = |when: &str, then: &str| Link { score: links::REMOVED, ..link(0, when, then, 0, 50.0) };
        let make = |gone: Vec<Link>| {
            let mut f = Follow::new(vec![link(-1, "mkdir {a}", "cd {a}", 80, 0.0)], gone, 5);
            for t in 0..4 {
                f.observe("mkdir x1", "ls", t as f64, false);
                f.observe("git clone https://x.io/me/app.git", "cd app", t as f64, false);
            }
            f
        };
        let names = |f: &mut Follow, p: &str| after(f, p).into_iter().map(|a| a.0).collect::<Vec<_>>();
        assert_eq!(names(&mut make(vec![]), "mkdir new").len(), 2);
        let mut f = make(vec![gone("mkdir {a}", "cd {a}")]);
        assert_eq!(after(&mut f, "mkdir new"), [("ls".into(), 99)]);
        f.observe("mkdir x2", "cd x2", 60.0, false); // once isn't enough
        assert_eq!(names(&mut f, "mkdir new"), ["ls"]);
        f.observe("mkdir x3", "cd x3", 61.0, false);
        assert_eq!(names(&mut f, "mkdir new").len(), 2);
        // Everything after a command, also for the next one of its kind.
        let mut f = make(vec![gone("mkdir ...", "")]);
        assert!(names(&mut f, "mkdir new").is_empty() && !f.table().iter().any(|g| g["when"].as_str().unwrap().starts_with("mkdir")));
        // Shown with the name of the last one, but it means the same for others.
        let table = make(vec![]).table();
        let row = table.iter().flat_map(|g| g["options"].as_array().unwrap()).find(|o| o["when"].as_str().unwrap().contains("clone")).unwrap();
        let mut f = make(vec![gone(row["when"].as_str().unwrap(), row["then"].as_str().unwrap())]);
        f.observe("git clone https://x.io/me/other.git", "ls", 60.0, false);
        assert!(names(&mut f, "git clone https://x.io/me/third.git").is_empty());
    }

    #[test]
    fn the_closer_template_counts() {
        let of = |id, when| link(id, when, "cd {repo}", 80, 0.0);
        let mut f = Follow::new(vec![of(-1, "git clone https://{h}/{u}/{repo}.git"), of(-2, "git clone https://{h}/{u}/{repo}")], vec![], 5);
        for _ in 0..2 {
            assert_eq!(after(&mut f, "git clone https://x.io/me/app"), [("cd app".into(), 99)]);
            assert_eq!(after(&mut f, "git clone https://x.io/me/app.git"), [("cd app".into(), 99)]);
        }
    }

    #[test]
    fn the_table_is_what_decides() {
        let mut f = Follow::new(templates().templates, vec![link(4, "make", "make test", 0, 0.0)], 5);
        times(&mut f, 30, "git status", "git diff");
        times(&mut f, 2, "git sttaus", "git status");
        for d in ["aa", "bb", "cc"] {
            f.observe(&format!("mkdir {d}"), &format!("cd {d}"), 1.0, false);
        }
        let t = f.table();
        let when: Vec<_> = t.iter().map(|g| g["when"].as_str().unwrap()).collect();
        assert_eq!(when, ["make", "git status", "mkdir {a}", "ls"]); // no typos
        assert!(t[0]["options"][0]["score"] == 0 && t[0]["options"][0]["id"] == 4);
        assert!(t[2]["options"][0]["then"] == "cd {a}" && t[2]["options"][0]["count"] == 3);
        assert!(t[3]["options"][0]["score"] == 75 && t[3]["options"][0]["first"] == true && t[3]["options"][1]["first"] == false);
    }

    #[test]
    fn typos() {
        for (a, b) in [("git sttaus", "git status"), ("git statys", "git status"), ("git statu", "git status"), ("bfdl", "bdfl"), ("git status", "git statuss")] {
            assert!(slip(a, b), "{a} {b}");
        }
        for (a, b) in [("cd", "cp"), ("git push", "git pull"), ("git status", "git status"), ("status", "git status"), ("mkdir", "rmdir")] {
            assert!(!slip(a, b), "{a} {b}");
        }
    }
}
