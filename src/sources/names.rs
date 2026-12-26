//! Read available names using bounded, read-only queries.
use crate::util;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

/// Rarely what someone is looking for, so they go last.
const MADE: [&str; 8] = ["node_modules", "target", "dist", "build", "vendor", "venv", "__pycache__", "coverage"];

/// A list of names, and where it's from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum List {
    Tool(super::tools::Resource,PathBuf,String),
    Keywords(&'static [&'static str]),
    Files(PathBuf),
    Make(PathBuf),
    Hosts,
    Branches(PathBuf), // the current one first
    Refs(PathBuf),     // and remote branches and tags
    Remotes(PathBuf),
    Changed(PathBuf), // and new files
    Edited(PathBuf),
    Staged(PathBuf),
    Scripts(PathBuf),
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    pub folder: bool,
    pub runs: bool, // it's a program
    pub current: bool, // the branch you're on
}

// ------------------------------------------------------------------ reading
impl List {
    /// None if there was no telling, like when git took too long.
    pub fn read(&self) -> Option<Vec<Name>> {
        let plain = |v: Vec<String>| v.into_iter().map(|text| Name { text, ..Name::default() }).collect();
        Some(match self {
            List::Tool(r,cwd,tool)=>plain(super::tools::read(*r,cwd,tool)),
            List::Keywords(items) => plain(items.iter().map(|s|s.to_string()).collect()),
            List::Scripts(dir) => { let mut items: Vec<_> = scripts(dir).unwrap_or_default().into_iter().collect(); items.sort(); plain(items) },
            List::Files(dir) => files_in_time(dir),
            List::Make(dir) => plain(targets(dir).unwrap_or_default()),
            List::Hosts => plain(hosts(&util::home_dir().join(".ssh"))),
            List::Branches(dir) => {
                let all = git(dir, &["for-each-ref", "--sort=-committerdate", "--count=100", "--format=%(HEAD)%(refname:short)", "refs/heads/"], "\n")?;
                let mut all: Vec<_> = all.iter().filter_map(|b| Some(Name { text: b.get(1..)?.to_owned(), current: b.starts_with('*'), ..Name::default() })).collect();
                all.sort_by_key(|b| !b.current);
                all
            }
            List::Remotes(dir) => {
                let mut all = git(dir, &["remote"], "\n")?;
                all.sort_by_key(|r| r != "origin");
                plain(all)
            }
            List::Changed(dir) => plain(git(dir, &["ls-files", "-z", "--modified", "--others", "--exclude-standard", "--directory", "--no-empty-directory"], "\0")?),
            List::Edited(dir) => plain(git(dir, &["ls-files", "-z", "--modified"], "\0")?),
            List::Staged(dir) => plain(git(dir, &["diff", "--cached", "--name-only", "--no-renames", "--relative", "--no-ext-diff", "-z"], "\0")?),
            List::Refs(dir) => plain(git(dir, &["for-each-ref", "--format=%(refname:short)", "refs/heads/", "refs/remotes/", "refs/tags/"], "\n")?),
        })
    }
}

fn git(dir: &Path, args: &[&str], between: &str) -> Option<Vec<String>> {
    if crate::sources::cache::roots(&dir.to_string_lossy())[1].is_none() {
        return None;
    }
    // As a repository can say what to run when git looks for changes.
    let r = util::run(Command::new("git").arg("-C").arg(dir).args(["--no-optional-locks", "-c", "core.fsmonitor=false"]).args(args), "", Duration::from_millis(300));
    let text = r.ok().filter(|r| r.code == 0)?.stdout;
    let mut seen = HashSet::new();
    Some(text.split(between).filter(|s| !s.is_empty() && !s.contains('\u{fffd}') && seen.insert(*s)).take(MOST).map(str::to_owned).collect())
}

/// What's in a folder, what changed last first. Another thread looks, as a disk or server that
/// doesn't answer can't be interrupted. Until it does, that folder isn't asked again.
fn files_in_time(dir: &Path) -> Vec<Name> {
    static BUSY: LazyLock<Mutex<HashSet<PathBuf>>> = LazyLock::new(Default::default);
    if !util::lock(&BUSY).insert(dir.to_owned()) {
        return vec![];
    }
    let (tx, rx) = mpsc::channel();
    let of = dir.to_owned();
    std::thread::spawn(move || {
        let found = files(&of);
        util::lock(&BUSY).remove(&of);
        let _ = tx.send(found);
    });
    rx.recv_timeout(PATIENCE).unwrap_or_default()
}

fn files(dir: &Path) -> Vec<Name> {
    use std::os::unix::fs::PermissionsExt;
    let Ok(all) = std::fs::read_dir(dir) else { return vec![] };
    let mut out: Vec<(bool, SystemTime, Name)> = all.flatten().take(ENTRIES).filter_map(|e| {
        let text = e.file_name().into_string().ok().filter(|n| n != ".DS_Store")?;
        let m = std::fs::metadata(e.path()).ok(); // of what a link points to
        let folder = m.as_ref().is_some_and(|m| m.is_dir());
        let runs = m.as_ref().is_some_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        let time = m.and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
        Some((MADE.contains(&text.as_str()), time, Name { text, folder, runs, current: false }))
    }).collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)).then_with(|| a.2.text.cmp(&b.2.text)));
    out.into_iter().map(|x| x.2).collect()
}

