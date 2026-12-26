//! What you usually run next: counts in a tree, and the waterfall that picks from it.
//!
//! Every command adds one to the counts of what ran before it, for all folders together and for
//! the folder it ran in. To suggest something, start with the most specific question and stop at
//! the first clear winner:
//!
//! 1. after the last three commands
//! 2. after the last two
//! 3. after the last one
//! 4. after the same kind of command, like any `git fetch`
//! 5. anything recent
//!
//! A clear winner ran there at least twice, and makes up most of the uses that fit what's typed.
//! Without one it's the top one of step 3, 4 or 5, whichever is first to have something.
//!
//! The commands before the last are compared by kind, so `git add .` and `git add a.py` are the
//! same there. A new tab is a place of its own. Counts fade as the branch they're on is used.
//!
//! These numbers were chosen by replaying a real history (see `foreshell eval`).
use crate::links::{self, Link};
use crate::starters::{self, Follow};
use crate::store::is_usable;
use crate::{here::Here, providers, shellparse as sp};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;

/// A use in the folder you're in counts as this many, once there were two of them.
const HERE: f64 = 3.0;
/// About twice lately. Once could be chance.
const TWICE: f64 = 1.5;
const CLEAR: f64 = 0.6;
/// After this many more uses of the branch, a use counts half.
const HALF: f64 = 50.0;
/// The same for everything that ran: what's recent, which counts more, and what's a habit.
const RECENT: (f64, f64) = (60.0, 5.0);
const HABIT: f64 = 1000.0;
/// A branch that was seen once is dropped after this many commands.
const KEEP: u32 = 300;
/// How many suggestions the list has for each command.
const ROWS: usize = 10;

/// Uses that fade.
#[derive(Default)]
struct Uses {
    of: HashMap<u32, (f64, u32)>, // how many, and when that was worked out
    n: u32,
    at: u32, // the last command that was added, for all branches
}

fn fade(n: u32, half: f64) -> f64 {
    0.5f64.powf(n as f64 / half)
}

impl Uses {
    fn add(&mut self, id: u32, half: f64, at: u32) {
        self.n += 1;
        self.at = at;
        let n = self.n;
        let u = self.of.entry(id).or_insert((0.0, n));
        *u = (u.0 * fade(n - u.1, half) + 1.0, n);
    }
    fn get(&self, id: u32, half: f64) -> f64 {
        self.of.get(&id).map_or(0.0, |u| u.0 * fade(self.n - u.1, half))
    }
}

/// Texts as numbers. 0 is none.
#[derive(Default)]
struct Names {
    ids: HashMap<String, u32>,
    all: Vec<String>,
}

impl Names {
    fn id(&mut self, name: &str) -> u32 {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        self.all.push(name.to_owned());
        self.ids.insert(name.to_owned(), self.all.len() as u32);
        self.all.len() as u32
    }
    fn find(&self, name: &str) -> Option<u32> {
        self.ids.get(name).copied()
    }
    fn text(&self, id: u32) -> &str {
        &self.all[id as usize - 1]
    }
}

/// Where in the tree: after these commands, in this folder or in all of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Branch {
    last: u32, // the command
    before: [u32; 2], // the kinds before it, the closest first
    folder: u32,
}

#[derive(Default)]
struct Kind {
    uses: Uses, // of patterns, which take names from the command before
    example: String,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Step {
    Last3,
    Last2,
    Last,
    Kind,
    Recent,
    /// Once, or never: common commands
    Rest,
}

impl Step {
    pub fn words(self) -> &'static str {
        match self {
            Step::Last3 => "after your last 3 commands",
            Step::Last2 => "after your last 2 commands",
            Step::Last => "after your last command",
            Step::Kind => "after this kind of command",
            Step::Recent => "what you run most lately",
            Step::Rest => "fits what you typed",
        }
    }
}

/// A command that fits, without its message if it's a commit.
#[derive(Clone, Debug)]
pub struct Found {
    pub cmd: String,
    pub step: Step,
    pub share: f64, // of the uses that fit, at that step
    pub runs: u32,
    pub yours: Option<i64>,
    pub forms: Vec<Form>, // if it's a commit: the ways to write its message, the first one first
}

/// One way to write a commit message: in someone's own words, by the AI or from the files' names.
#[derive(Clone, Debug)]
pub struct Form {
    bare: String,
    when: String,
    pub then: String,
    count: f64,
    pub yours: Option<i64>,
}

impl Form {
    /// The command with its message. `text` is for the part that isn't in the person's words.
    pub fn fill(&self, prev: Option<&str>, text: &str) -> Option<String> {
        match (self.yours, prev) {
            (Some(_), Some(p)) => links::suggest(&self.when, &self.then, p, &mut || Some(text.into())),
            _ => Some(format!("{}{}\"", self.bare, sp::escape_dq(text))),
        }
    }
}

/// What the person changed about what follows one command.
#[derive(Default)]
struct Changes {
    set: HashMap<String, (f64, i64)>, // count and id
    more: HashSet<String>, // of those, commits that have messages with a learned count too
    again: HashMap<String, u32>, // removed ones: how often they ran since
    all: bool, // everything was removed
}

impl Changes {
    fn count(&self, cmd: &str, learned: f64) -> f64 {
        match (self.set.get(cmd), self.again.get(cmd)) {
            (Some(s), _) if self.more.contains(cmd) => s.0.max(learned),
            (Some(s), _) => s.0,
            (None, Some(n)) => learned.min(*n as f64),
            (None, None) if self.all => 0.0,
            _ => learned,
        }
    }
    fn gone(&self, cmd: &str) -> bool {
        !self.set.contains_key(cmd) && self.again.get(cmd).map_or(self.all, |n| *n < 2)
    }
}

