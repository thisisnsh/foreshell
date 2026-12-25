//! Where things are kept, and the settings with their defaults.
use crate::util;
use serde_json::{json, Map, Value};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// The folder that holds everything, normally ~/.foreshell.
#[derive(Clone, Debug)]
pub struct Home(pub PathBuf);

impl Home {
    pub fn from_env() -> Home {
        Home(match util::env("FORESHELL_HOME") {
            Some(p) => match p.strip_prefix("~/") {
                Some(rest) => util::home_dir().join(rest),
                None => PathBuf::from(p),
            },
            None => util::home_dir().join(".foreshell"),
        })
    }
    pub fn dir(&self) -> &Path {
        &self.0
    }
    pub fn db(&self) -> PathBuf {
        self.0.join("history.db")
    }
    pub fn sock(&self) -> PathBuf {
        self.0.join("foreshell.sock")
    }
    pub fn pidfile(&self) -> PathBuf {
        self.0.join("daemon.pid")
    }
    pub fn log(&self) -> PathBuf {
        self.0.join("daemon.log")
    }
    pub fn weights(&self) -> PathBuf {
        self.0.join("weights.json")
    }
    pub fn config(&self) -> PathBuf {
        self.0.join("config.json")
    }
    pub fn links(&self) -> PathBuf {
        self.0.join("connections.json")
    }
    /// Connections to start from, besides the built-in ones: learned elsewhere and imported here.
    pub fn templates(&self) -> PathBuf {
        self.0.join("templates.json")
    }
    pub fn bin(&self) -> PathBuf {
        self.0.join("bin")
    }
    pub fn script(&self, shell: &str) -> PathBuf {
        self.0.join("shell").join(format!("foreshell.{shell}"))
    }

    /// Create the folder, for this user only.
    pub fn ensure(&self) {
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.0);
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
    }

    pub fn load(&self) -> Value {
        let mut cfg = DEFAULTS.clone();
        if let Some(over) = std::fs::read(self.config()).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            merge(&mut cfg, over);
        }
        cfg
    }

    /// Keep only what differs from the defaults, so that new defaults still reach people.
    pub fn save(&self, cfg: &Value) -> std::io::Result<()> {
        self.ensure();
        util::replace_file(&self.config(), &(serde_json::to_string_pretty(&diff(cfg, &DEFAULTS)).unwrap() + "\n"), 0o600)
    }
}

static DEFAULTS: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "suggestions": {
            "count": 5,         // options to choose from
            "list": "key",      // show them: "key" (when asked) or "always"
            "flicker": "always", // the grey text burns like a flame (zsh): "always", "brief" (when it appears) or "off"
            "dismiss": "left",  // the key for it (zsh): "left", "left-left", "esc" or "esc-esc"
            "next": true,       // suggest before anything is typed
            "starters": true,   // built-in connections and commands, adjusted as we learn
            "all_tabs": true,   // also pick up commands from shells without foreshell
        },
        // On an empty prompt, only offer something when this sure.
        "min_confidence_next": 0.3,
        // Suggestions that reuse an argument (`mkdir x` -> `cd x`) are right far more often than
        // their confidence says, so they get a lower bar.
        "min_confidence_bound": 0.1,
        "min_confidence_prefix": 0.0,
        "llm": {
            "enabled": "auto",  // on when the model works on this machine; or true, false
            // apple    Apple's on-device model (macOS 26+, nothing to download)
            // server   any Chat Completions server: Ollama, LM Studio, llama.cpp, ...  (url)
            // command  any program: prompt on stdin, command line on stdout            (command)
            "provider": "apple",
            "model": null,
            "url": null,
            "key_env": null,    // the NAME of the environment variable with an API key, never the key
            "command": null,
            "suggest_next": false, // let it guess on an empty prompt; general models are rarely right there
            "debounce_ms": 120, // wait for a pause in typing before asking
            "timeout": 8,
            "wait_ms": 3000,    // bash only: how long the right arrow may wait for it
            "max_tokens": 48,
            "threshold": 0.6,   // only ask when the ranker is less sure than this
            "context": "session", // everything run in this tab | recent: the last 10 | none
            "screen": false,    // also what's on screen, where the terminal can tell us (tmux)
        },
    })
});

fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(x) => merge(x, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (Value::Object(_), _) => {} // a hand-edited "llm": 3 shouldn't lose the defaults
        (b, v) => *b = v,
    }
}

