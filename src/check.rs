//! What `foreshell` alone shows: what works on this machine, what to run for what doesn't, and
//! how to use it. Also the last step of `foreshell install`.
use crate::config::{Cfg, Home};
use crate::providers::{self, Apple, Server, OLLAMA_URL};
use crate::links::Links;
use crate::store::Store;
use crate::{daemon, setup, util};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

#[derive(PartialEq, Clone, Copy)]
pub enum Level {
    Ok,
    Off, // optional, the rest works without it
    Bad,
}

pub struct Row {
    pub name: String,
    pub level: Level,
    pub text: String,
    pub steps: Vec<(String, String)>, // what to do, the command to run
}

fn row(name: &str, level: Level, text: impl Into<String>, steps: &[(&str, &str)]) -> Row {
    let steps = steps.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
    Row { name: name.into(), level, text: text.into(), steps }
}

/// How to call foreshell in this terminal, even when it isn't on PATH.
pub fn me(home: &Home) -> String {
    util::which("foreshell").map_or_else(|| home.bin().join("foreshell").display().to_string(), |_| "foreshell".into())
}

pub fn shell_version(shell: &str) -> Option<(u32, u32)> {
    let sh = util::env("SHELL").unwrap_or_default();
    let exe = if sh.rsplit('/').next() == Some(shell) { sh } else { shell.to_owned() };
    let out = util::output(&exe, &["--version"], 5.0);
    // "zsh 5.9 (...)", "GNU bash, version 5.2.37(1)-release"
    out.split(|c: char| !c.is_ascii_digit() && c != '.').find_map(|w| {
        let mut p = w.split('.');
        Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
    })
}

fn check_shell(home: &Home, shell: Option<&str>, actual: &str) -> Row {
    let me = me(home);
    let Some(shell) = shell else {
        let actual = if actual.is_empty() { "this shell" } else { actual };
        let text = format!("foreshell works in zsh and bash, not {actual}");
        return row("shell", Level::Bad, text, &[("to use it in zsh", &format!("{me} install --shell zsh"))]);
    };
    let Some((major, minor)) = shell_version(shell) else { return row(shell, Level::Bad, "not installed here", &[]) };
    if shell == "zsh" && (major, minor) < (5, 3) {
        return row(shell, Level::Bad, format!("version {major}.{minor} is too old, foreshell needs 5.3"), &[]);
    }
    let hooked: Vec<_> = setup::rc_files(shell).into_iter().filter(|rc| setup::is_hooked(rc)).collect();
    if hooked.is_empty() {
        return row(shell, Level::Bad, "not set up yet", &[("run", &format!("{me} install --shell {shell}"))]);
    }
    let has = |rc: &Path| std::fs::read(rc).is_ok_and(|b| String::from_utf8_lossy(&b).contains("zsh-autosuggestions"));
    let replaces = shell == "zsh" && util::env("FORESHELL_KEEP_AUTOSUGGEST").is_none() && hooked.iter().any(|rc| has(rc));
    row(shell, Level::Ok, if replaces { "ready, replaces zsh-autosuggestions" } else { "ready" }, &[])
}

/// Another foreshell that comes first in PATH, most likely the Python version from before 0.2.
fn other_copy() -> Option<Row> {
    let found = util::which("foreshell")?;
    let (real, ours) = (found.canonicalize().ok()?, std::env::current_exe().ok()?.canonicalize().ok()?);
    if real == ours {
        return None;
    }
    let text = real.to_string_lossy();
    let fix = if text.contains("pipx") {
        "pipx uninstall foreshell".to_owned()
    } else if text.contains("/uv/") {
        "uv tool uninstall foreshell".to_owned()
    } else {
        format!("rm {}", util::quote(&found.to_string_lossy()))
    };
    Some(row("program", Level::Off, format!("another copy comes first: {}", setup::tilde(&found)), &[("remove it", &fix)]))
}

/// How to use it, with an example that says it's one.
pub fn lesson(shell: &str, dismiss: &str, c: &dyn Fn(&str, &str) -> String) -> Vec<String> {
    let key = |k: &str| c("1", k);
    let (example, keys) = if shell == "zsh" {
        let grey = c("2", "atus");
        let grey = if grey == "atus" { "[atus]   (the part in [ ] is grey)".into() } else { grey };
        (
            format!("Example: type \"git st\" and you may see   git st{grey}"),
            format!("{} accept     {} other options     {} dismiss", key("→"), key("↓"), key(if dismiss == "esc" { "Esc" } else { "←" })),
        )
    } else if shell_version("bash").is_some_and(|v| v < (4, 0)) {
        (format!("Example: run \"git add .\" and you may see   {}   above the next line", c("2", "↳ git commit")), format!("{} accept", key("Ctrl-]")))
    } else {
        (format!("Example: type \"git st\", press {}, and you may get   git status", key("→")), format!("{} accept     {} other options", key("→"), key("→ again")))
    };
    vec![example, keys, c("2", "Nothing runs until you press Enter")]
}

