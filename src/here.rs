//! Does a command make sense in this folder? `npm run` needs the script in package.json, and `cd`
//! and a few others need the folder or file to be there. And what is there that fits what's typed.
use crate::names::{self, List, Lists};
use crate::shellparse as sp;
use crate::util;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FILES: &[&str] = &["cd", "source", "cat", "bat", "less", "more", "head", "tail", "wc", "vim", "open", "python3", "base64", "rm", "rmdir"];
const READERS: &[&str] = &["cat", "bat", "less", "more", "head", "tail", "wc"];

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Probe { Any, Directory, File, RemoveFile, RemoveDir }

/// Files can come and go without a command being run.
const FRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Here {
    known: HashMap<String, HashMap<(String, Probe), bool>>, // folder, command
    scripts: HashMap<String, Option<HashSet<String>>>,
    names: Lists,
    at: Option<Instant>,
    pending: Option<Checks>,
}

/// One batch of cache misses, resolved without holding the engine mutex.
#[derive(Default)]
pub struct Checks {
    scripts: bool,
    paths: HashSet<(String, Probe)>,
    names: HashSet<List>,
}

impl Checks {
    pub fn resolve(self, folder: &str) -> Here {
        let mut here = Here::default();
        if self.scripts { here.scripts.insert(folder.into(), scripts(folder)); }
        let known = here.known.entry(folder.into()).or_default();
        for (path, probe) in self.paths {
            let ok = exists(folder, &path, probe);
            known.insert((path, probe), ok);
        }
        here.names = self.names.into_iter().map(|l| (l.clone(), l.read())).collect();
        here
    }
}

/// The file or folder it's about, and where that starts in the command. None if there isn't one,
/// or no telling which.
fn target(cmd: &str) -> Option<(String, usize)> {
    if !FILES.contains(&cmd.split_whitespace().next()?) { return None; }
    let toks = sp::lex(cmd);
    let program = toks.first().filter(|t| !t.op && FILES.contains(&t.value.as_str()))?.value.as_str();
    let mut skip = false;
    for t in &toks[1..] {
        if std::mem::take(&mut skip) { continue; }
        match t.value.as_str() {
            "<" if t.op => continue,
            _ if t.op => return None, // `cat > new.txt`, `cat | …`
            "-m" | "-c" if program == "python3" => return None,
            "-n" | "-c" if matches!(program, "head" | "tail") => skip = true,
            "-" => return None,
            v if v.starts_with('-') => continue,
            v => {
                let unclear = v.contains("://") || v.contains(['$', '`', '?', '[', '{']) || (v.starts_with('~') && !(v == "~" || v.starts_with("~/")));
                let file = matches!(program, "cd" | "rm" | "rmdir") || READERS.contains(&program) || v.contains(['.', '/']);
                return (file && !unclear).then(|| (v.to_owned(), t.start));
            }
        }
    }
    None
}

fn exists(folder: &str, path: &str, probe: Probe) -> bool {
    let full = match path.strip_prefix('~') {
        Some(rest) => util::home_dir().join(rest.trim_start_matches('/')),
        None => Path::new(folder).join(path),
    };
    let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match (name.split_once('*'), full.parent()) {
        (Some((a, b)), Some(dir)) if !b.contains('*') => std::fs::read_dir(dir).is_ok_and(|d| {
            d.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).any(|n| n.len() >= a.len() + b.len() && n.starts_with(a) && n.ends_with(b))
        }),
        _ if path.contains('*') => true,
        _ if probe == Probe::Directory => full.is_dir(),
        _ if probe == Probe::File => full.is_file(),
        _ if probe == Probe::RemoveFile => full.symlink_metadata().is_ok_and(|m| m.is_file()),
        _ if probe == Probe::RemoveDir => full.symlink_metadata().is_ok_and(|m| m.is_dir()),
        _ => full.exists(),
    }
}

