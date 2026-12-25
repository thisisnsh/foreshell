//! Connections and commands foreshell knows on day one.
//!
//! Each score says how often the second command follows the first, for people in general, and so
//! how much it takes to change that (see `follow`). Nothing destructive belongs in either list.
use crate::config::Home;
use crate::links::{Link, Links};
use crate::{shellparse as sp, util};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// `score | when | then`
pub static CONNECTIONS: LazyLock<Vec<Link>> = LazyLock::new(|| {
    include_str!("starters.txt")
        .lines()
        .enumerate()
        .map(|(n, line)| {
            let mut f = line.splitn(3, " | ");
            let mut next = || f.next().expect("score | when | then").trim();
            let score = next().parse().expect("a score");
            Link { id: -(n as i64) - 1, score, when: next().into(), then: next().into(), ts: 0.0 }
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

/// The connections everyone starts with, and imported ones. Those give theirs another score.
pub fn templates(home: &Home) -> Vec<Link> {
    let mut all = CONNECTIONS.clone();
    for x in Links::open(&home.templates()).items {
        match all.iter_mut().find(|a| a.when == x.when && a.then == x.then) {
            Some(a) => a.score = x.score,
            None => all.push(Link { id: -(all.len() as i64) - 1, ..x }),
        }
    }
    all
}

pub fn complete(buffer: &str) -> Vec<&'static str> {
    COMMANDS
        .iter()
        .filter(|c| c.starts_with(buffer) && c.trim_end() != buffer.trim_end() && runnable(c))
        .map(|c| c.trim_end())
        .take(5)
        .collect()
}

/// Programs on this computer that start with what's typed, the shortest first.
pub fn programs(buffer: &str) -> Vec<String> {
    type Seen = Option<(Instant, Vec<String>)>;
    static ALL: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);
    if util::len(buffer) < 2 || !buffer.chars().all(|c| c.is_alphanumeric() || "-_.+".contains(c)) {
        return vec![];
    }
    let mut all = util::lock(&ALL);
    if all.as_ref().map_or(true, |a| a.0.elapsed() > Duration::from_secs(300)) {
        let path = util::env("PATH").unwrap_or_default();
        let files = path.split(':').filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten();
        let runs = |f: &std::fs::DirEntry| f.path().metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        let mut names: Vec<String> = files.filter(runs).filter_map(|f| f.file_name().into_string().ok()).collect();
        names.sort_by(|a, b| (a.len(), a).cmp(&(b.len(), b)));
        names.dedup();
        *all = Some((Instant::now(), names));
    }
    let all = &all.as_ref().unwrap().1;
    all.iter().filter(|n| n.starts_with(buffer) && *n != buffer).take(5).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::links::suggest;
    use crate::{follow, links, providers, store};
    use serde_json::json;

    #[test]
    fn they_are_valid_and_harmless() {
        assert!(CONNECTIONS.len() > 100 && COMMANDS.len() > 100 && COMMANDS.contains(&"git clone "));
        for x in CONNECTIONS.iter() {
            links::validate(&json!(x.when), &json!(x.then), &json!(x.score)).unwrap();
            assert!(!providers::is_destructive(&x.then), "{}", x.then);
            assert!(suggest(&x.when, &x.then, &follow::example(&x.when), &mut || Some("m".into())).is_some(), "{}", x.when);
        }
        for c in COMMANDS.iter() {
            assert!(!providers::is_destructive(c) && !store::is_sensitive(c), "{c}");
        }
    }

    #[test]
    fn they_fit_real_commands() {
        let d = crate::testing::Dir::new();
        Links::open(&d.home().templates()).put(&json!("mkdir {dir}"), &json!("cd {dir}"), &json!(50), None).unwrap();
        Links::open(&d.home().templates()).put(&json!("cd ..."), &json!("pwd"), &json!(66), None).unwrap();
        let all = templates(&d.home());
        assert!(all.len() == CONNECTIONS.len() + 1 && all[0].score == 50);
        for (prev, want) in [
            ("chmod +x ./run.sh", "./run.sh"), ("chmod +x run.sh", "./run.sh"), ("chmod +x /usr/local/bin/x.sh", ""),
            ("tar -xzvf app.tar.gz", "cd app"), ("git tag -a v1.2 -m 'one two'", "git push origin v1.2"),
            ("conda create -n ml python=3.12", "conda activate ml"), ("docker run -d --name web -p 80:80 nginx", "docker logs -f web"),
            ("npx create-next-app@latest shop --ts", "cd shop"), ("kubectl rollout restart deployment api", "kubectl rollout status deployment api"),
            ("git checkout main", "git pull"), ("git clone https://github.com/me/app.git", "cd app"),
        ] {
            let got: Vec<_> = all.iter().filter_map(|t| suggest(&t.when, &t.then, prev, &mut || None)).collect();
            assert!(if want.is_empty() { got.is_empty() } else { got.iter().any(|c| c == want) }, "{prev}: {got:?}");
        }
    }

    #[test]
    fn programs_that_are_installed() {
        assert!(programs("mkdi").contains(&"mkdir".to_string()) && programs("m").is_empty() && programs("git s").is_empty());
    }
}
