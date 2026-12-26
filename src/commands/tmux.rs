use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    let last = i.given.last().copied().unwrap_or("");
    Some(match i.plain.as_slice() {
        ["attach" | "a" | "attach-session" | "switch-client"] if last == "-t" => Tmux,
        _ => return None,
    })
}

pub(super) fn still(args: &[&str], cwd: &std::path::Path) -> Vec<super::Need> {
    match args {
        // The start of a name is enough. `work:2.1` is a window and a pane in it, and `$1` or `=work` are other ways to say it
        ["attach" | "a" | "attach-session" | "switch-client", "-t", name] if !name.contains([':', '.', '$', '=', '@', '%', '*', '?']) => {
            let name = name.to_string();
            super::listed(Tmux, cwd, "tmux", move |n| n.starts_with(&name))
        }
        _ => vec![],
    }
}
