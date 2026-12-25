//! The settings people see, in one list, for `foreshell settings`.
use crate::config;
use crate::links::Problem;
use serde_json::{json, Value};

pub enum Kind {
    Switch,
    Number(i64, i64),
    Percent,
    Choice(&'static [(&'static str, &'static str)]),
}
use Kind::*;

pub struct Setting {
    pub name: &'static str,
    key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    kind: Kind,
    pub group: &'static str,
}

const fn s(group: &'static str, name: &'static str, key: &'static str, label: &'static str, help: &'static str, kind: Kind) -> Setting {
    Setting { name, key, label, help, kind, group }
}

const MAIN: &str = "Suggestions";
pub const AI: &str = "AI";
pub static SETTINGS: [Setting; 11] = [
    s(MAIN, "options", "suggestions.count", "Options to choose from", "How many ↓ (or → again in bash) goes through", Number(1, 9)),
    s(MAIN, "list", "suggestions.list", "Show the options", "", Choice(&[("key", "When I press ↓"), ("always", "Always")])),
    s(MAIN, "flicker", "suggestions.flicker", "Flicker the suggestion", "Makes it easier to notice, in zsh",
        Choice(&[("always", "Always"), ("brief", "When it appears"), ("off", "Off")])),
    s(MAIN, "dismiss", "suggestions.dismiss", "Dismiss suggestions", "→ brings them back, in zsh",
        Choice(&[("left", "When I press ←"), ("left-left", "When I press ← twice"), ("esc", "When I press Esc"), ("esc-esc", "When I press Esc twice")])),
    s(MAIN, "next", "suggestions.next", "Suggest the next command", "Before you type anything", Switch),
    s(MAIN, "cutoff", "min_confidence_next", "Only when at least this sure", "Applies before you type anything", Percent),
    s(MAIN, "starters", "suggestions.starters", "Starter suggestions", "Common commands, until foreshell knows yours", Switch),
    s(MAIN, "all-tabs", "suggestions.all_tabs", "Learn from every tab", "Also from tabs and shells without foreshell, through your history file", Switch),
    s(AI, "ai-context", "llm.context", "What the AI sees", "More gives better suggestions",
        Choice(&[("session", "Everything you ran in this tab"), ("recent", "Your last 10 commands"), ("none", "Only what you're typing")])),
    s(AI, "ai-screen", "llm.screen", "Also show it the screen", "Output and errors, only inside tmux", Switch),
    s(AI, "ai-next", "llm.suggest_next", "Let the AI guess the next command", "Before you type anything. Often wrong", Switch),
];

pub fn by_name(name: &str) -> Result<&'static Setting, Problem> {
    SETTINGS.iter().find(|s| s.name == name).ok_or_else(|| format!("There is no setting called {name}.").into())
}

pub fn get(cfg: &Value, s: &Setting) -> Value {
    let v = config::get(cfg, s.key);
    match s.kind {
        Percent => json!((v.as_f64().unwrap_or(0.0) * 100.0).round() as i64),
        _ => v.clone(),
    }
}

/// Check and set. `value` may be text from the command line.
pub fn put(cfg: &mut Value, name: &Value, value: &Value) -> Result<&'static Setting, Problem> {
    let s = by_name(name.as_str().unwrap_or("that"))?;
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    let number = |lo: i64, hi: i64| {
        let n = text.trim_end_matches('%').parse().ok().filter(|n| (lo..=hi).contains(n));
        n.ok_or_else(|| Problem(format!("{} is a number from {lo} to {hi}.", s.name)))
    };
    let new = match s.kind {
        Switch => match text.to_lowercase().as_str() {
            "on" | "yes" | "true" => json!(true),
            "off" | "no" | "false" => json!(false),
            _ => return Err(format!("{} is on or off.", s.name).into()),
        },
        Choice(all) if all.iter().any(|c| c.0 == text) => json!(text),
        Choice(all) => return Err(format!("{} is one of: {}.", s.name, all.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")).into()),
        Number(lo, hi) => json!(number(lo, hi)?),
        Percent => json!(number(0, 100)? as f64 / 100.0),
    };
    config::set(cfg, s.key, new);
    Ok(s)
}

pub fn show(cfg: &Value, s: &Setting) -> String {
    let v = get(cfg, s);
    match s.kind {
        Switch => if v == false { "off" } else { "on" }.into(),
        Percent => format!("{v}%"),
        _ => v.as_str().map_or_else(|| v.to_string(), str::to_owned),
    }
}

/// The value as people read it.
pub fn words(cfg: &Value, s: &Setting) -> String {
    match s.kind {
        Switch => if get(cfg, s) == false { "Off" } else { "On" }.into(),
        Choice(all) => {
            let v = show(cfg, s);
            all.iter().find(|c| c.0 == v).map_or(v.clone(), |c| c.1.into())
        }
        _ => show(cfg, s),
    }
}

/// The next value up or down. `around` goes back to the first after the last. False if it
/// was the last already.
pub fn turn(cfg: &mut Value, s: &Setting, up: bool, around: bool) -> bool {
    let old = get(cfg, s);
    let step = |v: i64, by: i64, lo: i64, hi: i64| {
        let n = v + if up { by } else { -by };
        if around && n > hi { lo } else { n.clamp(lo, hi) }
    };
    let new = match s.kind {
        Switch => json!(old == false),
        Number(lo, hi) => json!(step(old.as_i64().unwrap_or(lo), 1, lo, hi)),
        Percent => json!(step(old.as_i64().unwrap_or(0), 5, 0, 100)),
        Choice(all) => {
            let i = all.iter().position(|c| old == c.0).unwrap_or(0) as i64;
            json!(all[step(i, 1, 0, all.len() as i64 - 1) as usize].0)
        }
    };
    new != old && put(cfg, &json!(s.name), &new).is_ok()
}
