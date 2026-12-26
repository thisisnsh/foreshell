//! Names that exist already, to complete what's typed with something you never used: files and
//! folders, make targets, SSH hosts, and what git has. All of it is only read. Nothing here runs
//! `make`, which could run what's in the Makefile of a repository you just cloned.
use crate::{shellparse as sp, util};
use crate::sources::names::{List, Name};
use std::path::Path;

/// Of one list, for one line.
const MOST: usize = 100;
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

/// The word that's being typed.
struct Word<'a> {
    before: &'a str, // the line up to it
    raw: &'a str,
    value: String,
    quote: Option<char>, // still open
}

/// What could be typed there.
pub(super) enum Kind {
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

pub(super) struct Input<'a> {
    pub program: &'a str,
    pub given: Vec<&'a str>,
    pub plain: Vec<&'a str>,
    pub cwd: &'a Path,
    word: &'a Word<'a>,
}

impl Input<'_> {
    pub fn value(&self) -> &str { &self.word.value }
    pub fn quoted(&self) -> bool { self.word.quote.is_some() }
    pub fn path_start(&self) -> usize { self.value().rfind('/').map_or(0, |i| i + 1) }

    pub fn flag(&self, flags: &[&str]) -> bool {
        self.given.iter().any(|arg| flags.contains(arg))
    }

    pub fn path(&self, folders: bool, programs: bool, endings: &'static [&'static str]) -> Vec<(List, Kind)> {
        let v = self.value();
        let to = self.path_start();
        let dir = match v[..to].strip_prefix("~/") {
            Some(rest) if self.word.raw.starts_with("~/") => util::home_dir().join(rest),
            None if !v.starts_with('~') => self.cwd.join(&v[..to]),
            _ => return vec![],
        };
        vec![(List::Files(dir), Kind::Path { folders, programs, endings })]
    }
}

fn wanted(args: &[sp::Tok], word: &Word, cwd: &Path) -> Vec<(List, Kind)> {
    let program = args.first().map_or("", |t| t.value.as_str());
    let given: Vec<_> = args.iter().skip(1).filter(|t| !t.op).map(|t| t.value.as_str()).collect();
    let plain = given.iter().copied().filter(|a| !a.starts_with('-')).collect();
    let input = Input { program, given, plain, cwd, word };
    if word.value.starts_with('-') { return vec![]; }
    if program.is_empty() {
        return if input.path_start() > 0 { input.path(false, true, &[]) } else { vec![] };
    }
    if args.last().is_some_and(|t| t.op) {
        return input.path(false, false, &[]);
    }
    super::handler(program).map_or_else(|| generic(&input), |handler| handler(&input))
}

fn generic(input: &Input) -> Vec<(List, Kind)> {
    let (v, to) = (input.value(), input.path_start());
    let path = |folders, programs, endings| input.path(folders, programs, endings);
    match input.program {
        "touch" if v.is_empty() => vec![], // wait for the start of a new name
        _ if FOLDERS.contains(&input.program) => if input.plain.is_empty() { path(true, false, &[]) } else { vec![] },
        _ => {
            let endings = endings(input.program);
            let first = input.plain.is_empty();
            if !endings.is_empty() && !first && to == 0 {
                return vec![]; // for the script, and only it knows
            }
            if to > 0 || listed(FILES, input.program) || !first && listed(FILES_LATER, input.program) {
                // `python3 -m`, `bash -c`: not a file
                if !endings.is_empty() && input.flag(&["-m", "-c", "-e"]) { return vec![]; }
                return path(false, false, if first { endings } else { &[] });
            }
            vec![]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;
    use crate::sources::names::hosts;
    use std::time::{SystemTime, Duration};
    use std::process::Command;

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