struct Row {
    cmd: String,
    count: f64,
    from: Option<usize>, // the common follow-up it is
}

#[derive(Default)]
pub struct Tree {
    cmds: Names,
    kinds: Names,
    patterns: Names,
    folders: Names,
    runs: Vec<u32>, // of each command
    risky: Vec<bool>,
    sorted: BTreeMap<String, u32>,
    branches: HashMap<Branch, Uses>,
    after: HashMap<u32, Kind>, // kinds
    recent: Uses,
    habit: Uses,
    in_folder: HashMap<u32, Uses>,
    n: u32,
    lower: [u32; 2], // commit messages that start in lowercase, and Capitalized
    common: Vec<Follow>,
    set: Vec<Link>,
    removed: Vec<Link>,
    again: HashMap<(usize, u32), u32>, // since each was removed, how often that pattern ran
    /// Leaves out what doesn't work in the folder. None when measuring: old folders have changed.
    pub here: Option<Here>,
    /// Is there an AI? Without it, what it would write isn't suggested or listed.
    pub ai: bool,
}

/// The same kind of command: the program, its sub-command and its flags, but not its arguments.
pub fn kind(cmd: &str) -> String {
    let mut k = sp::head(cmd);
    for t in sp::lex(cmd).iter().filter(|t| t.op || t.value.starts_with('-')) {
        k.push(' ');
        k += &t.value;
    }
    k
}

/// Does this change apply after `prev`? What's learned about `a && b` is shown with one example
/// but counts for all of its kind.
fn applies(x: &Link, prev: &str) -> bool {
    links::matches(&x.when, prev, false).is_some()
        || (links::vars(&x.when).is_empty() && sp::lex(&x.when).iter().any(|t| t.op) && kind(&x.when) == kind(prev))
}

impl Tree {
    pub fn new(common: Vec<Follow>, set: Vec<Link>, removed: Vec<Link>) -> Tree {
        Tree { common, set, removed, lower: [1, 0], ..Default::default() }
    }

    /// Other counts that the person set. After removing one, everything has to be learned again.
    pub fn change(&mut self, set: Vec<Link>) {
        self.set = set;
    }

    pub fn removed(&self) -> &[Link] {
        &self.removed
    }

    /// Does this person start commit messages in lowercase?
    pub fn lower(&self) -> bool {
        self.lower[0] >= self.lower[1]
    }

    // ---------------------------------------------------------------- learning
    /// `cmd` ran after `before`, the last one last.
    pub fn learn(&mut self, before: &[&str], folder: Option<&str>, cmd: &str, ts: f64) {
        if !is_usable(cmd) {
            return;
        }
        for t in sp::message_tokens(cmd) {
            if let Some(c) = t.value.chars().next().filter(|c| c.is_alphabetic()) {
                self.lower[!c.is_lowercase() as usize] += 1;
            }
        }
        let cmd = sp::bare(cmd);
        self.n += 1;
        let (n, id) = (self.n, self.cmds.id(&cmd));
        if self.runs.len() < id as usize {
            self.know(&cmd);
        }
        if self.runs[id as usize - 1] == 0 {
            self.sorted.insert(cmd.clone(), id);
        }
        self.runs[id as usize - 1] += 1;
        let folder = folder.map(|f| self.folders.id(f));
        let before: Vec<String> = before.iter().map(|c| sp::bare(c)).collect();
        let last = before.last().map_or(0, |c| self.cmds.id(c));
        if self.runs.len() < last as usize {
            self.know(before.last().unwrap()); // it ran, but it isn't something to suggest
        }
        let kinds: Vec<u32> = before.iter().rev().skip(1).take(2).map(|c| self.kinds.id(&kind(c))).collect();
        for depth in 0..=kinds.len() {
            let mut b = Branch { last, before: [0; 2], folder: 0 };
            b.before[..depth].copy_from_slice(&kinds[..depth]);
            for folder in [Some(0), folder].into_iter().flatten() {
                self.branches.entry(Branch { folder, ..b }).or_default().add(id, HALF, n);
            }
        }
        if let Some(prev) = before.last() {
            let pattern = self.patterns.id(&sp::abstracted(&cmd, prev));
            let k = self.after.entry(self.kinds.id(&kind(prev))).or_default();
            k.uses.add(pattern, HALF, n);
            k.example.clone_from(prev);
            for (i, _) in self.removed.iter().enumerate().filter(|(_, x)| ts > x.ts && applies(x, prev)) {
                *self.again.entry((i, pattern)).or_default() += 1;
            }
        }
        self.recent.add(id, RECENT.0, n);
        self.habit.add(id, HABIT, n);
        if let Some(f) = folder {
            self.in_folder.entry(f).or_default().add(id, HALF, n);
        }
        if n % KEEP == 0 {
            let stays = |u: &Uses| u.n > 1 || n - u.at < KEEP;
            self.branches.retain(|_, u| stays(u));
            self.after.retain(|_, k| stays(&k.uses));
            for u in self.branches.values_mut().chain(self.after.values_mut().map(|k| &mut k.uses)) {
                let now = u.n;
                u.of.retain(|_, x| x.0 * fade(now - x.1, HALF) > 0.05);
            }
        }
        if let Some(h) = &mut self.here {
            h.forget();
        }
    }

    fn know(&mut self, cmd: &str) {
        self.runs.push(0);
        self.risky.push(providers::is_destructive(cmd));
    }

