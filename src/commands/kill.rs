use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    Some(match i.plain.as_slice() {
        [] if i.value().bytes().all(|b| b.is_ascii_digit()) => Processes,
        _ => return None,
    })
}

/// The number of a process that ended can belong to another one by now.
pub(super) fn still(args: &[&str], cwd: &std::path::Path) -> Vec<super::Need> {
    match args.last().map(|id| id.to_string()) {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) => super::listed(Processes, cwd, "kill", move |n| n == id),
        _ => vec![],
    }
}
