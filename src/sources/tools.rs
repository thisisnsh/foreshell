//! Fixed queries. Typed arguments never become subprocess arguments.
use crate::util;
use serde_json::Value;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::Command,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub enum Resource {
    Running,
    Containers,
    Images,
    Networks,
    Services,
    Contexts,
    Namespaces,
    Pods,
    Pulls,
    Issues,
    Repos,
    Packages,
    Bins,
    Examples,
    Members,
    Tmux,
    Profiles,
    Workspaces,
    Processes,
}
use Resource::*;

impl Resource {
    pub fn setting(self) -> Option<&'static str> {
        match self {
            Running | Containers | Images | Networks | Services => Some("docker"),
            Contexts | Namespaces | Pods => Some("kubectl"),
            Pulls | Issues | Repos => Some("gh"),
            Workspaces => Some("terraform"),
            _ => None,
        }
    }

    fn query(self, cwd: &Path, tool: &str) -> Vec<String> {
        let args: &[&str] = match self {
            Running => &["ps", "--format", "{{.Names}}"],
            Containers => &["ps", "-a", "--format", "{{.Names}}"],
            Images => &["image", "ls", "--format", "{{.Repository}}:{{.Tag}}"],
            Networks => &["network", "ls", "--format", "{{.Name}}"],
            Services => &["compose", "config", "--services"],
            Contexts => &["config", "get-contexts", "-o", "name"],
            Namespaces => &[
                "get",
                "namespaces",
                "-o",
                "custom-columns=NAME:.metadata.name",
                "--no-headers",
            ],
            Pods => &[
                "get",
                "pods",
                "-o",
                "custom-columns=NAME:.metadata.name",
                "--no-headers",
            ],
            Pulls => &["pr", "list", "--json", "number", "--jq", ".[].number"],
            Issues => &["issue", "list", "--json", "number", "--jq", ".[].number"],
            Repos => &[
                "repo",
                "list",
                "--json",
                "nameWithOwner",
                "--jq",
                ".[].nameWithOwner",
            ],
            Packages => &["list", "-1"],
            Bins | Examples | Members => &[
                "metadata",
                "--no-deps",
                "--offline",
                "--format-version",
                "1",
            ],
            Tmux => &["list-sessions", "-F", "#{session_name}"],
            Profiles => &["configure", "list-profiles"],
            Workspaces => &["workspace", "list", "-no-color"],
            Processes => &["-U", &unsafe { libc::getuid() }.to_string(), "-o", "pid="],
        };
        let program = if self == Processes { "ps" } else { tool };
        let mut cmd = Command::new(program);
        cmd.current_dir(cwd)
            .args(args)
            .env("GH_PROMPT_DISABLED", "1")
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("TF_INPUT", "0");
        let timeout = if self.setting().is_some() { 3000 } else { 180 };
        let Ok(out) = util::run(&mut cmd, "", Duration::from_millis(timeout)) else {
            return vec![];
        };
        if out.code != 0 {
            return vec![];
        }
        if matches!(self, Bins | Examples | Members) {
            let data: Value = serde_json::from_str(&out.stdout).unwrap_or_default();
            let mut names = vec![];
            for pkg in data["packages"].as_array().into_iter().flatten() {
                if self == Members {
                    if let Some(n) = pkg["name"].as_str() {
                        names.push(n.into())
                    }
                    continue;
                }
                let kind = if self == Bins { "bin" } else { "example" };
                for target in pkg["targets"].as_array().into_iter().flatten() {
                    if target["kind"][0] == kind {
                        if let Some(n) = target["name"].as_str() {
                            names.push(n.into())
                        }
                    }
                }
            }
            return names;
        }
        out.stdout
            .lines()
            .take(1000)
            .map(|s| s.trim().trim_start_matches("* ").to_owned())
            .collect()
    }
}

pub type Key = (Resource, PathBuf, String);
type Listener = Box<dyn FnOnce() + Send>;
struct Entry {
    listeners: HashMap<String,Listener>,
    at: Instant,
    names: Vec<String>,
    running: bool,
}
static CACHE: LazyLock<Mutex<HashMap<Key, Entry>>> = LazyLock::new(Default::default);

pub fn read(resource: Resource, cwd: &Path, tool: &str) -> Vec<String> {
    if resource.setting().is_none() {
        return resource.query(cwd, tool);
    }
    let key = (resource, cwd.to_owned(), tool.to_owned());
    let mut cache = util::lock(&CACHE);
    cache.retain(|_, e| e.running || e.at.elapsed() < Duration::from_secs(120));
    if let Some(e) = cache.get(&key) {
        if e.running || e.at.elapsed() < Duration::from_secs(15) {
            return e.names.clone();
        }
    }
    if cache.values().filter(|e| e.running).count() >= 4 {
        return vec![];
    }
    let names = cache.get(&key).map(|e| e.names.clone()).unwrap_or_default();
    cache.insert(
        key.clone(),
        Entry {
            at: Instant::now(),
            names: names.clone(),
            running: true,
            listeners: HashMap::new(),
        },
    );
    std::thread::spawn(move || {
        let names = resource.query(&key.1, &key.2);
        let listeners={
            let mut cache=util::lock(&CACHE);
            let Some(entry)=cache.get_mut(&key) else{return};
            entry.at=Instant::now();
            entry.names=names;
            entry.running=false;
            std::mem::take(&mut entry.listeners)
        };
        for reply in listeners.into_values(){reply();}
    });
    names
}

/// Keep one outstanding redraw per shell. A very fast query may already have finished.
pub fn subscribe(key:&Key,sid:&str,reply:Listener){
    let mut cache=util::lock(&CACHE);
    if let Some(entry)=cache.get_mut(key){
        if entry.running {
            entry.listeners.insert(sid.into(),reply);
        } else if entry.at.elapsed()<Duration::from_millis(250) {
            drop(cache);
            reply()
        }
    }
}