    // --------------------------------------------------------------- suggesting
    /// The counts after this kind of command, with the names from `prev` filled in.
    fn after_kind(&self, prev: &str) -> Vec<Row> {
        let mut rows: Vec<Row> = vec![];
        if let Some(k) = self.kinds.find(&kind(prev)).and_then(|k| self.after.get(&k)) {
            let mut ids: Vec<_> = k.uses.of.keys().copied().collect();
            ids.sort();
            for id in ids {
                let Some(cmd) = sp::instantiate(self.patterns.text(id), prev) else { continue };
                let count = k.uses.get(id, HALF);
                match rows.iter_mut().find(|r| r.cmd == cmd) {
                    Some(r) => r.count += count,
                    None => rows.push(Row { cmd, count, from: None }),
                }
            }
        }
        for (i, cmd) in self.common_after(prev) {
            let count = self.common[i].uses;
            match rows.iter_mut().find(|r| r.cmd == cmd) {
                // Two ways to write the same commit are still one habit.
                Some(r) => {
                    let had = r.from.map_or(0.0, |i| self.common[i].uses);
                    (r.count, r.from) = (r.count + (count - had).max(0.0), r.from.or(Some(i)));
                }
                None => rows.push(Row { cmd, count, from: Some(i) }),
            }
        }
        rows
    }

    /// Common follow-ups. Of two that say the same, like for "…/{repo}.git" and "…/{repo}", the
    /// closer one counts.
    fn common_after(&self, prev: &str) -> Vec<(usize, String)> {
        let program = |when: &str| prev.strip_prefix(when.split(' ').next().unwrap_or("")).is_some_and(|r| r.is_empty() || r.starts_with(' '));
        let fit = |(i, f): (usize, &Follow)| {
            let cmd = links::suggest(&f.when, &f.then, prev, &mut || Some("m".into())).filter(|_| program(&f.when))?;
            Some((i, sp::bare(&cmd)))
        };
        let all: Vec<_> = self.common.iter().enumerate().filter(|(_, f)| program(&f.when) && self.usable(&f.then)).filter_map(fit).collect();
        let closer = |a: usize, b: usize| a != b && self.common[a].then == self.common[b].then && self.common[a].when.len() > self.common[b].when.len();
        all.iter().filter(|(i, cmd)| starters::runnable(cmd) && !all.iter().any(|(j, _)| closer(*j, *i))).cloned().collect()
    }

    fn usable(&self, then: &str) -> bool {
        self.ai || !links::by_ai(then)
    }

    /// The ways to write the message of this commit that everyone has, except those this person
    /// removed after `prev` or has a count of their own for.
    fn messages(&self, prev: Option<&str>, bare: &str) -> impl Iterator<Item = &'static Follow> + '_ {
        let same = |a: &str, b: &str| links::writer(a).is_some() && links::by_ai(a) == links::by_ai(b);
        let changed: Vec<&Link> = prev.map_or(vec![], |p| self.removed.iter().chain(&self.set).filter(|x| applies(x, p)).collect());
        // Only what's staged is looked at, and these commit more.
        let staged = !sp::lex(bare).iter().any(|t| ["--all", "--amend"].contains(&&*t.value) || (t.value.starts_with('-') && !t.value.starts_with("--") && t.value.contains('a')));
        let commit = bare.ends_with('"') && sp::head(bare) == "git commit";
        starters::MESSAGES.iter().filter(move |m| commit && self.usable(&m.then) && (staged || !links::by_ai(&m.then)) && !changed.iter().any(|x| same(&x.then, &m.then)))
    }

    /// All ways to write it. `learned` is how often it ran, whatever it said.
    fn forms(&self, prev: Option<&str>, bare: &str, learned: f64) -> Vec<Form> {
        let mut out = vec![];
        if !bare.ends_with('"') || sp::head(bare) != "git commit" {
            return out;
        }
        for x in self.set.iter().filter(|x| self.usable(&x.then)) {
            let Some(p) = prev.filter(|p| applies(x, p) && !dots(x, p)) else { continue }; // "Add ." says nothing
            if links::suggest(&x.when, &x.then, p, &mut || Some("m".into())).is_some_and(|c| c != bare && sp::bare(&c) == bare) {
                out.push(Form { bare: bare.into(), when: x.when.clone(), then: x.then.clone(), count: x.count as f64, yours: Some(x.id) });
            }
        }
        out.extend(self.messages(prev, bare).map(|m| Form { bare: bare.into(), when: m.when.clone(), then: m.then.clone(), count: learned, yours: None }));
        out.sort_by(|a, b| b.count.total_cmp(&a.count));
        out
    }

    fn changes(&self, prev: &str) -> Changes {
        let mut c = Changes::default();
        let mut unwritten: Vec<(String, u32)> = vec![];
        for (i, x) in self.removed.iter().enumerate().filter(|(_, x)| applies(x, prev)) {
            let ran = self.again.iter().filter(|(k, _)| k.0 == i);
            let ran = ran.filter_map(|(k, n)| Some((sp::instantiate(self.patterns.text(k.1), prev)?, *n)));
            if x.then.is_empty() {
                c.all = true;
                c.again.extend(ran);
            } else if let Some(cmd) = links::suggest(&x.when, &x.then, prev, &mut || Some("m".into())).or_else(|| Some(x.then.clone())) {
                let cmd = sp::bare(&cmd);
                let n = ran.filter(|r| r.0 == cmd).map(|r| r.1).sum();
                if links::writer(&x.then).is_some() {
                    unwritten.push((cmd, n));
                } else {
                    c.again.insert(cmd, n);
                }
            }
        }
        for x in self.set.iter().filter(|x| applies(x, prev) && self.usable(&x.then)) {
            let Some(cmd) = links::suggest(&x.when, &x.then, prev, &mut || Some("m".into())) else { continue };
            let (bare, new) = (sp::bare(&cmd), (x.count as f64, x.id));
            if self.messages(Some(prev), &bare).next().is_some() {
                c.more.insert(bare.clone());
            }
            let old = c.set.entry(bare).or_insert(new);
            if new.0 > old.0 {
                *old = new;
            }
        }
        // Without one way to write the message there may be another. Without any, the commit is gone.
        for (cmd, n) in unwritten {
            if self.messages(Some(prev), &cmd).next().is_none() {
                let old = c.again.entry(cmd).or_insert(n);
                *old = n.min(*old);
            }
        }
        c
    }

