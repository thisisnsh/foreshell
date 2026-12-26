use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    Some(match i.plain.as_slice() {
        [] if i.value().bytes().all(|b| b.is_ascii_digit()) => Processes,
        _ => return None,
    })
}
