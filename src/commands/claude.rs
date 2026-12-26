use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    if input.value().starts_with('-') {
        vec![(
            List::Keywords(&["--resume ", "--continue", "-r "]),
            Kind::Keyword,
        )]
    } else {
        vec![]
    }
}

use super::sessions::Argument;
pub(super) fn argument(arg: &str, _partial: bool) -> Argument {
    use Argument::*;
    match arg {
        "--resume" | "-r" => Resume,
        "--continue" | "--remote" | "--" => Stop,
        "--model" | "--permission-mode" | "--settings" | "--agent" | "--name" => Value,
        _ if arg.starts_with('-') => Flag,
        _ => Positional,
    }
}
