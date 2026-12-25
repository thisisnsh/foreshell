//! The settings people see, in one list, for `foreshell settings` and the Settings tab.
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
    help: &'static str,
    kind: Kind,
    pub group: &'static str,
}

const fn s(group: &'static str, name: &'static str, key: &'static str, label: &'static str, help: &'static str, kind: Kind) -> Setting {
    Setting { name, key, label, help, kind, group }
}

const MAIN: &str = "Suggestions";
const AI: &str = "AI";
pub static SETTINGS: [Setting; 11] = [
    s(MAIN, "options", "suggestions.count", "Options to choose from", "How many ↓ (or → again in bash) goes through", Number(1, 9)),
    s(MAIN, "list", "suggestions.list", "Show the options", "", Choice(&[("key", "When I press ↓"), ("always", "Always")])),
    s(MAIN, "flicker", "suggestions.flicker", "Flicker the suggestion", "Makes it easier to notice, in zsh",
        Choice(&[("brief", "When it appears"), ("always", "Always"), ("off", "Off")])),
    s(MAIN, "dismiss", "suggestions.dismiss", "Dismiss suggestions with", "Until you clear the line, in zsh",
        Choice(&[("esc", "Esc"), ("esc-esc", "Esc twice"), ("left", "←"), ("left-left", "← twice")])),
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

pub fn as_json(cfg: &Value) -> Vec<Value> {
    let row = |s: &Setting| {
        let (kind, lo, hi, choices) = match s.kind {
            Switch => ("switch", 0, 100, vec![]),
            Percent => ("percent", 0, 100, vec![]),
            Number(lo, hi) => ("number", lo, hi, vec![]),
            Choice(c) => ("choice", 0, 100, c.to_vec()),
        };
        json!({"name": s.name, "label": s.label, "help": s.help, "kind": kind, "low": lo, "high": hi,
               "choices": choices, "group": s.group, "value": get(cfg, s)})
    };
    SETTINGS.iter().map(row).collect()
}
