//! The local log of commands (SQLite), importing shell history, and the secret filter.
//! Nothing here ever leaves the machine.
use crate::util::{self, lock};
use regex::Regex;
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::collections::HashMap;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Event {
    pub ts: f64,
    pub session: String,
    pub cwd: Option<String>,
    pub cmd: String,
    pub exit: Option<i64>,
    pub duration_ms: Option<i64>,
    pub source: String,
}

impl Event {
    pub fn failed(&self) -> bool {
        !matches!(self.exit, None | Some(0))
    }
}

const SECRETS: &[&str] = &[
    r##"(?i)\b[\w-]*(api[_-]?key|token|secret|passw(or)?d|passwd|private[_-]?key|access[_-]?key|credential)s?[\w-]*\s*[=:]\s*\S+"##,
    r##"(?i)--(password|passwd|token|secret|api-key)[= ]\S+"##,
    r##"(?i)\bbearer\s+[a-z0-9._~+/=-]{12,}"##,
    r##"(?i)\bauthorization:\s*\S+"##,
    r##"\b(sk|pk|rk)[-_][A-Za-z0-9_-]{16,}"##,
    r##"\bgh[pousr]_[A-Za-z0-9]{20,}"##,
    r##"\bgithub_pat_[A-Za-z0-9_]{20,}"##,
    r##"\bxox[abprs]-[A-Za-z0-9-]{10,}"##,
    r##"\bAKIA[0-9A-Z]{16}\b"##,
    r##"\bAIza[0-9A-Za-z_-]{30,}"##,
    r##"-----BEGIN [A-Z ]*PRIVATE KEY"##,
    r##"://[^/\s:@]+:[^/\s@]+@"##,
    r##"\b(ASIA|AROA)[0-9A-Z]{16}\b"##,
    r##"\b(glpat|npm|hf|pypi|dop_v1|shpat|sq0atp)[-_][A-Za-z0-9_-]{16,}"##,
    r##"\bSG\.[A-Za-z0-9_-]{16,}"##,
    r##"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\."##,
    r##"(?i)\b\w*(_pass|_pwd|passphrase)\s*=\s*\S+"##,
    r##"(?i)--(pass|passphrase|proxy-password|http-password|auth-token|access-token|secret-key|client-secret)[= ]\S+"##,
    r##"\b(mysql\w*|mariadb[\w-]*|mycli)\b[^|;&]*\s-p[^\s]+"##,
    r##"\baws\s+configure\s+set\s+\S*(secret|token|access_key)\S*\s+\S+"##,
    r##"\bsshpass\b[^|;&]*\s-p"##,
    r##"\b(docker|podman|nerdctl|helm|oc|az|buildah|skopeo|crane)\b[^|;&]*\blogin\b[^|;&]*\s-p[= ]?\S+"##,
    r##"\b(mongo|mongosh|mongodump|mongorestore)\b[^|;&]*\s-p[= ]?\S+"##,
    r##"\bredis-cli\b[^|;&]*\s(-a|--pass)[= ]?\S+"##,
    r##"\bldap\w+\b[^|;&]*\s-w[= ]?\S+"##,
    r##"\b(curl|wget)\b[^|;&]*\s(-[a-zA-Z]*[uU]|--user|--proxy-user)[= ]?[\"']?[^\s:\"']+:[^\s\"']+"##,
    r##"\b(http|https|xh)\b[^|;&]*\s(-a|--auth)[= ]?[\"']?[^\s:\"']+:[^\s\"']+"##,
    r##"\bsmbclient\b[^|;&]*%\S+"##,
    r##"\bopenssl\b[^|;&]*\bpass:\S+"##,
    r##"\b(zip|unzip)\b[^|;&]*\s-P[= ]?\S+"##,
    r##"\b7z\w*\b[^|;&]*\s-p\S+"##,
    r##"\bsecurity\b[^|;&]*(-password\b|unlock-keychain)[^|;&]*\s-[pw][= ]?\S+"##,
    r##"\bvault\s+login\s+[^\s-]"##,
    r##"\bgh\s+secret\s+set\b[^|;&]*\s(-b|--body)[= ]?\S+"##,
    r##"\becho\b[^|;&]*\|\s*sudo\s+-S"##,
];
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    let all: Vec<_> = SECRETS.iter().map(|p| format!("(?:{p})")).collect();
    Regex::new(&all.join("|")).unwrap()
});
/// `password hunter2hunter2`: a word that means secret, then something long with a digit in it.
static SECRET_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(password|passwd|secret|token|api[_-]?key|access[_-]?key|_authtoken)\s+").unwrap());

