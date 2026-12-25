//! Connections and commands foreshell knows on day one.
//!
//! Each score says how often the second command follows the first, for people in general. From
//! there, `Templates` adjusts it to what this person really does. Nothing destructive belongs
//! in either list.
//!
//! High scores are for steps that clearly follow, mostly because they reuse something
//! (`mkdir x` -> `cd x`). Vague ones (`cd x` -> `ls`) stay under the default cutoff of 30: they're
//! there when someone asks for more options, but aren't offered on their own.
use crate::config::{Cfg, Home};
use crate::links::{self, suggest, Link, Links};
use crate::{shellparse as sp, util};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// `score | when | then`
pub static CONNECTIONS: LazyLock<Vec<Link>> = LazyLock::new(|| {
    include_str!("starters.txt")
        .lines()
        .enumerate()
        .map(|(n, line)| {
            let mut f = line.splitn(3, " | ");
            let mut next = || f.next().expect("score | when | then").trim();
            let score = next().parse().expect("a score");
            Link { id: -(n as i64) - 1, score, when: next().into(), then: next().into() }
        })
        .collect()
});

/// What to complete before there is any history, the most common first.
pub static COMMANDS: LazyLock<Vec<&str>> =
    LazyLock::new(|| include_str!("commands.txt").lines().flat_map(|l| l.split('|')).filter(|c| !c.is_empty()).collect());

const BUILTIN: [&str; 11] = ["cd", "ls", "pwd", "clear", "history", "export", "source", "which", "man", "echo", "cat"];

fn installed(program: &str) -> bool {
    static SEEN: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);
    if BUILTIN.contains(&program) || program.starts_with(['.', '~', '/']) {
        return true;
    }
    let mut seen = util::lock(&SEEN);
    if seen.len() > 500 {
        seen.clear();
    }
    *seen.entry(program.to_owned()).or_insert_with(|| util::which(program).is_some())
}

pub fn runnable(cmd: &str) -> bool {
    let w = sp::words(cmd);
    let first = if w.len() > 1 && w[0].value == "sudo" { &w[1] } else { match w.first() { Some(f) => f, None => return false } };
    installed(&first.value)
}

/// For lists: every template, unless they're turned off.
pub fn shown(home: &Home, cfg: &Value) -> Vec<Link> {
    if Cfg::of(cfg).starters { Templates::open(home).all } else { vec![] }
}

/// The built-in connections and imported ones, with how often each turned out right here.
#[derive(Default)]
pub struct Templates {
    pub all: Vec<Link>,
    by_program: HashMap<String, Vec<usize>>,
    seen: Vec<(f64, f64)>, // times the first command ran, and times the second one followed
}

const PRIOR: f64 = 5.0; // the score we start from counts like this many times
const MEMORY: f64 = 40.0; // beyond this, what happened long ago counts for less

impl Templates {
    pub fn open(home: &Home) -> Templates {
        let mut all = CONNECTIONS.clone();
        for x in Links::open(&home.templates()).items {
            match all.iter_mut().find(|a| a.when == x.when && a.then == x.then) {
                Some(a) => a.score = x.score,
                None => all.push(Link { id: -(all.len() as i64) - 1, ..x }),
            }
        }
        let mut by_program: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, x) in all.iter().enumerate() {
            by_program.entry(x.when.split(' ').next().unwrap_or("").to_owned()).or_default().push(i);
        }
        Templates { seen: vec![(0.0, 0.0); all.len()], all, by_program }
    }

    fn of(&self, prev: &str) -> &[usize] {
        sp::words(prev).first().and_then(|w| self.by_program.get(&w.value)).map_or(&[], Vec::as_slice)
    }

    /// `cmd` ran right after `prev`.
    pub fn observe(&mut self, prev: &str, cmd: &str) {
        for i in self.of(prev).to_vec() {
            let x = &self.all[i];
            // Whatever the commit message was, it was a commit.
            let Some(want) = suggest(&x.when, &x.then, prev, &mut || Some("{message}".into())) else { continue };
            let right = want == cmd || (want.contains("{message}") && links::matches(&want, cmd, true).is_some());
            let (n, hits) = &mut self.seen[i];
            *n += 1.0;
            *hits += right as u8 as f64;
            if *n > MEMORY {
                (*n, *hits) = (*n / 2.0, *hits / 2.0);
            }
        }
    }

    /// The ones to pass on: seen often enough to know better, or imported.
    pub fn changed(&self) -> Vec<(String, String, i64)> {
        let new = |i: usize| CONNECTIONS.get(i).map_or(true, |c| c.score != self.all[i].score);
        let it = self.all.iter().enumerate().filter(|(i, _)| self.seen[*i].0 >= 5.0 || new(*i));
        it.map(|(i, x)| (x.when.clone(), x.then.clone(), self.score(i).round() as i64)).collect()
    }

    /// Is this one of them, perhaps with other names for its parts?
    pub fn has(&self, example: &str, when: &str, then: &str) -> bool {
        let said = |a: &str, b: &str| suggest(a, b, example, &mut || Some("{message}".into()));
        let want = said(when, then);
        want.is_some() && self.of(example).iter().any(|&i| said(&self.all[i].when, &self.all[i].then) == want)
    }

    pub fn score(&self, i: usize) -> f64 {
        let (n, hits) = self.seen[i];
        (self.all[i].score as f64 * PRIOR + 100.0 * hits) / (PRIOR + n)
    }

    /// What may follow `prev`, with the scores.
    pub fn after(&self, prev: &str, msg: &mut dyn FnMut() -> Option<String>) -> Vec<(String, f64)> {
        self.of(prev)
            .iter()
            .filter_map(|&i| Some((suggest(&self.all[i].when, &self.all[i].then, prev, msg)?, self.score(i))))
            .filter(|(cmd, _)| !cmd.is_empty() && runnable(cmd))
            .collect()
    }
}

