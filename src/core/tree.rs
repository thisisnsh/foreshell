//! Interpolated command histories. Each more specific context borrows probability
//! from the broader distribution, so a rare sequence can't erase a strong habit.
//! Counts decay on use. Session, feedback and working state adjust the final odds.
use crate::links::{self, Link};
use crate::starters::{self, Follow};
use crate::store::is_usable;
use crate::{sources::cache::Here, providers, shellparse as sp, templates};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Bound;

/// A use in the folder you're in counts as this many, once there were two of them.
const HERE: f64 = 3.0;
/// About twice lately. Once could be chance.
const TWICE: f64 = 1.5;
/// Two imported observations of a shared argument, allowing for decay.
const REUSED: f64 = 1.45;
/// Evidence a sparse sequence borrows from its parent.
const PRIOR: f64 = 4.0;
pub const LIMIT: usize = 40;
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
        self.weighted(id, half, at, 1.0);
    }
    fn weighted(&mut self, id: u32, half: f64, at: u32, weight: f64) {
        self.n += 1;
        self.at = at;
        let n = self.n;
        let u = self.of.entry(id).or_insert((0.0, n));
        *u = (u.0 * fade(n - u.1, half) + weight, n);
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
    Outcome,
    Project,
    Feedback,
    /// A name that's there, like a file or a branch
    Here,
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
            Step::Outcome => "how the last command ended",
            Step::Project => "what you use in this project",
            Step::Feedback => "your corrections",
            Step::Here => "it's there",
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
    priority: HashMap<String, usize>,
    taught: HashSet<String>,
    set: HashMap<String, (f64, i64)>, // count and id
    more: HashSet<String>, // of those, commits that have messages with a learned count too
    again: HashMap<String, u32>, // removed ones: how often they ran since
    all: bool, // everything was removed
}