pub fn is_sensitive(cmd: &str) -> bool {
    SECRET.is_match(cmd)
        || SECRET_WORD.find_iter(cmd).any(|m| {
            let word = cmd[m.end()..].split(char::is_whitespace).next().unwrap_or("");
            word.chars().any(|c| c.is_numeric())
                && !word.starts_with(['/', '.', '-'])
                && word.chars().skip(1).take_while(|c| *c != '/').count() >= 11
        })
}

/// Commands to learn from and suggest: one line, not private, not secret.
pub fn is_usable(cmd: &str) -> bool {
    !cmd.trim().is_empty() && !cmd.starts_with(' ') && !cmd.contains('\n') && util::len(cmd) <= 400 && !is_sensitive(cmd)
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS events(
    id INTEGER PRIMARY KEY,
    ts REAL NOT NULL,
    session TEXT,
    cwd TEXT,
    cmd TEXT NOT NULL,
    exit INTEGER,
    duration_ms INTEGER,
    source TEXT NOT NULL DEFAULT 'live'
);
CREATE INDEX IF NOT EXISTS events_ts ON events(ts);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value REAL);
-- One row per command run while foreshell was active: did it help? The command itself is only in
-- events, with the same ts.
CREATE TABLE IF NOT EXISTS usage(
    id INTEGER PRIMARY KEY,
    ts REAL NOT NULL,
    cmd_len INTEGER NOT NULL,
    shown INTEGER NOT NULL,     -- something was offered
    was_right INTEGER NOT NULL, -- ... and the first of it is what ran
    accepted INTEGER NOT NULL,  -- a suggestion was accepted with a key
    saved INTEGER NOT NULL,     -- characters that didn't have to be typed
    source TEXT,                -- what the accepted suggestion came from
    typed INTEGER,              -- we saw it being typed, so it isn't from ↑ or pasted. NULL in rows
                                -- from when `shown` was about the empty prompt
    dismissed TEXT              -- the suggestion that was dismissed, if any
);
";
const USAGE_COLS: &str = "ts, cmd_len, shown, was_right, accepted, saved, source, typed, dismissed";
const COLS: &str = "ts, session, cwd, cmd, exit, duration_ms, source";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub ts: f64,
    pub cmd_len: i64,
    pub shown: bool,
    pub right: bool,
    pub accepted: bool,
    pub saved: i64,
    pub source: Option<String>,
    pub typed: Option<bool>,
    pub dismissed: Option<String>,
}

pub struct Store {
    db: Mutex<Connection>,
}

type Res<T> = rusqlite::Result<T>;

