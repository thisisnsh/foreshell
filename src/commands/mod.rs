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

use crate::sources::names::List;
use completion::{Input, Kind};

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
