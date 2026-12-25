//! Commit messages written from what's actually staged: `git add README.md` -> "update readme".
use crate::{shellparse, util};
use std::collections::HashMap;
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

type Files = Vec<(char, String)>;
static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Files)>>> = LazyLock::new(Default::default);

fn git(cwd: &str, args: &[&str]) -> Option<String> {
    if !std::path::Path::new(cwd).is_dir() {
        return None;
    }
    let r = util::run(Command::new("git").args(["-C", cwd]).args(args), "", Duration::from_millis(500)).ok()?;
    (r.code == 0).then_some(r.stdout)
}

fn staged_files(cwd: &str) -> Files {
    if let Some((t, f)) = util::lock(&CACHE).get(cwd) {
        if t.elapsed() < Duration::from_secs(2) {
            return f.clone();
        }
    }
    let files: Files = git(cwd, &["diff", "--cached", "--name-status", "--no-renames"])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| Some((l.chars().next()?, l.split_once('\t')?.1.rsplit('\t').next()?.to_owned())))
        .collect();
    let mut cache = util::lock(&CACHE);
    if cache.len() > 200 {
        cache.clear();
    }
    cache.insert(cwd.to_owned(), (Instant::now(), files.clone()));
    files
}

/// A command ran, so what's staged may be different now.
pub fn forget_staged() {
    util::lock(&CACHE).clear();
}

/// The repository in one line, for the AI: branch, staged and changed files.
pub fn git_summary(cwd: &str) -> Option<String> {
    let out = git(cwd, &["status", "--porcelain=v1", "--branch"])?;
    let mut lines = out.lines();
    let branch = lines.next().and_then(|l| l.strip_prefix("## ")).map_or("?", |b| b.split("...").next().unwrap_or(b));
    let (mut staged, mut modified, mut untracked) = (vec![], vec![], 0);
    for l in lines {
        let (Some(name), b) = (l.get(3..), l.as_bytes()) else { continue };
        if b[0] != b' ' && b[0] != b'?' {
            staged.push(name);
        }
        if b[1] == b'M' {
            modified.push(name);
        }
        untracked += (b[0] == b'?') as usize;
    }
    let mut parts = vec![format!("branch {branch}")];
    for (what, names) in [("staged", staged), ("modified", modified)] {
        if !names.is_empty() {
            parts.push(format!("{what}: {}{}", names[..names.len().min(5)].join(", "), if names.len() > 5 { " …" } else { "" }));
        }
    }
    if untracked > 0 {
        parts.push(format!("{untracked} untracked"));
    }
    Some(parts.join("; "))
}

fn nice(path: &str, lower: bool) -> String {
    let base = path.trim_end_matches('/').rsplit('/').next().filter(|b| !b.is_empty()).unwrap_or(path);
    let dot = base.rfind('.').filter(|&i| base[..i].contains(|c| c != '.'));
    let (stem, ext) = base.split_at(dot.unwrap_or(base.len()));
    if [".md", ".txt", ".rst", ".adoc", ""].contains(&ext.to_lowercase().as_str()) {
        if lower { stem.to_lowercase() } else { stem.to_owned() }
    } else {
        base.to_owned()
    }
}

fn dir(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

pub fn commit_message(cwd: Option<&str>, prev: Option<&str>, lower: bool) -> Option<String> {
    let mut files = cwd.map(staged_files).unwrap_or_default();
    if files.is_empty() {
        let prev = prev.filter(|p| shellparse::head(p) == "git add")?;
        files = shellparse::words(prev)
            .into_iter()
            .skip(2)
            .filter(|t| !t.value.starts_with('-') && t.value != "." && t.value != "*")
            .map(|t| ('M', t.value))
            .collect();
    }
    let verb_of = |c| match c {
        'A' => "add",
        'D' => "remove",
        'R' => "rename",
        'C' => "copy",
        _ => "update",
    };
    let first = files.first()?;
    let verb = if files.iter().all(|f| verb_of(f.0) == verb_of(first.0)) { verb_of(first.0) } else { "update" };
    let msg = if files.len() <= 3 {
        let mut names: Vec<_> = files.iter().map(|f| nice(&f.1, lower)).collect();
        let last = names.pop()?;
        format!("{verb} {}", if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) })
    } else {
        // The deepest folder that holds all of them.
        let mut common: Vec<&str> = dir(&first.1).split('/').filter(|p| !p.is_empty()).collect();
        for f in &files {
            let same = common.iter().zip(dir(&f.1).split('/')).take_while(|(a, b)| *a == b).count();
            common.truncate(same);
        }
        if common.is_empty() { format!("{verb} {} files", files.len()) } else { format!("{verb} {}", common.join("/")) }
    };
    if lower {
        return Some(msg);
    }
    let mut c = msg.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_from_git_add() {
        let m = |c: &str, lower| commit_message(None, Some(c), lower);
        assert_eq!(m("git add README.md", true).unwrap(), "update readme");
        assert_eq!(m("git add README.md", false).unwrap(), "Update README");
        assert_eq!(m("git add a.py b.py .env", true).unwrap(), "update a.py, b.py and .env");
        assert_eq!(m("git add s/a s/b s/t/c s/d", true).unwrap(), "update s");
        assert_eq!(m("git add a b c d", true).unwrap(), "update 4 files");
        assert_eq!(m("git add .", true), None);
        assert_eq!(m("ls", true), None);
    }
}