impl Store {
    pub fn open(path: &Path) -> Res<Store> {
        if let Some(d) = path.parent() {
            let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(d);
        }
        let db = Connection::open(path)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
        db.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))?; // deleted means gone from the file
        db.execute_batch(SCHEMA)?;
        if db.prepare("SELECT typed, dismissed FROM usage").is_err() {
            // From an older version. Another process may be adding them right now, so errors are fine.
            let _ = db.execute_batch("ALTER TABLE usage ADD COLUMN typed INTEGER");
            let _ = db.execute_batch("ALTER TABLE usage ADD COLUMN dismissed TEXT");
        }
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
        Ok(Store { db: Mutex::new(db) })
    }

    pub fn add_many(&self, evs: &[Event]) -> Res<()> {
        let mut db = lock(&self.db);
        let tx = db.transaction()?;
        {
            let mut st = tx.prepare(&format!("INSERT INTO events({COLS}) VALUES (?,?,?,?,?,?,?)"))?;
            for e in evs {
                st.execute(params![e.ts, e.session, e.cwd, e.cmd, e.exit, e.duration_ms, e.source])?;
            }
        }
        tx.commit()
    }

    fn select(&self, rest: &str, args: impl rusqlite::Params) -> Res<Vec<Event>> {
        let event = |r: &Row| {
            Ok(Event {
                ts: r.get(0)?,
                session: r.get::<_, Option<String>>(1)?.unwrap_or_else(|| "?".into()),
                cwd: r.get(2)?,
                cmd: r.get(3)?,
                exit: r.get(4)?,
                duration_ms: r.get(5)?,
                source: r.get(6)?,
            })
        };
        lock(&self.db).prepare(&format!("SELECT {COLS} FROM events {rest} ORDER BY ts, id"))?.query_map(args, event)?.collect()
    }

    pub fn all(&self) -> Res<Vec<Event>> {
        self.select("", [])
    }

    pub fn since(&self, ts: f64) -> Res<Vec<Event>> {
        self.select("WHERE ts >= ?", [ts])
    }

    pub fn count(&self, source: Option<&str>) -> Res<i64> {
        lock(&self.db).query_row("SELECT COUNT(*) FROM events WHERE ?1 IS NULL OR source=?1", [source], |r| r.get(0))
    }

    pub fn first_live_ts(&self) -> Res<Option<f64>> {
        lock(&self.db).query_row("SELECT MIN(ts) FROM events WHERE source='live'", [], |r| r.get(0))
    }

    /// Swap what was read from the shell's history for `evs`. Before `ts` they also cover what
    /// was picked up from that file later.
    pub fn replace_import(&self, evs: &[Event], ts: f64) -> Res<()> {
        lock(&self.db).execute("DELETE FROM events WHERE source='import' OR (source='file' AND ts < ?)", [ts])?;
        self.add_many(evs)
    }

    /// Connections are learned from what ran after this, or from everything if it's 0. None if
    /// nobody chose, which means everything too.
    pub fn since_mark(&self) -> Res<Option<f64>> {
        lock(&self.db).query_row("SELECT value FROM meta WHERE key='connections_since'", [], |r| r.get(0)).optional()
    }

    pub fn set_since(&self, ts: f64) -> Res<usize> {
        lock(&self.db).execute("INSERT OR REPLACE INTO meta VALUES ('connections_since', ?)", [ts])
    }

    /// May the shell's history be read from the start again? Not once something was forgotten:
    /// it would come back. Before 0.3 that wasn't written down, so then it's no as well.
    pub fn may_read_again(&self) -> Res<bool> {
        lock(&self.db).query_row("SELECT COUNT(*) FROM meta WHERE key='nothing_forgotten'", [], |r| r.get::<_, i64>(0)).map(|n| n > 0)
    }

    pub fn set_read(&self) -> Res<usize> {
        lock(&self.db).execute("INSERT OR REPLACE INTO meta VALUES ('nothing_forgotten', 1)", [])
    }

    /// Delete the commands that contain `text`.
    pub fn forget(&self, text: &str) -> Res<usize> {
        lock(&self.db).execute("DELETE FROM meta WHERE key='nothing_forgotten'", [])?;
        let n = lock(&self.db).execute("DELETE FROM events WHERE instr(cmd, ?) > 0", [text])?;
        lock(&self.db).execute("UPDATE usage SET dismissed=NULL WHERE instr(dismissed, ?) > 0", [text])?;
        self.flush();
        Ok(n)
    }

    /// Fold the write-ahead log into the database, so deleted text doesn't linger there.
    fn flush(&self) {
        // Fails when another process is reading; the next checkpoint does it then.
        let _ = lock(&self.db).query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    /// How far into the shell's history file we've read. Only newer entries are picked up, so
    /// what someone told us to forget doesn't come back.
    pub fn mark(&self) -> Res<Option<f64>> {
        let db = lock(&self.db);
        match db.query_row("SELECT value FROM meta WHERE key='history_mark'", [], |r| r.get(0)).optional()? {
            Some(v) => Ok(Some(v)),
            None => db.query_row("SELECT MAX(ts) FROM events WHERE source='import'", [], |r| r.get(0)),
        }
    }

    pub fn set_mark(&self, ts: f64) -> Res<usize> {
        lock(&self.db).execute("INSERT OR REPLACE INTO meta VALUES ('history_mark', ?)", [ts])
    }

    /// A long command shows up in the history file before it finishes here: keep one copy.
    pub fn drop_from_file(&self, cmd: &str, start: f64) -> Res<usize> {
        lock(&self.db).execute("DELETE FROM events WHERE source='file' AND cmd=? AND ABS(ts - ?) < 10", params![cmd, start])
    }

    /// Remove commands that an older, weaker secret filter let through.
    pub fn purge_sensitive(&self) -> Res<usize> {
        let ids: Vec<i64> = {
            let db = lock(&self.db);
            let mut st = db.prepare("SELECT id, cmd FROM events")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            rows.filter_map(Result::ok).filter(|r| is_sensitive(&r.1)).map(|r| r.0).collect()
        };
        for id in &ids {
            lock(&self.db).execute("DELETE FROM events WHERE id=?", [id])?;
        }
        if !ids.is_empty() {
            self.flush();
        }
        Ok(ids.len())
    }

    pub fn add_usage(&self, u: &Usage) -> Res<usize> {
        lock(&self.db).execute(
            &format!("INSERT INTO usage({USAGE_COLS}) VALUES (?,?,?,?,?,?,?,?,?)"),
            params![u.ts, u.cmd_len, u.shown, u.right, u.accepted, u.saved, u.source, u.typed, u.dismissed],
        )
    }

    pub fn usage(&self) -> Res<Vec<Usage>> {
        let row = |r: &Row| {
            Ok(Usage {
                ts: r.get(0)?,
                cmd_len: r.get(1)?,
                shown: r.get(2)?,
                right: r.get(3)?,
                accepted: r.get(4)?,
                saved: r.get(5)?,
                source: r.get(6)?,
                typed: r.get(7)?,
                dismissed: r.get(8)?,
            })
        };
        lock(&self.db)
            .prepare(&format!("SELECT {USAGE_COLS} FROM usage ORDER BY ts"))?
            .query_map([], row)?
            .collect()
    }
}

