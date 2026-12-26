//! foreshell: AI next-command suggestions for zsh and bash. This file is the command line.
mod ai;
mod check;
mod commands;
mod config;
mod core;
mod daemon;
mod history;
mod menu;
mod never;
mod report;
mod settings;
mod setup;
mod shell;
mod sources;
mod starters;
mod stats;
#[cfg(test)]
mod testing;
mod update;
mod util;

use crate::core::{engine, eval, links, templates, tree};
use ai::providers;
use history::{know, store};
use shell::shellparse;
use check::Level;
use clap::{Parser, Subcommand, ValueEnum};
use config::{Cfg, Home, Llm};
use links::{Links, Problem};
use serde_json::{json, Value};
use std::error::Error;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use store::Store;

type Done = Result<i32, Box<dyn Error>>;

impl Error for Problem {}

#[derive(Parser)]
#[command(name = "foreshell", version, disable_version_flag = true, about = "AI next-command suggestions for zsh and bash.\nWithout a command: what works, how to fix the rest, and how to use it")]
struct Cli {
    /// Show which version this is
    #[arg(short = 'v', short_alias = 'V', long, action = clap::ArgAction::Version)]
    version: Option<bool>,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(ValueEnum, Clone, Copy, PartialEq)]
enum Shells {
    Zsh,
    Bash,
    All,
}

#[derive(ValueEnum, Clone, Copy)]
enum LinkDo {
    List,
    /// Teach a follow-up
    Add,
    /// Choose the first suggestion for a pattern
    Prefer,
    /// Let foreshell choose again
    Unprefer,
    /// Remove one, by its id or both commands, or everything after a command
    Remove,
    Export,
    Import,
}

