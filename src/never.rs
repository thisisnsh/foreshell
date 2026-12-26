//! Local exclusions use the same patterns as the left side of a taught rule.
use crate::{daemon, Done, Home};
use serde_json::json;
use std::io::{self, IsTerminal, Write};

pub fn load(home: &Home) -> Vec<String> {
    serde_json::from_value(home.load()["never"].take()).unwrap_or_default()
}

fn list(rules: &[String]) {
    if rules.is_empty() {
        println!("No hidden suggestions.");
    }
    for (i, rule) in rules.iter().enumerate() {
        println!("{}  {}", i + 1, rule);
    }
}

pub fn run(home: &Home, args: &[String]) -> Done {
    let interactive = args.is_empty() && io::stdin().is_terminal();
    let mut rules = load(home);
    loop {
        let input;
        let action = if interactive {
            list(&rules);
            print!("Enter a pattern to hide, remove NUMBER, or press Return to exit > ");
            io::stdout().flush()?;
            let mut line = String::new();
            io::stdin().read_line(&mut line)?;
            let line = line.trim();
            if line.is_empty() {
                return Ok(0);
            }
            input = match line.strip_prefix("remove ") {
                Some(id) => vec!["remove".into(), id.trim().into()],
                None => vec![line.to_owned()],
            };
            &input
        } else {
            args
        };
        match action {
            [] => {
                list(&rules);
                return Ok(0);
            }
            [cmd] if cmd == "list" => {
                list(&rules);
                return Ok(0);
            }
            [cmd, id] if cmd == "remove" => {
                let index = id.parse::<usize>().ok().filter(|n| (1..=rules.len()).contains(n))
                    .ok_or("Choose a number from foreshell never list")?;
                rules.remove(index - 1);
            }
            [pattern] => {
                let pattern = pattern.trim();
                if pattern.is_empty() || pattern.chars().any(char::is_control) {
                    return Err("Enter a single command pattern".into());
                }
                if crate::store::is_sensitive(pattern) {
                    return Err("That looks like a secret. Use a pattern without its value.".into());
                }
                if !rules.iter().any(|r| r == pattern) {
                    rules.push(pattern.to_owned());
                }
            }
            _ => return Err("Use foreshell never 'rm ...', never list or never remove NUMBER".into()),
        }
        let mut cfg = home.load();
        cfg["never"] = json!(rules);
        home.save(&cfg)?;
        if daemon::pid(home).is_some()
            && daemon::query(home, &json!({"reload_never":true}), 2.0) != Some(json!(true))
        {
            daemon::restart(home);
        }
        if !interactive {
            list(&rules);
            return Ok(0);
        }
    }
}
