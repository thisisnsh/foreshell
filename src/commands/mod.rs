//! Command-specific rules for suggestions in the shell.
pub mod completion;
pub mod git;
mod make;
mod scripts;
mod ssh;

use crate::sources::names::List;
use completion::{Input, Kind};

type Handler = fn(&Input) -> Vec<(List, Kind)>;

fn handler(program: &str) -> Option<Handler> {
    Some(match program {
        "git" => git::complete,
        "make" | "gmake" => make::complete,
        "ssh" | "sftp" | "mosh" | "ssh-copy-id" | "scp" | "rsync" => ssh::complete,
        "npm" | "pnpm" | "yarn" | "bun" => scripts::complete,
        _ => return None,
    })
}
