//! Only session identifiers, directories and modification times leave this module.
use crate::util;
use rusqlite::{Connection, OpenFlags};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

pub fn uuid(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn home(var: &str, default: &str) -> PathBuf {
    util::env(var)
        .map(PathBuf::from)
        .unwrap_or_else(|| util::home_dir().join(default))
}

fn claude(root: &Path, cwd: &str) -> Option<Vec<String>> {
    let key: String = cwd
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let mut entries = Vec::new();
    for e in fs::read_dir(root.join("projects").join(key))
        .ok()?
        .flatten()
        .take(10000)
    {
        let name = e.file_name();
        let Some(id) = name
            .to_str()
            .and_then(|s| s.strip_suffix(".jsonl"))
            .filter(|id| uuid(id))
        else {
            continue;
        };
        if let Ok(meta) = e.metadata() {
            if meta.is_file() && meta.len() > 0 {
                entries.push((meta.modified().ok(), id.to_owned()));
            }
        }
    }
    entries.sort_unstable_by(|a, b| b.cmp(a));
    Some(entries.into_iter().map(|(_, id)| id).collect())
}

fn codex(root: &Path, cwd: &str, all: bool, include_exec: bool) -> Option<Vec<String>> {
    let path = fs::read_dir(root)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name();
            let version = n
                .to_str()?
                .strip_prefix("state_")?
                .strip_suffix(".sqlite")?
                .parse::<u32>()
                .ok()?;
            Some((version, e.path()))
        })
        .max()?
        .1;
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    db.busy_timeout(Duration::from_millis(25)).ok()?;
    let mut stmt=db.prepare("SELECT id FROM threads WHERE archived=0 AND (cwd=?1 OR ?2) AND (source IN ('cli','vscode','appServer','app_server') OR (?3 AND source='exec')) ORDER BY updated_at DESC, id DESC LIMIT 2000").ok()?;
    let rows = stmt
        .query_map(rusqlite::params![cwd, all, include_exec], |r| {
            r.get::<_, String>(0)
        })
        .ok()?;
    Some(rows.flatten().filter(|id| uuid(id)).collect())
}

#[derive(PartialEq, Clone)]
pub struct Query {
    pub tool: String,
    pub cwd: String,
    pub all: bool,
    pub include_exec: bool,
}
struct Recent {
    query: Query,
    at: Instant,
    ids: Option<Vec<String>>,
}
static CACHE: LazyLock<Mutex<Option<Recent>>> = LazyLock::new(Default::default);

pub fn invalidate() {
    *util::lock(&CACHE) = None;
}
pub fn read(q: Query) -> Option<Vec<String>> {
    if let Some(hit) = util::lock(&CACHE)
        .as_ref()
        .filter(|r| r.query == q && r.at.elapsed() < Duration::from_millis(800))
    {
        return hit.ids.clone();
    }
    let cwd = Path::new(&q.cwd)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(&q.cwd));
    let cwd = cwd.to_str()?;
    let ids = if q.tool == "claude" {
        claude(&home("CLAUDE_CONFIG_DIR", ".claude"), cwd)
    } else {
        codex(&home("CODEX_HOME", ".codex"), cwd, q.all, q.include_exec)
    };
    *util::lock(&CACHE) = Some(Recent {
        query: q,
        at: Instant::now(),
        ids: ids.clone(),
    });
    ids
}