#[derive(Subcommand)]
enum Cmd {
    /// Remember a Claude or Codex session for the calling shell tab
    #[command(hide = true)]
    SessionHook { tool: String },
    /// Set up your shell and start
    Install {
        #[arg(long)]
        shell: Option<Shells>,
        /// Don't ask before changing startup files
        #[arg(short, long)]
        yes: bool,
        /// From when that was a choice
        #[arg(long, hide = true)]
        history: bool,
        /// Don't read your shell history at all
        #[arg(long)]
        no_import: bool,
        #[arg(long, hide = true)]
        ask: bool,
    },
    /// Remove foreshell from your shell, and with --purge delete all its data
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
    /// The same as foreshell alone
    #[command(hide = true)]
    Check {
        #[arg(long)]
        shell: Option<Shells>,
    },
    /// See and change everything, including the AI model
    Settings {
        name: Option<String>,
        /// For ai: apple, ollama [MODEL], server URL, command 'PROGRAM', on or off
        value: Vec<String>,
        /// For ai: the server's model
        #[arg(long)]
        model: Option<String>,
        /// For ai: the environment variable that holds the server's API key
        #[arg(long, value_name = "VAR")]
        key_env: Option<String>,
        /// For ai: allow a server that isn't on this computer
        #[arg(long)]
        allow_remote: bool,
    },
    /// Get the latest release or install a specific version
    Update { version: Option<String> },
    /// Show which version this is
    Version,
    /// Teach a follow-up interactively or with two quoted commands
    Teach { args: Vec<String> },
    /// See, teach, prefer and remove follow-ups
    #[command(aliases = ["connections", "conn"])]
    Suggestions {
        action: Option<LinkDo>,
        args: Vec<String>,
        #[arg(short, default_value_t = 25)]
        n: usize,
    },
    /// Keystrokes saved, what to teach it and what you use most
    Stats {
        /// How many rows to show in each list
        #[arg(short, default_value_t = 3)]
        n: usize,
        /// All numbers, for scripts
        #[arg(long)]
        json: bool,
    },
    /// Show what foreshell would suggest, and why
    Predict {
        #[arg(default_value = "")]
        buffer: String,
        /// Pretend these commands just ran
        #[arg(long, num_args = 0..)]
        after: Vec<String>,
        #[arg(long)]
        cwd: Option<String>,
        #[arg(short, default_value_t = 5)]
        k: usize,
    },
    /// Hide matching suggestions (PATTERN, list, or remove ID)
    Never { args: Vec<String> },
    /// Delete every recorded command that contains TEXT
    Forget { text: String },
    /// Open a GitHub bug report for you to review and submit
    Report {
        /// Optional public title. The link also includes the foreshell version, OS and architecture
        title: Option<String>,
        /// Print the link without opening a browser
        #[arg(long)]
        print: bool,
    },
    /// Measure prediction accuracy by replaying your recent history
    Eval {
        /// Fraction of history to score, from 0.01 to 0.9
        #[arg(long, default_value_t = 0.2)]
        holdout: f64,
        /// Apply today's taught suggestions, preferences and removals throughout the replay
        #[arg(long)]
        with_taught: bool,
    },
    /// Start the background process. The shell does this by itself
    #[command(hide = true)]
    Start {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Stop the background process
    #[command(hide = true)]
    Stop {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Stop and start it
    #[command(hide = true)]
    Restart {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Print the shell plugin, for setups that use eval
    #[command(hide = true)]
    Init { shell: Shells },
    #[command(hide = true)]
    Daemon,
    /// Pass requests on stdin to the background process (used by the bash plugin)
    #[command(hide = true)]
    Talk { socket: String },
    /// Copy the history database
    #[command(hide = true)]
    Snapshot { to: PathBuf },
}

// ------------------------------------------------------------------ printing
fn out(text: &str) {
    let mut o = std::io::stdout().lock();
    if o.write_all(text.as_bytes()).and_then(|_| o.flush()).is_err() {
        std::process::exit(0); // `foreshell stats | head`
    }
}
macro_rules! say {
    () => { out("\n") };
    ($($t:tt)*) => { out(&(format!($($t)*) + "\n")) };
}

fn tty() -> bool {
    std::io::stdout().is_terminal()
}
fn c(code: &str, s: &str) -> String {
    if tty() { format!("\x1b[{code}m{s}\x1b[0m") } else { s.into() }
}
fn step(msg: &str) {
    say!("{}{msg}", c("1;36", "▸ "));
}
fn oops(msg: &str) -> Done {
    say!("{}{msg}", c("31", "✗ "));
    Ok(1)
}
fn ask(question: &str) -> String {
    out(question);
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    line.trim().to_lowercase()
}
fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).unwrap()
}

// ------------------------------------------------------------------- install
fn shell_name(s: Shells) -> &'static str {
    if s == Shells::Bash { "bash" } else { "zsh" }
}

fn login_shell() -> String {
    util::env("SHELL").unwrap_or_else(|| "zsh".into()).rsplit('/').next().unwrap_or("").to_owned()
}

fn detect(arg: Option<Shells>) -> Vec<&'static str> {
    match arg {
        Some(Shells::All) => vec!["zsh", "bash"],
        Some(s) => vec![shell_name(s)],
        None => ["zsh", "bash"].into_iter().filter(|s| *s == login_shell()).collect(),
    }
}

fn install(home: &Home, shell: Option<Shells>, yes: bool, import: bool) -> Done {
    let shells = detect(shell);
    if shells.is_empty() {
        say!("\n  {}  foreshell works in zsh and bash, and your shell is {}", c("31", "✗"), login_shell());
        say!("     to set it up in zsh anyway:  {}\n", c("1", "foreshell install --shell zsh"));
        return Ok(1);
    }
    if !yes && std::io::stdin().is_terminal() {
        let files: Vec<_> = shells.iter().flat_map(|s| setup::rc_files(s)).map(|f| setup::tilde(&f)).collect();
        if !["", "y", "yes"].contains(&ask(&format!("\n  Set up foreshell in {}? [Y/n] ", files.join(", "))).as_str()) {
            return Ok(1);
        }
    }
    if tty() {
        out(&c("2", "\n  Setting up..."));
    }
    let work = || -> Result<(), Box<dyn Error>> {
        home.ensure();
        setup::write_entry(home)?;
        daemon::install_shell_scripts(home);
        for sh in &shells {
            setup::hook(home, sh)?;
        }
        daemon::stop(home); // it may be an older version, with the database open
        let store = Store::open(&home.db())?;
        if import && store.count(Some("import"))? == 0 {
            know::read_histories(&store, None)?;
        }
        daemon::start(home);
        Ok(())
    };
    let done = work();
    if tty() {
        out("\r\x1b[K\x1b[A");
    }
    done?;
    checkup(home, Some(shells[0]))
}

