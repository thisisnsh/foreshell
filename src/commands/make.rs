use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let (given, here) = (&input.given, input.cwd.to_owned());
    if input.quoted() {
        return vec![];
    }
    let elsewhere = given.iter().any(|a| {
        a.starts_with("-C")
            || a.starts_with("-f")
            || a.starts_with("--directory")
            || a.starts_with("--file")
            || a.starts_with("--makefile")
    });
    if elsewhere {
        vec![]
    } else {
        vec![(List::Make(here), Kind::Plain)]
    }
}
