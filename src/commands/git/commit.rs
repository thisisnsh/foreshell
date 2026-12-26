//! Commit messages from what's actually staged, never from what was typed: after `git add a` and
//! `git add b` it's about both. And what's staged, for the AI to write one.
use crate::store::is_sensitive;
use crate::{shellparse as sp, util};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::{LazyLock, Mutex};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// What's staged: how and which files, and git's own description, which differs whenever they do.
#[derive(Clone, Default)]
pub struct Staged {
    pub signals: crate::tree::Signals,
    files: Vec<(char, String)>,
    edited: Option<Vec<(char, String)>>, // not staged, for `git commit -a`. None if there's no telling
    id: String,
}

static EPOCH: AtomicU64 = AtomicU64::new(0);
static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Staged)>>> = LazyLock::new(Default::default);

fn git(cwd: &str, args: &[&str], ms: u64) -> Option<String> {
    if !std::path::Path::new(cwd).is_dir() {
        return None;
    }
    let r = util::run(Command::new("git").args(["-C", cwd, "-c", "core.fsmonitor=false"]).args(args), "", Duration::from_millis(ms)).ok()?;
    (r.code == 0).then_some(r.stdout)
}

pub fn cached(cwd: &str) -> Option<Staged> {
    util::lock(&CACHE).get(cwd).filter(|(t, _)| t.elapsed() < Duration::from_secs(2)).map(|(_, s)| s.clone())
}