pub fn complete(buffer: &str) -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|c| c.starts_with(buffer) && c.trim_end() != buffer.trim_end() && runnable(c))
        .map(|c| c.trim_end())
        .take(5)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{board, links, providers, store};
    use serde_json::json;

    #[test]
    fn they_are_valid_and_harmless() {
        assert!(CONNECTIONS.len() > 100 && COMMANDS.len() > 100 && COMMANDS.contains(&"git clone "));
        for x in CONNECTIONS.iter() {
            links::validate(&json!(x.when), &json!(x.then), &json!(x.score)).unwrap();
            assert!(!providers::is_destructive(&x.then), "{}", x.then);
            assert!(suggest(&x.when, &x.then, &board::example(&x.when), &mut || Some("m".into())).is_some(), "{}", x.when);
        }
        for c in COMMANDS.iter() {
            assert!(!providers::is_destructive(c) && !store::is_sensitive(c), "{c}");
        }
    }

    #[test]
    fn scores_follow_what_happens() {
        let d = crate::testing::Dir::new();
        let mut t = Templates::open(&d.home());
        let score = |t: &Templates, prev: &str, cmd: &str| {
            t.after(prev, &mut || Some("x".into())).iter().find(|c| c.0 == cmd).map_or(-1.0, |c| c.1)
        };
        assert_eq!(score(&t, "mkdir a", "cd a"), 85.0);
        (0..60).for_each(|n| t.observe(&format!("mkdir d{n}"), &format!("cd d{n}")));
        assert!(score(&t, "mkdir a", "cd a") > 95.0); // always right, so surer than at first
        (0..60).for_each(|n| t.observe(&format!("mkdir d{n}"), "ls"));
        assert!(score(&t, "mkdir a", "cd a") < 30.0); // and habits may change
        (0..20).for_each(|n| t.observe("git add .", &format!("git commit -m 'part {n}'")));
        assert!(score(&t, "git add .", "git commit -m \"x\"") > 95.0 && score(&t, "git add .", "git status") < 5.0);
        // Imported ones are more to start from, or another score for the same.
        Links::open(&d.home().templates()).put(&json!("mkdir {dir}"), &json!("cd {dir}"), &json!(50), None).unwrap();
        Links::open(&d.home().templates()).put(&json!("cd ..."), &json!("pwd"), &json!(66), None).unwrap();
        let t = Templates::open(&d.home());
        assert!(score(&t, "mkdir a", "cd a") == 50.0 && score(&t, "cd a", "pwd") == 66.0 && t.all.len() == CONNECTIONS.len() + 1);
    }

    #[test]
    fn they_fit_real_commands() {
        let d = crate::testing::Dir::new();
        let t = Templates::open(&d.home());
        for (prev, want) in [
            ("chmod +x ./run.sh", "./run.sh"), ("chmod +x run.sh", "./run.sh"), ("chmod +x /usr/local/bin/x.sh", ""),
            ("tar -xzvf app.tar.gz", "cd app"), ("git tag -a v1.2 -m 'one two'", "git push origin v1.2"),
            ("conda create -n ml python=3.12", "conda activate ml"), ("docker run -d --name web -p 80:80 nginx", "docker logs -f web"),
            ("npx create-next-app@latest shop --ts", "cd shop"), ("kubectl rollout restart deployment api", "kubectl rollout status deployment api"),
            ("git checkout main", "git pull"),
        ] {
            let all: Vec<_> = t.of(prev).iter().filter_map(|&i| suggest(&t.all[i].when, &t.all[i].then, prev, &mut || None)).collect();
            assert!(if want.is_empty() { all.is_empty() } else { all.iter().any(|c| c == want) }, "{prev}: {all:?}");
        }
    }
}
