//! The settings people see, for `foreshell settings`. The simple ones are in one list here.
//! `ai` does more than save a value, so the command line and the menu handle that.
use crate::config;
use crate::links::Problem;
use serde_json::{json, Value};

pub enum Kind {
    Switch,
    Seconds(i64, i64),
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
/// These matter only while there is an AI model, so they're only shown then.
pub const AI: &str = "AI";
pub static SETTINGS: [Setting; 9] = [
    s(MAIN, "list", "suggestions.list", "Show the options", "", Choice(&[("key", "When I press ↓"), ("always", "Always")])),
    s(MAIN, "flicker", "suggestions.flicker", "Flicker the suggestion", "Makes it easier to notice, in zsh", Switch),
    s(MAIN, "dismiss", "suggestions.dismiss", "Dismiss suggestions", "→ brings them back, in zsh",
        Choice(&[("left", "When I press ←"), ("esc", "When I press Esc")])),
    s(MAIN, "all-tabs", "suggestions.all_tabs", "Learn from every tab", "Also from tabs and shells without foreshell, through your history file", Switch),
    s(MAIN, "live-docker", "live.docker", "Live docker names", "Allow background CLI queries, including remote services", Switch),
    s(MAIN, "live-gh", "live.gh", "Live gh names", "Allow background CLI queries, including remote services", Switch),
    s(MAIN, "live-kubectl", "live.kubectl", "Live kubectl names", "Allow background CLI queries, including remote services", Switch),
    s(MAIN, "live-terraform", "live.terraform", "Live terraform names", "Allow background CLI queries, including remote services", Switch),
    s(AI, "ai-timeout", "llm.timeout", "Wait for the AI", "Slow models need longer", Seconds(1, 60)),
];

pub fn by_name(name: &str) -> Result<&'static Setting, Problem> {
    SETTINGS.iter().find(|s| s.name == name).ok_or_else(|| match name {
        "options" | "connections" => format!("{name} is always 5 now.").into(),
        "history" => "Your history and common commands are always used now.".into(),
        "ai-when" | "ai-context" | "ai-screen" => "The AI only writes commit messages now, and only sees what you staged.".into(),
        _ => format!("There is no setting called {name}. See them all:  foreshell settings").into(),
    })
}

pub fn get(cfg: &Value, s: &Setting) -> Value {
    config::get(cfg, s.key).clone()
}

pub fn switch(name: &str, text: &str) -> Result<bool, Problem> {
    match text.to_lowercase().as_str() {
        "on" | "yes" | "true" => Ok(true),
        "off" | "no" | "false" => Ok(false),
        _ => Err(format!("{name} is on or off.").into()),
    }
}

/// Check and set. `value` is text, from the command line.
pub fn put(cfg: &mut Value, name: &str, value: &str) -> Result<&'static Setting, Problem> {
    let s = by_name(name)?;
    let new = match s.kind {
        Switch => json!(switch(name, value)?),
        Choice(all) if all.iter().any(|c| c.0 == value) => json!(value),
        Choice(all) => return Err(format!("{name} is one of: {}.", all.iter().map(|c| c.0).collect::<Vec<_>>().join(", ")).into()),
        Seconds(lo, hi) => match value.parse::<i64>() {
            Ok(n) if (lo..=hi).contains(&n) => json!(n),
            _ => return Err(format!("{name} is a number of seconds from {lo} to {hi}.").into()),
        },
    };
    config::set(cfg, s.key, new);
    Ok(s)
}

pub fn show(cfg: &Value, s: &Setting) -> String {
    let v = get(cfg, s);
    match s.kind {
        Switch => on_off(v != false).into(),
        _ => v.as_str().map_or_else(|| v.to_string(), str::to_owned),
    }
}

pub fn on_off(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// The value as people read it.
pub fn words(cfg: &Value, s: &Setting) -> String {
    let v = show(cfg, s);
    match s.kind {
        Switch => if v == "off" { "Off" } else { "On" }.into(),
        Choice(all) => all.iter().find(|c| c.0 == v).map_or(v.clone(), |c| c.1.into()),
        Seconds(..) => format!("{v} seconds"),
    }
}

/// The next value up or down. `around` goes back to the first after the last. False if it
/// was the last already.
pub fn turn(cfg: &mut Value, s: &Setting, up: bool, around: bool) -> bool {
    let old = get(cfg, s);
    let step = |v: i64, lo: i64, hi: i64| {
        let n = v + if up { 1 } else { -1 };
        if around && n > hi { lo } else { n.clamp(lo, hi) }
    };
    let new = match s.kind {
        Switch => json!(old == false),
        Seconds(lo, hi) => json!(step(old.as_f64().unwrap_or(0.0) as i64, lo, hi)),
        Choice(all) => {
            let i = all.iter().position(|c| old == c.0).unwrap_or(0) as i64;
            json!(all[step(i, 0, all.len() as i64 - 1) as usize].0)
        }
    };
    let changed = new != old;
    config::set(cfg, s.key, new);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;

    #[test]
    fn values_are_checked() {
        let d = Dir::new();
        let mut cfg = d.home().load();
        let mut go = |n: &str, v: &str| put(&mut cfg, n, v).map(|s| show(&cfg, s)).map_err(|e| e.0);
        for (n, v) in [("list", "always"), ("flicker", "off"), ("dismiss", "esc"), ("all-tabs", "off"), ("ai-timeout", "30")] {
            assert_eq!(go(n, v).unwrap(), v);
        }
        for (n, v, why) in [
            ("flicker", "brief", "on or off"), ("dismiss", "left-left", "left, esc"), ("ai-timeout", "0", "1 to 60"), ("ai-timeout", "x", "1 to 60"),
            ("options", "7", "always 5"), ("ai-context", "screen", "commit messages"), ("history", "on", "always used"), ("ai-when", "often", "commit messages"), ("nonsense", "1", "no setting"),
        ] {
            assert!(go(n, v).unwrap_err().contains(why), "{n} {v}");
        }
    }
}
