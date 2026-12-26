use crate::commands::filesystem::target;
use crate::commands::completion;
use super::names::{self, List, Lists};
use crate::util;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Probe { Entry, Any, Directory, File, NonDirectory, DirectoryEntry }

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
    pub fn resolve(self, folder: &str, enabled: &[String]) -> Here {
        let mut here = Here::default();
        if self.scripts {
            here.scripts.insert(folder.into(), names::scripts(Path::new(folder)));
        }
        let known = here.known.entry(folder.into()).or_default();
        for (path, probe) in self.paths {
            let ok = exists(folder, &path, probe);
            known.insert((path, probe), ok);
        }
        let read = |l: &List| {
            let disabled = matches!(l, List::Tool(r, _, _) if r.setting().is_some_and(|key| !enabled.iter().any(|v| v == key)));
            if disabled { Some(vec![]) } else { l.read() }
        };
        // Someone is typing, so ask git and the others at the same time.
        here.names = std::thread::scope(|s| {
            let all: Vec<_> = self.names.into_iter().map(|l| s.spawn(move || { let names = read(&l); (l, names) })).collect();
            all.into_iter().filter_map(|t| t.join().ok()).collect()
        });
        here
    }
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
        _ if probe == Probe::Entry => full.symlink_metadata().is_ok(),
        _ if probe == Probe::File => full.is_file(),
        _ if probe == Probe::NonDirectory => full.symlink_metadata().is_ok_and(|m| !m.is_dir()),
        _ if probe == Probe::DirectoryEntry => full.symlink_metadata().is_ok_and(|m| m.is_dir()),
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

