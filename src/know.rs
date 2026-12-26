//! What foreshell learns from, and moving suggestions to another computer.
use crate::config::{Cfg, Home};
use crate::links::{self, Links, Problem};
use crate::store::{self, Store};
use crate::tree::Tree;
use crate::{engine, providers, starters, util};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

fn failed(what: &str) -> impl Fn(rusqlite::Error) -> Problem + '_ {
    move |e| Problem(format!("Couldn't {what}: {e}"))
}

// ------------------------------------------------------------------- history
/// Read the shell's own history, instead of what was read from it before. Returns how many commands
/// there were.
pub fn read_histories(store: &Store, file: Option<&Path>) -> Result<usize, Problem> {
    let files = match file {
        Some(f) if !f.is_file() => return Err(Problem(format!("There is no file {}", f.display()))),
        Some(f) => vec![(if f.to_string_lossy().contains("bash") { "bash" } else { "zsh" }, f.to_owned())],
        None => store::default_history_files(),
    };
    let oops = failed("read the history");
    let before = store.first_live_ts().map_err(&oops)?.map(f64::floor); // the file has whole seconds
    let mut all = vec![];
    for (kind, path) in files {
        let entries = store::read_history(kind, &path);
        let end = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        all.extend(store::history_to_events(&entries, before, end.map_or_else(util::now, |d| d.as_secs_f64()), "import", "import"));
    }
    if !all.is_empty() {
        let first = store.count(Some("import")).map_err(&oops)? == 0;
        store.replace_import(&all, before.unwrap_or(f64::MAX)).map_err(&oops)?;
        if first {
            store.note("nothing_forgotten").map_err(&oops)?;
        }
        store.note(LINES).map_err(&oops)?;
        if before.is_none() && file.is_none() {
            store.set_mark(util::now()).map_err(&oops)?;
        }
    }
    Ok(all.len())
}

/// Set once commands that go on over several lines were read too. Up to 0.2 they were left out.
const LINES: &str = "several_lines";

/// Read those from the shells' history now. Not if something was forgotten, because it could be in
/// one of them. That shows: what's in the file but isn't known.
pub fn read_long_ones(store: &Store, files: &[(&str, PathBuf)]) -> rusqlite::Result<usize> {
    if store.has(LINES)? {
        return Ok(0);
    }
    let known = store.all()?;
    let mut new = vec![];
    if known.iter().any(|e| e.source == "import") {
        let cmds: HashSet<&str> = known.iter().map(|e| e.cmd.as_str()).collect();
        let mark = store.mark()?.unwrap_or(0.0);
        for (kind, path) in files {
            let entries: Vec<_> = store::read_history(kind, path).into_iter().filter(|e| e.ts.is_some_and(|t| t <= mark)).collect();
            let (long, short): (Vec<_>, Vec<_>) = entries.into_iter().partition(|e| e.cmd.contains('\n'));
            let gone = |e: &store::Entry| store::is_usable(&e.cmd) && !cmds.contains(e.cmd.as_str());
            if store.nothing_forgotten()? || !short.iter().any(gone) {
                new.extend(store::history_to_events(&long, None, 0.0, "lines", "file"));
            }
        }
    }
    // Where they ran: in the tab of the one before.
    for e in &mut new {
        let i = known.partition_point(|k| k.ts <= e.ts);
        if let Some(k) = known[..i].last().filter(|k| e.ts - k.ts < 1200.0) {
            (e.session, e.cwd) = (k.session.clone(), k.cwd.clone());
        }
    }
    store.add_many(&new)?;
    store.note(LINES)?;
    Ok(new.len())
}

/// The tree as the background process has it, for when it can't be asked.
pub fn tree(home: &Home) -> Result<Tree, Problem> {
    let store = Store::open(&home.db()).map_err(failed("open the history"))?;
    let events = store.all().map_err(failed("read the history"))?;
    let mut tree = engine::tree(home, &Links::open(&home.links()), &events);
    tree.ai = providers::works(home, &Cfg::of(&home.load()).llm);
    Ok(tree)
}

// --------------------------------------------------------- export and import
pub const FILE: &str = "~/foreshell-suggestions.json";
const MAX_BYTES: u64 = 4_000_000;