/// Copy a database without changing it, including what's still in its write-ahead log.
pub fn snapshot(from: &Path, to: &Path) -> Res<()> {
    let db = Connection::open_with_flags(from, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    db.backup(rusqlite::DatabaseName::Main, to, None)
}

// ------------------------------------------------------------- shell history
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub ts: Option<f64>,
    pub secs: i64,
    pub cmd: String,
}

/// zsh stores bytes from 0x80 "metafied": 0x83, then the byte ^ 0x20.
fn unmetafy(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut it = raw.iter();
    while let Some(&b) = it.next() {
        match b {
            0x83 => out.extend(it.next().map(|n| n ^ 0x20)),
            _ => out.push(b),
        }
    }
    out
}

pub fn read_zsh_history(raw: &[u8]) -> Vec<Entry> {
    // ": 1700000000:3;the command"
    fn extended(line: &str) -> Option<Entry> {
        let (ts, rest) = line.strip_prefix(": ")?.split_once(':')?;
        let (secs, cmd) = rest.split_once(';')?;
        Some(Entry { ts: Some(ts.parse::<u64>().ok()? as f64), secs: secs.parse::<u32>().ok()? as i64, cmd: cmd.to_owned() })
    }
    let raw = unmetafy(raw);
    let mut entries: Vec<Entry> = Vec::new();
    let mut open = false; // the last entry goes on: it ended in a backslash
    for line in String::from_utf8_lossy(&raw).split('\n') {
        if open {
            let e = entries.last_mut().unwrap();
            e.cmd.pop();
            e.cmd.push('\n');
            e.cmd.push_str(line);
        } else if line.is_empty() {
            continue;
        } else {
            entries.push(extended(line).unwrap_or_else(|| Entry { ts: None, secs: 0, cmd: line.to_owned() }));
        }
        open = entries.last().unwrap().cmd.ends_with('\\');
    }
    entries
}