impl Here {
    pub fn expire_tool(&mut self,key:&super::tools::Key) {
        self.names.remove(&List::Tool(key.0,key.1.clone(),key.2.clone()));
    }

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
        self.scripts.entry(folder.to_owned()).or_insert_with(|| names::scripts(Path::new(folder))).as_ref()
    }

    /// A list of what's there. None if it's to be read first, or couldn't be.
    fn names(&mut self, list: &List) -> Option<&Vec<names::Name>> {
        if let Some(todo) = &mut self.pending {
            if !self.names.contains_key(list) {
                todo.names.insert(list.clone());
                return None;
            }
        }
        if matches!(list, List::Tool(..)) { return self.names.get(list)?.as_ref(); }
        self.names.entry(list.clone()).or_insert_with(|| list.read()).as_ref()
    }

    /// Everything here that what's typed could go on with, the best first.
    pub fn completions(&mut self, folder: &str, typed: &str) -> Vec<String> {
        if !folder.starts_with('/') {
            return vec![];
        }
        self.refresh();
        completion::completions(typed, folder, |l| self.names(l).cloned())
    }

    /// `make test` is common, but not every Makefile has it.
    pub fn makes(&mut self, folder: &str, cmd: &str) -> bool {
        self.refresh();
        self.names(&List::Make(folder.into())).map_or(true, |t| names::has_target(t, cmd))
    }

    fn refresh(&mut self) {
        if self.pending.is_none() && self.at.map_or(true, |t| t.elapsed() > FRESH) {
            *self = Here { at: Some(Instant::now()), ..Default::default() };
        }
    }

    pub fn allows(&mut self, cmd: &str, folder: &str) -> bool {
        if !folder.starts_with('/') {
            return true;
        }
        if let Some(branch) = crate::commands::git::switch_target(cmd) {
            if let Some(names) = self.names(&List::Branches(folder.into())) {
                return names.is_empty()
                    || names.len() >= 100
                    || names.iter().any(|n| n.text == branch && !n.current);
            }
        }
        crate::commands::transfer::allows(cmd, |path, probe| self.check(folder, path, probe))
    }

    /// Is what it's about still there? `git diff a.py` isn't worth much once a.py is committed.
    pub fn current(&mut self, cmd: &str, folder: &str) -> bool {
        if !folder.starts_with('/') {
            return true;
        }
        let wanted = crate::commands::still(cmd, Path::new(folder));
        // Ask for everything first, so that all of it is read at once.
        let mut ok = true;
        for need in wanted {
            let lists: Vec<_> = need.lists.iter().map(|l| self.names(l).filter(|n| n.len() < names::MOST).cloned()).collect();
            let exists = need.path.map(|p| self.check(folder, p, Probe::Entry));
            ok &= lists.into_iter().collect::<Option<Vec<_>>>().map_or(true, |l| (need.fits)(&l, exists.unwrap_or(false)));
        }
        ok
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
        let probe = crate::commands::filesystem::probe(cmd);
        self.check(folder, path, probe)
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
    fn git_names_that_are_still_current() {
        let d = crate::testing::Dir::new();
        let w = d.path();
        let sh = |c: &str| assert!(std::process::Command::new("sh").args(["-c", c]).current_dir(w).output().unwrap().status.success(), "{c}");
        sh("git init -q -b main && mkdir sub && touch old.py edited.py staged.py gone.py 'a b.py' sub/x.py sub/y.py && git add . && git -c user.name=a -c user.email=a@b commit -qm x");
        sh("git branch topic && git tag v1.0 && git update-ref refs/remotes/origin/theirs HEAD");
        sh("echo 1 > edited.py && echo 1 > 'a b.py' && echo 1 > sub/x.py && rm gone.py && echo 1 > staged.py && git add staged.py && mkdir -p new/in && touch new/in/z.py");
        let (top, sub) = (w.to_str().unwrap(), w.join("sub"));
        let sub = sub.to_str().unwrap();
        let own = format!("kill {}", std::process::id());
        for (cmd, folder, current) in [
            ("git diff", top, true), ("git diff edited.py", top, true), ("git diff ./edited.py", top, true), ("git diff 'a b.py'", top, true), ("git diff gone.py", top, true),
            ("git diff old.py", top, false), ("git diff staged.py", top, false), ("git diff missing.py", top, false), ("git diff edited.py old.py", top, false),
            ("git diff --stat old.py | cat", top, false), ("git diff -- old.py", top, false), ("git diff -- edited.py", top, true),
            ("git diff --cached staged.py", top, true), ("git diff --staged edited.py", top, false), ("git diff --staged old.py", top, false),
            ("git diff --cached", sub, true), ("git diff sub", top, true), ("git diff sub/", top, true), ("git diff sub/y.py", top, false), ("git diff .", top, true), ("git diff *.py", top, true),
            ("git diff x.py", sub, true), ("git diff y.py", sub, false), ("git diff ../edited.py", sub, true), ("git diff ../old.py", sub, false), ("git -C .. diff old.py", sub, false),
            ("git diff topic", top, true), ("git diff v1.0", top, true), ("git diff origin/theirs", top, true), ("git diff merged", top, false),
            ("git diff HEAD old.py", top, true), ("git diff HEAD~1", top, true), ("git diff main..topic", top, true), ("git diff --no-index old.py staged.py", top, true),
            ("git add edited.py", top, true), ("git add old.py", top, false), ("git add new", top, true), ("git add new/in/z.py", top, true), ("git add new/no.py", top, false), ("git add .", top, true), ("git add -f old.log", top, true),
            ("git restore edited.py", top, true), ("git restore old.py", top, false), ("git restore --staged staged.py", top, true), ("git restore --staged edited.py", top, false), ("git restore --source HEAD~1 old.py", top, true),
            ("git checkout -- edited.py", top, true), ("git checkout -- old.py", top, false), ("git checkout topic", top, true), ("git checkout theirs", top, true), ("git checkout merged", top, false), ("git checkout -b merged", top, true), ("git checkout -", top, true),
            ("git merge topic", top, true), ("git merge merged", top, false), ("git merge theirs", top, false), ("git rebase -i HEAD~3", top, true), ("git branch -d topic", top, true), ("git branch -d merged", top, false),
            ("git diff old.py", "/", true), ("git log old.py", top, true), ("ls old.py", top, true),
            (&own, top, true), ("kill 999999999", top, false), ("kill -9 999999999", top, false), ("kill %1", top, true),
        ] {
            // Nothing is ruled out before it's known, and then all of it is.
            let mut h = Here::default();
            h.defer();
            assert!(h.current(cmd, folder), "{cmd}");
            if let Some(checks) = h.take_checks() {
                h.merge(checks.resolve(folder, &[]));
            }
            assert_eq!(h.current(cmd, folder), current, "{cmd} in {folder}");
        }
    }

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
            ("rm web", top, false), ("rm -rf web", top, true), ("rmdir web", top, true),
            ("rm missing", top, false), ("rmdir a.py", top, false),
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
