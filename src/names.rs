//! Names that exist already, to complete what's typed with something you never used: files and
//! folders, make targets, SSH hosts, and what git has. All of it is only read. Nothing here runs
//! `make`, which could run what's in the Makefile of a repository you just cloned.
use crate::{shellparse as sp, util};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{mpsc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

/// Of one list, for one line.
const MOST: usize = 100;
/// What's read of a folder with more.
const ENTRIES: usize = 4000;
/// A folder that takes longer, like one on a server that's gone, has nothing to offer.
const PATIENCE: Duration = Duration::from_millis(150);

const FOLDERS: [&str; 2] = ["cd", "pushd"];
/// Programs whose arguments are files.
const FILES: &str = " cat less more head tail bat vim vi nvim nano emacs code cursor subl zed open xdg-open source . \
    cp mv rm ls stat wc file diff tree du touch tar gzip gunzip python python3 node ruby bash sh zsh scp rsync unzip ";
/// The same, but the first argument is something else: a pattern, or a mode.
const FILES_LATER: &str = " grep rg sed awk jq chmod chown ";
/// Programs that open one kind of file.
const ENDINGS: [(&str, &[&str]); 5] = [
    ("python python3", &["py"]),
    ("node", &["js", "mjs", "cjs", "ts"]),
    ("ruby", &["rb"]),
    ("bash sh zsh", &["sh", "bash", "zsh"]),
    ("unzip", &["zip"]),
];
pub fn endings(program: &str) -> &'static [&'static str] {
    ENDINGS.iter().find(|e| e.0.split(' ').any(|p| p == program)).map_or(&[][..], |e| e.1)
}

/// Rarely what someone is looking for, so they go last.
const MADE: [&str; 8] = ["node_modules", "target", "dist", "build", "vendor", "venv", "__pycache__", "coverage"];
/// Options of ssh and scp with a value.
const SSH_VALUES: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// A list of names, and where it's from.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum List {
    Files(PathBuf),
    Make(PathBuf),
    Hosts,
    Branches(PathBuf), // the current one first
    Remotes(PathBuf),
    Changed(PathBuf), // and new files
    Edited(PathBuf),
    Staged(PathBuf),
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Name {
    pub text: String,
    folder: bool,
    runs: bool, // it's a program
    current: bool, // the branch you're on
}

/// The word that's being typed.
struct Word<'a> {
    before: &'a str, // the line up to it
    raw: &'a str,
    value: String,
    quote: Option<char>, // still open
}

/// What could be typed there.
enum Kind {
    Path { folders: bool, programs: bool, endings: &'static [&'static str] },
    Plain,         // as it is
    Other,         // the same, but not the branch you're on
    Host(String),  // after `user@`, and what follows it
    Changes,       // paths from git
}

fn listed(list: &str, program: &str) -> bool {
    !program.contains(' ') && list.contains(&format!(" {program} "))
}

/// The word at the end of the line, and the words of the same command before it.
fn split(typed: &str) -> Option<(Vec<sp::Tok>, Word<'_>)> {
    let mut toks = sp::lex(typed);
    let ends = toks.last().is_some_and(|t| !t.op && t.end == typed.len());
    let word = if ends { toks.pop() } else { None };
    if word.is_none() && !typed.ends_with([' ', '\t']) {
        return None; // nothing is typed, or it ends in a comment or an operator
    }
    let start = word.as_ref().map_or(typed.len(), |t| t.start);
    let raw = &typed[start..];
    let quote = raw.chars().next().filter(|c| "'\"".contains(*c));
    if let Some(q) = quote {
        let mut rest = raw[1..].chars();
        while let Some(c) = rest.next() {
            if c == '\\' && q == '"' {
                rest.next();
            } else if c == q {
                return None; // it's finished
            }
        }
    } else if word.as_ref().is_some_and(|w| w.quote.is_some()) {
        return None;
    }
    if raw.chars().any(|c| "$`*?[]{}".contains(c)) || raw.contains("://") {
        return None;
    }
    // `cat a > b`: b belongs to the same command
    let from = toks.iter().rposition(|t| t.op && !matches!(t.value.as_str(), "<" | ">" | ">>" | "&>")).map_or(0, |i| i + 1);
    let args = sp::without_prefix(&toks[from..]).to_vec();
    Some((args, Word { before: &typed[..start], raw, value: word.map(|t| t.value).unwrap_or_default(), quote }))
}