    /// Everything that fits, the one to suggest first.
    pub fn rank(&mut self, before: &[&str], folder: Option<&str>, typed: &str) -> Vec<Found> {
        struct Item {
            cmd: String,
            id: Option<u32>,
            runs: u32,
            common: Option<usize>, // its place in that list
            named: bool, // it has a name from the command before
            count: [f64; 6],
        }
        let before: Vec<String> = before.iter().map(|c| sp::bare(c)).collect();
        let prev = before.last().map(String::as_str);
        let ch = prev.map_or_else(Changes::default, |p| self.changes(p));
        let follows = prev.map_or_else(Vec::new, |p| self.after_kind(p));

        // 1. What fits
        let open = sp::bare(typed); // the message has been started
        let commit = (sp::head(typed) == "git commit" && open.ends_with('"')).then_some(open.as_str());
        let fits = |c: &str| (c.starts_with(typed) && c != typed) || Some(c) == commit;
        let from = commit.unwrap_or(typed);
        let mut items: Vec<Item> = vec![];
        let mut have: HashSet<String> = HashSet::new();
        let known = self.sorted.range::<str, _>((Bound::Included(from), Bound::Unbounded)).take_while(|c| c.0.starts_with(from));
        for (cmd, id) in known.filter(|c| fits(c.0)) {
            have.insert(cmd.clone());
            items.push(Item { cmd: cmd.clone(), id: Some(*id), runs: self.runs[*id as usize - 1], common: None, named: false, count: [0.0; 6] });
        }
        for cmd in follows.iter().map(|r| &r.cmd).chain(ch.set.keys()).filter(|c| fits(c)) {
            if have.insert(cmd.clone()) {
                items.push(Item { cmd: cmd.clone(), id: None, runs: 0, common: None, named: true, count: [0.0; 6] });
            }
        }
        if !typed.is_empty() {
            for (i, cmd) in starters::BARE.iter().enumerate().filter(|(_, c)| fits(c) && starters::runnable(c)) {
                match items.iter_mut().find(|x| x.cmd == *cmd) {
                    Some(x) => x.common = Some(i),
                    None => items.push(Item { cmd: cmd.clone(), id: None, runs: 0, common: Some(i), named: false, count: [0.0; 6] }),
                }
            }
        }
        let risky = |x: &Item| {
            let is = || x.id.map_or_else(|| providers::is_destructive(&x.cmd), |id| self.risky[id as usize - 1]);
            x.runs < 2 && !ch.set.contains_key(&x.cmd) && is()
        };
        items.retain(|x| !ch.gone(&x.cmd) && !risky(x));

        // 2. What works here
        let mut starts: BTreeMap<String, u32> = BTreeMap::new();
        if let (Some(h), Some(folder)) = (&mut self.here, folder) {
            items.retain(|x| {
                let named = x.named || prev.is_some_and(|p| sp::head(p) == "mkdir" && x.cmd.starts_with("cd ") && sp::abstracted(&x.cmd, p).contains(sp::SLOT));
                if named || h.works(&x.cmd, folder) {
                    return true;
                }
                if let Some(start) = h.start(&x.cmd).filter(|s| s.starts_with(typed) && *s != typed) {
                    *starts.entry(start.to_owned()).or_default() += x.runs;
                }
                false
            });
        }

        // 3. How often each one ran, at each step
        let folder = folder.and_then(|f| self.folders.find(f));
        let kinds: Vec<Option<u32>> = before.iter().rev().skip(1).take(2).map(|c| self.kinds.find(&kind(c))).collect();
        let last = prev.map_or(Some(0), |p| self.cmds.find(p));
        let uses = |depth: usize, folder: u32| -> Option<&Uses> {
            let mut b = Branch { last: last?, before: [0; 2], folder };
            for i in 0..depth {
                b.before[i] = (*kinds.get(i)?)?;
            }
            self.branches.get(&b)
        };
        let branch: Vec<_> = (0..3).map(|depth| (uses(depth, 0), folder.and_then(|f| uses(depth, f)))).collect();
        let mine = folder.and_then(|f| self.in_folder.get(&f));
        for x in &mut items {
            let get = |u: Option<&Uses>| x.id.and_then(|id| Some(u?.get(id, HALF))).unwrap_or(0.0);
            for (i, (all, here)) in branch.iter().enumerate() {
                let (all, here) = (get(*all), get(*here));
                let count = if here >= TWICE { all + (HERE - 1.0) * here } else { all };
                x.count[2 - i] = if prev.is_some() { ch.count(&x.cmd, count) } else { count };
            }
            let after = follows.iter().find(|r| r.cmd == x.cmd).map_or(0.0, |r| r.count);
            x.count[3] = if prev.is_some() { ch.count(&x.cmd, after) } else { 0.0 };
            let lately = x.id.map_or(0.0, |id| self.recent.get(id, RECENT.0) * RECENT.1 + self.habit.get(id, HABIT));
            let here = get(mine);
            // What ran once comes after the rest, and common ones that never did in their order.
            x.count[5] = match (x.runs, x.common) {
                (0, common) => 1e-9 * (2.0 - common.unwrap_or(99_999) as f64 / 1e5),
                (1, _) => 1e-3 * lately,
                _ => {
                    x.count[4] = lately + if here >= TWICE { RECENT.1 * (HERE - 1.0) * here } else { 0.0 };
                    1.0 + lately
                }
            };
        }

        // 4. The first clear winner, or the top one anyway
        const STEPS: [Step; 6] = [Step::Last3, Step::Last2, Step::Last, Step::Kind, Step::Recent, Step::Rest];
        let most = |s: usize| items.iter().map(|x| x.count[s]).fold(0.0, f64::max);
        let sum = |s: usize| items.iter().map(|x| x.count[s]).sum::<f64>();
        let clear = (0..5).find(|s| most(*s) >= TWICE && most(*s) >= CLEAR * sum(*s));
        let step = clear.or_else(|| (2..5).find(|s| most(*s) >= TWICE)).unwrap_or(5);
        let total = sum(step).max(1e-12);
        items.sort_by(|a, b| b.count[step].total_cmp(&a.count[step]).then(b.count[5].total_cmp(&a.count[5])));
        let shown = |x: &Item| {
            let set = ch.set.get(&x.cmd).filter(|_| step < 4);
            let after = follows.iter().find(|r| r.cmd == x.cmd).map_or(0.0, |r| r.count);
            let at = if x.count[step] > 0.0 { STEPS[step] } else { Step::Rest };
            Found { cmd: x.cmd.clone(), step: at, share: if step < 5 { x.count[step] / total } else { 0.0 }, runs: x.runs, yours: set.map(|s| s.1), forms: self.forms(prev, &x.cmd, after.max(x.count[2])) }
        };
        let mut out: Vec<Found> = items.iter().map(shown).collect();

        // 5. What ran once says little: only its start, if that's used more, or a common one
        let once = items.first().filter(|x| x.runs == 1 && x.common.is_none() && x.count[step] < TWICE).map(|x| x.cmd.clone());
        if let Some(cmd) = once {
            let used = |start: &str| {
                let same = |c: &str| c.strip_prefix(start).is_some_and(|r| r.is_empty() || r.starts_with(' '));
                items.iter().filter(|x| same(&x.cmd)).map(|x| x.runs).sum::<u32>()
            };
            let ends: Vec<usize> = sp::lex(&cmd).iter().map(|t| t.end).filter(|e| *e < cmd.len()).collect();
            let start = ends.into_iter().rev().map(|e| &cmd[..e]).take_while(|s| s.len() > typed.len() + 1).find(|s| used(s) >= 2);
            if let Some(start) = start {
                let runs = used(start);
                out.retain(|f| f.cmd != start);
                out.insert(0, Found { cmd: start.into(), step: Step::Rest, share: 0.0, runs, yours: None, forms: vec![] });
            } else if let Some(i) = items.iter().position(|x| x.runs == 0 && x.common.is_some()) {
                out[..=i].rotate_right(1);
            }
        }
        if out.is_empty() {
            let best = starts.into_iter().filter(|s| s.1 >= 2).max_by_key(|s| s.1);
            out.extend(best.map(|(cmd, runs)| Found { cmd, step: Step::Rest, share: 0.0, runs, yours: None, forms: vec![] }));
        }
        out
    }

