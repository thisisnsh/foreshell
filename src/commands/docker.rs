use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    Some(match i.plain.as_slice() {
        ["compose", "up" | "logs" | "restart" | "start" | "exec" | "build" | "stop", ..] => {
            Services
        }
        ["start" | "inspect" | "restart"] => Containers,
        ["logs" | "exec" | "stats" | "stop" | "attach"] => Running,
        ["image", "inspect"] | ["run" | "pull" | "history"] => Images,
        ["network", "inspect"] => Networks,
        _ => return None,
    })
}
