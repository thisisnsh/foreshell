use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    if input.given.is_empty() {
        vec![(List::Keywords(&["resume ", "fork "]), Kind::Keyword)]
    } else {
        vec![]
    }
}

use super::sessions::Argument;
pub(super) fn argument(arg: &str, partial: bool) -> Argument {
    use Argument::*;
    match arg {
        "resume" | "fork" => Resume,
        "--all" => All,
        "--include-non-interactive" => IncludeExec,
        "--last" | "--remote" | "--" => Stop,
        "--cd" | "-C" => Directory,
        "--model" | "--config" | "--profile" | "--sandbox" | "-m" | "-p" | "-c" => Value,
        _ if arg.starts_with('-') && !partial => Flag,
        _ => Positional,
    }
}
