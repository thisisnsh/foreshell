use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let (program, given, v) = (input.program, &input.given, input.value());
    let (quoted, to) = (input.quoted(), input.path_start());
    let path = |folders, programs, endings| input.path(folders, programs, endings);
    const SSH_VALUES: &str = "BbcDEeFIiJLlmOoPpQRSWw";
    let copies = matches!(program, "scp" | "rsync");
    let value = |a: &str| {
        program != "rsync" && a.len() == 2 && a.starts_with('-') && SSH_VALUES.contains(&a[1..])
    };
    if v.contains(':') {
        return vec![]; // a path over there
    }
    let mut lists = vec![];
    if to > 0 || copies || given.last() == Some(&"-i") {
        lists = path(false, false, &[]);
    }
    let args = given
        .iter()
        .enumerate()
        .filter(|(i, a)| !a.starts_with('-') && !(*i > 0 && value(given[i - 1])))
        .count();
    if to == 0 && !quoted && !given.last().is_some_and(|a| value(a)) && (copies || args == 0) {
        lists.push((
            List::Hosts,
            Kind::Host(if copies { ":".into() } else { String::new() }),
        ));
    }
    lists
}