/// The same as `staged`, but only waits a moment, as someone is typing. It's remembered once it's there.
pub fn staged_soon(cwd: &str) -> Option<Staged> {
    const MOMENT: Duration = Duration::from_millis(120);
    static BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
    if let Some(s) = cached(cwd) {
        return Some(s);
    }
    if !util::lock(&BUSY).insert(cwd.to_owned()) {
        return None; // git is slow here, and the first one to ask gets to know
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let of = cwd.to_owned();
    std::thread::spawn(move || {
        let now = staged(&of);
        util::lock(&BUSY).remove(&of);
        let _ = tx.send(now);
    });
    rx.recv_timeout(MOMENT).ok()
}

pub fn staged(cwd: &str) -> Staged {
    let epoch = EPOCH.load(Ordering::Acquire);
    if let Some(s) = cached(cwd) { return s; }
    if crate::sources::cache::roots(cwd)[1].is_none() { return Staged::default(); }
    let raw = git(cwd, &["-c", "core.quotepath=off", "diff", "--cached", "--raw", "--no-renames", "--abbrev=40"], 500);
    let mut signals = crate::tree::Signals { staged: raw.as_ref().map(|id| !id.is_empty()), ..Default::default() };
    let mut edited = None;
    if raw.is_some() {
        if let Some(status) = git(cwd, &["--no-optional-locks", "-c", "core.quotepath=off", "status", "--porcelain=v2", "--branch", "--untracked-files=no", "--ignore-submodules=all"], 150) {
            let edited = edited.insert(vec![]);
            for line in status.lines() {
                if let Some(counts) = line.strip_prefix("# branch.ab ") {
                    if let Some((ahead, behind)) = counts.split_once(' ') {
                        signals.ahead = ahead != "+0";
                        signals.behind = behind != "-0";
                    }
                } else if line.starts_with("1 ") || line.starts_with("2 ") {
                    let how = line.as_bytes().get(3).map_or('.', |c| *c as char);
                    signals.dirty |= how != '.';
                    // 1 .M N... 100644 100644 100644 1234abc 5678def path, and a 2 has one more before it
                    let fields = if line.starts_with('1') { 9 } else { 10 };
                    if let Some(path) = line.splitn(fields, ' ').nth(fields - 1).filter(|_| how != '.') {
                        edited.push((how, path.split('\t').next().unwrap_or(path).to_owned()));
                    }
                }
            }
        }
    }
    let id = raw.unwrap_or_default();
    // :100644 100644 1234abc 5678def M<tab>path
    let file = |l: &str| l.split_once('\t').and_then(|(how, path)| Some((how.rsplit(' ').next()?.chars().next()?, path.to_owned())));
    let now = Staged { signals, files: id.lines().filter_map(file).collect(), edited, id };
    let mut cache = util::lock(&CACHE);
    if cache.len() > 200 {
        cache.clear();
    }
    // A command in another tab can invalidate the snapshot while Git is running.
    if EPOCH.load(Ordering::Acquire) == epoch {
        cache.insert(cwd.to_owned(), (Instant::now(), now.clone()));
    }
    now
}

/// The same for as long as the same changes are staged. None if there are none.
impl Staged {
    pub fn id(&self) -> Option<String> {
        (!self.id.is_empty()).then(|| self.id.clone())
    }
}

#[cfg(test)]
pub fn staged_id(cwd: &str) -> Option<String> {
    Some(staged(cwd).id).filter(|id| !id.is_empty())
}

/// A command ran, so what's staged may be different now.
pub fn forget_staged() {
    let mut cache = util::lock(&CACHE);
    EPOCH.fetch_add(1, Ordering::Release);
    cache.clear();
}

/// The staged changes in a few thousand characters, for the AI: code before docs and tests, and the
/// files with the most changes first. Without anything that looks like a secret.
pub fn staged_changes(cwd: &str) -> Option<String> {
    const ROOM: usize = 3000; // characters: a small model loses the thread in more
    const FILES: usize = 8;
    static SECRETS: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(^|/)(\.env[^/]*|\.netrc|\.npmrc|\.pypirc|id_[a-z0-9]+|[^/]*(secret|credential|password)[^/]*|[^/]*\.(pem|key|p12|pfx|keystore|jks|asc|gpg|tfvars|tfstate))$").unwrap());
    static MADE: LazyLock<Regex> = // by programs
        LazyLock::new(|| Regex::new(r"(?i)(\.lock|[-.]lock\.(json|yaml)|\.sum|\.min\.\w+|\.map|\.svg|\.ipynb|\.snap)$|(^|/)(dist|vendor|node_modules)/").unwrap());
    static LAST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\.(md|txt|rst|html|css|json|ya?ml|toml)$|test|spec").unwrap());
    static RANDOM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/_=-]{32,}").unwrap()); // could be a key
    let files = staged(cwd).files;
    if files.is_empty() {
        return None;
    }
    let how = |c| match c {
        'A' => "new",
        'D' => "deleted",
        _ => "changed",
    };
    let names: Vec<_> = files.iter().take(12).map(|(c, f)| format!("{f} ({})", how(*c))).collect();
    // A small model writes about whatever it saw last unless it's told.
    let one = |c| files.iter().all(|f| f.0 == c);
    let note = match files.len() {
        1 => String::new(),
        n => format!("\nThis commit has {n} files. Read every one, and cover all of them in the message: what they do together, or each change, joined with \"and\".{}\n",
            if one('A') { " Every file is new." } else if one('D') { " Every file is deleted." } else { "" }),
    };
    let mut out = format!("Files: {}{}\n", names.join(", "), if files.len() > 12 { format!(" and {} more", files.len() - 12) } else { String::new() });

    let mut read: Vec<_> = files.iter().filter(|(_, f)| !SECRETS.is_match(f) && !MADE.is_match(f) && !f.starts_with('"')).collect();
    read.sort_by_key(|(_, f)| LAST.is_match(f));
    let paths: Vec<String> = read.iter().take(40).map(|(_, f)| format!(":(top,literal){f}")).collect();
    if paths.is_empty() {
        return Some(out + &note);
    }
    let mut args = vec!["-c", "core.quotepath=off", "diff", "--cached", "--no-color", "--no-ext-diff", "--no-textconv", "--no-renames", "--src-prefix=a/", "--dst-prefix=b/", "-U0", "--"];
    args.extend(paths.iter().map(String::as_str));
    let diff = git(cwd, &args, 3000)?;
    let mut parts: Vec<(bool, usize, String, String)> = vec![];
    for file in diff.split("\ndiff --git ").map(|f| f.strip_prefix("diff --git ").unwrap_or(f)) {
        let Some((_, name)) = file.lines().next().and_then(|l| l.split_once(" b/")) else { continue };
        let (mut text, mut n, mut body) = (String::new(), 0, false);
        for l in file.lines() {
            let line = match l.chars().next() {
                Some('@') => {
                    body = true; // before this it's about the file
                    let place = l.splitn(3, "@@").nth(2).unwrap_or("").trim();
                    if place.is_empty() { continue } else { format!("in {}", util::head(place, 80)) }
                }
                Some(c @ ('+' | '-')) if body => format!("{c} {}", util::head(&l[1..].split_whitespace().collect::<Vec<_>>().join(" "), 140)),
                _ => continue,
            };
            if line.len() > 2 && !is_sensitive(&line) && !RANDOM.is_match(&line) {
                n += 1;
                if text.len() < 2 * ROOM {
                    text += &(line + "\n");
                }
            }
        }
        if n > 0 {
            parts.push((LAST.is_match(name), usize::MAX - n, name.to_owned(), text));
        }
    }
    parts.sort();
    parts.truncate(FILES);
    // An equal share for each, and what the short ones leave goes to the others.
    let mut sizes: Vec<usize> = parts.iter().map(|p| util::len(&p.3)).collect();
    sizes.sort();
    let (mut left, mut share) = (ROOM, ROOM);
    for (i, size) in sizes.iter().enumerate() {
        share = left / (sizes.len() - i);
        left -= share.min(*size);
    }
    for (.., name, text) in &parts {
        out += &format!("\n{name}:\n{}\n", util::head(text, share));
    }
    Some(out + &note)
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

/// What a commit takes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Scope {
    Staged,
    All, // `-a`: also what's edited
}

