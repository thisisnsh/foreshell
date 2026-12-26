use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    Some(match i.plain.as_slice() {
        ["info" | "upgrade" | "list" | "reinstall" | "deps" | "pin" | "unpin", ..] => Packages,
        _ => return None,
    })
}