impl Changes {
    fn count(&self, cmd: &str, learned: f64) -> f64 {
        match (self.set.get(cmd), self.again.get(cmd)) {
            (Some(s), _) if self.taught.contains(cmd) => s.0 + learned,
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
    pattern: Option<u32>, // the actual learned slots for display and export
    bound: f64, // observations that reused an operand, excluding starter weights
}

struct Prepared {
    before: Vec<String>,
    ai: bool,
    changes: Changes,
    follows: HashMap<String, Row>,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Signals {
    pub exit: Option<i64>,
    pub staged: Option<bool>,
    pub ahead: bool,
    pub behind: bool,
    pub dirty: bool,
}

struct Warm {
    before: Vec<String>,
    folder: String,
    signals: Signals,
    ai: bool,
    at: std::time::Instant,
    found: Vec<Found>,
}

#[derive(Default)]
pub struct Tree {
    outcomes: HashMap<(u32, bool), Uses>,
    // Last explicit preferences by previous command kind, with a short half-life.
    feedback: HashMap<u32, HashMap<String, (f64, u32)>>,
    scopes: HashMap<String, [Option<String>; 2]>,
    projects: HashMap<String, Uses>,
    warm: HashMap<String, Warm>,
    prefix: String,
    matching: Vec<u32>,
    prepared: Option<Prepared>,
    fresh: HashMap<u32, usize>, // only recall literal destinations once typing the name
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

/// Keep positions and fixed arguments when binding values from this command.
fn kind(cmd: &str) -> String {
    templates::shape(cmd, &sp::lex(cmd)).map_or_else(|| action(cmd), |s| s.when)
}

/// Older commands only supply context. Both `git add .` and `git add src` are staging.
fn action(cmd: &str) -> String {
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
        self.prefix.clear();
        self.prepared = None;
        self.warm.clear();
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
    #[cfg(test)]
    pub fn learn(&mut self, before: &[&str], folder: Option<&str>, cmd: &str, ts: f64) {
        self.observe(before, folder, cmd, ts, None, true);
    }

    pub fn observe(&mut self, before: &[&str], folder: Option<&str>, cmd: &str, ts: f64, exit: Option<i64>, live: bool) {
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
        let n = self.n;
        // Learn the invocation, while the session provider supplies volatile IDs.
        let cmd=crate::commands::sessions::literal(&cmd).map(|(prefix,_)|prefix.to_owned()).unwrap_or(cmd);
        let raw = self.record(&cmd);
        let tokens = sp::lex(&cmd);
        let id = if let Some(start) = templates::shape(&cmd, &tokens).and_then(|s| s.start(&cmd, &tokens)) {
            self.fresh.insert(raw, start.len() + 1);
            self.record(start)
        } else { raw };
        self.prefix.clear();
        self.prepared = None;
        self.warm.clear();
        if let Some(f) = folder.filter(|_| self.here.is_some()) {
            let roots = self.scopes.entry(f.to_owned()).or_insert_with(|| crate::sources::cache::roots(f));
            for root in roots.iter().flatten().collect::<HashSet<_>>() {
                self.projects.entry(root.clone()).or_default().add(id, HALF, n);
            }
        }
        // Imported sessions can interleave multiple tabs. Preserve their vocabulary.
        let weight = if live { 1.0 } else { 0.75 };
        let folder = folder.map(|f| self.folders.id(f));
        let before: Vec<String> = before.iter().map(|c| sp::bare(c)).collect();
        let last = before.last().map_or(0, |c| self.cmds.id(c));
        if self.runs.len() < last as usize {
            self.know(before.last().unwrap()); // it ran, but it isn't something to suggest
        }
        let mut bridged = false;
        if let Some(prev) = before.last() {
            // Prefer the immediate predecessor. Look past a brief inspection
            // only when the follow-up actually reused the earlier operand.
            let mut pattern = sp::abstracted(&cmd, prev);
            let mut source = prev.as_str();
            if !pattern.contains(sp::SLOT) {
                if let Some(earlier) = templates::recent(&before) {
                    let alternative = sp::abstracted(&cmd, earlier);
                    if alternative.contains(sp::SLOT) && !self.risky[raw as usize - 1] {
                        pattern = alternative;
                        source = earlier;
                        bridged = true;
                    }
                }
            }
            let kind = self.kinds.id(&kind(source));
            // Success/failure should never cast a second vote for a stale path.
            if let Some(exit) = exit.filter(|_| !pattern.contains(sp::SLOT)) {
                self.outcomes.entry((kind, exit == 0)).or_default().add(id, HALF, n);
            }
            let pattern = self.patterns.id(&pattern);
            let k = self.after.entry(kind).or_default();
            k.uses.weighted(pattern, HALF, n, weight);
            k.example = source.to_owned();
            for (i, _) in self.removed.iter().enumerate().filter(|(_, x)| ts > x.ts && applies(x, source)) {
                *self.again.entry((i, pattern)).or_default() += 1;
            }
        }
        // A name carried across an inspection belongs to the earlier
        // command. Don't teach a literal shortcut after every subsequent ls.
        if !bridged {
            let kinds: Vec<u32> = before.iter().rev().skip(1).take(2).map(|c| self.kinds.id(&action(c))).collect();
            for depth in 0..=kinds.len() {
                let mut b = Branch { last, before: [0; 2], folder: 0 };
                b.before[..depth].copy_from_slice(&kinds[..depth]);
                for folder in [Some(0), folder].into_iter().flatten() {
                    self.branches.entry(Branch { folder, ..b }).or_default().weighted(id, HALF, n, weight);
                }
            }
        }
        self.recent.add(id, RECENT.0, n);
        self.habit.add(id, HABIT, n);
        if let Some(f) = folder {
            self.in_folder.entry(f).or_default().add(id, HALF, n);
        }
        if n % KEEP == 0 {
            let stays = |u: &Uses| u.n > 1 || n - u.at < KEEP;
            self.feedback.retain(|_, by_cmd| {
                by_cmd.retain(|_, (_, at)| n - *at < KEEP);
                !by_cmd.is_empty()
            });
            self.outcomes.retain(|_, u| stays(u));
            self.branches.retain(|_, u| stays(u));
            self.after.retain(|_, k| stays(&k.uses));
            for u in self.branches.values_mut().chain(self.outcomes.values_mut()).chain(self.after.values_mut().map(|k| &mut k.uses)) {
                let now = u.n;
                u.of.retain(|_, x| x.0 * fade(now - x.1, HALF) > 0.05);
            }
        }
        if let Some(h) = &mut self.here {
            h.forget();
        }
    }

    fn record(&mut self, cmd: &str) -> u32 {
        let id = self.cmds.id(cmd);
        if self.runs.len() < id as usize { self.know(cmd); }
        let runs = &mut self.runs[id as usize - 1];
        if *runs == 0 { self.sorted.insert(cmd.to_owned(), id); }
        *runs += 1;
        id
    }

    fn know(&mut self, cmd: &str) {
        self.runs.push(0);
        self.risky.push(providers::is_destructive(cmd));
    }

    pub fn feedback(&mut self, prev: Option<&str>, cmd: &str, amount: f64) {
        let k = prev.map_or(0, |p| self.kinds.id(&kind(&sp::bare(p))));
        if !is_usable(cmd) { return; }
        self.warm.clear();
        let mut key = sp::bare(cmd);
        if let Some(p) = prev {
            let pattern = sp::abstracted(&key, &sp::bare(p));
            if pattern.contains(sp::SLOT) { key = pattern; }
        }
        let value = self.feedback.entry(k).or_default().entry(key).or_insert((0.0, self.n));
        *value = ((value.0 * fade(self.n - value.1, 40.0) + amount).clamp(-2.5, 2.5), self.n);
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
                let bound = if self.patterns.text(id).contains(sp::SLOT) { count } else { 0.0 };
                match rows.iter_mut().find(|r| r.cmd == cmd) {
                    Some(r) => {
                        if bound > 0.0 { r.pattern = Some(id); }
                        r.count += count;
                        r.bound += bound;
                    }
                    None => rows.push(Row { cmd, count, from: None, pattern: Some(id), bound }),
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
                None => rows.push(Row { cmd, count, from: Some(i), pattern: None, bound: 0.0 }),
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
            templates::suitable(&cmd).then(|| (i, sp::bare(&cmd)))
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
        let preferred = |f: &Form| f.yours.and_then(|id| self.set.iter().find(|x| x.id == id && x.preferred)).map(|x| x.when.len());
        out.sort_by(|a, b| preferred(b).cmp(&preferred(a)).then(b.count.total_cmp(&a.count)));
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
            if x.preferred { c.priority.insert(bare.clone(), x.when.len()); }
            if x.origin == links::Origin::Taught { c.taught.insert(bare.clone()); }
            if x.origin == links::Origin::Pin { c.more.insert(bare.clone()); }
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

    pub fn apply_preferences(&self, previous: Option<&str>, lines: &mut Vec<String>) {
        if let Some(prev) = previous {
            let rules = self.changes(prev);
            lines.retain(|line| !rules.gone(line));
            lines.sort_by_key(|line| std::cmp::Reverse(rules.priority.get(line).copied()));
        }
    }

    /// Everything that fits, the one to suggest first.
    #[cfg(test)]
    pub fn rank(&mut self, before: &[&str], folder: Option<&str>, typed: &str) -> Vec<Found> {
        self.predict(before, folder, typed, Signals::default())
    }

    /// The next few likely initials, for idle-time work after each prompt.
    pub fn initials(&self, prev: &str) -> Vec<String> {
        let mut scores = BTreeMap::<char, f64>::new();
        for r in self.after_kind(prev) {
            if let Some(c) = r.cmd.chars().next() { *scores.entry(c).or_default() += r.count; }
        }
        let mut choices: Vec<_> = scores.into_iter().collect();
        choices.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut out: Vec<_> = choices.into_iter().take(3).map(|x| x.0.to_string()).collect();
        for c in prev.chars().take(1).chain(['g', 'c']) {
            if out.len() < 3 && !out.contains(&c.to_string()) { out.push(c.to_string()); }
        }
        out
    }

    pub fn predict(&mut self, before: &[&str], folder: Option<&str>, typed: &str, signals: Signals) -> Vec<Found> {
        let cwd = folder.unwrap_or("");
        if let Some(w) = self.warm.get(typed) {
            if w.signals == signals && w.folder == cwd && w.before == before && w.ai == self.ai && w.at.elapsed().as_millis() < 1500 {
                return w.found.clone();
            }
        }
        let found = self.score(before, folder, typed, signals);
        if self.here.as_ref().is_some_and(Here::needs_checks) { return vec![]; }
        if self.here.is_some() && typed.len() == 1 {
            if self.warm.len() >= 8 { self.warm.clear(); }
            self.warm.insert(typed.to_owned(), Warm {
                before: before.iter().map(|c| c.to_string()).collect(), folder: cwd.to_owned(),
                signals, ai: self.ai, at: std::time::Instant::now(), found: found.clone(),
            });
        }
        found
    }

    fn score(&mut self, before: &[&str], folder: Option<&str>, typed: &str, signals: Signals) -> Vec<Found> {
        struct Item {
            cmd: String,
            id: Option<u32>,
            runs: u32,
            common: Option<usize>, // its place in that list
            count: [f64; 6],
            score: f64,
            step: Step,
        }
        let before: Vec<String> = before.iter().map(|c| sp::bare(c)).collect();
        let prev = before.last().map(String::as_str);
        if !self.prepared.as_ref().is_some_and(|p| p.before == before && p.ai == self.ai) {
            let changes = prev.map_or_else(Changes::default, |p| self.changes(p));
            let mut follows: HashMap<_, _> = prev.map_or_else(Vec::new, |p| self.after_kind(p))
                .into_iter().filter(|r| r.bound == 0.0 || templates::suitable(&r.cmd)).map(|r| (r.cmd.clone(), r)).collect();
            if let Some(earlier) = templates::recent(&before) {
                let past = self.changes(earlier);
                for mut r in self.after_kind(earlier) {
                    if r.bound == 0.0 || !templates::suitable(&r.cmd) || past.gone(&r.cmd) || providers::is_destructive(&r.cmd) { continue; }
                    r.count = past.count(&r.cmd, r.bound) * 0.75;
                    follows.entry(r.cmd.clone()).or_insert(r);
                }
            }
            self.prepared = Some(Prepared { before: before.clone(), ai: self.ai, changes, follows });
        }
        let Prepared { changes: ch, follows, .. } = self.prepared.as_ref().unwrap();
        let roots = if let Some(f) = folder.filter(|_| self.here.is_some()) {
            self.scopes.entry(f.to_owned()).or_insert_with(|| crate::sources::cache::roots(f)).clone()
        } else { [None, None] };

        // 1. What fits
        let open = sp::bare(typed); // the message has been started
        let commit = (sp::head(typed) == "git commit" && open.ends_with('"')).then_some(open.as_str());
        let fits = |c: &str| (c.starts_with(typed) && c != typed) || Some(c) == commit;
        let from = commit.unwrap_or(typed);
        let mut items: Vec<Item> = vec![];
        let mut have: HashSet<String> = HashSet::new();
        // As typing continues narrow the last range by ID. Backspace, changing
        // tabs or a newly learned command can always fall back to the full index.
        if !self.prefix.is_empty() && from.starts_with(&self.prefix) {
            self.matching.retain(|id| self.cmds.text(*id).starts_with(from));
        } else {
            self.matching.clear();
            self.matching.extend(self.sorted.range::<str, _>((Bound::Included(from), Bound::Unbounded))
                .take_while(|c| c.0.starts_with(from)).map(|(_, id)| *id));
        }
        self.prefix.clear();
        self.prefix.push_str(from);
        for id in &self.matching {
            let cmd = self.cmds.text(*id);
            if !fits(cmd) || self.fresh.get(id).is_some_and(|start| typed.len() <= *start) { continue; }
            have.insert(cmd.to_owned());
            items.push(Item { cmd: cmd.to_owned(), id: Some(*id), runs: self.runs[*id as usize - 1], common: None, score: 0.0, step: Step::Rest, count: [0.0; 6] });
        }
        // Names that are there can be entirely new to the history: files, branches, scripts.
        // `cd web/` and `cd web` are the same, and the way it's in the history stays.
        let mut there: HashMap<String, usize> = HashMap::new();
        if let (Some(h), Some(f)) = (&mut self.here, folder) {
            for (i, cmd) in h.completions(f, typed).into_iter().enumerate() {
                let other = cmd.strip_suffix('/').map_or_else(|| format!("{cmd}/"), str::to_owned);
                there.insert(if have.contains(&other) && !have.contains(&cmd) { other } else { cmd }, i);
            }
        }
        for cmd in follows.keys().chain(ch.set.keys()).chain(there.keys()).filter(|c| fits(c)) {
            if have.insert(cmd.clone()) {
                items.push(Item { cmd: cmd.clone(), id: None, runs: 0, common: None, score: 0.0, step: Step::Rest, count: [0.0; 6] });
            }
        }
        if !typed.is_empty() {
            for (i, cmd) in starters::BARE.iter().enumerate().filter(|(_, c)| fits(c) && starters::runnable(c)) {
                match items.iter_mut().find(|x| x.cmd == *cmd) {
                    Some(x) => x.common = Some(i),
                    None => items.push(Item { cmd: cmd.clone(), id: None, runs: 0, common: Some(i), score: 0.0, step: Step::Rest, count: [0.0; 6] }),
                }
            }
        }
        let failed = signals.exit.is_some_and(|e| e != 0);
        items.retain(|x| {
            if ch.gone(&x.cmd) { return false; }
            // Signal zero only probes whether a process exists.
            if let Some(pid)=x.cmd.strip_prefix("kill -0 ") {
                return pid.parse::<u32>().is_ok_and(|p|p>1) && there.contains_key(&x.cmd)
            }
            if x.runs >= 2 || ch.set.contains_key(&x.cmd) { return true; }
            let risky = x.id.map_or_else(|| providers::is_destructive(&x.cmd), |id| self.risky[id as usize - 1]);
            if !risky { return true; }
            if failed || !follows.get(&x.cmd).is_some_and(|r| r.bound >= REUSED) { return false; }
            let Some((path, dir)) = prev.and_then(|p| templates::removal(p, &x.cmd, typed)) else { return false; };
            self.here.as_mut().is_some_and(|h| h.removable(folder.unwrap_or_default(), path, dir))
        });

        // 2. What works here
        let mut starts: BTreeMap<String, u32> = BTreeMap::new();
        if let (Some(h), Some(folder)) = (&mut self.here, folder) {
            items.retain(|x| {
                if !h.allows(&x.cmd,folder,typed) {return false;}
                if there.contains_key(&x.cmd) && !follows.contains_key(&x.cmd) {
                    return true;
                }
                if x.runs == 0 && x.common.is_some() && x.cmd.starts_with("make ") && !h.makes(folder, &x.cmd) {
                    return false;
                }
                if h.works(&x.cmd, folder) {
                    return true;
                }
                if let Some(start) = h.start(&x.cmd).filter(|s| s.starts_with(typed) && *s != typed) {
                    *starts.entry(start.to_owned()).or_default() += x.runs;
                }
                false
            });
        }

        if self.here.as_ref().is_some_and(Here::needs_checks) { return vec![]; }

        // 3. How often each one ran, at each step
        let folder = folder.and_then(|f| self.folders.find(f));
        let kinds: Vec<Option<u32>> = before.iter().rev().skip(1).take(2).map(|c| self.kinds.find(&action(c))).collect();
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
        let k = prev.map_or(Some(0), |p| self.kinds.find(&kind(p)));
        let outcome = k.zip(signals.exit).and_then(|(k, e)| self.outcomes.get(&(k, e == 0)));
        let project = roots[1].as_ref().and_then(|r| self.projects.get(r));
        let package = roots[0].as_ref().filter(|r| Some(*r) != roots[1].as_ref()).and_then(|r| self.projects.get(r));
        for x in &mut items {
            let get = |u: Option<&Uses>| x.id.and_then(|id| Some(u?.get(id, HALF))).unwrap_or(0.0);
            for (i, (all, here)) in branch.iter().enumerate() {
                let (all, here) = (get(*all), get(*here));
                let count = if here >= TWICE && ch.set.is_empty() { all + (HERE - 1.0) * here } else { all };
                x.count[2 - i] = if branch[i].0.is_some() && !ch.taught.contains(&x.cmd) {
                    ch.count(&x.cmd, count)
                } else { count };
            }
            let after = follows.get(&x.cmd).map_or(0.0, |r| r.count);
            x.count[3] = if prev.is_some() { ch.count(&x.cmd, after) } else { 0.0 };
            let lately = x.id.map_or(0.0, |id| self.recent.get(id, RECENT.0) * RECENT.1 + self.habit.get(id, HABIT));
            let here = get(mine);
            let local = get(project) + get(package) * 2.0;
            x.count[5] = if outcome.is_some() && !ch.taught.contains(&x.cmd) { ch.count(&x.cmd, get(outcome)) } else { get(outcome) };
            // Even a single recent command can break a tie. Use a weak prior for
            // unseen common commands in their published order.
            // Names that are there come in the order they have, after those used before.
            let place = there.get(&x.cmd);
            let name = place.map_or(0.0, |i| 0.16 / (1.0 + *i as f64)); // after the common ones: `code .`
            let common = x.common.map_or(0.0, |i| 0.25 / (1.0 + i as f64 * 0.015)).max(name);
            let session: f64 = before.iter().rev().enumerate().filter(|(_, c)| **c == x.cmd)
                .map(|(i, _)| 1.0 / (i + 1) as f64).sum();
            x.count[4] = match x.runs {
                0 => common.max(0.001),
                1 if place.is_some() => 0.3 + lately * 0.02,
                1 => common.max(lately * 0.02),
                _ => lately + local + if here >= TWICE { 10.0 * here } else { 0.0 } + session * 2.0,
            };
            if local > lately { x.step = Step::Project; }
            if place.is_some() && x.runs < 2 { x.step = Step::Here; }
        }

        // Blend normalized estimates, starting with recent usage. The contribution of
        // each context grows with evidence. Don't count identical nested samples twice.
        let mut totals = [0.0; 6];
        for x in &items {
            for (sum, n) in totals.iter_mut().zip(x.count) { *sum += n; }
        }
        let cold = !items.iter().any(|x| x.runs >= 2);
        // Seeing the same value on both sides is stronger evidence than
        // mere adjacency. Two imported observations weigh just under 1.5.
        let carried = items.iter().any(|x| follows.get(&x.cmd).is_some_and(|r| r.bound >= REUSED));
        let previous = prev.map(sp::head).unwrap_or_default();
        for x in &mut items {
            let mut p = x.count[4] / totals[4].max(1e-12);
            if x.step == Step::Rest && x.runs >= 2 { x.step = Step::Recent; }
            for (i, why, prior) in [
                (3, Step::Kind, if cold && !failed { 0.5 } else if carried && !failed { 1.0 } else { PRIOR }),
                (2, Step::Last, PRIOR), (1, Step::Last2, 6.0), (0, Step::Last3, 6.0),
                (5, Step::Outcome, if failed { 1.0 } else { 6.0 }),
            ] {
                let n = totals[i];
                if n == 0.0 || (i < 2 && (n - totals[i + 1]).abs() < 1e-9) { continue; }
                let support = if i < 3 { n.min(1.0) * n } else { n };
                // One observation still helps, but singletons in overlapping
                // contexts are usually the same event, not independent votes.
                let weak = n < 1.45 && !((cold || carried) && i == 3);
                let weight = support / (support + prior) * if weak { 0.15 } else { 1.0 };
                let fraction = x.count[i] / n;
                if fraction > 0.0 && (fraction >= p || (i == 2 && x.count[i] >= TWICE)) { x.step = why; }
                p += weight * (fraction - p);
            }
            let correction = k.and_then(|k| {
                let by_cmd = self.feedback.get(&k)?;
                let pattern = follows.get(&x.cmd).and_then(|r| r.pattern).map(|id| self.patterns.text(id));
                pattern.and_then(|p| by_cmd.get(p)).or_else(|| by_cmd.get(&x.cmd))
            });
            if let Some((bias, at)) = correction {
                let adjustment = bias * fade(self.n - *at, 40.0);
                p *= adjustment.exp();
                if adjustment > 0.4 { x.step = Step::Feedback; }
            }
            if !ch.set.contains_key(&x.cmd) {
                crate::commands::git::ranking::adjust(&x.cmd, &previous, signals, failed, &mut p);
                if failed && matches!(previous.as_str(), "mkdir" | "git clone") && x.cmd.starts_with("cd ") { p *= 0.1; }
                if x.id.is_some_and(|id| self.risky[id as usize - 1]) && typed.len() < 3 { p *= 0.1; }
            }
            if x.runs == 1 && !there.contains_key(&x.cmd) && x.count[3] < 1.4 && !ch.set.contains_key(&x.cmd) { p *= 0.1; }
            x.score = p;
        }
        let total = items.iter().map(|x| x.score).sum::<f64>().max(1e-12);
        let compare = |a: &Item, b: &Item| ch.priority.get(&b.cmd).cmp(&ch.priority.get(&a.cmd))
            .then_with(|| b.score.total_cmp(&a.score)).then_with(|| b.count[4].total_cmp(&a.count[4]))
            .then_with(|| a.cmd.cmp(&b.cmd));
        if items.len() > LIMIT {
            items.select_nth_unstable_by(LIMIT, compare);
            items.truncate(LIMIT);
        }
        items.sort_unstable_by(compare);
        let shown = |x: &Item| {
            let after = follows.get(&x.cmd).map_or(0.0, |r| r.count);
            Found { cmd: x.cmd.clone(), step: x.step, share: x.score / total, runs: x.runs,
                yours: ch.set.get(&x.cmd).map(|s| s.1), forms: self.forms(prev, &x.cmd, after.max(x.count[2])) }
        };
        let mut out: Vec<Found> = items.iter().map(shown).collect();

        // 5. What ran once says little: only its start, if that's used more, or a common one
        let once = items.first().filter(|x| x.runs == 1 && x.common.is_none() && !there.contains_key(&x.cmd) && !ch.set.contains_key(&x.cmd) && x.count[3] < TWICE && x.count[2] < TWICE).map(|x| x.cmd.clone());
        if let Some(cmd) = once {
            let used = |start: &str| {
                let same = |c: &str| c.strip_prefix(start).is_some_and(|r| r.is_empty() || r.starts_with(' '));
                items.iter().filter(|x| same(&x.cmd)).map(|x| x.runs).sum::<u32>()
            };
            let ends: Vec<usize> = sp::lex(&cmd).iter().map(|t| t.end).filter(|e| *e < cmd.len()).collect();
            let start = ends.into_iter().rev().map(|e| &cmd[..e]).take_while(|s| s.len() > typed.len() + 1)
                .find(|s| used(s) >= 2 && !ch.gone(s) && !providers::is_destructive(s));
            if let Some(start) = start {
                let runs = used(start);
                out.retain(|f| f.cmd != start);
                out.insert(0, Found { cmd: start.into(), step: Step::Rest, share: 0.0, runs, yours: None, forms: vec![] });
            } else if let Some(i) = items.iter().position(|x| x.runs == 0 && x.common.is_some()) {
                out[..=i].rotate_right(1);
            }
        }
        // Ambiguous arguments: finish the shared action when it has most of the
        // mass but neither leading alternative has a convincing lead.
        if let [first, second, ..] = items.as_slice() {
            if first.runs > 1 && second.runs > 1 && first.score < 0.48 * total &&
                second.score >= 0.78 * first.score && !ch.set.contains_key(&first.cmd) {
                for t in sp::lex(&first.cmd).iter().rev().filter(|t| !t.op && t.end > typed.len() + 1 && t.end < first.cmd.len()) {
                    let prefix = &first.cmd[..t.end];
                    let same = |c: &str| c.strip_prefix(prefix).is_some_and(|r| r.starts_with(' '));
                    if sp::lex(prefix).iter().any(|t| t.op || t.quote.is_some()) { continue; }
                    if !same(&second.cmd) || !prefix.contains(' ') || providers::is_destructive(prefix) || ch.gone(prefix) { continue; }
                    let mass = items.iter().filter(|x| same(&x.cmd)).map(|x| x.score).sum::<f64>();
                    if mass > 0.8 * total {
                        out.retain(|f| f.cmd != prefix);
                        out.insert(0, Found { cmd: prefix.into(), step: Step::Kind, share: mass / total, runs: first.runs, yours: None, forms: vec![] });
                        break;
                    }
                }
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
                rows.push(Row { cmd, count: 0.0, from: None, pattern: None, bound: 0.0 });
            }
            let learned: HashMap<String, f64> = rows.iter().map(|r| (r.cmd.clone(), r.count)).collect();
            rows.iter_mut().for_each(|r| r.count = ch.count(&r.cmd, r.count));
            rows.retain(|r| !ch.gone(&r.cmd) && (r.count >= TWICE || r.bound >= REUSED || r.from.is_some() || ch.set.contains_key(&r.cmd)));
            rows.sort_by(|a, b| ch.priority.get(&b.cmd).cmp(&ch.priority.get(&a.cmd)).then(b.count.total_cmp(&a.count)).then(a.cmd.cmp(&b.cmd)));
            rows.truncate(ROWS);
            if id > 0 && typo(id, n, &rows) {
                continue;
            }
            let row = |when: String, then: String, kind: &str, id: Option<i64>, count: f64| {
                let preferred = id.is_some_and(|id| self.set.iter().any(|x| x.id == id && x.preferred));
                let v = json!({"when": when, "then": then, "kind": kind, "id": id, "preferred": preferred, "count": (count.round() as i64).max(1)});
                (when, then, v)
            };
            let mut options: Vec<(String, String, Value)> = rows
                .iter()
                .flat_map(|r| {
                    let ran = learned[&r.cmd];
                    let template = || {
                        let pattern = r.pattern.map_or(r.cmd.as_str(), |id| self.patterns.text(id));
                        links::generalize(&prev, &r.cmd, pattern)
                    };
                    let kind = |i: usize| if ran - self.common[i].uses >= 0.5 { "learned" } else { "common" };
                    let mut forms = self.forms(Some(&prev), &r.cmd, ran);
                    // Those everyone has are only listed after what they usually follow.
                    forms.retain(|f| f.yours.is_some() || r.from.is_some());
                    if !forms.is_empty() {
                        let mut out: Vec<_> = forms.into_iter().map(|f| row(f.when, f.then, if f.yours.is_some() { "yours" } else { kind(r.from.unwrap_or(0)) }, f.yours, f.count)).collect();
                        if r.from.is_none() && ran >= TWICE {
                            let (when, then) = template();
                            out.push(row(when, then, "learned", None, ran));
                        }
                        return out;
                    }
                    let mine = ch.set.get(&r.cmd).and_then(|s| self.set.iter().find(|x| x.id == s.1));
                    let (when, then) = match (mine, r.from) {
                        (Some(x), _) => (x.when.clone(), x.then.clone()),
                        (_, Some(i)) => (self.common[i].when.clone(), self.common[i].then.clone()),
                        _ => template(),
                    };
                    let from = if mine.is_some() { "yours" } else { r.from.map_or("learned", kind) };
                    vec![row(when, then, from, mine.map(|x| x.id), r.count)]
                })
                .collect();
            options.sort_by_key(|o| (o.2["preferred"] != true, -o.2["count"].as_i64().unwrap_or(0)));
            // A specific starter (e.g. editing a shell profile) can also
            // match a broad learned template. List and export each rule once.
            options.retain(|(w, t, _)| had.insert((w.clone(), t.clone())));
            if options.is_empty() { continue; }
            let title = if id == 0 { when } else { options[0].0.clone() };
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
        Link { id, when: when.into(), then: then.into(), count, ts, ..Link::default() }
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
    fn learns_a_relationship_not_a_default_filename() {
        let mut t = Tree::default();
        assert!(t.after_kind("touch new").is_empty());
        again(&mut t, 3, "/w", &["pwd", "touch nishant", "cat nishant"]);
        assert_eq!(top(&mut t, "/w", &["pwd"], "tou"), "touch");
        assert_eq!(top(&mut t, "/w", &[], "touch "), "");
        assert_eq!(top(&mut t, "/w", &[], "touch nis"), "touch nishant");
        assert_eq!(top(&mut t, "/w", &["touch 'a b'"], "c"), "cat 'a b'");
        assert_eq!(top(&mut t, "/w", &["touch x", "ls"], "cat "), "cat x");
        assert_eq!(top(&mut t, "/w", &["touch y", "ls"], "cat "), "cat y");
        assert_ne!(top(&mut t, "/w", &["touch x", "cd sub"], "cat "), "cat x");
        let list = t.table();
        assert!(list.iter().any(|g| g["when"] == "touch {file}" && g["options"][0]["then"] == "cat {file}"), "{list:?}");
        assert!(!format!("{list:?}").contains("nishant"));
    }

    #[test]
    fn corrections_follow_the_operand() {
        let mut t = Tree::default();
        for file in ["a", "b", "c"] {
            for reader in ["cat", "cut"] {
                t.learn(&[&format!("touch {file}")], None, &format!("{reader} {file}"), 1.0);
            }
        }
        assert_eq!(top(&mut t, "/w", &["touch d"], "c"), "cut d");
        t.feedback(Some("touch d"), "cut d", -1.0);
        assert_eq!(top(&mut t, "/w", &["touch e"], "c"), "cat e");
    }

    #[test]
    fn displaying_a_rule_does_not_invent_a_binding_from_its_last_example() {
        let mut t = Tree::default();
        for name in ["a", "b", "c"] {
            t.learn(&[&format!("touch {name}")], None, "cat README", 1.0);
        }
        t.learn(&["touch README"], None, "ls", 1.0);
        assert_eq!(t.table()[0]["options"][0]["then"], "cat README");
    }

    #[test]
    fn learns_from_imports_and_brief_inspections() {
        let mut t = Tree::default();
        for name in ["a", "b", "c"] {
            t.observe(&[&format!("touch {name}"), "ls -la"], None, &format!("wc -l {name}"), 1.0, None, false);
        }
        assert_eq!(top(&mut t, "/w", &["touch src/new", "pwd", "ls"], "wc"), "wc -l src/new");
        assert_eq!(top(&mut t, "/w", &["touch src/new"], "wc"), "wc -l src/new");
        assert!(t.after_kind("ls -la").is_empty());
        t.removed.push(link(0, "touch {file}", "wc -l {file}", 0, 2.0));
        assert_ne!(top(&mut t, "/w", &["touch other", "ls"], "wc"), "wc -l other");
    }

    #[test]
    fn distinguish_stable_actions_and_reused_operands() {
        let mut t = Tree::default();
        for (a, b, c, want) in [
            ("cp a b", "diff b a", "cp x y", "diff y x"),
            ("echo hi > a", "cat a", "echo bye > 'a b'", "cat 'a b'"),
            ("touch a", "head -n 10 a", "touch b", "head -n 10 b"),
            ("touch dev", "npm run dev", "touch z", "npm run dev"),
            ("touch test", "make test", "touch q", "make test"),
            ("touch status", "git status", "touch note", "git status"),
            ("git switch -c api", "git push -u upstream api", "git switch -c other", "git push -u upstream other"),
            ("brew info x", "brew install x", "brew info app", "brew install app"),
            ("gh pr view 1", "gh pr diff 1", "gh pr view 23", "gh pr diff 23"),
        ] {
            t.learn(&[a], None, b, 1.0);
            assert!(t.after_kind(c).iter().any(|r| r.cmd == want), "{a} then {b} after {c}");
        }
        t.learn(&["npm run dev"], None, "open http://localhost", 1.0);
        assert!(t.after_kind("npm run lint").is_empty());
        assert!(t.after_kind("touch a b").is_empty());
        again(&mut t, 3, "/w", &["vim x.py", "python3 x.py"]);
        assert_eq!(top(&mut t, "/w", &["vim src/job.py"], "py"), "python3 src/job.py");
        assert_ne!(top(&mut t, "/w", &["vim notes.txt"], "py"), "python3 notes.txt");
        t.common.push(common("vim ~/.zshrc", "source ~/.zshrc", 1.0));
        let list = t.table();
        let rules = list.iter().flat_map(|g| g["options"].as_array().unwrap());
        assert_eq!(rules.filter(|r| r["then"] == "python3 {file}").count(), 1);
    }

    #[test]
    fn newly_bound_removals_require_explicit_intent_and_a_real_entry() {
        let d = crate::testing::Dir::new();
        let w = d.path().to_str().unwrap();
        std::fs::write(d.path().join("new"), "").unwrap();
        std::fs::create_dir(d.path().join("sub")).unwrap();
        std::os::unix::fs::symlink("new", d.path().join("link")).unwrap();
        let mut t = Tree { here: Some(Here::default()), ..Tree::default() };
        run(&mut t, w, &["touch a", "rm a"]);
        assert_eq!(top(&mut t, w, &["touch new"], "rm "), "");
        run(&mut t, w, &["touch b", "rm b"]);
        assert_eq!(top(&mut t, w, &["touch new"], "rm "), "rm new");
        for p in ["", "r", "rm"] {
            assert!(!t.rank(&["touch new"], Some(w), p).iter().any(|x| x.cmd == "rm new"));
        }
        for a in ["touch missing", "touch link", "touch sub", "touch *", "touch ../new", "touch $HOME", "touch -- -rf"] {
            assert_eq!(top(&mut t, w, &[a], "rm "), "", "{a}");
        }
        assert_eq!(top(&mut t, w, &["touch new", "ls"], "rm "), "");
        assert!(t.predict(&["touch new"], Some(w), "rm ", Signals { exit: Some(1), ..Default::default() }).is_empty());
        for name in ["a", "b"] {
            run(&mut t, w, &[&format!("mkdir {name}"), &format!("rmdir {name}")]);
            run(&mut t, w, &[&format!("touch {name}"), &format!("rm -rf {name}")]);
            run(&mut t, w, &[&format!("cp from {name}"), &format!("cat {name}")]);
        }
        assert_eq!(top(&mut t, w, &["mkdir sub"], "rmdir "), "rmdir sub");
        assert_eq!(top(&mut t, w, &["touch new"], "rm -rf "), "");
        assert_eq!(top(&mut t, w, &["cp from sub"], "cat sub"), "cat sub/"); // can keep navigating
        assert!(!t.rank(&["cp from sub"], Some(w), "c").iter().any(|x| x.cmd == "cat sub"));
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
        assert_eq!(top(&mut t, w, &["mkdir new"], "cd n"), ""); // creation failed
        std::fs::write(d.path().join("two.p12"), "").unwrap();
        run(&mut t, "/a", &["ls"]);
        assert_eq!(top(&mut t, w, &[], "bas"), "base64 -i two.p12");
    }

    #[test]
    fn common_priors_and_exit_status_guide_cold_starts() {
        let mut t = Tree::new(starters::FOLLOW_UPS.clone(), vec![], vec![]);
        let first = |t: &mut Tree, prev: &str, exit, staged| {
            let signals = Signals { exit: Some(exit), staged, ..Default::default() };
            t.predict(&[prev], None, "g", signals)[0].cmd.clone()
        };
        assert_eq!(first(&mut t, "git commit -m fix", 0, None), "git push");
        assert_eq!(first(&mut t, "git commit -m fix", 1, None), "git status");
        assert_eq!(first(&mut t, "git switch main", 0, None), "git pull");
        assert_eq!(first(&mut t, "git add .", 0, Some(false)), "git status");
        assert!(first(&mut t, "git add .", 0, Some(true)).starts_with("git commit"));
        assert_eq!(top(&mut t, "/w", &["foreshell teach 'make test' 'git diff'"], "f"), "foreshell predict --after 'make test'");
        assert_eq!(top(&mut t, "/w", &[], "foreshell u"), "foreshell update");
    }

    #[test]
    fn sparse_context_borrows_from_a_stronger_history() {
        let mut t = Tree::default();
        again(&mut t, 40, "/a", &["git fetch", "git status"]);
        again(&mut t, 2, "/a", &["pwd", "ls", "git fetch", "git push"]);
        assert_eq!(top(&mut t, "/new", &["pwd", "ls", "git fetch"], "g"), "git status");
        again(&mut t, 12, "/a", &["pwd", "ls", "git fetch", "git push"]);
        assert_eq!(top(&mut t, "/new", &["pwd", "ls", "git fetch"], "g"), "git push");
    }

    #[test]
    fn outcome_and_feedback_have_separate_contexts() {
        let mut t = Tree::default();
        for _ in 0..8 {
            t.observe(&["make test"], None, "show logs", 1.0, Some(1), true);
            t.observe(&["make test"], None, "ship", 1.0, Some(0), true);
        }
        let pick = |t: &mut Tree, exit| t.predict(&["make test"], None, "s", Signals { exit, ..Default::default() })[0].cmd.clone();
        assert_eq!(pick(&mut t, Some(1)), "show logs");
        assert_eq!(pick(&mut t, Some(0)), "ship");
        t.feedback(Some("make test"), "ship", -1.0);
        assert_eq!(pick(&mut t, None), "show logs");
        t.feedback(Some("make test"), "ship", 1.5);
        assert_eq!(pick(&mut t, None), "ship");
    }

    #[test]
    fn uncertain_arguments_and_new_local_names() {
        let mut t = Tree::default();
        for _ in 0..5 {
            for cmd in ["npm run preview", "npm run lint", "npm run docs"] {
                run(&mut t, "/w", &[cmd]);
            }
        }
        assert_eq!(top(&mut t, "/w", &[], "n"), "npm run");
        assert_eq!(top(&mut t, "/w", &[], "npm run pr"), "npm run preview");
        assert_eq!(top(&mut t, "/w", &[], "npm run l"), "npm run lint");
        let d = crate::testing::Dir::new();
        let cwd = d.path().to_str().unwrap();
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"quick-check":"x","evil;ls":"x"}}"#).unwrap();
        t.here = Some(Here::default());
        assert_eq!(top(&mut t, cwd, &[], "npm run q"), "npm run quick-check");
        assert_eq!(top(&mut t, cwd, &[], "npm run e"), "");
        // Used once is better than never.
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"alpha":"x","beta":"x","gamma":"x"}}"#).unwrap();
        run(&mut t, cwd, &["npm run beta", "ls"]);
        assert_eq!(t.rank(&["ls"], Some(cwd), "npm run ").iter().map(|f| f.cmd.as_str()).collect::<Vec<_>>(), ["npm run beta", "npm run alpha", "npm run gamma"]);
    }

    #[test]
    fn names_that_are_there() {
        let d = crate::testing::Dir::new();
        let w = d.path().to_str().unwrap();
        for f in ["web", "worker", "docs"] { std::fs::create_dir(d.path().join(f)).unwrap(); }
        std::fs::write(d.path().join("notes.txt"), "").unwrap();
        let mut t = Tree { here: Some(Here::default()), ..Tree::default() };
        assert_eq!(first(&mut t, w, &[], "cd we"), ("cd web".into(), Step::Here));
        assert_eq!(top(&mut t, w, &[], "cat n"), "cat notes.txt");
        assert!(top(&mut t, w, &[], "rm n").is_empty()); // not something to suggest by itself
        // The common ones are only for a Makefile that has them.
        assert_eq!(top(&mut t, w, &[], "make "), "");
        std::fs::write(d.path().join("Makefile"), "deploy:\nbuild:\n").unwrap();
        run(&mut t, w, &["cd docs/", "ls"]);
        let all = |t: &mut Tree, typed: &str| t.rank(&["ls"], Some(w), typed).into_iter().map(|f| f.cmd).collect::<Vec<_>>();
        assert_eq!(all(&mut t, "make "), ["make deploy", "make build"]);
        // One you went to comes first, and once.
        let cd = all(&mut t, "cd ");
        assert!(cd[0] == "cd docs/" && !cd.contains(&"cd docs".into()) && cd.contains(&"cd web".into()), "{cd:?}");
        again(&mut t, 3, w, &["cd worker", "ls"]);
        assert_eq!(all(&mut t, "cd ")[0], "cd worker");
    }

    #[test]
    fn scopes_and_warm_predictions_follow_edits() {
        let d = crate::testing::Dir::new();
        let folder = |name| d.path().join(name).to_string_lossy().into_owned();
        std::fs::create_dir_all(folder("repo/.git")).unwrap();
        std::fs::create_dir_all(folder("repo/app/src")).unwrap();
        std::fs::write(folder("repo/app/Cargo.toml"), "").unwrap();
        let mut t = Tree { here: Some(Here::default()), ..Tree::default() };
        again(&mut t, 6, &folder("repo/app"), &["ls", "make local"]);
        again(&mut t, 7, &folder("other"), &["ls", "make other"]);
        let here = folder("repo/app/src");
        let pick = |t: &mut Tree| top(t, &here, &["pwd"], "m");
        assert_eq!(pick(&mut t), "make local");
        let mut pin = link(1, "pwd", "make other", 1, 0.0);
        pin.preferred = true;
        t.change(vec![pin]);
        assert_eq!(pick(&mut t), "make other");
        t.change(vec![]);
        assert_eq!(pick(&mut t), "make local");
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