fn checkup(home: &Home, shell: Option<&'static str>) -> Done {
    let shell = shell.or(detect(None).first().copied());
    let rows = check::run(home, shell, &login_shell());
    let bad = rows.iter().any(|r| r.level == Level::Bad);
    say!("\n  {}\n", c("1", if bad { "foreshell needs one more thing" } else { "foreshell is ready" }));
    for r in &rows {
        let mark = match r.level {
            Level::Ok => c("32", "✓"),
            Level::Off => c("33", "○"),
            Level::Bad => c("31", "✗"),
        };
        say!("  {mark}  {:<13}{}", r.name, r.text);
        for (text, cmd) in &r.steps {
            let gap = if text.is_empty() || cmd.is_empty() { "" } else { "  " };
            say!("{:18}{}{gap}{}", "", c("2", text), if cmd.is_empty() { String::new() } else { c("1", cmd) });
        }
    }
    say!();
    if bad {
        return Ok(1);
    }
    say!("  {}", c("1", "How to use it"));
    for line in check::lesson(shell.unwrap_or("zsh"), &Cfg::of(&home.load()).dismiss, &c) {
        say!("    {line}");
    }
    say!("\n  {}", c("1", "Commands"));
    for (cmd, what) in [
        ("settings", "change anything, including AI"),
        ("suggestions", "what is suggested after each command"),
        ("teach", "teach a new suggestion"),
        ("update", "install the latest or a specific release"),
        ("predict", "what it would suggest, and why"),
        ("stats", "keystrokes saved, and what you use most"),
        ("never PATTERN", "hide matching suggestions"),
        ("forget TEXT", "delete recorded commands with that text"),
        ("report", "open a bug report on GitHub"),
        ("uninstall", "remove it"),
    ] {
        say!("    foreshell {cmd:<14}{}", c("2", what));
    }
    let me = check::me(home);
    if me != "foreshell" {
        say!("\n  If your shell can't find foreshell, use  {me}");
    }
    say!();
    if util::env("FORESHELL_BIN").is_none() {
        say!("  {}\n", c("1", "Open a new tab to start"));
    }
    Ok(0)
}

fn uninstall(home: &Home, purge: bool) -> Done {
    daemon::stop(home);
    for rc in setup::unhook() {
        step(&format!("removed foreshell from {}", setup::tilde(&rc)));
    }
    let remove = setup::how_to_remove(home);
    if purge {
        if let Err(e) = setup::purge(home) {
            return oops(&e);
        }
        step(&format!("deleted {}: history, settings and suggestions", setup::tilde(home.dir())));
    } else {
        say!("Your data is still in {} (delete it with --purge)", setup::tilde(home.dir()));
    }
    // Deleting the data may have taken the program along.
    let left = std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).is_some();
    if let Some(cmd) = remove.filter(|_| left) {
        say!("To remove the program too:  {cmd}");
    } else {
        let link = util::home_dir().join(".local/bin/foreshell");
        if std::fs::read_link(&link).is_ok_and(|to| to.starts_with(home.dir())) {
            let _ = std::fs::remove_file(link);
        }
    }
    Ok(0)
}