/// The options that fit, in the form they'd have on the line. `get` gives a list, or None if it
/// isn't there yet.
pub fn completions(typed: &str, cwd: &str, mut get: impl FnMut(&List) -> Option<Vec<Name>>) -> Vec<String> {
    let Some((args, word)) = split(typed) else { return vec![] };
    let mut out: Vec<String> = vec![];
    for (list, kind) in wanted(&args, &word, Path::new(cwd)) {
        for n in get(&list).unwrap_or_default() {
            let line = match &kind {
                Kind::Path { folders, programs, endings } => {
                    if n.text.starts_with('.') != file_name(&word.value).starts_with('.') || *folders && !n.folder || *programs && !n.folder && !n.runs {
                        continue;
                    }
                    let ending = n.text.rsplit_once('.').map_or("", |x| x.1);
                    if !endings.is_empty() && !n.folder && !endings.contains(&ending) {
                        continue;
                    }
                    let to = word.raw.rfind('/').map_or(0, |i| i + 1);
                    let from = if to == 0 { word.quote.map_or(0, char::len_utf8) } else { to };
                    if to == 0 && n.text.starts_with('-') {
                        continue; // would be an option
                    }
                    // `cd` is done with a folder, the others may want something in it.
                    write(&word, from, &n.text, n.folder && !folders)
                }
                Kind::Changes => {
                    let folder = n.text.ends_with('/');
                    if n.text.starts_with('-') { continue; }
                    write(&word, word.quote.map_or(0, char::len_utf8), n.text.trim_end_matches('/'), folder)
                }
                Kind::Other if n.current => continue,
                Kind::Plain | Kind::Other => (util::quote(&n.text) == n.text && !n.text.starts_with('-')).then(|| word.before.to_owned() + &n.text),
                Kind::Host(end) => {
                    let user = word.value.split_once('@').map_or(String::new(), |(u, _)| format!("{u}@"));
                    Some(format!("{}{user}{}{end}", word.before, n.text))
                }
            };
            let Some(line) = line.filter(|l| l.starts_with(typed) && l != typed) else { continue };
            let again = matches!(kind, Kind::Changes | Kind::Plain | Kind::Other | Kind::Path { .. }) && args.iter().any(|a| !a.op && a.value.trim_end_matches('/') == n.text.trim_end_matches('/'));
            if !again && !out.contains(&line) {
                out.push(line);
            }
            if out.len() >= MOST {
                return out;
            }
        }
    }
    out
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The line with a name in place of what's typed of it, from there in the word. The way it's
/// quoted stays the same, and nothing in the name can mean something to the shell.
fn write(word: &Word, from: usize, name: &str, folder: bool) -> Option<String> {
    let hidden = |c: char| c.is_control() || ('\u{200b}'..='\u{200f}').contains(&c) || ('\u{2028}'..='\u{202e}').contains(&c) || ('\u{2060}'..='\u{2069}').contains(&c);
    if name.chars().any(hidden) {
        return None;
    }
    let mut out = format!("{}{}", word.before, &word.raw[..from]);
    match word.quote {
        Some('\'') if name.contains('\'') => return None,
        Some('"') if name.contains('!') => return None, // history, even in quotes
        Some('\'') => out += name,
        Some(_) => out += &sp::escape_dq(name),
        None => for (i, c) in name.chars().enumerate() {
            if !(c.is_alphanumeric() || "_@%+:,./-".contains(c) || c == '=' && i > 0) {
                out.push('\\');
            }
            out.push(c);
        },
    }
    if folder {
        out.push('/'); // and the quote stays open, to go on
    } else {
        out.extend(word.quote);
    }
    Some(out)
}

/// Which lists fit there, the best first.
fn wanted(args: &[sp::Tok], word: &Word, cwd: &Path) -> Vec<(List, Kind)> {
    let v = word.value.as_str();
    let to = v.rfind('/').map_or(0, |i| i + 1);
    let path = |folders, programs, endings| -> Vec<(List, Kind)> {
        let dir = match v[..to].strip_prefix("~/") {
            Some(rest) if word.raw.starts_with("~/") => util::home_dir().join(rest),
            None if !v.starts_with('~') => cwd.join(&v[..to]),
            _ => return vec![],
        };
        vec![(List::Files(dir), Kind::Path { folders, programs, endings })]
    };
    let Some(program) = args.first() else {
        return if to > 0 { path(false, true, &[]) } else { vec![] }; // ./build.sh
    };
    if v.starts_with('-') {
        return vec![];
    }
    if args.last().is_some_and(|t| t.op) {
        return path(false, false, &[]); // > file
    }
    let program = program.value.as_str();
    let given: Vec<&str> = args[1..].iter().filter(|t| !t.op).map(|t| t.value.as_str()).collect();
    let plain: Vec<&str> = given.iter().copied().filter(|a| !a.starts_with('-')).collect();
    let flag = |f: &[&str]| given.iter().any(|a| f.contains(a));
    let here = cwd.to_path_buf();
    let quoted = word.quote.is_some();
    match program {
        "git" => {
            let Some((&verb, rest)) = plain.split_first().filter(|_| !given[0].starts_with('-')) else { return vec![] };
            if flag(&["--"]) && verb != "add" && verb != "diff" {
                return path(false, false, &[]);
            }
            let branches = || (List::Branches(here.clone()), Kind::Plain);
            let others = || (List::Branches(here.clone()), Kind::Other);
            let mut lists = match (verb, rest.len()) {
                _ if quoted && !matches!(verb, "add" | "diff") => vec![],
                ("switch" | "checkout", 0) if flag(&["-c", "-C", "-b", "-B", "--create"]) => vec![],
                ("switch" | "checkout" | "merge" | "rebase", 0) => vec![others()],
                ("log", 0) => vec![branches()],
                ("branch", 0) if flag(&["-d", "--delete", "-m", "--move"]) => vec![others()],
                ("push" | "pull" | "fetch", 0) => vec![(List::Remotes(here.clone()), Kind::Plain)],
                ("push" | "pull" | "fetch", _) => vec![branches()],
                ("add", _) => vec![(List::Changed(here.clone()), Kind::Changes)],
                ("diff", _) if flag(&["--cached", "--staged"]) => vec![(List::Staged(here.clone()), Kind::Changes)],
                ("diff", n) => {
                    let mut l = vec![(List::Edited(here.clone()), Kind::Changes)];
                    if n < 2 && !quoted && !flag(&["--"]) { l.push(others()); }
                    l
                }
                _ => vec![],
            };
            if to > 0 && matches!(verb, "add" | "mv" | "rm") {
                lists.extend(path(false, false, &[]));
            }
            lists
        }
        "make" | "gmake" if !quoted => {
            let elsewhere = given.iter().any(|a| a.starts_with("-C") || a.starts_with("-f") || a.starts_with("--directory") || a.starts_with("--file") || a.starts_with("--makefile"));
            if elsewhere { vec![] } else { vec![(List::Make(here), Kind::Plain)] }
        }
        "ssh" | "sftp" | "mosh" | "ssh-copy-id" | "scp" | "rsync" => {
            let copies = matches!(program, "scp" | "rsync");
            let value = |a: &str| program != "rsync" && a.len() == 2 && a.starts_with('-') && SSH_VALUES.contains(&a[1..]);
            if v.contains(':') {
                return vec![]; // a path over there
            }
            let mut lists = vec![];
            if to > 0 || copies || given.last() == Some(&"-i") {
                lists = path(false, false, &[]);
            }
            let args = given.iter().enumerate().filter(|(i, a)| !a.starts_with('-') && !(*i > 0 && value(given[i - 1]))).count();
            if to == 0 && !quoted && !given.last().is_some_and(|a| value(a)) && (copies || args == 0) {
                lists.push((List::Hosts, Kind::Host(if copies { ":".into() } else { String::new() })));
            }
            lists
        }
        "touch" if v.is_empty() => vec![], // wait for the start of a new name
        _ if FOLDERS.contains(&program) => if plain.is_empty() { path(true, false, &[]) } else { vec![] },
        _ => {
            let endings = endings(program);
            let first = plain.is_empty();
            if !endings.is_empty() && !first && to == 0 {
                return vec![]; // for the script, and only it knows
            }
            if to > 0 || listed(FILES, program) || !first && listed(FILES_LATER, program) {
                // `python3 -m`, `bash -c`: not a file
                if !endings.is_empty() && flag(&["-m", "-c", "-e"]) { return vec![]; }
                return path(false, false, if first { endings } else { &[] });
            }
            vec![]
        }
    }
}

// ------------------------------------------------------------------ reading
impl List {
    pub fn read(&self) -> Vec<Name> {
        let plain = |v: Vec<String>| v.into_iter().map(|text| Name { text, ..Name::default() }).collect();
        match self {
            List::Files(dir) => files_in_time(dir),
            List::Make(dir) => plain(targets(dir).unwrap_or_default()),
            List::Hosts => plain(hosts(&util::home_dir().join(".ssh"))),
            List::Branches(dir) => {
                let all = git(dir, &["for-each-ref", "--sort=-committerdate", "--count=100", "--format=%(HEAD)%(refname:short)", "refs/heads/"], "\n");
                let mut all: Vec<_> = all.iter().filter_map(|b| Some(Name { text: b.get(1..)?.to_owned(), current: b.starts_with('*'), ..Name::default() })).collect();
                all.sort_by_key(|b| !b.current);
                all
            }
            List::Remotes(dir) => {
                let mut all = git(dir, &["remote"], "\n");
                all.sort_by_key(|r| r != "origin");
                plain(all)
            }
            List::Changed(dir) => plain(git(dir, &["ls-files", "-z", "--modified", "--others", "--exclude-standard", "--directory", "--no-empty-directory"], "\0")),
            List::Edited(dir) => plain(git(dir, &["ls-files", "-z", "--modified"], "\0")),
            List::Staged(dir) => plain(git(dir, &["diff", "--cached", "--name-only", "--relative", "--no-ext-diff", "-z"], "\0")),
        }
    }
}

fn git(dir: &Path, args: &[&str], between: &str) -> Vec<String> {
    if crate::here::roots(&dir.to_string_lossy())[1].is_none() {
        return vec![];
    }
    // As a repository can say what to run when git looks for changes.
    let r = util::run(Command::new("git").arg("-C").arg(dir).args(["--no-optional-locks", "-c", "core.fsmonitor=false"]).args(args), "", Duration::from_millis(300));
    let text = r.ok().filter(|r| r.code == 0).map(|r| r.stdout).unwrap_or_default();
    let mut seen = HashSet::new();
    text.split(between).filter(|s| !s.is_empty() && !s.contains('\u{fffd}') && seen.insert(*s)).take(1000).map(str::to_owned).collect()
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
fn targets(dir: &Path) -> Option<Vec<String>> {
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
fn hosts(ssh: &Path) -> Vec<String> {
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

pub type Lists = HashMap<List, Vec<Name>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;

    fn offer(typed: &str, cwd: &Path) -> Vec<String> {
        completions(typed, cwd.to_str().unwrap(), |l| Some(l.read()))
    }
    fn put(d: &Path, names: &[&str]) {
        for n in names {
            let p = d.join(n);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            if n.ends_with('/') { std::fs::create_dir_all(p).unwrap() } else { std::fs::write(p, "x").unwrap() }
        }
    }
    fn sorted(mut v: Vec<String>) -> Vec<String> {
        v.sort();
        v
    }

    #[test]
    fn files_and_folders() {
        let d = Dir::new();
        let w = d.path();
        put(w, &["web/src/app.ts", "web/readme.txt", "worker/", "notes.txt", "run.py", ".env.example", ".config/", "-rf"]);
        assert_eq!(sorted(offer("cd w", w)), ["cd web", "cd worker"]);
        assert_eq!(offer("cd web/", w), ["cd web/src"]);
        assert_eq!(offer("cat n", w), ["cat notes.txt"]);
        assert_eq!(offer("cat we", w), ["cat web/"]); // to go on in there
        assert_eq!(offer("cat web/r", w), ["cat web/readme.txt"]);
        assert_eq!(offer("cat web/src/", w), ["cat web/src/app.ts"]);
        assert_eq!(offer("mytool --x web/r", w), ["mytool --x web/readme.txt"]); // any program, with a /
        assert_eq!(offer("ls && sudo cat n", w), ["ls && sudo cat notes.txt"]);
        assert_eq!(offer("echo hi > n", w), ["echo hi > notes.txt"]);
        assert_eq!(offer("cat .e", w), ["cat .env.example"]);
        assert_eq!(offer("cd .", w), ["cd .config"]);
        assert_eq!(offer("python3 r", w), ["python3 run.py"]);
        assert_eq!(offer("grep x n", w), ["grep x notes.txt"]);
        assert_eq!(offer("cp notes.txt ru", w), ["cp notes.txt run.py"]);
        for none in ["cd", "c", "mytool n", "grep n", "cat -", "cat $H", "cat *", "cat ~n", "cat https://web/", "cd web s", "python3 n", "python3 -m r", "cat nowhere/", "cat notes.txt n", "'cat n", "cat 'notes.txt'", "cat x#", "# cat n", ""] {
            assert!(offer(none, w).is_empty(), "{none}: {:?}", offer(none, w));
        }
        assert!(!offer("rm ", w).iter().any(|c| c.contains("-rf")));
        assert_eq!(offer("cat ./-", w), ["cat ./-rf"]);
    }

    #[test]
    fn programs_in_a_folder() {
        use std::os::unix::fs::PermissionsExt;
        let d = Dir::new();
        put(d.path(), &["tools/", "go.sh", "go.txt"]);
        std::fs::set_permissions(d.path().join("go.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(sorted(offer("./", d.path())), ["./go.sh", "./tools/"]);
        assert!(offer("g", d.path()).is_empty());
    }

    #[test]
    fn a_name_is_never_more_than_a_name() {
        let d = Dir::new();
        let w = d.path();
        put(w, &["a b", "a$(touch x)", "a`id`", "a;ls", "a'q", "a!!", "a\nb", "a\u{202e}b", "aé", "a&b|c>d"]);
        assert_eq!(sorted(offer("cat a", w)), ["cat a\\ b", "cat a\\!\\!", "cat a\\$\\(touch\\ x\\)", "cat a\\&b\\|c\\>d", "cat a\\'q", "cat a\\;ls", "cat a\\`id\\`", "cat aé"]);
        assert_eq!(offer("cat a\\ ", w), ["cat a\\ b"]);
        assert_eq!(sorted(offer("cat \"a", w)), ["cat \"a b\"", "cat \"a&b|c>d\"", "cat \"a'q\"", "cat \"a;ls\"", "cat \"a\\$(touch x)\"", "cat \"a\\`id\\`\"", "cat \"aé\""]);
        assert!(offer("cat 'a", w).contains(&"cat 'a$(touch x)'".to_owned()) && !offer("cat 'a", w).iter().any(|c| c.contains('q')));
        // What a real shell makes of them.
        for c in offer("cat a", w).iter().chain(&offer("cat \"a", w)).chain(&offer("cat 'a", w)) {
            let out = Command::new("sh").arg("-c").arg(format!("printf '%s|' {}", &c[4..])).current_dir(w).output().unwrap();
            let name = String::from_utf8(out.stdout).unwrap();
            assert!(w.join(name.strip_suffix('|').unwrap()).exists(), "{c}");
        }
        assert!(!w.join("x").exists());
    }

    #[test]
    fn recent_ones_first_and_made_ones_last() {
        let d = Dir::new();
        put(d.path(), &["old/", "new/", "node_modules/"]);
        let at = |n: &str, secs| std::fs::File::open(d.path().join(n)).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs)).unwrap();
        at("old", 10);
        at("new", 20);
        at("node_modules", 30);
        assert_eq!(offer("cd ", d.path()), ["cd new", "cd old", "cd node_modules"]);
    }

    #[test]
    fn make_targets() {
        let d = Dir::new();
        let w = d.path();
        assert!(offer("make ", w).is_empty());
        put(w, &["x"]);
        std::fs::write(w.join("more.mk"), "extra:\n").unwrap();
        std::fs::write(w.join("Makefile"), "CC := gcc\nURL = http://x\nA ?= b:c\n.PHONY: deploy lint\ninclude more.mk\ndeploy: lint ## ship it\n\ttouch ran: now\nlint fmt::\n\ttrue\n%.o: %.c\n$(OUT): x\nlong: a \\\n  b: c\nlint: CC = x\ndefine T\nhidden: x\nendef\nbad;name:\nX=$(shell touch ran)\n").unwrap();
        assert_eq!(offer("make ", w), ["make deploy", "make lint", "make fmt", "make long", "make extra"]);
        assert_eq!(offer("make -j8 lint d", w), ["make -j8 lint deploy"]);
        assert!(offer("make -C web d", w).is_empty() && offer("make deploy d", w).is_empty());
        assert!(!w.join("ran").exists());
    }

    #[test]
    fn ssh_hosts() {
        let d = Dir::new();
        let w = d.path();
        put(w, &["config.d/", "stuff.txt"]);
        std::fs::write(w.join("config"), "Host staging stage-2 *.x.io !no\n  HostName 1.2.3.4\nInclude config.d/*.conf\nMatch host other\nhost=\"quoted\"\nHost -oProxyCommand=x a;b\n").unwrap();
        std::fs::write(w.join("config.d/a.conf"), "Host inner # note\n").unwrap();
        std::fs::write(w.join("config.d/b.txt"), "Host never\n").unwrap();
        assert_eq!(hosts(w), ["staging", "stage-2", "quoted", "inner"]);
        let offer = |typed: &str| completions(typed, w.to_str().unwrap(), |l| Some(if *l == List::Hosts { hosts(w).into_iter().map(|text| Name { text, ..Name::default() }).collect() } else { l.read() }));
        assert_eq!(offer("ssh st"), ["ssh staging", "ssh stage-2"]);
        assert_eq!(offer("ssh -p 22 me@i"), ["ssh -p 22 me@inner"]);
        assert_eq!(offer("scp s"), ["scp stuff.txt", "scp staging:", "scp stage-2:"]);
        assert_eq!(offer("scp stuff.txt i"), ["scp stuff.txt inner:"]);
        for none in ["ssh -p s", "ssh staging s", "scp inner:s"] {
            assert!(offer(none).is_empty(), "{none}");
        }
    }

    #[test]
    fn what_git_has() {
        let d = Dir::new();
        let w = d.path();
        let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(w).args(["-c", "user.name=a", "-c", "user.email=a@b.c"]).args(args).output().unwrap().status.success(), "{args:?}");
        assert!(offer("git add ", w).is_empty()); // no repository
        git(&["init", "-q", "-b", "main"]);
        put(w, &["a.txt", "b.txt", "sub/c.txt", ".gitignore"]);
        std::fs::write(w.join(".gitignore"), "*.log\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "x"]);
        git(&["branch", "feature/login"]);
        git(&["remote", "add", "fork", "x"]);
        git(&["remote", "add", "origin", "x"]);
        std::fs::write(w.join("a.txt"), "changed").unwrap();
        put(w, &["new file", "new/x", "x.log"]);
        assert_eq!(sorted(offer("git add ", w)), ["git add a.txt", "git add new/", "git add new\\ file"]);
        assert_eq!(sorted(offer("git add a.txt ", w)), ["git add a.txt new/", "git add a.txt new\\ file"]);
        assert_eq!(offer("git add new/", w), ["git add new/x"]);
        assert_eq!(offer("git diff ", w), ["git diff a.txt", "git diff feature/login"]);
        std::fs::write(w.join("sub/c.txt"), "changed").unwrap();
        assert_eq!(offer("git add c", &w.join("sub")), ["git add c.txt"]); // from where you are
        git(&["add", "a.txt"]);
        assert_eq!(offer("git diff --cached ", w), ["git diff --cached a.txt"]);
        assert_eq!(offer("git switch ", w), ["git switch feature/login"]); // not the one you're on
        assert_eq!(offer("git push ", w), ["git push origin", "git push fork"]);
        assert_eq!(offer("git push -u origin ", w), ["git push -u origin main", "git push -u origin feature/login"]);
        for none in ["git switch -c f", "git commit ", "git "] {
            assert!(offer(none, w).is_empty(), "{none}");
        }
    }
}