pub fn expand(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => util::home_dir().join(rest),
        None => PathBuf::from(path),
    }
}

/// Would this mean anything on another computer? Not with web addresses, ids, someone's folders
/// or long texts in it, which also tend to be private.
fn travels(cmd: &str) -> bool {
    static ID: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"[0-9a-fA-F]{7,}|[0-9a-f]{4,}-[0-9a-f]{4,}|\d{5,}|\d+\.\d+\.\d+\.\d+|\S@\S|\S:/|/(Users|home)/").unwrap());
    store::is_usable(cmd)
        && !cmd.contains(&*util::home_dir().to_string_lossy())
        && !ID.is_match(cmd)
        && cmd.split_whitespace().all(|w| util::len(w) <= 30)
        && util::len(cmd) <= 80
}

/// The person's own suggestions, and how often the others turned out to be right.
pub fn export(home: &Home) -> Result<Value, Problem> {
    let mine = Links::open(&home.links());
    if let Some(e) = mine.error {
        return Err(Problem(e));
    }
    let row = |when: &str, then: &str, count: i64| json!({"when": when, "then": then, "count": count});
    let mut learned = vec![];
    for g in tree(home)?.table() {
        for o in g["options"].as_array().into_iter().flatten() {
            let (when, then) = (o["when"].as_str().unwrap_or(""), o["then"].as_str().unwrap_or(""));
            // Common ones nobody here has used are there on the other side too.
            if o["kind"] != "learned" {
                continue;
            }
            let good = [when, then].iter().all(|c| travels(c) && starters::runnable(c)) && !providers::is_destructive(then);
            if good && links::validate(&json!(when), &json!(then), &o["count"]).is_ok() {
                learned.push(row(when, then, o["count"].as_i64().unwrap_or(1)));
            }
        }
    }
    Ok(json!({
        "foreshell": 1,
        "yours": mine.items.iter().map(|x| {
            let mut r = x.json();
            r.as_object_mut().unwrap().retain(|k, _| k != "ts" && k != "id");
            r
        }).collect::<Vec<_>>(),
        "learned": learned,
    }))
}

fn count(v: &Value, key: &str) -> usize {
    v[key].as_array().map_or(0, Vec::len)
}

/// Returns how many of the person's own suggestions it has, and how many learned ones.
pub fn export_to(home: &Home, path: &Path) -> Result<(usize, usize), Problem> {
    // Another file with this name isn't ours to replace.
    if path.exists() && !read(path).is_ok_and(|v| v.get("foreshell").is_some()) {
        return Err(Problem(format!("{} is something else. Choose another name", path.display())));
    }
    let v = export(home)?;
    util::replace_file(path, &(serde_json::to_string_pretty(&v).unwrap() + "\n"), 0o600)
        .map_err(|e| Problem(format!("Couldn't write {}: {e}", path.display())))?;
    Ok((count(&v, "yours"), count(&v, "learned")))
}

fn read(path: &Path) -> Result<Value, Problem> {
    let no = |e: String| Problem(format!("Couldn't read {}: {e}", path.display()));
    let meta = path.metadata().map_err(|e| no(e.to_string()))?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err(no("it isn't a file of suggestions".into()));
    }
    serde_json::from_slice(&std::fs::read(path).map_err(|e| no(e.to_string()))?).map_err(|e| no(e.to_string()))
}

#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub yours: Vec<(String, String, i64)>,
    pub learned: usize,
    pub skipped: usize,
}

impl Imported {
    pub fn words(&self) -> String {
        let skipped = if self.skipped > 0 { format!(", and skipped {} that can't be used", self.skipped) } else { String::new() };
        format!("Imported {} of your own suggestions and {} learned ones{skipped}", self.yours.len(), self.learned)
    }
}