pub fn read_bash_history(raw: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut ts = None;
    for line in String::from_utf8_lossy(raw).split('\n') {
        // HISTTIMEFORMAT writes "#1700000000" above each command
        if let Some(t) = line.strip_prefix('#').filter(|t| t.len() >= 9 && t.bytes().all(|b| b.is_ascii_digit())) {
            ts = t.parse().ok();
        } else if !line.is_empty() {
            entries.push(Entry { ts: ts.take(), secs: 0, cmd: line.to_owned() });
        }
    }
    entries
}

/// Give raw history entries times and sessions.
pub fn history_to_events(entries: &[Entry], before: Option<f64>, end: f64, tag: &str, source: &str) -> Vec<Event> {
    const SESSION_GAP: f64 = 20.0 * 60.0;
    let mut out = Vec::new();
    let (mut last, mut session): (Option<f64>, usize) = (None, 0);
    for (i, e) in entries.iter().enumerate() {
        let ts = e.ts.unwrap_or_else(|| last.map_or(end - (entries.len() - i) as f64 * 60.0, |l| l + 1.0));
        if before.is_some_and(|b| ts >= b) {
            continue;
        }
        if last.map_or(true, |l| ts - l > SESSION_GAP) {
            session += 1;
        }
        last = Some(ts);
        if is_usable(&e.cmd) {
            out.push(Event {
                ts,
                session: format!("{tag}-{session}"),
                cmd: e.cmd.clone(),
                duration_ms: (e.secs > 0).then_some(e.secs * 1000),
                source: source.into(),
                ..Default::default()
            });
        }
    }
    out
}

pub fn read_history(kind: &str, path: &Path) -> Vec<Entry> {
    let raw = std::fs::read(path).unwrap_or_default();
    if kind == "zsh" { read_zsh_history(&raw) } else { read_bash_history(&raw) }
}

/// Commands in the shells' own history files that foreshell didn't see being run.
pub fn new_in_files(store: &Store, files: &[(&str, PathBuf)], now: f64) -> Res<Vec<Event>> {
    let Some(mark) = store.mark()? else {
        store.set_mark(now)?;
        return Ok(vec![]);
    };
    let mut known: HashMap<String, Vec<Event>> = HashMap::new();
    for e in store.since(mark - 7200.0)? {
        known.entry(e.cmd.clone()).or_default().push(e);
    }
    let mut found = Vec::new();
    for (kind, path) in files {
        // Without times there's no telling what's new. The last minute may still be running.
        let fresh: Vec<_> =
            read_history(kind, path).into_iter().filter(|e| e.ts.is_some_and(|t| mark < t && t <= now - 60.0)).collect();
        found.extend(history_to_events(&fresh, None, 0.0, &format!("file-{}", mark as i64), "file").into_iter().filter(|e| {
            let seen = |k: &Event| {
                let slack = k.duration_ms.filter(|d| *d != 0).map_or(3600.0, |d| d as f64 / 1000.0 + 10.0);
                e.ts - 10.0 <= k.ts && k.ts <= e.ts + slack
            };
            !known.get(&e.cmd).is_some_and(|ks| ks.iter().any(seen))
        }));
    }
    store.set_mark(mark.max(now - 60.0))?;
    found.sort_by(|a, b| a.ts.total_cmp(&b.ts));
    Ok(found)
}

