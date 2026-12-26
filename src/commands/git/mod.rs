pub mod commit;

use super::completion::{Input, Kind};
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let mut here = input.cwd.to_owned();
    let mut given = input.given.as_slice();
    while let ["-C", dir, rest @ ..] = given {
        if dir.contains(['$', '`', '~']) {
            return vec![];
        }
        here.push(dir);
        given = rest;
    }
    if given == ["-C"] {
        return input.path(true, false, &[]);
    }
    let mut plain = Vec::new();
    let mut skip = false;
    for &arg in given {
        if std::mem::take(&mut skip) {
            continue;
        }
        if matches!(
            arg,
            "--strategy"
                | "-s"
                | "--upload-pack"
                | "--receive-pack"
                | "--depth"
                | "--filter"
                | "--recurse-submodules-default"
                | "--pathspec-from-file"
                | "--conflict"
                | "--orphan"
        ) {
            skip = true;
        } else if !arg.starts_with('-') {
            plain.push(arg)
        }
    }
    if skip {
        return vec![];
    }
    let (quoted, to) = (input.quoted(), input.path_start());
    let flag = |flags: &[&str]| given.iter().any(|arg| flags.contains(arg));
    let path = |folders, programs, endings| input.path(folders, programs, endings);
    let Some((&verb, rest)) = plain.split_first().filter(|_| !given[0].starts_with('-')) else {
        return vec![];
    };
    if flag(&["--"]) && verb != "add" && verb != "diff" {
        return path(false, false, &[]);
    }
    let branches = || (List::Branches(here.clone()), Kind::Plain);
    let others = || (List::Branches(here.clone()), Kind::Other);
    let mut lists = match (verb, rest.len()) {
        _ if quoted && !matches!(verb, "add" | "diff") => vec![],
        ("switch" | "checkout", 0) if flag(&["-c", "-C", "-b", "-B", "--create"]) => vec![],
        ("switch" | "checkout" | "merge" | "rebase", 0) => vec![others()],
        ("log", 0) => vec![branches()],
        ("branch", 0) if flag(&["-d", "--delete", "-m", "--move"]) => vec![others()],
        ("push" | "pull" | "fetch", 0) => vec![(List::Remotes(here.clone()), Kind::Plain)],
        ("push" | "pull" | "fetch", _) => vec![branches()],
        ("add", _) => vec![(List::Changed(here.clone()), Kind::Changes)],
        ("diff", _) if flag(&["--cached", "--staged"]) => {
            vec![(List::Staged(here.clone()), Kind::Changes)]
        }
        ("diff", n) => {
            let mut l = vec![(List::Edited(here.clone()), Kind::Changes)];
            if n < 2 && !quoted && !flag(&["--"]) {
                l.push(others());
            }
            l
        }
        _ => vec![],
    };
    if to > 0 && matches!(verb, "add" | "mv" | "rm") {
        lists.extend(path(false, false, &[]));
    }
    lists
}

pub mod ranking;
/// Never wait on a Git subprocess with the shared engine locked.
pub fn snapshot(cwd: &str, buffer: &str) -> Option<commit::Staged> {
    if cwd.is_empty() || !("git ".starts_with(buffer) || buffer.starts_with("git ")) {
        return None;
    }
    commit::cached(cwd).or_else(|| {
        ("git commit".starts_with(buffer) || buffer.starts_with("git commit"))
            .then(|| commit::staged(cwd))
    })
}

pub fn switch_target(cmd: &str) -> Option<String> {
    if !cmd.starts_with("git switch ") {
        return None;
    }
    let tokens = crate::shellparse::lex(cmd);
    let [_, _, branch] = tokens.as_slice() else {
        return None;
    };
    (!branch.value.starts_with('-') && !branch.value.contains(['$', '`']))
        .then(|| branch.value.clone())
}