    // -------------------------------------------------------------- the list
    /// Every "after this, suggest that" with its count, for people to see and change.
    pub fn table(&self) -> Vec<Value> {
        let mut seen: Vec<_> = self.after.iter().filter(|(_, k)| k.uses.n > 1).map(|(id, k)| (*id, k.uses.n, k.example.clone())).collect();
        seen.sort_by(|a, b| b.1.cmp(&a.1).then(a.2.cmp(&b.2)));
        // "git sttaus", then "git status": worth suggesting, but not a habit to show.
        let often = |k: &str| self.kinds.find(k).and_then(|k| self.after.get(&k)).map_or(0, |k| k.uses.n);
        let typo = |id: u32, n: u32, rows: &[Row]| {
            let next = rows.first().map_or(String::new(), |r| kind(&r.cmd));
            slip(self.kinds.text(id), &next) && n <= 5 && often(&next) >= 10 * n
        };
        let given = |when: &str| (0, 0, when.to_owned());
        let all = self.set.iter().filter(|x| self.usable(&x.then)).map(|x| given(&x.when)).chain(seen).chain(self.common.iter().map(|f| given(&f.when)));
        let mut had: HashSet<(String, String)> = HashSet::new();
        let mut out = vec![];
        for (id, n, when) in all {
            let prev = if id == 0 { links::example(&when) } else { when.clone() };
            let ch = self.changes(&prev);
            let mut rows = self.after_kind(&prev);
            for cmd in ch.set.keys().filter(|c| !rows.iter().any(|r| r.cmd == **c)).cloned().collect::<Vec<_>>() {
                rows.push(Row { cmd, count: 0.0, from: None });
            }
            let learned: HashMap<String, f64> = rows.iter().map(|r| (r.cmd.clone(), r.count)).collect();
            rows.iter_mut().for_each(|r| r.count = ch.count(&r.cmd, r.count));
            rows.retain(|r| !ch.gone(&r.cmd) && (r.count >= TWICE || r.from.is_some() || ch.set.contains_key(&r.cmd)));
            rows.sort_by(|a, b| b.count.total_cmp(&a.count).then(a.cmd.cmp(&b.cmd)));
            rows.truncate(ROWS);
            if id > 0 && typo(id, n, &rows) {
                continue;
            }
            let row = |when: String, then: String, kind: &str, id: Option<i64>, count: f64| {
                let v = json!({"when": when, "then": then, "kind": kind, "id": id, "count": (count.round() as i64).max(1)});
                (when, then, v)
            };
            let mut options: Vec<(String, String, Value)> = rows
                .iter()
                .flat_map(|r| {
                    let ran = learned[&r.cmd];
                    let kind = |i: usize| if ran - self.common[i].uses >= 0.5 { "learned" } else { "common" };
                    let mut forms = self.forms(Some(&prev), &r.cmd, ran);
                    // Those everyone has are only listed after what they usually follow.
                    forms.retain(|f| f.yours.is_some() || r.from.is_some());
                    if !forms.is_empty() {
                        let mut out: Vec<_> = forms.into_iter().map(|f| row(f.when, f.then, if f.yours.is_some() { "yours" } else { kind(r.from.unwrap_or(0)) }, f.yours, f.count)).collect();
                        if r.from.is_none() && ran >= TWICE {
                            let (when, then) = links::generalize(&prev, &r.cmd);
                            out.push(row(when, then, "learned", None, ran));
                        }
                        return out;
                    }
                    let mine = ch.set.get(&r.cmd).and_then(|s| self.set.iter().find(|x| x.id == s.1));
                    let (when, then) = match (mine, r.from) {
                        (Some(x), _) => (x.when.clone(), x.then.clone()),
                        (_, Some(i)) => (self.common[i].when.clone(), self.common[i].then.clone()),
                        _ => links::generalize(&prev, &r.cmd),
                    };
                    let from = if mine.is_some() { "yours" } else { r.from.map_or("learned", kind) };
                    vec![row(when, then, from, mine.map(|x| x.id), r.count)]
                })
                .collect();
            options.sort_by_key(|o| -o.2["count"].as_i64().unwrap_or(0));
            if options.iter().all(|(w, t, _)| had.contains(&(w.clone(), t.clone()))) {
                continue;
            }
            let title = if id == 0 { when } else { options[0].0.clone() };
            had.extend(options.iter().map(|(w, t, _)| (w.clone(), t.clone())));
            out.push(json!({"when": title, "options": options.into_iter().map(|o| o.2).collect::<Vec<_>>()}));
        }
        out
    }
}

