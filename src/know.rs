//! Where foreshell starts from, and moving what it knows to another computer.
//!
//! Everyone starts with the built-in connections. Their shell history is read only when they ask.
//! Whatever they choose, every command that runs from then on is learned from.
//!
//! None of this may run while the background process does: it saves what it knows when it stops.
use crate::config::Home;
use crate::links::{self, Links, Problem};
use crate::starters::{self, Templates};
use crate::store::{self, Store};
use crate::{providers, stats, train, util};
use serde_json::{json, Value};
use std::collections::HashMap;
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
        store.replace_import(&all, before.unwrap_or(f64::MAX)).map_err(&oops)?;
        if before.is_none() && file.is_none() {
            store.set_mark(util::now()).map_err(&oops)?;
        }
    }
    Ok(found)
}

/// Learn the ranking from every recorded command. None if there are none.
pub fn rank(home: &Home, store: &Store, passes: u32) -> Result<Option<(usize, u64)>, Problem> {
    let events = store.all().map_err(failed("read the history"))?;
    if events.is_empty() {
        return Ok(None);
    }
    let model = train::train(&events, passes);
    model.save_weights(&home.weights()).map_err(|e| Problem(format!("Couldn't save the ranking: {e}")))?;
    Ok(Some((events.len(), model.updates)))
}

pub fn learn(home: &Home, file: Option<&Path>) -> Result<Vec<Found>, Problem> {
    let store = Store::open(&home.db()).map_err(failed("open the history"))?;
    let found = read_histories(&store, file)?;
    if found.iter().any(|f| f.commands > 0) {
        rank(home, &store, 2)?;
    }
    Ok(found)
}

/// Forget everything learned or imported. Someone's own connections and settings stay.
pub fn start_over(home: &Home) -> Result<(), Problem> {
    Store::open(&home.db()).and_then(|s| s.start_over(util::now())).map_err(failed("clear the history"))?;
    for f in [home.weights(), home.templates()] {
        match std::fs::remove_file(&f) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(Problem(format!("Couldn't delete {}: {e}", f.display()))),
            _ => {}
        }
    }
    Ok(())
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
    let events = Store::open(&home.db()).and_then(|s| s.all()).map_err(failed("read the history"))?;
    let mut templates = Templates::open(home);
    let mut last: HashMap<&str, &str> = HashMap::new();
    for e in &events {
        if let Some(prev) = last.insert(&e.session, &e.cmd) {
            templates.observe(prev, &e.cmd);
        }
    }
    let row = |when: &str, then: &str, score: i64| json!({"when": when, "then": then, "score": score});
    let mut learned = templates.changed();
    for l in links::learned(&stats::transitions(&events), 3) {
        let good = l.score >= 10 && [&l.when, &l.then].iter().all(|c| travels(c) && starters::runnable(c)) && !providers::is_destructive(&l.then);
        if good && links::validate(&json!(l.when), &json!(l.then), &json!(l.score)).is_ok() && !templates.has(&l.example, &l.when, &l.then) {
            learned.push((l.when, l.then, l.score));
        }
    }
    Ok(json!({
        "foreshell": 1,
        "yours": mine.items.iter().map(|x| row(&x.when, &x.then, x.score)).collect::<Vec<_>>(),
        "learned": learned.iter().map(|(a, b, s)| row(a, b, *s)).collect::<Vec<_>>(),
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
    fn learns_from_history_and_starts_over() {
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

        Links::open(&home.links()).put(&json!("a"), &json!("b"), &json!(70), None).unwrap();
        Links::open(&home.templates()).put(&json!("c"), &json!("d"), &json!(70), None).unwrap();
        for _ in 0..2 {
            start_over(&home).unwrap();
            assert!(cmds(&home).is_empty() && !home.weights().exists() && !home.templates().exists());
        }
        assert_eq!(Links::open(&home.links()).items.len(), 1);
        assert!(store.mark().unwrap().unwrap() >= now); // the history file isn't picked up by itself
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
        assert_eq!(text.matches("cd {").count(), 1, "{text}"); // built in already, now with this person's score
        export_to(&a.home(), &file).unwrap(); // its own file can be replaced

        Links::open(&b.home().links()).put(&json!("make {x}"), &json!("make test"), &json!(5), None).unwrap();
        for _ in 0..2 {
            let got = import(&b.home(), &file).unwrap();
            assert_eq!((got.yours, got.learned, got.skipped), (vec![("make {x}".into(), "make test".into(), 77)], learned, 0));
            let mine = Links::open(&b.home().links()).items;
            assert!(mine.len() == 1 && mine[0].score == 77); // not twice
        }
        let score = |t: &Templates| t.after("mkdir q", &mut || None).iter().find(|c| c.0 == "cd q").unwrap().1;
        assert!(score(&Templates::open(&b.home())) > 90.0);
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