pub fn default_history_files() -> Vec<(&'static str, PathBuf)> {
    let home = util::home_dir();
    let mut out: Vec<(&str, PathBuf)> = Vec::new();
    let custom = util::env("HISTFILE").map(PathBuf::from);
    for (kind, p) in [("zsh", custom), ("zsh", Some(home.join(".zsh_history"))), ("bash", Some(home.join(".bash_history")))] {
        let Some(p) = p.filter(|p| p.is_file() && out.iter().all(|o| o.1 != *p)) else { continue };
        let bash = p.to_string_lossy().ends_with("bash_history");
        out.push((if bash { "bash" } else { kind }, p));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_caught() {
        for cmd in [
            "mysql -u root -phunter2", "mysqldump -phunter2 db", "curl -u bob:hunter2 https://x.io", "curl -sSu 'bob:hunter2' x.io",
            "curl --user bob:hunter2 x.io", "wget --http-password=hunter2 x.io", "sshpass -p hunter2 ssh h", "sshpass -phunter2 ssh h",
            "docker login -u me -p hunter2", "docker login ghcr.io -p=hunter2", "helm registry login -p hunter2 r.io", "redis-cli -a hunter2",
            "mongosh -u a -p hunter2", "ldapsearch -x -w hunter2", "http -a me:hunter2 x.io", "openssl enc -pass pass:hunter2",
            "zip -P hunter2 a.zip b", "7z a -phunter2 a.7z b", "export DB_PASS=hunter2", "MYSQL_PWD=hunter2 mysql",
            "aws configure set aws_secret_access_key wJalrXUtnFEMI1K7MDENG", "vault login s.abc123", "gh secret set KEY --body hunter2",
            "echo hunter2 | sudo -S ls", "tool --auth-token hunter2", "echo glpat-abcdefghij0123456789",
            "echo eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abc", "security add-generic-password -a me -s x -w hunter2",
            "npm config set //r.io/:_authToken abcdef0123456789", "export OPENAI_API_KEY=sk-abcdefghijklmnopqrstuvwx",
            "curl -H 'Authorization: Bearer abcdefghijklmnop'", "mysql --password=hunter2", "git clone https://me:pw@github.com/x/y",
            "echo ghp_abcdefghijklmnopqrstuvwxyz",
        ] {
            assert!(is_sensitive(cmd) && !is_usable(cmd), "{cmd}");
        }
    }

    #[test]
    fn ordinary_commands_are_kept() {
        for cmd in [
            "mkdir -p src/app", "docker run -p 8080:80 nginx", "docker run -u 1000:1000 nginx", "ssh -p 2222 host", "cp -p a b",
            "curl -s https://x.io/a", "curl -o out.txt http://localhost:3000", "git push -u origin main", "mysql -u root -p",
            "docker login", "docker login -u me --password-stdin", "gh auth login", "redis-cli ping", "zip -r a.zip b", "7z x a.7z",
            "grep -r password src/", "vim token.ts", "cat secrets/README.md", "python -m http.server", "npm run test:auth",
            "psql -U me -p 5432 db", "http GET x.io/a", "git log --author=me", "vault login -method=oidc", "ps aux | grep mysql",
            "sort -u names:old", "docker compose -p proj up",
        ] {
            assert!(is_usable(cmd), "{cmd}");
        }
        assert!(!is_usable(" ls") && !is_usable("a\nb") && !is_usable("") && !is_usable(&"x".repeat(401)));
    }

    #[test]
    fn zsh_history_with_metafied_bytes_and_long_commands() {
        let raw = b": 100:0;echo caf\xc3\x83\x89\n: 101:0;for i in 1 2\\\ndo echo $i\\\ndone\n: 102:3;ls\nplain\n";
        let e = read_zsh_history(raw);
        let cmds: Vec<_> = e.iter().map(|e| e.cmd.as_str()).collect();
        assert_eq!(cmds, ["echo café", "for i in 1 2\ndo echo $i\ndone", "ls", "plain"]);
        let evs = history_to_events(&e, None, 0.0, "import", "import");
        assert_eq!(evs.iter().map(|e| e.cmd.as_str()).collect::<Vec<_>>(), ["echo café", "ls", "plain"]);
        assert_eq!((evs[1].duration_ms, evs[2].ts), (Some(3000), 103.0));
    }

    #[test]
    fn bash_history_with_and_without_times() {
        let e = read_bash_history(b"#1700000000\nls\npwd\n#note\n");
        assert_eq!(e.iter().map(|e| (e.ts, e.cmd.as_str())).collect::<Vec<_>>(), [(Some(1.7e9), "ls"), (None, "pwd"), (None, "#note")]);
    }
}