/// Would `{a}` be "." in what this suggests?
fn dots(x: &Link, prev: &str) -> bool {
    let env = links::matches(&x.when, prev, false).unwrap_or_default();
    links::variables(&x.then).iter().any(|v| env.get(*v).is_some_and(|e| e.0.chars().all(|c| c == '.')))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn link(id: i64, when: &str, then: &str, count: i64, ts: f64) -> Link {
        Link { id, when: when.into(), then: then.into(), count, ts }
    }
    fn common(when: &str, then: &str, uses: f64) -> Follow {
        Follow { when: when.into(), then: then.into(), uses }
    }
    /// Run these in one tab, in this folder.
    fn run(t: &mut Tree, folder: &str, cmds: &[&str]) {
        for i in 0..cmds.len() {
            t.learn(&cmds[i.saturating_sub(3)..i], Some(folder), cmds[i], 10.0);
        }
    }
    fn again(t: &mut Tree, n: usize, folder: &str, cmds: &[&str]) {
        (0..n).for_each(|_| run(t, folder, cmds));
    }
    fn first(t: &mut Tree, folder: &str, before: &[&str], typed: &str) -> (String, Step) {
        t.rank(before, Some(folder), typed).first().map_or((String::new(), Step::Rest), |f| (f.cmd.clone(), f.step))
    }
    fn top(t: &mut Tree, folder: &str, before: &[&str], typed: &str) -> String {
        first(t, folder, before, typed).0
    }

    #[test]
    fn looks_further_back_first() {
        let mut t = Tree::default();
        again(&mut t, 4, "/w", &["git add .", "git status", "git commit -m 'one'"]);
        again(&mut t, 9, "/w", &["ls", "git status", "git diff"]);
        assert_eq!(first(&mut t, "/w", &["git status"], "g"), ("git diff".into(), Step::Last));
        // By kind, so another file is the same. And whatever the message was.
        assert_eq!(first(&mut t, "/w", &["git add b.py", "git status"], "g"), ("git commit -m \"".into(), Step::Last2));
        again(&mut t, 4, "/w", &["make", "git add .", "git status", "git log"]);
        assert_eq!(first(&mut t, "/w", &["make", "git add c", "git status"], "g"), ("git log".into(), Step::Last3));
        assert_eq!(first(&mut t, "/w", &["pwd"], "git l"), ("git log".into(), Step::Recent));
    }

    #[test]
    fn a_folder_with_a_habit_counts_three_times() {
        let mut t = Tree::default();
        again(&mut t, 11, "/a", &["make", "git push"]);
        run(&mut t, "/b", &["make", "git pull"]);
        assert_eq!(top(&mut t, "/b", &["make"], "g"), "git push"); // once here says nothing
        again(&mut t, 5, "/b", &["make", "git pull"]);
        assert_eq!(top(&mut t, "/b", &["make"], "g"), "git pull"); // 6 here against 11 elsewhere
        assert_eq!(top(&mut t, "/a", &["make"], "g"), "git push"); // and nowhere else
        assert_eq!(top(&mut t, "/c", &["make"], "g"), "git push");
    }

    #[test]
    fn there_is_always_a_top_one() {
        let mut t = Tree::default();
        for c in ["git diff", "git log", "git stash", "git diff"] {
            again(&mut t, 2, "/w", &["ls", c]);
        }
        assert_eq!(first(&mut t, "/w", &["ls"], "g"), ("git diff".into(), Step::Last)); // half of them, so not clear
        assert_eq!(top(&mut t, "/w", &[], "qqq"), "");
        assert_eq!(t.rank(&["ls"], Some("/w"), "g").iter().map(|f| f.share).sum::<f64>().round(), 1.0);
    }

    #[test]
    fn names_carry_over() {
        let mut t = Tree::new(vec![common("mkdir {d}", "cd {d}", 1.7), common("git clone https://{h}/{u}/{r}.git", "cd {r}", 1.6), common("git clone https://{h}/{u}/{r}", "cd {r}", 1.6)], vec![], vec![]);
        assert_eq!(first(&mut t, "/w", &["mkdir photos"], "c"), ("cd photos".into(), Step::Kind));
        assert_eq!(top(&mut t, "/w", &["git clone https://x.io/me/app.git"], "cd a"), "cd app");
        assert_eq!(t.after_kind("git clone https://x.io/me/app.git").len(), 1); // not app.git too
        for d in ["aa", "bb", "cc"] {
            run(&mut t, "/w", &[&format!("tar -xzf {d}.tar.gz"), &format!("cat {d}/README")]);
            run(&mut t, "/w", &[&format!("cp {d} x{d}"), &format!("diff {d} x{d}")]);
        }
        assert_eq!(top(&mut t, "/w", &["cp one two"], "d"), "diff one two");
        again(&mut t, 3, "/w", &["mkdir zz", "ls"]); // a habit passes what's common
        assert_eq!(top(&mut t, "/w", &["mkdir photos"], ""), "ls");
    }

    #[test]
    fn once_is_only_a_start() {
        let mut t = Tree::default();
        run(&mut t, "/w", &["zz run dev", "ls", "zz run release", "ls", "yy --all"]);
        assert_eq!(top(&mut t, "/w", &[], "z"), "zz run");
        assert_eq!(top(&mut t, "/w", &[], "zz run d"), "zz run dev"); // nothing else fits
        assert_eq!(top(&mut t, "/w", &[], "yy"), "yy --all"); // "y" is also yarn, where that is installed
        run(&mut t, "/w", &["zz run dev"]);
        assert_eq!(top(&mut t, "/w", &[], "z"), "zz run dev");
        // Risky ones say nothing the first time.
        run(&mut t, "/w", &["rm -rf zzz", "kill 12"]);
        assert!(top(&mut t, "/w", &[], "rm -rf z").is_empty() && top(&mut t, "/w", &[], "kill 1").is_empty());
        run(&mut t, "/w", &["rm -rf zzz"]);
        assert_eq!(top(&mut t, "/w", &[], "rm -rf z"), "rm -rf zzz");
    }

    #[test]
    fn counts_fade_and_branches_are_dropped() {
        let mut t = Tree::default();
        again(&mut t, 30, "/w", &["ls", "make old"]);
        again(&mut t, 60, "/w", &["ls", "make new"]);
        assert_eq!(top(&mut t, "/w", &["ls"], "m"), "make new");
        let mut u = Uses::default();
        u.add(1, 50.0, 1);
        (0..50).for_each(|n| u.add(2, 50.0, n));
        assert!((u.get(1, 50.0) - 0.5).abs() < 1e-9);
        let mut t = Tree::default();
        for n in 0..3 * KEEP {
            t.learn(&[&format!("echo {n}")], None, "ls", 1.0);
        }
        assert!(t.branches.len() <= KEEP as usize + 1 && t.after.len() == 1, "{}", t.branches.len());
    }

    #[test]
    fn what_the_person_set() {
        let mut t = Tree::new(vec![], vec![link(1, "make", "git push", 20, 0.0), link(2, "git add {f}", "git commit -m \"Add {f}\"", 90, 0.0)], vec![]);
        again(&mut t, 9, "/w", &["make", "git pull"]);
        assert_eq!(top(&mut t, "/w", &["make"], "g"), "git push");
        let found = &t.rank(&["git add a.py"], Some("/w"), "g")[0];
        let own = |f: &Found, prev: &str| f.forms.iter().filter(|x| links::writer(&x.then).is_none()).filter_map(|x| x.fill(Some(prev), "")).collect::<Vec<_>>();
        assert!(own(found, "git add a.py") == ["git commit -m \"Add a.py\""] && found.yours == Some(2));
        assert!(own(&t.rank(&["git add ."], Some("/w"), "g")[0], "git add .").is_empty()); // "Add ." says nothing
        t.change(vec![link(1, "make", "git push", 1, 0.0)]);
        assert_eq!(top(&mut t, "/w", &["make"], "g"), "git pull");
    }

    #[test]
    fn a_commit_has_messages_by_the_ai_and_from_the_files() {
        let (ai, files) = (starters::MESSAGES[0].then.as_str(), starters::MESSAGES[1].then.as_str());
        assert!(starters::MESSAGES.len() == 2 && links::by_ai(ai) && !links::by_ai(files));
        let own = "git commit -m \"Add {f}\"";
        let make = |ai: bool, set: Vec<Link>, gone: Vec<Link>| {
            let mut t = Tree { ai, ..Tree::new(starters::MESSAGES.clone(), set, gone) };
            again(&mut t, 3, "/w", &["git add x", "git commit -m 'one'"]);
            t
        };
        let gone = |then: &str| link(0, "git add ...", then, 0, 50.0);
        // How it's offered, and how it's listed.
        let forms = |t: &mut Tree, prev: &str| -> Vec<String> { t.rank(&[prev], Some("/w"), "git c").first().map_or(vec![], |f| f.forms.iter().map(|f| f.then.clone()).collect()) };
        let listed = |t: &Tree| -> Vec<String> { t.table().iter().flat_map(|g| g["options"].as_array().unwrap().clone()).map(|o| o["then"].as_str().unwrap().to_owned()).collect() };
        for (on, set, removed, want) in [
            (true, vec![], vec![], vec![ai, files]),
            (false, vec![], vec![], vec![files]), // not while it's off
            (true, vec![], vec![gone(ai)], vec![files]),
            (true, vec![], vec![gone(files)], vec![ai]),
            (true, vec![link(1, "git add {f}", own, 90, 0.0)], vec![], vec![own, ai, files]),
            (true, vec![link(1, "git add ...", files, 90, 0.0)], vec![], vec![files, ai]),
            (true, vec![link(1, "git add ...", ai, 1, 0.0)], vec![], vec![files, ai]),
            (false, vec![link(1, "git add {f}", "git commit -m \"{f}: {ai: why}\"", 90, 0.0)], vec![], vec![files]),
        ] {
            let mut t = make(on, set, removed);
            assert_eq!(forms(&mut t, "git add a"), want);
            assert_eq!(listed(&t), want);
        }
        // Your own typing doesn't bring one back, and without any the commit is gone.
        let mut t = make(true, vec![], vec![gone(ai)]);
        (0..5).for_each(|_| t.learn(&["git add x"], None, "git commit -m 'two'", 60.0));
        assert_eq!(forms(&mut t, "git add a"), [files]);
        for (on, removed) in [(true, vec![gone(ai), gone(files)]), (false, vec![gone(files)])] {
            assert!(make(on, vec![], removed).rank(&["git add a"], Some("/w"), "git c").iter().all(|f| f.cmd != "git commit -m \""));
        }
        // The AI only sees what's staged.
        let mut t = make(true, vec![], vec![]);
        again(&mut t, 9, "/w", &["ls", "git commit -am 'x'"]);
        assert_eq!(forms(&mut t, "ls"), [files]);
    }

    #[test]
    fn removed_ones_are_gone_until_run_twice() {
        let make = |gone: Vec<Link>| {
            let mut t = Tree::new(vec![common("mkdir {d}", "cd {d}", 1.7)], vec![], gone);
            again(&mut t, 4, "/w", &["mkdir aa", "cd aa"]);
            again(&mut t, 3, "/w", &["mkdir aa", "ls"]);
            t
        };
        let shows = |t: &mut Tree, typed: &str| top(t, "/w", &["mkdir new"], typed);
        let after = |t: &mut Tree, d: &str| t.learn(&[&format!("mkdir {d}")], Some("/w"), &format!("cd {d}"), 60.0);
        assert_eq!(shows(&mut make(vec![]), ""), "cd new");
        let mut t = make(vec![link(0, "mkdir {a}", "cd {a}", 0, 50.0)]);
        assert_eq!((shows(&mut t, ""), shows(&mut t, "cd n")), ("ls".into(), "".into()));
        after(&mut t, "x1");
        assert_eq!(shows(&mut t, "cd n"), "");
        after(&mut t, "x2");
        assert_eq!(shows(&mut t, "cd n"), "cd new");
        assert_eq!(shows(&mut t, ""), "ls"); // from the start, not with its old count
        let mut t = make(vec![link(0, "mkdir ...", "", 0, 50.0)]);
        assert!(shows(&mut t, "").is_empty() && t.table().is_empty());
    }

    #[test]
    fn the_list() {
        let mut t = Tree::new(vec![common("mkdir {d}", "cd {d}", 1.7), common("git init", "git add .", 0.9)], vec![link(4, "make", "make test", 7, 0.0)], vec![]);
        again(&mut t, 30, "/w", &["git status", "git diff"]);
        again(&mut t, 2, "/w", &["git sttaus", "git status"]);
        for d in ["aa", "bb", "cc"] {
            run(&mut t, "/w", &[&format!("mkdir {d}"), &format!("cd {d}")]);
        }
        again(&mut t, 3, "/w", &["git clone https://x.io/me/app.git", "cd app"]);
        let list = t.table();
        let when: Vec<_> = list.iter().map(|g| g["when"].as_str().unwrap()).collect();
        assert_eq!(when, ["make", "git status", "git clone https://x.io/me/{a}.git", "mkdir {d}", "git init"]); // no typos
        let of = |i: usize| &list[i]["options"][0];
        assert!(of(0)["kind"] == "yours" && of(0)["id"] == 4 && of(0)["count"] == 7);
        assert!(of(3)["then"] == "cd {d}" && of(3)["kind"] == "learned" && of(3)["count"] == 5);
        assert!(of(2)["then"] == "cd {a}" && of(4)["kind"] == "common" && of(4)["count"] == 1);
        // What it says is what can be removed.
        for g in &list[1..] {
            let (w, th) = (g["options"][0]["when"].as_str().unwrap(), g["options"][0]["then"].as_str().unwrap());
            t.removed = vec![link(0, w, th, 0, 50.0)];
            assert!(!t.table().iter().flat_map(|g| g["options"].as_array().unwrap()).any(|o| o["when"] == w && o["then"] == th), "{w}");
        }
    }

    #[test]
    fn only_what_is_here() {
        let d = crate::testing::Dir::new();
        let w = d.path().to_str().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts": {"dev": "x"}}"#).unwrap();
        let mut t = Tree { here: Some(Here::default()), ..Tree::new(vec![common("mkdir {d}", "cd {d}", 1.7)], vec![], vec![]) };
        again(&mut t, 5, "/a", &["npm run other", "base64 -i one.p12", "base64 -i two.p12"]);
        again(&mut t, 2, "/a", &["npm run dev", "cd nowhere"]);
        assert_eq!(top(&mut t, w, &[], "npm r"), "npm run dev");
        assert_eq!(top(&mut t, w, &[], "bas"), "base64 -i");
        assert_eq!(top(&mut t, w, &[], "cd n"), "");
        assert_eq!(top(&mut t, w, &["mkdir new"], "cd n"), "cd new"); // it's about to be there
        std::fs::write(d.path().join("two.p12"), "").unwrap();
        run(&mut t, "/a", &["ls"]);
        assert_eq!(top(&mut t, w, &[], "bas"), "base64 -i two.p12");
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
