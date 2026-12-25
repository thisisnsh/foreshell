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
            merge(&mut cfg, today(over));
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
            "list": "key",      // show the options: "key" (when asked) or "always"
            "flicker": true,    // the grey text burns like a flame (zsh)
            "dismiss": "left",  // the key for it (zsh): "left" or "esc"
            "starters": true,   // built-in connections and commands, adjusted as we learn
            "all_tabs": true,   // also pick up commands from shells without foreshell
        },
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
            "timeout": 8,       // seconds
            "when": "unsure",   // ask it when unsure | often: unless nearly certain
            // none | recent: the last 10 commands | session: everything run in this tab
            // screen: that and what's on screen, where the terminal can tell us (tmux)
            "context": "session",
        },
    })
});

/// A file from 0.2 or older in today's words: the closest of what there is now. Where that
/// isn't clear, the AI gets to see less rather than more.
fn today(mut over: Value) -> Value {
    if let Some(s) = over.get_mut("suggestions").and_then(Value::as_object_mut) {
        if let Some(Value::String(how)) = s.get("flicker") {
            let on = how != "off";
            s.insert("flicker".into(), json!(on));
        }
        match s.get("dismiss").and_then(Value::as_str) {
            Some("left-left") => s.insert("dismiss".into(), json!("left")),
            Some("esc-esc") => s.insert("dismiss".into(), json!("esc")),
            _ => None,
        };
    }
    if let Some(l) = over.get_mut("llm").and_then(Value::as_object_mut) {
        if l.get("screen") == Some(&json!(true)) && l.get("context").map_or(true, |c| c == "session") {
            l.insert("context".into(), json!("screen"));
        }
        if l.get("threshold").and_then(Value::as_f64).is_some_and(|t| t > UNSURE) {
            l.insert("when".into(), json!("often"));
        }
    }
    over
}

/// Settings that no longer exist are left out, so they're gone from the file when it's next saved.
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                if let Some(x) = b.get_mut(&k) {
                    merge(x, v);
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
    pub always: bool,
    pub flicker: bool,
    pub dismiss: String,
    pub starters: bool,
    pub all_tabs: bool,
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
    pub timeout: f64,
    pub threshold: f64, // only ask when less sure than this
    pub context: String,
}

const UNSURE: f64 = 0.6;
const OFTEN: f64 = 0.9;

impl Cfg {
    pub fn of(v: &Value) -> Cfg {
        let on = |k: &str| get(v, k).as_bool() != Some(false);
        Cfg {
            always: get(v, "suggestions.list") == "always",
            dismiss: get(v, "suggestions.dismiss").as_str().unwrap_or("left").to_owned(),
            flicker: on("suggestions.flicker"),
            starters: on("suggestions.starters"),
            all_tabs: on("suggestions.all_tabs"),
            llm: Llm::of(&v["llm"]),
        }
    }
}

impl Llm {
    pub fn of(v: &Value) -> Llm {
        let text = |k: &str| v[k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        Llm {
            enabled: v["enabled"].as_bool() != Some(false),
            provider: text("provider").unwrap_or_default(),
            model: text("model"),
            url: text("url"),
            key_env: text("key_env"),
            command: text("command"),
            timeout: v["timeout"].as_f64().or(DEFAULTS["llm"]["timeout"].as_f64()).unwrap_or(8.0).max(0.1),
            threshold: if v["when"] == "often" { OFTEN } else { UNSURE },
            context: text("context").unwrap_or_default(),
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
        assert!(!Cfg::of(&h.load()).llm.enabled);
        assert!(Cfg::of(&h.load()).dismiss == "left" && Cfg::of(&h.load()).flicker);
        for odd in [r#"{"llm": 3, "suggestions": {"dismiss": 3}}"#, "3", "[", "[]"] {
            std::fs::write(h.config(), odd).unwrap();
            assert!(Cfg::of(&h.load()).llm.enabled && Cfg::of(&h.load()).dismiss == "left", "{odd}");
        }
    }

    #[test]
    fn older_files_keep_their_meaning() {
        let d = Dir::new();
        let h = d.home();
        let saved = |old: &str| {
            std::fs::write(h.config(), old).unwrap();
            h.save(&h.load()).unwrap();
            serde_json::from_slice::<Value>(&std::fs::read(h.config()).unwrap()).unwrap()
        };
        assert_eq!(saved(r#"{"suggestions": {"count": 7, "connections": 9, "flicker": "brief", "dismiss": "esc-esc", "list": "always"}}"#),
            json!({"suggestions": {"dismiss": "esc", "list": "always"}}));
        assert_eq!(saved(r#"{"suggestions": {"flicker": "off", "dismiss": "left-left"}}"#), json!({"suggestions": {"flicker": false}}));
        assert_eq!(saved(r#"{"llm": {"screen": true, "threshold": 0.8, "wait_ms": 1, "timeout": 20}}"#),
            json!({"llm": {"context": "screen", "when": "often", "timeout": 20}}));
        // It saw the screen but not the commands: now it can't have one without the other.
        assert_eq!(saved(r#"{"llm": {"screen": true, "context": "none", "threshold": 0.3}}"#), json!({"llm": {"context": "none"}}));
        assert_eq!(saved(r#"{"suggestions": {"flicker": false}}"#), json!({"suggestions": {"flicker": false}}));
    }
}
