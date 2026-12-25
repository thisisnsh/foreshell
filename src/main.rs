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
use links::{Links, Problem};
use serde_json::{json, Value};
use std::error::Error;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use store::{Event, Store};

type Done = Result<i32, Box<dyn Error>>;

impl Error for Problem {}

#[derive(Parser)]
#[command(name = "foreshell", version, about = "AI next-command suggestions for zsh and bash", arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(ValueEnum, Clone, Copy, PartialEq)]
enum Shells {
    Zsh,
    Bash,
    All,
}

#[derive(ValueEnum, Clone, Copy)]
enum LlmDo {
    Status,
    Use,
    Test,
    Enable,
    Disable,
}

#[derive(ValueEnum, Clone, Copy)]
enum LinkDo {
    List,
    Add,
    Set,
    Hide,
    /// Remove one, by its id or both commands, or everything after a command
    Remove,
    Export,
    Import,
    /// Make connections from the template and your history
    History,
    /// Make them from the template only
    Template,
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
        #[arg(long)]
        no_train: bool,
    },
    /// Remove foreshell from your shell, and with --purge delete all its data
    Uninstall {
        #[arg(long)]
        purge: bool,
    },
    /// Check your shell, the AI model and the rest, with what to do about each
    Check {
        #[arg(long)]
        shell: Option<Shells>,
    },
    /// See and change settings
    Settings { name: Option<String>, value: Option<String> },
    /// See, add and change "after X, suggest Y"
    #[command(visible_alias = "conn")]
    Connections {
        action: Option<LinkDo>,
        args: Vec<String>,
        /// How likely it is in percent. The others share the rest, and 0 is never
        #[arg(long)]
        score: Option<i64>,
        #[arg(long)]
        when: Option<String>,
        #[arg(long)]
        then: Option<String>,
        #[arg(short, default_value_t = 25)]
        n: usize,
    },
    /// Choose the AI model: Apple's, Ollama, any server or program
    Llm {
        action: LlmDo,
        args: Vec<String>,
        #[arg(long)]
        model: Option<String>,
        /// Environment variable that holds the server's API key
        #[arg(long, value_name = "VAR")]
        key_env: Option<String>,
        /// Allow a server that isn't on this computer
        #[arg(long)]
        allow_remote: bool,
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
    /// Read your shell history again
    Import {
        /// Read this history file, instead of your shell's
        #[arg(long)]
        file: Option<PathBuf>,
    },
    /// Learn the ranking again from your history
    Train {
        #[arg(long, default_value_t = 2)]
        epochs: u32,
    },
    /// Measure how often it's right, on your own recent history
    Eval {
        #[arg(long, default_value_t = 0.2)]
        holdout: f64,
    },
    /// Show what's running and where things are
    Status,
    /// Start the background process
    Start {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Stop the background process
    Stop {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Stop and start it
    Restart {
        #[arg(short, long)]
        quiet: bool,
    },
    /// Get or set any setting, like: foreshell config llm.timeout 10
    Config { key: Option<String>, value: Option<String> },
    /// Print the shell plugin, for setups that use eval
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

fn install(home: &Home, shell: Option<Shells>, yes: bool, import: bool, mut history: Option<bool>, ask_anyway: bool, learn: bool) -> Done {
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
        if learn {
            know::rank(home, &store, 2)?;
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
        say!("  {mark}  {:<10}{}", r.name, r.text);
        for (text, cmd) in &r.steps {
            let gap = if text.is_empty() || cmd.is_empty() { "" } else { "  " };
            say!("{:15}{}{gap}{}", "", c("2", text), if cmd.is_empty() { String::new() } else { c("1", cmd) });
        }
    }
    say!();
    if bad {
        return Ok(1);
    }
    for line in check::lesson(shell.unwrap_or("zsh"), &Cfg::of(&home.load()).dismiss, &c) {
        say!("  {line}");
    }
    say!();
    if util::env("FORESHELL_BIN").is_none() {
        say!("  {}", c("1", "Open a new tab to start"));
    }
    say!("  {}{} settings\n", c("2", "Change anything  "), check::me(home));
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
/// Returns a line about each file that was read.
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

fn learn(home: &Home, file: Option<&Path>) -> Done {
    if tty() {
        out(&c("2", "Learning from your history..."));
    }
    let found = paused(home, || know::learn(home, file));
    if tty() {
        out("\r\x1b[K");
    }
    let found = found?;
    for f in &found {
        let skipped = c("2", &format!("({} skipped: secrets, multi-line, private)", f.skipped));
        step(&format!("learned from {} commands in {} {skipped}", util::commas(f.commands as i64), setup::tilde(&f.path)));
    }
    if found.is_empty() {
        say!("no shell history found");
    }
    Ok(0)
}

fn use_history(home: &Home, yes: bool) -> Done {
    paused(home, || know::use_history(home, yes))?;
    if yes {
        step("connections are made from the template and your history");
        say!("{}", c("2", "  Only the template:  foreshell connections template"));
    } else {
        step("connections are back to the template, and learn from what you do from now on");
        say!("{}", c("2", "  Your history still completes what you type. Add it again:  foreshell connections history"));
    }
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

fn status(home: &Home) -> Done {
    let (store, mine) = (Store::open(&home.db())?, Links::open(&home.links()));
    say!("daemon       {}", daemon::pid(home).map_or_else(|| c("31", "stopped"), |p| c("32", &format!("running (pid {p})"))));
    say!("data         {}", home.dir().display());
    say!("history      {} imported + {} recorded live", store.count(Some("import"))?, store.count(Some("live"))?);
    say!("ranking      {}", if home.weights().exists() { "learned from you" } else { "not trained yet" });
    say!("ai model     {}", providers::status(home, &Cfg::of(&home.load()).llm));
    say!("connections  {} of yours{}", mine.items.len(), mine.error.map_or(String::new(), |e| format!("  ({e})")));
    let hooks: Vec<_> = ["zsh", "bash"].iter().flat_map(|s| setup::rc_files(s)).filter(|f| setup::is_hooked(f)).map(|f| setup::tilde(&f)).collect();
    say!("set up in    {}", if hooks.is_empty() { "no shell yet (run foreshell install)".into() } else { hooks.join(", ") });
    Ok(0)
}

// ------------------------------------------------------------------ changing
fn connections(home: &Home, action: LinkDo, args: &[String], score: Option<i64>, when: Option<String>, then: Option<String>, n: usize) -> Done {
    let mut mine = Links::open(&home.links());
    let pair = |usage: &str| match args {
        [a, b] => Ok((json!(a), json!(b))),
        _ => Err(Problem(format!("Usage: foreshell connections {usage}"))),
    };
    let id = |what: &str| match args {
        [a] if a.parse::<i64>().is_ok() => Ok(a.parse::<i64>().unwrap()),
        _ => Err(Problem(format!("Usage: foreshell connections {what} ID"))),
    };
    match action {
        LinkDo::Add => {
            let (a, b) = pair("add 'mkdir {a}' 'cd {a}' --score 90")?;
            let x = mine.put(&a, &b, &json!(score.unwrap_or(links::DEFAULT_SCORE)), None)?;
            step(&format!("saved {}:  {}  →  {}  (score {})", x.id, x.when, x.then, x.score));
        }
        LinkDo::Hide => {
            let (a, b) = pair("hide 'git add ...' 'git push'")?;
            let x = mine.put(&a, &b, &json!(0), None)?;
            step(&format!("never suggesting after  {}  :  {}", x.when, x.then));
        }
        LinkDo::Remove => {
            let (when, then) = match args {
                [a] if a.parse::<i64>().is_ok() => {
                    let x = &mine.items[mine.index(id("remove")?)?];
                    (x.when.clone(), x.then.clone())
                }
                [a] => (a.trim().to_owned(), String::new()),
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
            say!("{}", c("2", "  It can be learned again if you keep running it. To never see it:  foreshell connections hide"));
        }
        LinkDo::Set => {
            let id = id("set")?;
            let x = mine.items[mine.index(id)?].clone();
            let x = mine.put(&json!(when.unwrap_or(x.when)), &json!(then.unwrap_or(x.then)), &json!(score.unwrap_or(x.score)), Some(id))?;
            step(&format!("saved {}:  {}  →  {}  (score {})", x.id, x.when, x.then, x.score));
        }
        LinkDo::History => return use_history(home, true),
        LinkDo::Template => return use_history(home, false),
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

fn change_settings(home: &Home, name: Option<String>, value: Option<String>) -> Done {
    let mut cfg = home.load();
    let Some(name) = name else {
        let mut group = "";
        for s in &settings::SETTINGS {
            if s.group != group {
                group = s.group;
                say!("\n{}", c("1", group));
            }
            say!("  {:<12}{}  {}", s.name, c("36", &format!("{:<8}", settings::show(&cfg, s))), s.label);
        }
        say!("\n{}foreshell settings list always\n", c("2", "Change one:  "));
        return Ok(0);
    };
    match value {
        None => say!("{}", settings::show(&cfg, settings::by_name(&name)?)),
        Some(v) => {
            let s = settings::put(&mut cfg, &json!(name), &json!(v))?;
            apply(home, &cfg)?;
            step(&format!("{} is {}", s.name, settings::show(&cfg, s)));
        }
    }
    Ok(0)
}

fn change_config(home: &Home, key: Option<String>, value: Option<String>) -> Done {
    let mut cfg = home.load();
    match (key, value) {
        (None, _) => say!("{}", pretty(&cfg)),
        (Some(k), None) => say!("{}", config::get(&cfg, &k)),
        (Some(k), Some(v)) => {
            config::set(&mut cfg, &k, serde_json::from_str(&v).unwrap_or(json!(v)));
            apply(home, &cfg)?;
        }
    }
    Ok(0)
}

/// Ask the model one question and show the answer.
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
        Err(e) => oops(&e.0).is_err(),
    }
}

fn llm(home: &Home, action: LlmDo, args: &[String], model: Option<&str>, key_env: Option<&str>, allow_remote: bool) -> Done {
    let mut cfg = home.load();
    match action {
        LlmDo::Status => {
            say!("{}\n{}", providers::status(home, &Llm::of(&cfg["llm"])), pretty(&cfg["llm"]));
            return Ok(0);
        }
        LlmDo::Test => return Ok(!try_llm(home, &Llm::of(&cfg["llm"])) as i32),
        LlmDo::Disable => cfg["llm"]["enabled"] = json!(false),
        LlmDo::Enable => {
            cfg["llm"]["enabled"] = json!(true);
            if let Some(m) = model {
                cfg["llm"]["model"] = json!(m);
            }
            if !try_llm(home, &Llm::of(&cfg["llm"])) {
                return Ok(1);
            }
        }
        LlmDo::Use => {
            if args.len() > 2 {
                return oops("too many words. Put the program in quotes.");
            }
            let what = args.first().map_or("", String::as_str);
            cfg["llm"] = providers::choose(&cfg["llm"], what, args.get(1).map(String::as_str), model, key_env)?;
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
        }
    }
    apply(home, &cfg)?;
    let on = format!("on: {}", providers::describe(&Llm::of(&cfg["llm"])));
    step(&format!("AI model {}", if matches!(action, LlmDo::Disable) { "off" } else { &on }));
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
        Cmd::Install { shell, yes, history, no_import, ask, no_train } => install(home, shell, yes, !no_import, history.then_some(true), ask, !no_train),
        Cmd::Uninstall { purge } => uninstall(home, purge),
        Cmd::Check { shell } => checkup(home, shell.map(shell_name)),
        Cmd::Settings { name: None, .. } if menus() => menu(home, menu::Tab::Settings),
        Cmd::Connections { action: None, .. } if menus() => menu(home, menu::Tab::Connections),
        Cmd::Settings { name, value } => change_settings(home, name, value),
        Cmd::Connections { action, args, score, when, then, n } => connections(home, action.unwrap_or(LinkDo::List), &args, score, when, then, n),
        Cmd::Llm { action, args, model, key_env, allow_remote } => llm(home, action, &args, model.as_deref(), key_env.as_deref(), allow_remote),
        Cmd::Stats { n, json } => show_stats(home, n, json),
        Cmd::Predict { buffer, after, cwd, k } => {
            let cwd = cwd.or_else(|| std::env::current_dir().ok().map(|d| d.to_string_lossy().into_owned()));
            predict(home, json!({"buffer": buffer, "cwd": cwd, "k": k, "history": after}))
        }
        Cmd::Forget { text } => forget(home, &text),
        Cmd::Import { file } => learn(home, file.as_deref()),
        Cmd::Train { epochs } => {
            let t = std::time::Instant::now();
            let store = Store::open(&home.db())?;
            let learned = paused(home, || know::rank(home, &store, epochs));
            match learned? {
                None => say!("nothing to learn from yet"),
                Some((n, updates)) => {
                    let (n, updates) = (util::commas(n as i64), util::commas(updates as i64));
                    step(&format!("learned from {n} commands: {updates} updates in {:.1}s", t.elapsed().as_secs_f64()));
                }
            }
            Ok(0)
        }
        Cmd::Eval { holdout } => eval(home, holdout),
        Cmd::Status => status(home),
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
        Cmd::Config { key, value } => change_config(home, key, value),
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

fn main() {
    let cmd = Cli::parse().cmd;
    let code = run(&Home::from_env(), cmd).or_else(|e| oops(&e.to_string())).unwrap_or(1);
    std::process::exit(code);
}