fn diff(cfg: &Value, base: &Value) -> Value {
    let mut out = Map::new();
    for (k, v) in cfg.as_object().into_iter().flatten() {
        match base.get(k) {
            Some(b) if b.is_object() && v.is_object() => {
                let d = diff(v, b);
                if d.as_object().is_some_and(|d| !d.is_empty()) {
                    out.insert(k.clone(), d);
                }
            }
            Some(b) if b == v => {}
            _ => {
                out.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(out)
}

pub fn get<'a>(cfg: &'a Value, dotted: &str) -> &'a Value {
    dotted.split('.').fold(cfg, |v, k| &v[k])
}

pub fn set(cfg: &mut Value, dotted: &str, value: Value) {
    let mut node = cfg;
    for k in dotted.split('.') {
        if !node.is_object() {
            *node = json!({});
        }
        node = &mut node[k];
    }
    *node = value;
}

/// The settings the daemon reads all the time.
#[derive(Clone, Debug)]
pub struct Cfg {
    pub count: usize,
    pub always: bool,
    pub flicker: String,
    pub dismiss: String,
    pub next: bool,
    pub starters: bool,
    pub all_tabs: bool,
    pub min_next: f64,
    pub min_bound: f64,
    pub min_prefix: f64,
    pub llm: Llm,
}

#[derive(Clone, Debug)]
pub struct Llm {
    pub enabled: bool,
    pub provider: String,
    pub model: Option<String>,
    pub url: Option<String>,
    pub key_env: Option<String>,
    pub command: Option<String>,
    pub suggest_next: bool,
    pub debounce_ms: u64,
    pub timeout: f64,
    pub wait_ms: u64,
    pub max_tokens: u64,
    pub threshold: f64,
    pub context: String,
    pub screen: bool,
}

impl Cfg {
    pub fn of(v: &Value) -> Cfg {
        let on = |k: &str| get(v, k).as_bool() != Some(false);
        let num = |k: &str| get(v, k).as_f64().or(get(&DEFAULTS, k).as_f64()).unwrap_or(0.0);
        Cfg {
            count: num("suggestions.count").clamp(1.0, 50.0) as usize,
            always: get(v, "suggestions.list") == "always",
            dismiss: get(v, "suggestions.dismiss").as_str().unwrap_or("left").to_owned(),
            flicker: get(v, "suggestions.flicker").as_str().unwrap_or("always").to_owned(),
            next: on("suggestions.next"),
            starters: on("suggestions.starters"),
            all_tabs: on("suggestions.all_tabs"),
            min_next: num("min_confidence_next"),
            min_bound: num("min_confidence_bound"),
            min_prefix: num("min_confidence_prefix"),
            llm: Llm::of(&v["llm"]),
        }
    }
}

impl Llm {
    pub fn of(v: &Value) -> Llm {
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let num = |k: &str| v[k].as_f64().or(DEFAULTS["llm"][k].as_f64()).unwrap_or(0.0).max(0.0);
        Llm {
            enabled: v["enabled"].as_bool() != Some(false),
            provider: text("provider").unwrap_or_default(),
            model: text("model"),
            url: text("url"),
            key_env: text("key_env"),
            command: text("command"),
            suggest_next: v["suggest_next"] == true,
            debounce_ms: num("debounce_ms") as u64,
            timeout: num("timeout").max(0.1),
            wait_ms: num("wait_ms") as u64,
            max_tokens: num("max_tokens") as u64,
            threshold: num("threshold"),
            context: text("context").unwrap_or_default(),
            screen: v["screen"] == true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;

    #[test]
    fn only_changes_are_saved() {
        let d = Dir::new();
        let h = d.home();
        let mut cfg = h.load();
        set(&mut cfg, "llm.enabled", json!(false));
        h.save(&cfg).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(h.config()).unwrap()).unwrap(), json!({"llm": {"enabled": false}}));
        assert!(!Cfg::of(&h.load()).llm.enabled && Cfg::of(&h.load()).count == 5);
        assert!(Cfg::of(&h.load()).dismiss == "left" && Cfg::of(&h.load()).flicker == "always");
        std::fs::write(h.config(), r#"{"llm": 3, "suggestions": {"count": "x"}}"#).unwrap();
        assert!(Cfg::of(&h.load()).llm.enabled && Cfg::of(&h.load()).count == 5);
    }
}
