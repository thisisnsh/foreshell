use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    let last = i.given.last().copied().unwrap_or("");
    Some(match i.plain.as_slice() {
        ["attach" | "a" | "attach-session" | "switch-client"] if last == "-t" => Tmux,
        _ => return None,
    })
}