/// None if it's something else: `--amend`, only some files, or another repository.
pub fn scope(cmd: &str) -> Option<Scope> {
    let toks = sp::lex(cmd);
    let words: Vec<&str> = sp::without_prefix(&toks).iter().map(|t| t.value.as_str()).collect();
    let ["git", "commit", rest @ ..] = words.as_slice() else { return None };
    let mut all = false;
    for (i, w) in rest.iter().enumerate() {
        match *w {
            "--amend" | "-p" | "--patch" | "-i" | "--include" | "-o" | "--only" => return None,
            "--all" => all = true,
            w if w.starts_with("--") => {}
            w if w.starts_with('-') => all |= w[1..].split('m').next().is_some_and(|f| f.contains('a')),
            _ if i > 0 && rest[i - 1].starts_with('-') => {} // the message, or the value of a flag
            _ => return None,
        }
    }
    Some(if all { Scope::All } else { Scope::Staged })
}

/// From the names of the files that go into the commit. None if there aren't any, or if it isn't known.
pub fn commit_message(snapshot: Option<&Staged>, scope: Scope, lower: bool) -> Option<String> {
    let now = snapshot?;
    let mut files = now.files.clone();
    if scope == Scope::All {
        let new = now.edited.as_ref()?.iter().filter(|e| !now.files.iter().any(|f| f.1 == e.1));
        files.extend(new.cloned());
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
    fn messages_from_the_files() {
        let m = |files: &[(char, &str)], lower| {
            let now = Staged { files: files.iter().map(|f| (f.0, f.1.to_owned())).collect(), ..Default::default() };
            commit_message(Some(&now), Scope::Staged, lower)
        };
        let edited = |names: &str| names.split(' ').map(|n| ('M', n.to_owned())).collect::<Vec<_>>();
        let u = |names: &str| m(&edited(names).iter().map(|f| (f.0, f.1.as_str())).collect::<Vec<_>>(), true).unwrap();
        assert_eq!(u("README.md"), "update readme");
        assert_eq!(m(&[('M', "README.md")], false).unwrap(), "Update README");
        assert_eq!(u("a.py b.py .env"), "update a.py, b.py and .env");
        assert_eq!(u("s/a s/b s/t/c s/d"), "update s");
        assert_eq!(u("a b c d"), "update 4 files");
        assert_eq!(m(&[('A', "a"), ('A', "b")], true).unwrap(), "add a and b");
        assert_eq!(m(&[], true), None);
        assert_eq!(commit_message(None, Scope::Staged, true), None); // no guessing
    }
    #[test]
    fn what_a_commit_takes() {
        for (cmd, want) in [
            ("git commit -m \"", Some(Scope::Staged)), ("git commit --no-verify -m \"", Some(Scope::Staged)), ("git commit -S -m \"", Some(Scope::Staged)),
            ("git commit -am \"", Some(Scope::All)), ("git commit -a -m \"", Some(Scope::All)), ("git commit --all -m \"", Some(Scope::All)),
            ("git commit --amend -m \"", None), ("git commit a.py -m \"", None), ("git -C web commit -m \"", None), ("git push", None),
        ] {
            assert_eq!(scope(cmd), want, "{cmd}");
        }
    }
    #[test]
    fn edited_files_are_only_for_commit_all() {
        let d = crate::testing::Dir::new();
        let cwd = d.path().to_str().unwrap();
        let sh = |c: &str| assert!(Command::new("sh").args(["-c", c]).current_dir(cwd).output().unwrap().status.success(), "{c}");
        sh("git init -q && touch a.py 'b c.py' d.py e.py && git add . && git -c user.name=a -c user.email=a@b commit -qm x");
        sh("echo 1 > a.py && echo 1 > 'b c.py' && git rm -q --cached e.py && git add a.py && touch new.py");
        forget_staged();
        let now = staged(cwd);
        assert_eq!(commit_message(Some(&now), Scope::Staged, true).unwrap(), "update a.py and e.py");
        assert_eq!(commit_message(Some(&now), Scope::All, true).unwrap(), "update a.py, e.py and b c.py");
    }
    #[test]
    fn staged_changes_without_secrets() {
        let d = crate::testing::Dir::new();
        let cwd = d.path().to_str().unwrap();
        let sh = |c: &str| assert!(Command::new("sh").args(["-c", c]).current_dir(cwd).output().unwrap().status.success(), "{c}");
        sh("git init -q && mkdir src");
        assert!(staged_id(cwd).is_none() && staged_changes(cwd).is_none() && staged_changes("/nowhere").is_none());
        for (f, text) in [("README.md", "# hello\nmore\nand more\n"), ("src/a.rs", "fn login() {\n    redirect();\n}\nlet password = \"hunter2hunter2\";\n"), (".env", "NAME=topsecret1\n"), ("Cargo.lock", "locked\n"),
            ("key.txt", "abc\nMIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQ\n")] {
            std::fs::write(d.path().join(f), text).unwrap();
        }
        sh("git add -A");
        forget_staged();
        let (id, text) = (staged_id(cwd).unwrap(), staged_changes(cwd).unwrap());
        assert!(text.contains("+ fn login() {\n+ redirect();") && text.contains("+ # hello") && text.contains(".env (new)"), "{text}");
        assert!(text.find("\nsrc/a.rs:").unwrap() < text.find("\nREADME.md:").unwrap()); // code first
        for no in ["hunter2", "topsecret", "MIIE", "locked", "+++"] {
            assert!(!text.contains(no), "{no}: {text}");
        }
        sh("git -c user.name=a -c user.email=a@b commit -qm x && echo 'fn logout() {}' >> src/a.rs && git add .");
        forget_staged();
        let text = staged_changes(&format!("{cwd}/src")).unwrap(); // from a folder in it too
        assert!(staged_id(cwd).unwrap() != id && text.contains("src/a.rs (changed)") && text.contains("+ fn logout() {}") && !text.contains("hello"), "{text}");
        let big: String = (0..5000).map(|n| format!("line number {n}\n")).collect();
        std::fs::write(d.path().join("src/a.rs"), big).unwrap();
        sh("git add .");
        assert!(staged_changes(cwd).unwrap().len() < 4000);
    }
}
