//! Command-specific rules for suggestions in the shell.
pub mod completion;
pub mod filesystem;
pub mod git;
mod make;
mod roles;
pub use roles::roles;
mod aws;
mod brew;
mod cargo;
mod claude;
mod codex;
mod docker;
mod github;
mod kill;
mod kubernetes;
mod scripts;
pub mod sessions;
mod ssh;
mod terraform;
mod tmux;
pub mod transfer;

use crate::sources::names::{List, Name};
use completion::{Input, Kind};
use std::path::Path;

fn tool(i: &Input, resource: Option<crate::sources::tools::Resource>) -> Vec<(List, Kind)> {
    if i.quoted() {
        return vec![];
    }
    match resource {
        Some(r) => vec![(
            List::Tool(r, i.cwd.to_owned(), i.program.into()),
            Kind::Plain,
        )],
        None if i.path_start() > 0 => i.path(false, false, &[]),
        None => vec![],
    }
}

/// What has to be true for a command from the history to be offered again.
pub struct Need {
    pub lists: Vec<List>,
    pub path: Option<String>,
    /// Gets the lists, and if there's something at the path. Not asked if a list couldn't be read.
    pub fits: Box<dyn Fn(&[Vec<Name>], bool) -> bool>,
}

/// Names in the history go stale: files are committed, branches deleted, processes gone.
pub fn still(cmd: &str, cwd: &Path) -> Vec<Need> {
    let program = cmd.split(' ').next().unwrap_or("");
    if !matches!(program, "git" | "kill" | "tmux") {
        return vec![];
    }
    let tokens = crate::shellparse::lex(cmd);
    let args: Vec<&str> = tokens.iter().skip(1).take_while(|t| !t.op).map(|t| t.value.as_str()).collect();
    match program {
        "git" => git::still(&args, cwd),
        "kill" => kill::still(&args, cwd),
        _ => tmux::still(&args, cwd),
    }
}

/// One of the names a tool has. An empty list may also mean that it couldn't say.
fn listed(resource: crate::sources::tools::Resource, cwd: &Path, tool: &str, is: impl Fn(&str) -> bool + 'static) -> Vec<Need> {
    vec![Need {
        lists: vec![List::Tool(resource, cwd.to_owned(), tool.into())],
        path: None,
        fits: Box::new(move |l, _| l[0].is_empty() || l[0].iter().any(|n| is(&n.text))),
    }]
}

type Handler = fn(&Input) -> Vec<(List, Kind)>;

fn handler(program: &str) -> Handler {
    match program {
        "mv" | "cp" | "ln" => transfer::complete,
        "docker" => |i| tool(i, docker::resource(i)),
        "kubectl" => |i| tool(i, kubernetes::resource(i)),
        "gh" => |i| tool(i, github::resource(i)),
        "brew" => |i| tool(i, brew::resource(i)),
        "cargo" => |i| tool(i, cargo::resource(i)),
        "tmux" => |i| tool(i, tmux::resource(i)),
        "aws" => |i| tool(i, aws::resource(i)),
        "terraform" | "tofu" => |i| tool(i, terraform::resource(i)),
        "kill" => |i| tool(i, kill::resource(i)),
        "git" => git::complete,
        "claude" => claude::complete,
        "codex" => codex::complete,
        "make" | "gmake" => make::complete,
        "ssh" | "sftp" | "mosh" | "ssh-copy-id" | "scp" | "rsync" => ssh::complete,
        "npm" | "pnpm" | "yarn" | "bun" => scripts::complete,
        _ => filesystem::complete,
    }
}

/// Most handlers augment history with names. A handler owning an argument may
/// supply the entire ordered list. None from the source falls back to history.
pub struct Override<'a> {
    pub key: (String, String),
    pub source: &'static str,
    pub resolve: Box<dyn Fn(Option<&str>) -> Option<Vec<String>> + 'a>,
}

pub fn override_for<'a>(typed: &'a str, cwd: &str) -> Option<Override<'a>> {
    if typed.starts_with(' ') || typed.contains('\n') {
        return None;
    }
    let slot = sessions::slot(typed, cwd)?;
    Some(Override {
        key: (slot.query.tool.clone(), slot.query.cwd.clone()),
        source: "session",
        resolve: Box::new(move |pinned| slot.resolve(pinned)),
    })
}
