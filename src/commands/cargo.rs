use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    let last = i.given.last().copied().unwrap_or("");
    Some(match last {
        "--bin" => Bins,
        "--example" => Examples,
        "-p" | "--package" => Members,
        _ => return None,
    })
}