// ----------------------------------------------------------------- measuring
fn eval(home: &Home, holdout: f64, with_taught: bool) -> Done {
    let events = Store::open(&home.db())?.all()?;
    if events.len() < 50 {
        return oops("this needs at least 50 commands of history");
    }
    if !(0.01..=0.9).contains(&holdout) {
        return oops("--holdout is a share from 0.01 to 0.9");
    }
    let mut now = engine::Replay::new(home, with_taught)?;
    let mode = if with_taught { "with your current suggestions, preferences and removals" } else { "as unseen" };
    step(&format!("replaying {} commands, scoring the newest {:.0}% {mode}", util::commas(events.len() as i64), holdout * 100.0));
    if with_taught {
        say!("  Rules based on these commands can make the score optimistic.");
    }
    for (k, v) in eval::evaluate(&events, holdout, &mut now) {
        let v = if k.ends_with('%') { format!("{v:.1}") } else { v.to_string() };
        say!("  {k:<50} {v:>6}");
    }
    Ok(0)
}

// ------------------------------------------------------------------- looking
fn predict(home: &Home, q: Value) -> Done {
    let res = match daemon::query(home, &q, 12.0) {
        Some(r) => r,
        None => engine::Engine::open(home.clone(), Cfg::of(&home.load()), false)?.query(&q),
    };
    let text = |v: &Value| v.as_str().unwrap_or("").replace('\n', " ");
    let hist: Vec<String> = res["history"].as_array().into_iter().flatten().map(text).collect();
    if !hist.is_empty() {
        say!("{}", c("2", &format!("after: {}", hist.join("  ⏎  "))));
    }
    for (i, x) in res["candidates"].as_array().into_iter().flatten().enumerate() {
        let share = x["share"].as_i64().filter(|s| *s > 0).map_or(String::new(), |s| format!(", score {s}"));
        let why = match x["source"].as_str() {
            Some("yours") => "you set this".into(),
            Some("ai") => "written by the AI".into(),
            Some("common") => "a common command".into(),
            Some("program") => "installed here".into(),
            Some("here") => "it's there".into(),
            _ => text(&x["why"]) + &share,
        };
        let why=match (x["handler"].as_str(),x["source"].as_str()) {
            (Some(tool),Some("session"))=>format!("{tool} · recent session"),
            (Some(tool),_)=>format!("{tool} · {why}"),
            _=>why
        };
        say!("{}. {}  {}", i + 1, c("1", &text(&x["cmd"])), c("2", &format!("[{why}]")));
    }
    Ok(0)
}

fn show_stats(home: &Home, top: usize, raw: bool) -> Done {
    let store = Store::open(&home.db())?;
    let d = stats::compute(&store.all()?, &store.usage()?, util::now(), top);
    out(&if raw { pretty(&d) + "\n" } else { stats::page(&d, &c) });
    Ok(0)
}

