//! Command-specific rules for suggestions in the shell.
pub mod completion;
pub mod filesystem;
pub mod git;
mod make;
mod roles;
pub use roles::roles;
mod scripts;
pub mod sessions;
mod ssh;
mod tools;
pub mod transfer;

use crate::sources::names::List;
use completion::{Input, Kind};

type Handler = fn(&Input) -> Vec<(List, Kind)>;

fn handler(program: &str) -> Handler {
    match program {
        "mv" | "cp" | "ln" => transfer::complete,
        "docker" | "kubectl" | "gh" | "brew" | "cargo" | "tmux" | "aws" | "terraform" | "tofu"
        | "kill" => tools::complete,
        "git" => git::complete,
        "claude" | "codex" => sessions::complete,
        "make" | "gmake" => make::complete,
        "ssh" | "sftp" | "mosh" | "ssh-copy-id" | "scp" | "rsync" => ssh::complete,
        "npm" | "pnpm" | "yarn" | "bun" => scripts::complete,
        _ => filesystem::complete,
    }
}

/// A previously executed agent command must not opt a new session into a bypass.
pub fn permitted_suffix(typed: &str, candidate: &str) -> bool {
    const BYPASS: [&str; 3] = [
        "--dangerously-skip-permissions",
        "--dangerously-bypass-approvals-and-sandbox",
        "--yolo",
    ];
    BYPASS
        .iter()
        .all(|flag| !candidate.contains(flag) || typed.contains(flag))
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
