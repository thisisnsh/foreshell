//! Follow-ups and commands foreshell knows on day one.
//!
//! Each score says how often the second command follows the first, for people in general. The
//! likeliest are worth two uses, so habits soon pass them. Nothing destructive belongs in either.
//! Reuse names from the command when possible. Leave personal choices like editors, file names
//! and push destinations for the person's history or completions in the current folder.
use crate::config::Home;
use crate::links::{self, Links};
use crate::shellparse::{self, bare};
use crate::util;
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// How many uses a follow-up counts as, at most.
const WORTH: f64 = 2.0;
/// The same for those learned on another computer and imported here.
const IMPORTED: i64 = 10;

/// "After `when`, suggest `then`", worth this many uses.
#[derive(Clone, Debug)]
pub struct Follow {
    pub when: String,
    pub then: String,
    pub uses: f64,
}

/// `score | when | then`
pub static FOLLOW_UPS: LazyLock<Vec<Follow>> = LazyLock::new(|| {
    include_str!("starters.txt")
        .lines()
        .map(|line| {
            let mut f = line.splitn(3, " | ");
            let mut next = || f.next().expect("score | when | then").trim();
            let score: f64 = next().parse().expect("a score");
            Follow { uses: score / 100.0 * WORTH, when: next().into(), then: next().into() }
        })
        .collect()
});

/// The ways to write a commit message, the first one first.
pub static MESSAGES: LazyLock<Vec<Follow>> = LazyLock::new(|| FOLLOW_UPS.iter().filter(|f| links::writer(&f.then).is_some()).cloned().collect());

/// What to complete before there is any history, the most common first.
pub static COMMANDS: LazyLock<Vec<&str>> =
    LazyLock::new(|| include_str!("commands.txt").lines().flat_map(|l| l.split('|')).filter(|c| !c.is_empty()).collect());

/// The same as they're counted: without a space at the end, and commits without a message.
pub static BARE: LazyLock<Vec<String>> = LazyLock::new(|| COMMANDS.iter().map(|c| bare(c)).collect());

const BUILTIN: [&str; 11] = ["cd", "ls", "pwd", "clear", "history", "export", "source", "which", "man", "echo", "cat"];

fn installed(program: &str) -> bool {
    static SEEN: LazyLock<Mutex<HashMap<String, bool>>> = LazyLock::new(Default::default);
    if program == "foreshell" || BUILTIN.contains(&program) || program.starts_with(['.', '~', '/']) {
        return true;
    }
    let mut seen = util::lock(&SEEN);
    if seen.len() > 500 {
        seen.clear();
    }
    *seen.entry(program.to_owned()).or_insert_with(|| util::which(program).is_some())
}

pub fn runnable(cmd: &str) -> bool {
    let w = shellparse::words(cmd);
    let first = if w.len() > 1 && w[0].value == "sudo" { &w[1] } else { match w.first() { Some(f) => f, None => return false } };
    installed(&first.value)
}

/// The follow-ups everyone starts with, and imported ones. Those count more.
pub fn follow_ups(home: &Home) -> Vec<Follow> {
    let mut all = FOLLOW_UPS.clone();
    for x in Links::open(&home.templates()).items {
        let uses = x.count.min(IMPORTED) as f64;
        match all.iter_mut().find(|a| a.when == x.when && a.then == x.then) {
            Some(a) => a.uses = uses,
            None => all.push(Follow { when: x.when, then: x.then, uses }),
        }
    }
    all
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
    use crate::{providers, store};
    use serde_json::json;

    #[test]
    fn they_are_valid_and_harmless() {
        assert!(FOLLOW_UPS.len() > 100 && COMMANDS.len() > 100 && COMMANDS.contains(&"git clone "));
        for x in FOLLOW_UPS.iter() {
            links::validate(&json!(x.when), &json!(x.then), &json!(1)).unwrap();
            assert!(!providers::is_destructive(&x.then), "{}", x.then);
            assert!(suggest(&x.when, &x.then, &links::example(&x.when), &mut || Some("m".into())).is_some(), "{}", x.when);
        }
        for c in COMMANDS.iter() {
            assert!(!providers::is_destructive(c) && !store::is_sensitive(c), "{c}");
        }
    }

    #[test]
    fn they_fit_real_commands() {
        let d = crate::testing::Dir::new();
        Links::open(&d.home().templates()).put(&json!("mkdir {dir}"), &json!("cd {dir}"), &json!(5), None).unwrap();
        Links::open(&d.home().templates()).put(&json!("cd ..."), &json!("pwd"), &json!(66), None).unwrap();
        let all = follow_ups(&d.home());
        assert!(all.len() == FOLLOW_UPS.len() + 1 && all[0].uses == 5.0 && all.last().unwrap().uses == 10.0);
        for (prev, want) in [
            ("chmod +x ./run.sh", "./run.sh"), ("chmod +x run.sh", "./run.sh"), ("chmod +x /usr/local/bin/x.sh", ""),
            ("tar -xzvf app.tar.gz", "cd app"), ("git tag -a v1.2 -m 'one two'", "git show v1.2"),
            ("git remote add fork https://example.com/my/app", "git remote get-url fork"),
            ("gh repo create team/app --private --clone", "cd app"),
            ("ssh-keygen -t ed25519 -f 'my key' -C example", "cat 'my key'.pub"),
            ("python3 -m venv 'my env'", "source 'my env'/bin/activate"),
            ("conda create -n ml python=3.12", "conda activate ml"), ("docker run -d --name web -p 80:80 nginx", "docker logs -f web"),
            ("npx create-next-app@latest shop --ts", "cd shop"), ("kubectl rollout restart deployment api", "kubectl rollout status deployment api"),
            ("git checkout main", "git pull"), ("git clone https://github.com/me/app.git", "cd app"),
        ] {
            let got: Vec<_> = all.iter().filter_map(|t| suggest(&t.when, &t.then, prev, &mut || None)).collect();
            assert!(if want.is_empty() { got.is_empty() } else { got.iter().any(|c| c == want) }, "{prev}: {got:?}");
        }
    }

    #[test]
    fn personal_choices_are_left_to_history() {
        let after = |prev: &str| FOLLOW_UPS.iter().filter_map(|f| suggest(&f.when, &f.then, prev, &mut || None)).collect::<Vec<_>>();
        assert!(after("touch notes.txt").is_empty());
        assert!(after("ssh-keygen -t ed25519").is_empty());
        for prev in ["git switch -c feature", "git tag v2", "git remote add fork url"] {
            assert!(!after(prev).iter().any(|c| c.starts_with("git push ")), "{prev}");
        }
        assert!(BARE.iter().any(|c| c == "pip install -r"));
        assert!(!BARE.iter().any(|c| c.starts_with("pip install -r ") || c.starts_with("source ~/")));
    }

    #[test]
    fn programs_that_are_installed() {
        assert!(programs("mkdi").contains(&"mkdir".to_string()) && programs("m").is_empty() && programs("git s").is_empty());
    }
}