/// Other models this machine could run, the easiest first.
fn alternatives(me: &str) -> Vec<(String, String)> {
    let own = |a: &str, b: String| (a.to_owned(), b);
    let run = format!("{me} settings ai ollama");
    let pull = format!("ollama pull qwen2.5-coder:1.5b && {run}");
    if util::which("ollama").is_none() {
        return vec![own("use Ollama instead", "https://ollama.com".into()), own("then run", pull)];
    }
    match Server::new(OLLAMA_URL, None, 2.0).and_then(|s| s.models()) {
        Err(_) => vec![own("start Ollama, then run", run)],
        Ok(m) if m.is_empty() => vec![own("use your Ollama instead", pull)],
        Ok(m) => vec![own("use your Ollama instead", format!("{run} {}", m[0]))],
    }
}

/// What's wrong with Apple's model, and what to do. Nothing to do: another model, then.
fn apple(state: &str) -> (&'static str, Option<(&'static str, &'static str)>) {
    match state {
        "off" => ("Apple Intelligence is off", Some(("turn it on in System Settings > Apple Intelligence & Siri", ""))),
        "downloading" => ("macOS is still downloading it", Some(("leave this Mac on Wi-Fi and power for a while", ""))),
        "no_tools" => ("needs Apple's Command Line Tools", Some(("run", "xcode-select --install"))),
        "build_failed" => ("needs newer Command Line Tools", Some(("update them in System Settings > General > Software Update", ""))),
        "old_macos" => ("Apple's model needs macOS 26", None),
        "unsupported" => ("this Mac can't run Apple's model", None),
        "intel" => ("Apple's model needs Apple silicon", None),
        "not_mac" => ("Apple's model only runs on a Mac", None),
        _ => ("macOS says it isn't available", Some(("restarting the Mac often helps", ""))),
    }
}

fn check_ai(home: &Home) -> Row {
    let (lc, me) = (Cfg::of(&home.load()).llm, me(home));
    if !lc.enabled {
        return row("AI", Level::Off, "off (optional)", &[]);
    }
    if !providers::agreed(&lc) {
        let text = "off, it writes commit messages now, so it would receive your staged changes";
        return row("AI", Level::Off, text, &[("if that's fine", &format!("{me} settings ai on"))]);
    }
    let text = match lc.provider.as_str() {
        "apple" => "Apple's model, on this Mac".into(),
        _ => providers::describe(&lc) + if providers::is_remote(&lc) { ", not on this computer" } else { "" },
    };
    // The background process knows if it works. Asking a model takes a while, so only do that
    // when it isn't ready, or didn't answer the last time.
    if daemon::query(home, &json!({"k": 0}), 3.0).is_some_and(|r| r["ai"] == true && r["ai_error"].is_null()) {
        return row("AI", Level::Ok, text, &[]);
    }
    if lc.provider == "apple" {
        let state = Apple::state(home);
        if state != "ready" {
            let (why, step) = apple(state);
            let mut r = row("AI", Level::Off, format!("off, {why}"), &[]);
            r.steps = match step {
                None => alternatives(&me),
                Some((a, b)) => vec![(a.into(), b.into()), ("then run".into(), me.clone())],
            };
            return r;
        }
    }
    if let Err(e) = providers::try_out(home, &lc) {
        return row("AI", Level::Off, format!("off, {}", e.0.trim_end_matches('.')), &[("try again", &me)]);
    }
    // It works now. If the daemon gave up on it earlier, have it try again.
    let without = || daemon::query(home, &json!({"k": 0}), 3.0).is_some_and(|r| r["ai"] == false);
    if without() {
        std::thread::sleep(Duration::from_secs(1)); // it may only just have started
        if without() {
            daemon::restart(home);
        }
    }
    row("AI", Level::Ok, text, &[])
}

pub fn run(home: &Home, shell: Option<&str>, actual: &str) -> Vec<Row> {
    let mut rows = vec![check_shell(home, shell, actual)];
    rows.extend(other_copy());
    if daemon::start(home) {
        let n = Store::open(&home.db()).and_then(|s| s.count(None)).unwrap_or(0);
        let text = match n {
            0 => "from common commands, learning as you go".into(),
            1 => "from common commands, and 1 of yours".into(),
            _ => format!("from common commands, and {} of yours", util::commas(n)),
        };
        rows.push(row("background", Level::Ok, "running", &[]));
        rows.push(row("suggestions", Level::Ok, text, &[]));
        if let Some(e) = Links::open(&home.links()).error {
            rows.push(row("suggestions", Level::Off, format!("the ones you set are off. {e}"), &[]));
        }
    } else {
        rows.push(row("background", Level::Bad, "didn't start", &[("see why", &format!("cat {}", home.log().display()))]));
    }
    rows.push(check_ai(home));
    rows.sort_by_key(|r| r.level != Level::Bad); // what needs fixing comes first
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_apple_state_is_explained() {
        for (state, _) in providers::APPLE_STATES {
            assert!(state == "unknown" || apple(state).0 != apple("unknown").0, "{state}");
        }
    }

    #[test]
    fn the_example_says_so_without_colors_too() {
        let text = lesson("zsh", "esc", &|_, s| s.into()).join("\n");
        assert!(text.contains("Example") && text.contains("git st[atus]") && text.contains("Esc dismiss"), "{text}");
        assert!(lesson("zsh", "left", &|n, s| format!("<{n}>{s}")).join("\n").contains("git st<2>atus\n<1>→ accept"));
    }
}
