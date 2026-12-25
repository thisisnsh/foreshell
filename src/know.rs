//! What foreshell learns from, and moving connections to another computer.
//!
//! The shell's own history is always used to complete what's being typed. Connections start
//! from the template, and people choose whether that history shapes them too. Whatever they
//! choose, every command that runs from then on does.
//!
//! None of this may run while the background process does: it saves what it knows when it stops.
use crate::config::{Cfg, Home};
use crate::links::{self, Links, Problem};
use crate::follow::Follow;
use crate::store::{self, Store};
use crate::{engine, providers, starters, train, util};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

fn failed(what: &str) -> impl Fn(rusqlite::Error) -> Problem + '_ {
    move |e| Problem(format!("Couldn't {what}: {e}"))
}

// ------------------------------------------------------------------- history
pub struct Found {
    pub path: PathBuf,
    pub commands: usize,
    pub skipped: usize,
}

/// Read the shell's own history, instead of what was read from it before.
pub fn read_histories(store: &Store, file: Option<&Path>) -> Result<Vec<Found>, Problem> {
    let files = match file {
        Some(f) if !f.is_file() => return Err(Problem(format!("There is no file {}", f.display()))),
        Some(f) => vec![(if f.to_string_lossy().contains("bash") { "bash" } else { "zsh" }, f.to_owned())],
        None => store::default_history_files(),
    };
    let oops = failed("read the history");
    let before = store.first_live_ts().map_err(&oops)?.map(f64::floor); // the file has whole seconds
    let (mut all, mut found) = (vec![], vec![]);
    for (kind, path) in files {
        let entries = store::read_history(kind, &path);
        let end = path.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let evs = store::history_to_events(&entries, before, end.map_or_else(util::now, |d| d.as_secs_f64()), "import", "import");
        found.push(Found { path, commands: evs.len(), skipped: entries.len() - evs.len() });
        all.extend(evs);
    }
    if !all.is_empty() {
        let first = store.count(Some("import")).map_err(&oops)? == 0;
        store.replace_import(&all, before.unwrap_or(f64::MAX)).map_err(&oops)?;
        if first {
            store.set_read().map_err(&oops)?;
        }
        if before.is_none() && file.is_none() {
            store.set_mark(util::now()).map_err(&oops)?;
        }
    }
    Ok(found)
}

/// Learn the ranking from every recorded command, if there are any.
pub fn rank(home: &Home, store: &Store) -> Result<(), Problem> {
    let events = store.all().map_err(failed("read the history"))?;
    if events.is_empty() {
        return Ok(());
    }
    train::train(&events, 2).save_weights(&home.weights()).map_err(|e| Problem(format!("Couldn't save the ranking: {e}")))
}

pub fn learn(home: &Home, file: Option<&Path>) -> Result<Vec<Found>, Problem> {
    let store = Store::open(&home.db()).map_err(failed("open the history"))?;
    let found = read_histories(&store, file)?;
    if found.iter().any(|f| f.commands > 0) {
        rank(home, &store)?;
    }
    Ok(found)
}

/// Make connections from the template and everything that ran, or from the template alone.
/// Nothing is deleted, so this can be changed back at any time. Either way they learn from
/// whatever runs next. Turning it on reads the shell's history again, and returns what was read.
pub fn use_history(home: &Home, yes: bool) -> Result<Vec<Found>, Problem> {
    let oops = failed("change that");
    let store = Store::open(&home.db()).map_err(&oops)?;
    let read = yes && (store.count(Some("import")).map_err(&oops)? == 0 || store.may_read_again().map_err(&oops)?);
    let found = if read { learn(home, None)? } else { vec![] };
    store.set_since(if yes { 0.0 } else { util::now() }).map_err(&oops)?;
    Ok(found)
}

pub fn uses_history(home: &Home) -> bool {
    Store::open(&home.db()).and_then(|s| s.since_mark()).map_or(true, |t| t.unwrap_or(0.0) == 0.0)
}

/// Connections as the background process has them, for when it can't be asked.
pub fn connections(home: &Home) -> Result<Follow, Problem> {
    let store = Store::open(&home.db()).map_err(failed("open the history"))?;
    let (events, since) = store.all().and_then(|e| Ok((e, store.since_mark()?.unwrap_or(0.0)))).map_err(failed("read the history"))?;
    Ok(engine::connections(home, &Cfg::of(&home.load()), &Links::open(&home.links()), &events, since, &HashSet::new()))
}

// --------------------------------------------------------- export and import
pub const FILE: &str = "~/foreshell-connections.json";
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

/// The person's own connections, and how likely the others turned out to be.
pub fn export(home: &Home) -> Result<Value, Problem> {
    let mine = Links::open(&home.links());
    if let Some(e) = mine.error {
        return Err(Problem(e));
    }
    let row = |when: &str, then: &str, score: i64| json!({"when": when, "then": then, "score": score});
    let mut learned = vec![];
    for g in connections(home)?.table() {
        for o in g["options"].as_array().into_iter().flatten() {
            let (when, then) = (o["when"].as_str().unwrap_or(""), o["then"].as_str().unwrap_or(""));
            // Templates nobody here has used are there on the other side too.
            if o["kind"] == "yours" || (o["kind"] == "starter" && o["count"] == 0) {
                continue;
            }
            let good = [when, then].iter().all(|c| travels(c) && starters::runnable(c)) && !providers::is_destructive(then);
            if good && links::validate(&json!(when), &json!(then), &o["score"]).is_ok() {
                learned.push(row(when, then, o["score"].as_i64().unwrap_or(1)));
            }
        }
    }
    Ok(json!({
        "foreshell": 1,
        "yours": mine.items.iter().map(|x| row(&x.when, &x.then, x.score)).collect::<Vec<_>>(),
        "learned": learned,
    }))
}