// ------------------------------------------------------------------ changing
fn suggestions(home: &Home, action: LinkDo, args: &[String], n: usize) -> Done {
    let mut mine = Links::open(&home.links());
    match action {
        LinkDo::Add => {
            let [a, b] = args else { return Err("Usage: foreshell teach 'mkdir {a}' 'cd {a}'".into()) };
            let x = mine.teach(a, b, None)?;
            step(&format!("saved {}  {}  →  {}", x.id, x.when, x.then));
            if links::by_ai(&x.then) && !providers::works(home, &Llm::of(&home.load()["llm"])) {
                say!("{}", c("33", "  AI is off, so you won't see it. Turn it on:  foreshell settings ai on"));
            }
        }
        LinkDo::Prefer | LinkDo::Unprefer => {
            match (action, args) {
                (LinkDo::Prefer, [a, b]) => {
                    mine.prefer(a, Some(b))?;
                    step(&format!("preferred  {a}  →  {b}"));
                }
                (LinkDo::Unprefer, [a]) => {
                    mine.prefer(a, None)?;
                    step(&format!("automatic ranking after  {a}"));
                }
                _ => return Err("Use foreshell suggestions prefer WHEN THEN or foreshell suggestions unprefer WHEN".into()),
            }
        }
        LinkDo::Remove => {
            let (when, then) = match args {
                [a] => match a.parse::<i64>() {
                    Ok(id) => {
                        let x = &mine.items[mine.index(id)?];
                        (x.when.clone(), x.then.clone())
                    }
                    Err(_) => (a.trim().to_owned(), String::new()),
                },
                [a, b] => (a.trim().to_owned(), b.trim().to_owned()),
                _ => return Err("Usage: foreshell suggestions remove 'git add ...' 'git push'   (or just the first, for all that follows it)".into()),
            };
            // A name that's spelled another way would remove nothing.
            let has = |g: &Value| {
                let same = |v: &Value, s: &str| v.as_str() == Some(s);
                let any = g["options"].as_array().into_iter().flatten().any(|o| same(&o["then"], &then) && (same(&o["when"], &when) || same(&g["when"], &when)));
                any || (then.is_empty() && same(&g["when"], &when))
            };
            if !know::tree(home)?.table().iter().any(has) {
                return Err("There is no such suggestion. Copy it as it's written in: foreshell suggestions list -n 1000".into());
            }
            mine.remove(&when, &then)?;
            step(&format!("removed  {when}  →  {}", if then.is_empty() { "everything after it" } else { &then }));
            say!("{}", c("2", if links::writer(&then).is_some() { "  To have it again, add it" } else { "  It only comes back if you run it there twice again" }));
        }
        LinkDo::Export => match args {
            [] => say!("{}", pretty(&know::export(home)?)),
            [f] => {
                let (yours, learned) = know::export_to(home, &know::expand(f))?;
                step(&format!("exported {yours} of your own suggestions and {learned} learned ones to {f}"));
                say!("{}", c("2", "  They're made from commands you ran, so look through them before you share the file."));
            }
            _ => return Err("Usage: foreshell suggestions export FILE".into()),
        },
        LinkDo::Import => {
            let [f] = args else { return Err("Usage: foreshell suggestions import FILE".into()) };
            let got = know::import(home, &know::expand(f))?;
            step(&got.words());
            for (when, then, _) in &got.yours {
                say!("  {}  →  {}", when, then);
            }
            refresh(home);
        }
        LinkDo::List => {
            if let Some(e) = &mine.error {
                say!("{}", c("31", e));
            }
            daemon::start(home);
            let asked = daemon::query(home, &json!({"suggestions": true}), 10.0).and_then(|r| r["suggestions"].as_array().cloned());
            let groups = match asked {
                Some(g) => g,
                None => know::tree(home)?.table(),
            };
            for g in groups.iter().take(n) {
                say!("\n{}  {}", c("2", "after"), c("1", g["when"].as_str().unwrap_or("")));
                for (i, o) in g["options"].as_array().into_iter().flatten().enumerate() {
                    let tag = match o["kind"].as_str() {
                        Some("yours") => format!("you set this, id {}", o["id"]),
                        Some("common") => "common".into(),
                        _ => String::new(),
                    };
                    let mark = if o["preferred"] == true { c("32", "★") } else if i == 0 { c("32", "›") } else { " ".into() };
                    say!("  {mark} score {:>4}  {}  {}", o["count"].as_i64().unwrap_or(0), o["then"].as_str().unwrap_or("").replace('\n', " "), c("2", &tag));
                }
            }
            say!("\n{}foreshell suggestions", c("2", "Change them  "));
        }
    }
    Ok(0)
}

/// Save the settings and have the background process use them, if it's running.
fn apply(home: &Home, cfg: &Value) -> std::io::Result<()> {
    home.save(cfg)?;
    refresh(home);
    Ok(())
}

fn refresh(home: &Home) {
    if daemon::pid(home).is_some() {
        daemon::restart(home);
    }
}

fn show_settings(home: &Home) {
    let cfg = home.load();
    let ai = Llm::of(&cfg["llm"]);
    let line = |name: &str, value: &str, label: &str| say!("  {name:<12}{}  {label}", c("36", &format!("{value:<8}")));
    let group = |ai: bool| settings::SETTINGS.iter().filter(move |s| (s.group == settings::AI) == ai);
    for s in group(false) {
        line(s.name, &settings::show(&cfg, s), s.label);
    }
    line("ai", providers::name(&ai), "The AI that writes commit messages");
    for s in group(true).filter(|_| ai.enabled) {
        line(s.name, &settings::show(&cfg, s), s.label);
    }
    say!("\n{}foreshell settings list always", c("2", "Change one:  "));
}