/// Add the suggestions in a file to what's here. Where both have one, the file's count is used.
/// Takes what `export` writes, and a plain list like suggestions.json.
pub fn import(home: &Home, path: &Path) -> Result<Imported, Problem> {
    let v = read(path)?;
    let list = |v: &Value| v.as_array().cloned();
    let (yours, learned) = match (list(&v), v.get("foreshell")) {
        (Some(rows), _) => (rows, vec![]),
        (None, Some(n)) if n.as_i64() == Some(1) => (list(&v["yours"]).unwrap_or_default(), list(&v["learned"]).unwrap_or_default()),
        (None, Some(_)) => return Err("That file is from a newer foreshell. Update this one first.".into()),
        _ => return Err("That file has no suggestions in it.".into()),
    };
    let mut res = Imported::default();
    let mut check = |rows: Vec<Value>, own: bool| -> Vec<links::Link> {
        let n = rows.len();
        let good: Vec<_> = rows
            .iter()
            .filter_map(|r| links::Link::from_row(r).ok())
            .filter(|x| !(x.when.clone() + &x.then).contains(char::is_control)) // could disguise what it does
            .filter(|x| own || !providers::is_destructive(&x.then))
            .collect();
        res.skipped += n - good.len();
        good
    };
    let (yours, learned) = (check(yours, true), check(learned, false));
    home.ensure();
    if !yours.is_empty() {
        Links::open(&home.links()).merge(&yours)?;
    }
    if !learned.is_empty() {
        Links::open(&home.templates()).merge(&learned)?;
    }
    res.yours = yours.into_iter().map(|x| (x.when, x.then, x.count)).collect();
    res.learned = learned.len();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Event;
    use crate::testing::Dir;

    fn ev(ts: f64, cmd: &str, source: &str) -> Event {
        Event { ts, session: "s".into(), cmd: cmd.into(), exit: Some(0), source: source.into(), ..Default::default() }
    }

    fn cmds(home: &Home) -> Vec<String> {
        Store::open(&home.db()).unwrap().all().unwrap().into_iter().map(|e| e.cmd).collect()
    }

    #[test]
    fn reads_history_once() {
        let d = Dir::new();
        let (home, hist, now) = (d.home(), d.path().join("zsh_history"), util::now());
        let line = |ago: f64, c: &str| format!(": {}:0;{c}\n", (now - ago) as i64);
        std::fs::write(&hist, line(900.0, "make one") + &line(800.0, "make two") + &line(700.0, "in another tab") + &line(100.0, "seen live")).unwrap();
        let store = Store::open(&home.db()).unwrap();
        store.add_many(&[ev(now - 700.0, "in another tab", "file"), ev(now - 100.0, "seen live", "live")]).unwrap();
        for _ in 0..2 {
            assert_eq!(read_histories(&store, Some(&hist)).unwrap(), 3);
            assert_eq!(cmds(&home), ["make one", "make two", "in another tab", "seen live"]); // each once
        }
        // An empty history is no reason to lose what was read before.
        std::fs::write(&hist, "").unwrap();
        assert_eq!(read_histories(&store, Some(&hist)).unwrap(), 0);
        assert_eq!(cmds(&home).len(), 4);
        assert!(read_histories(&store, Some(&d.path().join("nothing"))).is_err());
    }

    #[test]
    fn long_commands_are_read_later_too() {
        let line = |ts: i64, c: &str| format!(": {ts}:0;{}\n", c.replace('\n', "\\\n"));
        let hist = line(1000, "make one") + &line(1010, "gh api x |\n  jq .a") + &line(1020, "make two") + &line(9000, "gh api later |\n jq .b");
        let go = |known: &[&str], forgotten: Option<&str>, live: bool| {
            let d = Dir::new();
            let (home, file) = (d.home(), d.path().join("h"));
            std::fs::write(&file, &hist).unwrap();
            let store = Store::open(&home.db()).unwrap();
            let evs: Vec<_> = known.iter().enumerate().map(|(i, c)| Event { cwd: Some("/w".into()), ..ev(1000.0 + 20.0 * i as f64, c, if live { "live" } else { "import" }) }).collect();
            store.add_many(&evs).unwrap();
            store.set_mark(5000.0).unwrap();
            forgotten.map(|t| store.forget(t).unwrap());
            let n = read_long_ones(&store, &[("zsh", file.clone())]).unwrap();
            assert_eq!(read_long_ones(&store, &[("zsh", file)]).unwrap(), 0); // only once
            (n, store.all().unwrap().into_iter().find(|e| e.cmd == "gh api x | jq .a").map(|e| (e.session, e.cwd)))
        };
        assert_eq!(go(&["make one", "make two"], None, false), (1, Some(("s".into(), Some("/w".into())))));
        assert_eq!(go(&["make one", "make two"], Some("two"), false), (0, None)); // it could have been in there
        assert_eq!(go(&["make one", "make two"], None, true), (0, None)); // they never wanted it read
    }

    #[test]
    fn preferences_survive_export() {
        let (a, b) = (Dir::new(), Dir::new());
        let mut mine = Links::open(&a.home().links());
        mine.teach("make test", "git status", None).unwrap();
        mine.prefer("make test", Some("git status")).unwrap();
        let path = a.path().join("export.json");
        export_to(&a.home(), &path).unwrap();
        import(&b.home(), &path).unwrap();
        let restored = Links::open(&b.home().links());
        assert!(restored.items[0].preferred && restored.items[0].origin == links::Origin::Taught);
    }

    #[test]
    fn moves_to_another_computer() {
        let (a, b) = (Dir::new(), Dir::new());
        let store = Store::open(&a.home().db()).unwrap();
        let mut evs = vec![];
        for n in 0..6 {
            for c in ["mkdir aa", "cd aa", "ls -la", "cat notes.md", "ls -la", "less https://x.example/a", "pwd", "sh /srv/deadbeef00/x"] {
                evs.push(ev(1e9 + n as f64 * 100.0 + evs.len() as f64, c, "live"));
            }
        }
        store.add_many(&evs).unwrap();
        Links::open(&a.home().links()).put(&json!("make {x}"), &json!("make test"), &json!(77), None).unwrap();
        let file = a.path().join("out.json");
        let (yours, learned) = export_to(&a.home(), &file).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(yours == 1 && learned > 1 && text.contains("cat notes.md"), "{text}");
        assert!(!text.contains("example") && !text.contains("deadbeef"), "{text}"); // private, and no use elsewhere
        export_to(&a.home(), &file).unwrap(); // its own file can be replaced

        Links::open(&b.home().links()).put(&json!("make {x}"), &json!("make test"), &json!(5), None).unwrap();
        for _ in 0..2 {
            let got = import(&b.home(), &file).unwrap();
            assert_eq!((got.yours, got.learned, got.skipped), (vec![("make {x}".into(), "make test".into(), 77)], learned, 0));
            let mine = Links::open(&b.home().links()).items;
            assert!(mine.len() == 1 && mine[0].count == 77); // not twice
        }
        let next = tree(&b.home()).unwrap().rank(&["cat notes.md"], None, "");
        assert_eq!(next[0].cmd, "ls -la");
        assert_eq!(cmds(&b.home()).len(), 0);
    }

    #[test]
    fn is_careful_with_files() {
        let d = Dir::new();
        let (home, f) = (d.home(), d.path().join("f.json"));
        let go = |text: &str| {
            std::fs::write(&f, text).unwrap();
            import(&home, &f)
        };
        for bad in ["", "{}", "3", "[", r#"{"foreshell": 2, "yours": []}"#] {
            assert!(go(bad).is_err(), "{bad}");
        }
        let got = go(r#"{"foreshell": 1, "yours": [{"when": "a", "then": "b"}, {"when": "a"}, 7, {"when": "a", "then": "b\u001b[8m"}],
            "learned": [{"when": "ls", "then": "rm -rf x", "score": 90}, {"when": "ls", "then": "pwd", "score": 9000}, {"when": "ls", "then": "pwd", "score": 9}]}"#).unwrap();
        assert_eq!((got.yours.len(), got.learned, got.skipped), (1, 1, 5));
        assert_eq!(go(r#"[{"id": 9, "when": "x", "then": "y", "score": 3}]"#).unwrap().yours.len(), 1);
        assert_eq!(Links::open(&home.links()).items.len(), 2);
        // Never over someone's other files.
        std::fs::write(&f, "my notes").unwrap();
        assert!(export_to(&home, &f).is_err() && std::fs::read_to_string(&f).unwrap() == "my notes");
        assert!(import(&home, d.path()).is_err());
        // A broken file of their own is left alone.
        std::fs::write(home.links(), "[oops").unwrap();
        assert!(go(r#"[{"when": "x", "then": "y"}]"#).is_err() && std::fs::read_to_string(home.links()).unwrap() == "[oops");
    }
}