fn count(v: &Value, key: &str) -> usize {
    v[key].as_array().map_or(0, Vec::len)
}

/// Returns how many of the person's own connections it has, and how many learned ones.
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
        return Err(no("it isn't a file of connections".into()));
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
        format!("Imported {} of your own connections and {} learned ones{skipped}", self.yours.len(), self.learned)
    }
}

/// Add the connections in a file to what's here. Where both have one, the file's score counts.
/// Takes what `export` writes, and a plain list like connections.json.
pub fn import(home: &Home, path: &Path) -> Result<Imported, Problem> {
    let v = read(path)?;
    let list = |v: &Value| v.as_array().cloned();
    let (yours, learned) = match (list(&v), v.get("foreshell")) {
        (Some(rows), _) => (rows, vec![]),
        (None, Some(n)) if n.as_i64() == Some(1) => (list(&v["yours"]).unwrap_or_default(), list(&v["learned"]).unwrap_or_default()),
        (None, Some(_)) => return Err("That file is from a newer foreshell. Update this one first.".into()),
        _ => return Err("That file has no connections in it.".into()),
    };
    let mut res = Imported::default();
    let mut check = |rows: Vec<Value>, own: bool| -> Vec<(String, String, i64)> {
        let n = rows.len();
        let good: Vec<_> = rows
            .iter()
            .filter_map(|r| links::validate(&r["when"], &r["then"], r.get("score").unwrap_or(&json!(links::DEFAULT_SCORE))).ok())
            .filter(|x| !(x.0.clone() + &x.1).contains(char::is_control)) // could disguise what it does
            .filter(|x| own || !providers::is_destructive(&x.1))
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
    (res.yours, res.learned) = (yours, learned.len());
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
            let found = learn(&home, Some(&hist)).unwrap();
            assert!(found.len() == 1 && found[0].commands == 3 && home.weights().exists());
            assert_eq!(cmds(&home), ["make one", "make two", "in another tab", "seen live"]); // each once
        }
        // An empty history is no reason to lose what was read before.
        std::fs::write(&hist, "").unwrap();
        assert_eq!(learn(&home, Some(&hist)).unwrap()[0].commands, 0);
        assert_eq!(cmds(&home).len(), 4);
        assert!(learn(&home, Some(&d.path().join("nothing"))).is_err());
        // What was forgotten is still in the shell's file, so that isn't read again by itself.
        assert!(store.may_read_again().unwrap());
        store.forget("make one").unwrap();
        assert!(!store.may_read_again().unwrap());
        use_history(&home, true).unwrap();
        assert!(!cmds(&home).contains(&"make one".into()));
    }

    #[test]
    fn connections_with_or_without_history() {
        let d = Dir::new();
        let (home, now) = (d.home(), util::now());
        let store = Store::open(&home.db()).unwrap();
        for n in 0..6 {
            store.add_many(&[ev(now - 900.0 + n as f64, "make", "import"), ev(now - 900.0 + n as f64 + 0.5, "make old", "import")]).unwrap();
        }
        let next = || connections(&home).unwrap().after("make", &mut || None).into_iter().map(|n| n.cmd).collect::<Vec<_>>();
        assert!(uses_history(&home) && next()[0] == "make old");
        use_history(&home, false).unwrap();
        assert!(!uses_history(&home) && next() == ["make test"]); // the template
        for n in 0..6 {
            store.add_many(&[ev(now + 10.0 + n as f64, "make", "live"), ev(now + 10.5 + n as f64, "make new", "live")]).unwrap();
        }
        assert_eq!(next()[0], "make new"); // it goes on learning
        use_history(&home, true).unwrap();
        assert!(next().contains(&"make old".into()) && cmds(&home).len() == 24); // and nothing was lost
    }

    #[test]
    fn moves_to_another_computer() {
        let (a, b) = (Dir::new(), Dir::new());
        let store = Store::open(&a.home().db()).unwrap();
        let mut evs = vec![];
        for n in 0..6 {
            for c in ["mkdir aa", "cd aa", "ls -la", "cat notes.md", "ls -la", "cat https://x.example/a", "pwd", "sh /srv/deadbeef00/x"] {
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
            assert!(mine.len() == 1 && mine[0].score == 77); // not twice
        }
        let next = connections(&b.home()).unwrap().after("cat notes.md", &mut || None);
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
            "learned": [{"when": "ls", "then": "rm -rf x", "score": 90}, {"when": "ls", "then": "pwd", "score": 900}, {"when": "ls", "then": "pwd", "score": 9}]}"#).unwrap();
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
