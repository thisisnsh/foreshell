use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    if input.given.as_slice() == ["run"] && !input.quoted() {
        return vec![(List::Scripts(input.cwd.to_owned()), Kind::Plain)];
    }
    if input.path_start() > 0 {
        input.path(false, false, &[])
    } else {
        vec![]
    }
}
