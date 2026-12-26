use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    Some(match i.plain.as_slice() {
        ["pr", "checkout" | "view" | "diff" | "edit"] => Pulls,
        ["issue", "view" | "edit"] => Issues,
        ["repo", "clone" | "view"] => Repos,
        _ => return None,
    })
}