/// The closest package and its repository. Do this once per distinct working directory.
pub fn roots(folder: &str) -> [Option<String>; 2] {
    let mut roots = [None, None];
    for dir in Path::new(folder).ancestors().filter(|p| p.is_absolute()) {
        if roots[0].is_none() && ["package.json", "Cargo.toml", "pyproject.toml", "go.mod"].iter().any(|m| dir.join(m).is_file()) {
            roots[0] = Some(dir.to_string_lossy().into_owned());
        }
        if dir.join(".git").exists() {
            roots[1] = Some(dir.to_string_lossy().into_owned());
            break;
        }
    }
    roots
}

/// The scripts of the closest package.json, looking up to the top of the repository.
fn scripts(folder: &str) -> Option<HashSet<String>> {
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

impl Here {
    /// Something ran, so there may be other files now.
    pub fn forget(&mut self) {
        *self = Here::default();
    }

    pub fn defer(&mut self) {
        self.refresh();
        self.pending = Some(Checks::default());
    }

    pub fn needs_checks(&self) -> bool {
        self.pending.as_ref().is_some_and(|c| c.scripts || !c.paths.is_empty() || !c.names.is_empty())
    }

    pub fn take_checks(&mut self) -> Option<Checks> {
        let needed = self.needs_checks();
        self.pending.take().filter(|_| needed)
    }

    pub fn merge(&mut self, checked: Here) {
        self.refresh();
        self.scripts.extend(checked.scripts);
        self.names.extend(checked.names);
        for (folder, paths) in checked.known {
            self.known.entry(folder).or_default().extend(paths);
        }
    }

    fn read_scripts(&mut self, folder: &str) -> Option<&HashSet<String>> {
        if let Some(todo) = &mut self.pending {
            if !self.scripts.contains_key(folder) {
                todo.scripts = true;
                return None;
            }
        }
        self.scripts.entry(folder.to_owned()).or_insert_with(|| scripts(folder)).as_ref()
    }

    /// A list of what's there. None if it's to be read first.
    fn names(&mut self, list: &List) -> Option<&Vec<names::Name>> {
        if let Some(todo) = &mut self.pending {
            if !self.names.contains_key(list) {
                todo.names.insert(list.clone());
                return None;
            }
        }
        Some(self.names.entry(list.clone()).or_insert_with(|| list.read()))
    }

    /// Everything here that what's typed could go on with, the best first.
    pub fn completions(&mut self, folder: &str, typed: &str) -> Vec<String> {
        if !folder.starts_with('/') {
            return vec![];
        }
        self.refresh();
        let mut all = self.script_names(folder, typed);
        all.sort();
        all.extend(names::completions(typed, folder, |l| self.names(l).cloned()));
        all
    }

    /// `make test` is common, but not every Makefile has it.
    pub fn makes(&mut self, folder: &str, cmd: &str) -> bool {
        self.refresh();
        self.names(&List::Make(folder.into())).map_or(true, |t| names::has_target(t, cmd))
    }

    /// Only suggest literal script names that form a single shell word.
    fn script_names(&mut self, folder: &str, typed: &str) -> Vec<String> {
        let Some((tool, rest)) = typed.split_once(' ') else { return vec![] };
        if !matches!(tool, "npm" | "pnpm" | "yarn" | "bun") || !rest.starts_with("run ") {
            return vec![];
        }
        self.read_scripts(folder)
            .into_iter().flatten().filter(|s| !s.starts_with('-') && !s.is_empty() && util::quote(s) == **s)
            .map(|s| format!("{tool} run {s}")).filter(|c| c.starts_with(typed) && c != typed).collect()
    }

    fn refresh(&mut self) {
        if self.pending.is_none() && self.at.map_or(true, |t| t.elapsed() > FRESH) {
            *self = Here { at: Some(Instant::now()), ..Default::default() };
        }
    }

    pub fn works(&mut self, cmd: &str, folder: &str) -> bool {
        if !folder.starts_with('/') {
            return true;
        }
        self.refresh();
        let mut words = cmd.split_whitespace();
        if let (Some("npm" | "pnpm" | "yarn" | "bun"), Some("run"), Some(script)) = (words.next(), words.next(), words.next()) {
            let all = self.read_scripts(folder);
            return script.starts_with('-') || all.map_or(true, |a| a.contains(script)); // can't read it: no telling
        }
        let Some((path, _)) = target(cmd) else { return true };
        let probe = match cmd.split_whitespace().next() {
            Some("cd" | "rmdir") => Probe::Directory,
            Some(p) if READERS.contains(&p) => Probe::File,
            _ => Probe::Any,
        };
        self.check(folder, path, probe)
    }

    /// Check the actual entry, not the destination of a symlink.
    pub fn removable(&mut self, folder: &str, path: String, dir: bool) -> bool {
        if !folder.starts_with('/') { return false; }
        self.refresh();
        self.check(folder, path, if dir { Probe::RemoveDir } else { Probe::RemoveFile })
    }

    fn check(&mut self, folder: &str, path: String, probe: Probe) -> bool {
        let known = self.known.entry(folder.to_owned()).or_default();
        let key = (path, probe);
        if let Some(todo) = &mut self.pending {
            if !known.contains_key(&key) {
                todo.paths.insert(key);
                return true;
            }
        }
        *known.entry(key).or_insert_with_key(|(path, probe)| exists(folder, path, *probe))
    }

    /// The part before the file, to offer when the file isn't here: `base64 -i`
    pub fn start<'a>(&self, cmd: &'a str) -> Option<&'a str> {
        let (_, at) = target(cmd).filter(|_| !cmd.starts_with("cd ") && !cmd.starts_with("rm ") && !cmd.starts_with("rmdir "))?;
        Some(cmd[..at].trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_works_in_the_folder() {
        let d = crate::testing::Dir::new();
        let sub = d.path().join("web/src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join("web/package.json"), r#"{"scripts": {"dev": "x"}}"#).unwrap();
        std::fs::write(d.path().join("a b.p12"), "").unwrap();
        let (top, sub) = (d.path().to_str().unwrap(), sub.to_str().unwrap());
        let mut h = Here::default();
        for (cmd, folder, works) in [
            ("npm run dev", sub, true), ("npm run dev -- --host", sub, true), ("npm run gone", sub, false), ("npm run dev", top, false), ("npm run", top, true),
            ("pnpm run gone", sub, false), ("npm install", top, true),
            ("cd web", top, true), ("cd web", sub, false), ("cd ..", sub, true), ("cd -", top, true), ("cd ~", top, true), ("cd $X", top, true), ("cd nope", top, false),
            ("cat 'a b.p12'", top, true), ("cat a\\ b.p12 | wc", top, true), ("cat b.p12", top, false), ("cat > new.txt", top, true),
            ("base64 -i a.p12", top, false), ("base64 -i < 'a b.p12'", top, true), ("rm *.p12", top, true), ("rm *.txt", top, false), ("rm web/*.json", top, true),
            ("open -a Safari", top, true), ("open https://x.io/a.html", top, true), ("python3 -m http.server", top, true), ("python3 x.py", top, false),
            ("ls nope.txt", top, true), ("cd nope", "", true),
        ] {
            assert_eq!(h.works(cmd, folder), works, "{cmd} in {folder}");
        }
        assert_eq!(h.start("base64 -i a.p12 | gh secret set X"), Some("base64 -i"));
        assert!(h.start("cd nope").is_none() && h.start("rm a.txt").is_none());
        // Noticed as soon as something runs.
        assert!(!h.works("cd new", top));
        std::fs::create_dir(d.path().join("new")).unwrap();
        h.forget();
        assert!(h.works("cd new", top));
    }
}
