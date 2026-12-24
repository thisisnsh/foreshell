//! Connections and commands foreshell knows on day one.
//!
//! They count in full for someone new and fade as foreshell sees what this person really does
//! after each kind of command (`strength`). Nothing destructive belongs in either list.
//!
//! High scores are for steps that clearly follow, mostly because they reuse something
//! (`mkdir x` -> `cd x`). Vague ones (`cd x` -> `ls`) stay under the default cutoff of 30: they're
//! there when someone asks for more options, but aren't offered on their own.
use crate::links::{suggest, Link};
use crate::{shellparse as sp, util};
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

fn runnable(cmd: &str) -> bool {
    let w = sp::words(cmd);
    let first = if w.len() > 1 && w[0].value == "sudo" { &w[1] } else { match w.first() { Some(f) => f, None => return false } };
    installed(&first.value)
}

/// 1 for someone new, 1/2 after 5 commands of this kind, 1/5 after 20.
pub fn strength(seen: u32) -> f64 {
    5.0 / (5.0 + seen as f64)
}

pub fn after(prev: &str, msg: &mut dyn FnMut() -> Option<String>) -> Vec<(String, &'static Link)> {
    let Some(program) = sp::words(prev).into_iter().next() else { return vec![] };
    CONNECTIONS
        .iter()
        .filter(|l| l.when.split(' ').next() == Some(&program.value))
        .filter_map(|l| Some((suggest(&l.when, &l.then, prev, msg)?, l)))
        .filter(|(cmd, _)| !cmd.is_empty() && runnable(cmd))
        .collect()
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
        assert!(CONNECTIONS.len() > 50 && COMMANDS.len() > 100 && COMMANDS.contains(&"git clone "));
        for x in CONNECTIONS.iter() {
            links::validate(&json!(x.when), &json!(x.then), &json!(x.score)).unwrap();
            assert!(!providers::is_destructive(&x.then), "{}", x.then);
            assert!(suggest(&x.when, &x.then, &board::example(&x.when), &mut || Some("m".into())).is_some(), "{}", x.when);
        }
        for c in COMMANDS.iter() {
            assert!(!providers::is_destructive(c) && !store::is_sensitive(c), "{c}");
        }
    }
}