fn change_settings(home: &Home, name: &str, value: &[String]) -> Done {
    let mut cfg = home.load();
    match (name, value) {
        (_, []) => say!("{}", settings::show(&cfg, settings::by_name(name)?)),
        (_, [v]) => {
            let s = settings::put(&mut cfg, name, v)?;
            apply(home, &cfg)?;
            step(&format!("{} is {}", s.name, settings::show(&cfg, s)));
        }
        _ => return oops("too many words. One value for each setting."),
    }
    Ok(0)
}

/// Ask the model one question and show the answer. False if it doesn't work.
fn try_llm(home: &Home, lc: &Llm) -> bool {
    step(&format!("trying {} on a small change", providers::describe(lc)));
    match providers::try_out(home, lc) {
        Ok((answer, took)) => {
            say!("{}", c("2", &format!("  {} in {} ms", answer.as_ref().map_or("nothing".into(), |a| format!("\"{a}\"")), took.as_millis())));
            if answer.is_none() {
                say!("{}", c("33", "  It answered, but not with a commit message. It may not suit this."));
            }
            true
        }
        Err(e) => {
            let _ = oops(&e.0);
            false
        }
    }
}

fn choose_ai(home: &Home, args: &[String], model: Option<&str>, key_env: Option<&str>, allow_remote: bool) -> Done {
    let mut cfg = home.load();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        [] if model.or(key_env).is_none() => {
            say!("{}", providers::status(home, &Llm::of(&cfg["llm"])));
            return Ok(0);
        }
        ["off"] => {
            cfg["llm"]["enabled"] = json!(false);
            apply(home, &cfg)?;
            step("ai is off");
            return Ok(0);
        }
        ["on"] => {
            cfg["llm"]["enabled"] = json!(true); // what it was before
            cfg["llm"]["sees"] = json!(providers::CHANGES);
        }
        [what] => cfg["llm"] = providers::choose(&cfg["llm"], what, None, model, key_env)?,
        [what, arg] => cfg["llm"] = providers::choose(&cfg["llm"], what, Some(arg), model, key_env)?,
        [] => return oops("say which model too, like:  foreshell settings ai ollama"),
        _ => return oops("too many words. Put the program in quotes."),
    }
    let lc = Llm::of(&cfg["llm"]);
    if providers::is_remote(&lc) {
        say!("{}{}", c("33", "! "), providers::remote_warning(&lc));
        let yes = || std::io::stdin().is_terminal() && ["y", "yes"].contains(&ask("Send them there? [y/N] ").as_str());
        if !allow_remote && !yes() {
            say!("Nothing changed. (Without a prompt: --allow-remote)");
            return Ok(1);
        }
    }
    if lc.provider == "command" {
        say!("{}", c("2", "  It will receive the changes you staged when a commit could be next, so parts of your code."));
    }
    if !try_llm(home, &lc) {
        say!("Nothing changed.");
        return Ok(1);
    }
    apply(home, &cfg)?;
    step(&format!("ai is {}", providers::describe(&lc)));
    Ok(0)
}

fn forget(home: &Home, text: &str) -> Done {
    if text.is_empty() {
        return oops("say which text the commands should contain");
    }
    let store = Store::open(&home.db())?;
    let n = store.forget(text)?;
    store.set_mark(util::now())?; // don't pick them up again from the shell's history file
    step(&format!("deleted {n} commands containing '{text}'"));
    for x in Links::open(&home.links()).items.iter().filter(|x| x.when.contains(text) || x.then.contains(text)) {
        say!("  still in your suggestion {0}:  {1}  →  {2}   (foreshell suggestions remove {0})", x.id, x.when, x.then);
    }
    say!("{}", c("2", "  Your shell's own history file is separate and wasn't changed."));
    refresh(home);
    Ok(0)
}

/// Menus need a real terminal. Anything else, like a pipe, gets plain text.
fn menus() -> bool {
    tty() && std::io::stdin().is_terminal() && util::env("TERM").is_some_and(|t| t != "dumb")
}

