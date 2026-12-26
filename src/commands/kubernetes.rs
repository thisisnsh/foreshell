use super::completion::Input;
use crate::sources::tools::Resource::{self, *};

pub(super) fn resource(i: &Input) -> Option<Resource> {
    let last = i.given.last().copied().unwrap_or("");
    Some(match i.plain.as_slice() {
        _ if matches!(last, "-n" | "--namespace") => Namespaces,
        _ if last == "--context" => Contexts,
        ["config", "use-context"] => Contexts,
        ["logs" | "exec" | "port-forward"] | ["get" | "describe", "pods" | "pod" | "po"] => Pods,
        _ => return None,
    })
}
