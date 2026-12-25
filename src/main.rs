//! foreshell: AI next-command suggestions for zsh and bash. This file is the command line.
mod check;
mod config;
mod daemon;
mod engine;
mod follow;
mod know;
mod links;
mod menu;
mod model;
mod msggen;
mod providers;
mod settings;
mod setup;
mod shellparse;
mod starters;
mod stats;
mod store;
#[cfg(test)]
mod testing;
mod train;
mod util;

use check::Level;
use clap::{Parser, Subcommand, ValueEnum};
use config::{Cfg, Home, Llm};
use indexmap::IndexMap;
use know::Found;
use links::{Links, Problem};
use serde_json::{json, Value};
use std::error::Error;
use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use store::{Event, Store};

type Done = Result<i32, Box<dyn Error>>;

impl Error for Problem {}

#[derive(Parser)]
#[command(name = "foreshell", version, about = "AI next-command suggestions for zsh and bash.\nWithout a command: what works, how to fix the rest, and how to use it")]
struct Cli {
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
    /// Add one, or change its score: add 'mkdir {a}' 'cd {a}' --score 90
    Add,
    /// Remove one, by its id or both commands, or everything after a command
    Remove,
    Export,
    Import,
}

#[derive(Subcommand)]
enum Cmd {
    /// Set up your shell and start
    Install {
        #[arg(long)]
        shell: Option<Shells>,
        /// Don't ask before changing startup files
        #[arg(short, long)]
        yes: bool,
        /// Use your shell history for connections too
        #[arg(long)]
        history: bool,
        /// Don't read your shell history at all
        #[arg(long)]
        no_import: bool,
        /// Ask about the history, even with --yes, if there's someone to ask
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
    /// See and change everything, including the history and the AI model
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
    /// See, add and change "after X, suggest Y"
    #[command(alias = "conn")]
    Connections {
        action: Option<LinkDo>,
        args: Vec<String>,
        /// How likely it is in percent. The others share the rest, and 0 is never
        #[arg(long)]
        score: Option<i64>,
        #[arg(short, default_value_t = 25)]
        n: usize,
    },
    /// Whether foreshell helps, and what to improve
    Stats {
        /// How many rows to show in each list
        #[arg(short, default_value_t = 5)]
        n: usize,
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
    /// Delete every recorded command that contains TEXT
    Forget { text: String },
    /// Measure how often it's right, on your own recent history. For working on foreshell
    #[command(hide = true)]
    Eval {
        #[arg(long, default_value_t = 0.2)]
        holdout: f64,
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

fn install(home: &Home, shell: Option<Shells>, yes: bool, import: bool, mut history: Option<bool>, ask_anyway: bool) -> Done {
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
    // Whoever has used foreshell before has chosen already.
    let new = Store::open(&home.db()).and_then(|s| Ok(s.count(None)? == 0 && s.since_mark()?.is_none()))?;
    if new && history.is_none() && import {
        history = ask_about_history(yes, ask_anyway);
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
        if new || history.is_some() {
            store.set_since(if history == Some(true) { 0.0 } else { util::now() })?;
        }
        know::rank(home, &store)?;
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

/// Your shell history always completes what you type. Should it shape connections as well?
fn ask_about_history(yes: bool, anyway: bool) -> Option<bool> {
    let mut keys: Box<dyn std::io::Read> = match std::fs::File::open("/dev/tty") {
        _ if !tty() => return None,
        Ok(t) if anyway => Box::new(t), // `curl | sh` has something else on stdin
        _ if !yes && std::io::stdin().is_terminal() => Box::new(std::io::stdin()),
        _ => return None,
    };
    say!("\n  Connections suggest what usually comes next, like  {}  after  {}.", c("1", "git commit"), c("1", "git add"));
    say!("  They start from a template of common ones, and learn from every command you run.");
    out("  Use your shell history for them too? You can change this later. [y/N] ");
    let (mut line, mut b) = (String::new(), [0]);
    while keys.read(&mut b).is_ok_and(|n| n == 1) && b[0] != b'\n' {
        line.push(b[0] as char);
    }
    Some(["y", "yes"].contains(&line.trim().to_lowercase().as_str()))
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
        ("connections", "what is suggested after each command"),
        ("predict", "what it would suggest, and why"),
        ("stats", "whether it helps, and what to improve"),
        ("forget TEXT", "delete recorded commands with that text"),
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
        step(&format!("deleted {}: history, settings and connections", setup::tilde(home.dir())));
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

// ------------------------------------------------------------------ learning
/// The background process has to be stopped while this changes what it knows.
fn paused<T>(home: &Home, work: impl FnOnce() -> T) -> T {
    let running = daemon::pid(home).is_some();
    daemon::stop(home);
    let done = work();
    if running {
        daemon::restart(home); // another tab may have started it meanwhile, with the old data
    }
    done
}

fn use_history(home: &Home, yes: bool) -> Done {
    if yes && tty() {
        out(&c("2", "Learning from your history..."));
    }
    let found = paused(home, || know::use_history(home, yes));
    if yes && tty() {
        out("\r\x1b[K");
    }
    for Found { path, commands, skipped } in found? {
        let skipped = c("2", &format!("({skipped} skipped: secrets, multi-line, private)"));
        step(&format!("read {} commands in {} {skipped}", util::commas(commands as i64), setup::tilde(&path)));
    }
    step(&format!("history is {}", settings::on_off(yes)));
    say!("{}", c("2", if yes {
        "  Connections are made from the template and your history"
    } else {
        "  Connections are back to the template, and learn from what you do from now on. Your history still completes what you type"
    }));
    Ok(0)
}

fn replay(home: &Home, events: &[Event], holdout: f64) -> IndexMap<String, f64> {
    let follow = engine::connections(home, &Cfg::of(&home.load()), &Links::open(&home.templates().with_extension("none")), &[], 0.0, &Default::default());
    train::evaluate(events, holdout, follow)
}

fn eval(home: &Home, holdout: f64) -> Done {
    let events = Store::open(&home.db())?.all()?;
    if events.len() < 50 {
        return oops("this needs at least 50 commands of history");
    }
    if !(0.01..=0.9).contains(&holdout) {
        return oops("--holdout is a share from 0.01 to 0.9");
    }
    step(&format!("replaying {} commands, scoring the newest {:.0}% as unseen", util::commas(events.len() as i64), holdout * 100.0));
    for (k, v) in replay(home, &events, holdout) {
        let v = if k.ends_with('%') { format!("{v:.1}") } else { v.to_string() };
        say!("  {k:<50} {v:>6}");
    }
    Ok(0)
}

// ------------------------------------------------------------------- looking
fn predict(home: &Home, q: Value) -> Done {
    let res = match daemon::query(home, &q, 3.0) {
        Some(r) => r,
        None => engine::Engine::open(home.clone(), Cfg::of(&home.load()), false)?.query(&q),
    };
    let text = |v: &Value| v.as_str().unwrap_or("").to_owned();
    let hist: Vec<String> = res["history"].as_array().into_iter().flatten().map(text).collect();
    if !hist.is_empty() {
        say!("{}", c("2", &format!("after: {}", hist[hist.len().saturating_sub(3)..].join("  ⏎  "))));
    }
    for (i, x) in res["candidates"].as_array().into_iter().flatten().enumerate() {
        let why: Vec<_> = x["why"].as_array().into_iter().flatten().map(|w| format!("{} {:+.2}", text(&w[0]), w[1].as_f64().unwrap_or(0.0))).collect();
        say!("{}. {}  {}", i + 1, c("1", &text(&x["cmd"])), c("2", &match x["share"].as_i64() {
            Some(s) => format!("[connection] {s}%"),
            None => format!("[{}] {}", text(&x["source"]), why.join(", ")),
        }));
    }
    Ok(0)
}

fn show_stats(home: &Home, top: usize, raw: bool) -> Done {
    let store = Store::open(&home.db())?;
    let events = store.all()?;
    let mut d = stats::compute(&events, &store.usage()?, util::now(), top);
    // Only the newest, so that it takes about a second however long the history is.
    let newest = &events[events.len().saturating_sub(5000)..];
    let best = || {
        let r = replay(home, newest, 0.2);
        json!({"commands": r["commands scored"], "saved_pct": r["typing saved, %"], "plain_pct": r["typing saved by plain history completion, %"]})
    };
    let enough = newest.len() >= 50;
    if raw {
        d["best_case"] = if enough { best() } else { Value::Null };
        say!("{}", pretty(&d));
        return Ok(0);
    }
    let int = |v: &Value| v.as_i64().unwrap_or(0);
    let num = |v: &Value| util::commas(int(v));
    let pct = |v: &Value| format!("{:.1}%", v.as_f64().unwrap_or(0.0));
    let text = |v: &Value, n: usize| util::head(v.as_str().unwrap_or(""), n).to_owned();
    let rows = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let line = |label: &str, value: &str, more: &str| say!("  {label:<24}{value:>6}  {}", c("2", more));
    let h = &d["help"];
    say!("{}", c("1", "Is foreshell helping?"));
    if int(&h["commands"]) > 0 {
        say!("  {:<24}{}  {}", "typing saved", c("1;32", &format!("{:>6}", pct(&h["saved_pct"]))),
            c("2", &format!("{} of {} characters since {}", num(&h["chars_saved"]), num(&h["chars_total"]), text(&h["since"], 10))));
        if !h["saved_pct_week"].is_null() && !h["saved_pct_week_before"].is_null() {
            line("  last 7 days", &pct(&h["saved_pct_week"]), &format!("{} in the 7 days before", pct(&h["saved_pct_week_before"])));
        }
        line("suggestions used", &pct(&h["accepted_pct"]), &format!("{} of {} commands", num(&h["accepted"]), num(&h["commands"])));
        if int(&h["offered"]) > 0 {
            line("first one was right", &pct(&h["offered_right_pct"]), &format!("{} of {} commands you typed", num(&h["offered_right"]), num(&h["offered"])));
        }
        if int(&h["right_but_typed"]) > 0 {
            line("  but you typed it", &num(&h["right_but_typed"]), &format!("of those {}", num(&h["offered_right"])));
        }
        if int(&h["dismissed"]) > 0 {
            line("dismissed", &num(&h["dismissed"]), &format!("most often  {}", text(&h["most_dismissed"][0][0], 60)));
        }
    } else {
        say!("{}", c("2", "  Nothing measured yet. Use a new terminal tab for a while, then look again."));
    }
    if enough {
        let b = best();
        say!("\n{}", c("1", "Best case, if you took every right suggestion"));
        line("foreshell", &pct(&b["saved_pct"]), &format!("typing saved, replaying your newest {} commands", util::commas(b["commands"].as_f64().unwrap_or(0.0) as i64)));
        line("plain history completion", &pct(&b["plain_pct"]), "completing with the newest command that matches");
    }
    let missed = rows(&h["missed"]);
    if !missed.is_empty() {
        say!("\n{}", c("1", "Typed in full, because the first suggestion wasn't it"));
    }
    for r in &missed {
        say!("  {:>5}×  {}", int(&r[1]), text(&r[0], 80));
        let (cmd, prev) = (r[0].as_str().unwrap_or(""), r[2].as_str().unwrap_or(""));
        // Braces and dots mean something else in a connection.
        if !prev.is_empty() && ![cmd, prev].iter().any(|x| x.contains(['{', '}']) || x.contains(links::ANY)) {
            say!("          {}", c("2", &format!("foreshell connections add {} {}", util::quote(prev), util::quote(cmd))));
        }
    }
    let failing = rows(&d["failing"]);
    if !failing.is_empty() {
        say!("\n{}", c("1", "Keeps failing"));
    }
    let user = util::home_dir().to_string_lossy().into_owned();
    for r in &failing {
        let dir = r[3].as_str().unwrap_or("");
        let dir = match dir.strip_prefix(&user) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
            _ => dir.to_owned(),
        };
        say!("  {:>2} of {:<3} {}  {}", int(&r[1]), int(&r[2]), text(&r[0], 60), c("2", &format!("in {dir}")));
    }
    let used = rows(&d["top_commands"]);
    if !used.is_empty() {
        say!("\n{}  {}", c("1", "Most used"), c("2", &format!("of {} commands since {}", num(&d["commands"]), text(&d["since"], 10))));
    }
    for r in &used {
        let saved = if int(&r[2]) > 0 { format!("{} characters saved", num(&r[2])) } else { String::new() };
        say!("  {:>5}×  {}  {}", num(&r[1]), text(&r[0], 60), c("2", &saved));
    }
    Ok(0)
}

// ------------------------------------------------------------------ changing
fn connections(home: &Home, action: LinkDo, args: &[String], score: Option<i64>, n: usize) -> Done {
    let mut mine = Links::open(&home.links());
    match action {
        LinkDo::Add => {
            let [a, b] = args else { return Err("Usage: foreshell connections add 'mkdir {a}' 'cd {a}' --score 90   (0 is never)".into()) };
            let x = mine.put(&json!(a), &json!(b), &json!(score.unwrap_or(links::DEFAULT_SCORE)), None)?;
            step(&match x.score {
                0 => format!("never suggesting after  {}  :  {}", x.when, x.then),
                n => format!("saved {}:  {}  →  {}  (score {n})", x.id, x.when, x.then),
            });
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
                _ => return Err("Usage: foreshell connections remove 'git add ...' 'git push'   (or just the first, for all that follows it)".into()),
            };
            // A name that's spelled another way would remove nothing.
            let has = |g: &Value| {
                let same = |v: &Value, s: &str| v.as_str() == Some(s);
                let any = g["options"].as_array().into_iter().flatten().any(|o| same(&o["then"], &then) && (same(&o["when"], &when) || same(&g["when"], &when)));
                any || (then.is_empty() && same(&g["when"], &when))
            };
            if !know::connections(home)?.table().iter().any(has) {
                return Err("There is no such connection. Copy it as it's written in: foreshell connections list -n 1000".into());
            }
            mine.remove(&when, &then)?;
            step(&format!("removed  {when}  →  {}", if then.is_empty() { "everything after it" } else { &then }));
            say!("{}", c("2", "  It can be learned again if you keep running it. To never see it, add it with --score 0"));
        }
        LinkDo::Export => match args {
            [] => say!("{}", pretty(&know::export(home)?)),
            [f] => {
                let (yours, learned) = know::export_to(home, &know::expand(f))?;
                step(&format!("exported {yours} of your own connections and {learned} learned ones to {f}"));
                say!("{}", c("2", "  They're made from commands you ran, so look through them before you share the file."));
            }
            _ => return Err("Usage: foreshell connections export FILE".into()),
        },
        LinkDo::Import => {
            let [f] = args else { return Err("Usage: foreshell connections import FILE".into()) };
            let got = know::import(home, &know::expand(f))?;
            step(&got.words());
            for (when, then, score) in &got.yours {
                say!("  {}  →  {}  (score {score})", when, then);
            }
            refresh(home);
        }
        LinkDo::List => {
            if let Some(e) = &mine.error {
                say!("{}", c("31", e));
            }
            daemon::start(home);
            let asked = daemon::query(home, &json!({"connections": true}), 10.0).and_then(|r| r["connections"].as_array().cloned());
            let groups = match asked {
                Some(g) => g,
                None => know::connections(home)?.table(),
            };
            for g in groups.iter().take(n) {
                say!("\n{}  {}", c("2", "after"), c("1", g["when"].as_str().unwrap_or("")));
                for o in g["options"].as_array().into_iter().flatten() {
                    let (top, score) = (o["first"] == true, o["score"].as_i64().unwrap_or(0));
                    let bar = format!("{:<10}", "█".repeat((score as f64 / 10.0).round() as usize));
                    let tag = match o["kind"].as_str() {
                        Some("yours") => format!("yours, id {}", o["id"]),
                        Some("starter") => "template".into(),
                        _ => "learned".into(),
                    };
                    let mark = if top { c("32", "›") } else { " ".into() };
                    say!("  {mark} {score:>3}% {}  {}  {}", c(if top { "32" } else { "34" }, &bar), o["then"].as_str().unwrap_or(""), c("2", &tag));
                }
            }
            say!("\n{}{}", c("2", "Made from  "), if know::uses_history(home) { "the template and your history" } else { "the template" });
            say!("{}foreshell connections", c("2", "Change them  "));
        }
    }
    Ok(0)
}

/// The setting that decides whether connections learn from the shell's history too.
const HISTORY: &str = "Connections use your history";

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
    line("history", settings::on_off(know::uses_history(home)), HISTORY);
    line("ai", providers::name(&ai), "The AI model");
    for s in group(true).filter(|_| ai.enabled) {
        line(s.name, &settings::show(&cfg, s), s.label);
    }
    say!("\n{}foreshell settings list always", c("2", "Change one:  "));
}

fn change_settings(home: &Home, name: &str, value: &[String]) -> Done {
    let mut cfg = home.load();
    match (name, value) {
        ("history", []) => say!("{}", settings::on_off(know::uses_history(home))),
        ("history", [v]) => return use_history(home, settings::switch(name, v)?),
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
    step(&format!("trying {}", providers::describe(lc)));
    match providers::try_out(home, lc) {
        Ok((answer, took)) => {
            say!("{}", c("2", &format!("  'tar ' → {} in {} ms", answer.as_ref().map_or("nothing".into(), |a| format!("'{a}'")), took.as_millis())));
            if answer.is_none() {
                say!("{}", c("33", "  It answered, but not with a command that continues 'tar '. It may not suit this."));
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
        ["on"] => cfg["llm"]["enabled"] = json!(true), // what it was before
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
        say!("  still in your connection {0}:  {1}  →  {2}   (foreshell connections remove {0})", x.id, x.when, x.then);
    }
    say!("{}", c("2", "  Your shell's own history file is separate and wasn't changed."));
    refresh(home);
    Ok(0)
}

/// Menus need a real terminal. Anything else, like a pipe, gets plain text.
fn menus() -> bool {
    tty() && std::io::stdin().is_terminal() && util::env("TERM").is_some_and(|t| t != "dumb")
}

fn menu(home: &Home, tab: menu::Tab) -> Done {
    daemon::start(home);
    let (a, b, d) = (home.clone(), home.clone(), home.clone());
    menu::run(menu::App::new(home.clone(), tab, Box::new(move |q| daemon::query(&a, q, 10.0)), Box::new(move || daemon::restart(&b)), Box::new(move || daemon::stop(&d)))?)?;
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
        Cmd::Install { shell, yes, history, no_import, ask } => install(home, shell, yes, !no_import, history.then_some(true), ask),
        Cmd::Uninstall { purge } => uninstall(home, purge),
        Cmd::Check { shell } => checkup(home, shell.map(shell_name)),
        Cmd::Settings { name: None, .. } if menus() => menu(home, menu::Tab::Settings),
        Cmd::Connections { action: None, .. } if menus() => menu(home, menu::Tab::Connections),
        Cmd::Settings { name: None, .. } => {
            show_settings(home);
            Ok(0)
        }
        Cmd::Settings { name: Some(name), value, model, key_env, allow_remote } => match name.as_str() {
            "ai" => choose_ai(home, &value, model.as_deref(), key_env.as_deref(), allow_remote),
            _ if model.is_some() || key_env.is_some() || allow_remote => oops("--model, --key-env and --allow-remote are for:  foreshell settings ai"),
            _ => change_settings(home, &name, &value),
        },
        Cmd::Connections { action, args, score, n } => connections(home, action.unwrap_or(LinkDo::List), &args, score, n),
        Cmd::Stats { n, json } => show_stats(home, n, json),
        Cmd::Predict { buffer, after, cwd, k } => {
            let cwd = cwd.or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()));
            predict(home, json!({"buffer": buffer, "cwd": cwd, "k": k, "history": after}))
        }
        Cmd::Forget { text } => forget(home, &text),
        Cmd::Eval { holdout } => eval(home, holdout),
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
        ["import", ..] => to("settings history on"),
        ["config", ..] => to("settings"),
        ["connections" | "conn", "history", ..] => to("settings history on"),
        ["connections" | "conn", "template", ..] => to("settings history off"),
        ["connections" | "conn", "hide", rest @ ..] => to(&format!("connections add {} --score 0", if rest.is_empty() { "'git add ...' 'git push'".into() } else { words(rest) })),
        ["connections" | "conn", "set", ..] => to("connections add 'git add ...' 'git push' --score 40"),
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
            ("connections hide a b", "foreshell connections add a b --score 0"),
            ("conn template", "foreshell settings history off"),
            ("import --file x", "foreshell settings history on"),
        ] {
            assert_eq!(moved(&old.split(' ').collect::<Vec<_>>()).unwrap(), new);
            assert!(Cli::try_parse_from(new.split(' ')).is_ok(), "{new}");
            assert!(Cli::try_parse_from(["foreshell"].into_iter().chain(old.split(' '))).is_err(), "{old}");
        }
        for now in ["", "settings", "connections", "connections add a b", "forget status"] {
            assert!(moved(&now.split(' ').collect::<Vec<_>>()).is_none(), "{now}");
        }
    }

    #[test]
    fn the_help_has_what_people_need_and_no_more() {
        let shown: Vec<_> = Cli::command().get_subcommands().filter(|c| !c.is_hide_set()).map(|c| c.get_name().to_owned()).collect();
        assert_eq!(shown, ["install", "uninstall", "settings", "connections", "stats", "predict", "forget"]);
    }
}