fn menu(home: &Home, tab: menu::Tab, teach: bool) -> Done {
    daemon::start(home);
    let (a, b) = (home.clone(), home.clone());
    let mut app = menu::App::new(home.clone(), tab, Box::new(move |q| daemon::query(&a, q, 10.0)), Box::new(move || daemon::restart(&b)))?;
    if teach { app.teach(); }
    menu::run(app)?;
    Ok(0)
}

fn run(home: &Home, cmd: Cmd) -> Done {
    let started = |quiet: bool| -> Done {
        let ok = daemon::start(home);
        if ok && !quiet {
            say!("{}running", c("32", "✓ "));
        } else if !quiet {
            return oops(&format!("it didn't start, see {}", home.log().display()));
        }
        Ok(!ok as i32)
    };
    match cmd {
        Cmd::Install { shell, yes, no_import, .. } => install(home, shell, yes, !no_import),
        Cmd::Uninstall { purge } => uninstall(home, purge),
        Cmd::Check { shell } => checkup(home, shell.map(shell_name)),
        Cmd::Settings { name: None, .. } if menus() => menu(home, menu::Tab::Settings, false),
        Cmd::Suggestions { action: None, .. } if menus() => menu(home, menu::Tab::Suggestions, false),
        Cmd::Settings { name: None, .. } => {
            show_settings(home);
            Ok(0)
        }
        Cmd::Settings { name: Some(name), value, model, key_env, allow_remote } => match name.as_str() {
            "ai" => choose_ai(home, &value, model.as_deref(), key_env.as_deref(), allow_remote),
            _ if model.is_some() || key_env.is_some() || allow_remote => oops("--model, --key-env and --allow-remote are for:  foreshell settings ai"),
            _ => change_settings(home, &name, &value),
        },
        Cmd::Update { version } => update::run(home, version.as_deref()),
        Cmd::Version => {
            say!("foreshell {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Cmd::Teach { args } if args.is_empty() && menus() => menu(home, menu::Tab::Suggestions, true),
        Cmd::Teach { args } => suggestions(home, LinkDo::Add, &args, 0),
        Cmd::Suggestions { action, args, n } => suggestions(home, action.unwrap_or(LinkDo::List), &args, n),
        Cmd::Stats { n, json } => show_stats(home, n, json),
        Cmd::SessionHook { tool } => {
            use std::io::Read;
            if let Some(sid) = util::env("FORESHELL_TAB") {
                if let Ok(event) = serde_json::from_reader::<_, Value>(std::io::stdin().take(65536)) {
                    let request = json!({"agent": tool, "sid": sid, "cwd": event["cwd"], "id": event["session_id"]});
                    let _ = daemon::query(home, &request, 0.3);
                }
            }
            Ok(0)
        }
        Cmd::Predict { buffer, after, cwd, k } => {
            let cwd = cwd.or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()));
            let sid = if after.is_empty() { util::env("FORESHELL_TAB") } else { None };
            predict(home, json!({"sid": sid, "buffer": buffer, "cwd": cwd, "k": k, "history": after, "wait": 8}))
        }
        Cmd::Never { args } => never::run(home, &args),
        Cmd::Forget { text } => forget(home, &text),
        Cmd::Report { title, print } => {
            let url = report::issue_url(title.as_deref());
            if print {
                say!("{url}");
            } else if report::open(&url) {
                say!("Review and submit the bug report on GitHub. Leave out any private details.");
            } else {
                say!("Couldn't open a browser. Open this link to report the bug on GitHub.\n{url}");
            }
            Ok(0)
        }
        Cmd::Eval { holdout, with_taught } => eval(home, holdout, with_taught),
        Cmd::Start { quiet } => started(quiet),
        Cmd::Stop { quiet } => {
            daemon::stop(home);
            if !quiet {
                say!("stopped");
            }
            Ok(0)
        }
        Cmd::Restart { quiet } => {
            daemon::stop(home);
            started(quiet)
        }
        Cmd::Init { shell } => {
            let entry = setup::write_entry(home)?;
            let plugin = daemon::PLUGINS.iter().find(|p| p.0 == shell_name(shell)).unwrap().1;
            out(&format!("export FORESHELL_BIN={}\n{plugin}", util::quote(&entry.to_string_lossy())));
            Ok(0)
        }
        Cmd::Daemon => Ok(daemon::serve(home.clone())),
        Cmd::Talk { socket } => Ok(daemon::talk(&socket)),
        Cmd::Snapshot { to } => store::snapshot(&home.db(), &to).map(|_| 0).map_err(Into::into),
    }
}