fn text(path: &Path) -> Option<String> {
    let m = path.metadata().ok().filter(|m| m.is_file() && m.len() < 1 << 20)?;
    (m.len() > 0).then(|| std::fs::read(path).ok()).flatten().map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The targets in the Makefile, in its order. None without one.
pub(crate) fn targets(dir: &Path) -> Option<Vec<String>> {
    let main = ["GNUmakefile", "makefile", "Makefile"].iter().find_map(|f| text(&dir.join(f)))?;
    let mut out = vec![];
    let mut left = vec![(main, true)];
    while let Some((file, top)) = left.pop() {
        let mut goes_on = false; // the line before ended in a backslash
        let mut define = false;
        for line in file.lines() {
            let inside = std::mem::replace(&mut goes_on, line.ends_with('\\'));
            define = (define || line.starts_with("define ")) && !line.starts_with("endef");
            if inside || define || line.starts_with(['\t', '#']) {
                continue;
            }
            if let Some(files) = line.trim_start().strip_prefix("include ").or_else(|| line.trim_start().strip_prefix("-include ")) {
                if top {
                    left.extend(files.split_whitespace().filter(|f| !f.contains(['$', '*'])).filter_map(|f| text(&dir.join(f))).map(|t| (t, false)));
                }
                continue;
            }
            let line = line.split('#').next().unwrap_or("");
            let Some((names, rest)) = line.split_once(':') else { continue };
            // `A := b`, `A = b:c`, `a: B = c`
            if rest.trim_start_matches(':').starts_with('=') || names.contains('=') || names.starts_with(' ') && names.trim().is_empty() {
                continue;
            }
            for n in names.split_whitespace() {
                let special = n.starts_with('.') || n.contains(['%', '$', '(', ')']);
                if !special && !out.iter().any(|o| o == n) && out.len() < 1000 {
                    out.push(n.to_owned());
                }
            }
        }
    }
    Some(out)
}

/// The names in the SSH configuration, without patterns.
pub(crate) fn hosts(ssh: &Path) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut left = vec![(ssh.join("config"), 0)];
    while let Some((path, depth)) = left.pop() {
        for line in text(&path).unwrap_or_default().lines() {
            // `Host name` or `Host=name`
            let (key, rest) = line.trim().split_once(|c: char| c.is_whitespace() || c == '=').unwrap_or_default();
            let mut words = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '=').split_whitespace().map(|w| w.trim_matches('"'));
            match key.to_lowercase().as_str() {
                "host" => for h in words.by_ref().take_while(|w| !w.starts_with('#')) {
                    let name = !h.contains(['*', '?', '!']) && !h.starts_with('-') && util::quote(h) == h;
                    if name && !out.iter().any(|o| o == h) && out.len() < 1000 {
                        out.push(h.to_owned());
                    }
                },
                "include" if depth < 3 => left.extend(words.flat_map(|w| included(ssh, w)).map(|p| (p, depth + 1))),
                _ => {}
            }
        }
    }
    out
}

/// `Include config.d/*`
fn included(ssh: &Path, name: &str) -> Vec<PathBuf> {
    let path = match name.strip_prefix("~/") {
        Some(rest) => util::home_dir().join(rest),
        None => ssh.join(name),
    };
    let last = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let (Some((a, b)), Some(dir)) = (last.split_once('*'), path.parent()) else { return vec![path] };
    let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().take(200)
        .filter(|f| f.file_name().to_str().is_some_and(|n| !n.starts_with('.') && n.len() >= a.len() + b.len() && n.starts_with(a) && n.ends_with(b)))
        .map(|f| f.path()).collect();
    all.sort();
    all
}

/// Is that target in the Makefile here? Not if there's none.
pub fn has_target(targets: &[Name], cmd: &str) -> bool {
    cmd.split_whitespace().nth(1).map_or(true, |t| targets.iter().any(|n| n.text == t))
}

pub type Lists = HashMap<List, Option<Vec<Name>>>;

/// The scripts of the closest package.json, looking up to the top of the repository.
pub fn scripts(folder: &Path) -> Option<HashSet<String>> {
    let mut at = Some(PathBuf::from(folder));
    while let Some(dir) = at {
        if let Ok(text) = std::fs::read(dir.join("package.json")) {
            let v: Value = serde_json::from_slice(&text).ok()?;
            return Some(v["scripts"].as_object().map(|s| s.keys().cloned().collect()).unwrap_or_default());
        }
        if dir.join(".git").exists() {
            break;
        }
        at = dir.parent().map(Path::to_owned);
    }
    Some(HashSet::new())
}

/// Of what git has. A list this long may not have everything.
pub const MOST: usize = 1000;
const ENTRIES: usize = 4000;
const PATIENCE: Duration = Duration::from_millis(150);
