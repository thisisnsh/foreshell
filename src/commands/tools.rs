use super::completion::{Input, Kind};
use crate::sources::{names::List, tools::Resource::*};

pub(super) fn complete(i: &Input) -> Vec<(List, Kind)> {
    if i.quoted() {
        return vec![];
    }
    let last = i.given.last().copied().unwrap_or("");
    let resource = match (i.program, i.plain.as_slice()) {
        (
            "docker",
            ["compose", "up" | "logs" | "restart" | "start" | "exec" | "build" | "stop", ..],
        ) => Services,
        ("docker", ["start" | "inspect" | "restart"]) => Containers,
        ("docker", ["logs" | "exec" | "stats" | "stop" | "attach"]) => Running,
        ("docker", ["image", "inspect"]) | ("docker", ["run" | "pull" | "history"]) => Images,
        ("docker", ["network", "inspect"]) => Networks,
        ("kubectl", _) if matches!(last, "-n" | "--namespace") => Namespaces,
        ("kubectl", _) if last == "--context" => Contexts,
        ("kubectl", ["config", "use-context"]) => Contexts,
        ("kubectl", ["logs" | "exec" | "port-forward"])
        | ("kubectl", ["get" | "describe", "pods" | "pod" | "po"]) => Pods,
        ("gh", ["pr", "checkout" | "view" | "diff" | "edit"]) => Pulls,
        ("gh", ["issue", "view" | "edit"]) => Issues,
        ("gh", ["repo", "clone" | "view"]) => Repos,
        ("brew", ["info" | "upgrade" | "list" | "reinstall" | "deps" | "pin" | "unpin", ..]) => {
            Packages
        }
        ("cargo", _) if last == "--bin" => Bins,
        ("cargo", _) if last == "--example" => Examples,
        ("cargo", _) if matches!(last, "-p" | "--package") => Members,
        ("tmux", ["attach" | "a" | "attach-session" | "switch-client"]) if last == "-t" => Tmux,
        ("aws", _) if last == "--profile" => Profiles,
        ("terraform" | "tofu", ["workspace", "select"]) => Workspaces,
        ("kill", [])
            if i.given == ["-0"]
                && i.value().len() >= 2
                && i.value().bytes().all(|c| c.is_ascii_digit()) =>
        {
            Processes
        }
        _ => {
            return if i.path_start() > 0 {
                i.path(false, false, &[])
            } else {
                vec![]
            }
        }
    };
    vec![(
        List::Tool(resource, i.cwd.to_owned(), i.program.into()),
        Kind::Plain,
    )]
}