/// What to use instead of a command from 0.2 or older. Can go after 0.3.
fn moved(args: &[&str]) -> Option<String> {
    let words = |rest: &[&str]| rest.iter().map(|a| util::quote(a)).collect::<Vec<_>>().join(" ");
    let to = |s: &str| Some(format!("foreshell {s}"));
    match args {
        ["status", ..] => Some("foreshell".into()),
        ["llm", "use", rest @ ..] => to(&format!("settings ai {}", words(rest))),
        ["llm", "enable", ..] => to("settings ai on"),
        ["llm", "disable", ..] => to("settings ai off"),
        ["llm", ..] => to("settings ai"),
        ["config", ..] => to("settings"),
        ["connections" | "conn", "hide", rest @ ..] => to(&format!("suggestions remove {}", if rest.is_empty() { "'git add ...' 'git push'".into() } else { words(rest) })),
        ["connections" | "conn", "set", ..] => to("suggestions prefer 'git add ...' 'git push'"),
        _ => None,
    }
}

fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if args.first() == Some(&"train") {
        say!("There's nothing to run: foreshell learns by itself.");
        return;
    }
    if let ["import", ..] | ["connections" | "conn", "history" | "template", ..] = args[..] {
        say!("There's nothing to run: your history and common commands are always used.");
        return;
    }
    if let Some(new) = moved(&args) {
        say!("{}that's now  {}", c("33", "! "), c("1", &new));
        std::process::exit(2);
    }
    let home = Home::from_env();
    let done = match Cli::parse().cmd {
        Some(cmd) => run(&home, cmd),
        None => checkup(&home, None),
    };
    std::process::exit(done.or_else(|e| oops(&e.to_string())).unwrap_or(1));
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn commands_that_moved_lead_to_ones_that_exist() {
        for (old, new) in [
            ("status", "foreshell"),
            ("llm use ollama tiny", "foreshell settings ai ollama tiny"),
            ("llm test", "foreshell settings ai"),
            ("connections hide a b", "foreshell suggestions remove a b"),
        ] {
            assert_eq!(moved(&old.split(' ').collect::<Vec<_>>()).unwrap(), new);
            assert!(Cli::try_parse_from(new.split(' ')).is_ok(), "{new}");
            assert!(Cli::try_parse_from(["foreshell"].into_iter().chain(old.split(' '))).is_err(), "{old}");
        }
        for now in ["", "settings", "suggestions", "connections add a b", "forget status"] {
            assert!(moved(&now.split(' ').collect::<Vec<_>>()).is_none(), "{now}");
        }
    }

    #[test]
    fn every_way_to_ask_for_the_version_works() {
        for flag in ["-v", "-V", "--version"] {
            let e = Cli::try_parse_from(["foreshell", flag]).err().unwrap();
            assert_eq!(e.kind(), clap::error::ErrorKind::DisplayVersion, "{flag}");
        }
        assert!(matches!(Cli::try_parse_from(["foreshell", "version"]).unwrap().cmd, Some(Cmd::Version)));
    }

    #[test]
    fn the_help_has_what_people_need_and_no_more() {
        let shown: Vec<_> = Cli::command().get_subcommands().filter(|c| !c.is_hide_set()).map(|c| c.get_name().to_owned()).collect();
        assert_eq!(shown, ["install", "uninstall", "settings", "update", "version", "teach", "suggestions", "stats", "predict", "never", "forget", "report", "eval"]);
    }
}
