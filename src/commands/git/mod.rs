pub mod commit;

use super::completion::{Input, Kind};
use super::Need;
use crate::sources::names::{List, Name};
use std::path::{Component, Path, PathBuf};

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
    let restores = verb == "restore" && !flag(&["-s", "--source"]) || verb == "checkout" && rest.is_empty() && flag(&["--"]);
    if flag(&["--"]) && verb != "add" && verb != "diff" && !restores {
        return path(false, false, &[]);
    }
    let branches = || (List::Branches(here.clone()), Kind::Plain);
    let others = || (List::Branches(here.clone()), Kind::Other);
    let mut lists = match (verb, rest.len()) {
        _ if quoted && !restores && !matches!(verb, "add" | "diff") => vec![],
        _ if restores && flag(&["--staged", "-S"]) => vec![(List::Staged(here.clone()), Kind::Changes)],
        _ if restores => vec![(List::Edited(here.clone()), Kind::Changes)],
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
/// What's staged, for a line that may become a commit. Waits for git only so long, and never with
/// the shared engine locked. None if it isn't known, which is not the same as nothing staged.
pub fn snapshot(cwd: &str, buffer: &str) -> Option<commit::Staged> {
    if cwd.is_empty() || !("git ".starts_with(buffer) || buffer.starts_with("git ")) {
        return None;
    }
    if may_commit(buffer) { commit::staged_soon(cwd) } else { commit::cached(cwd) }
}

pub fn may_commit(buffer: &str) -> bool {
    !buffer.is_empty() && ("git commit".starts_with(buffer) || buffer.starts_with("git commit"))
}

/// Paths and branches from the history that are worth offering again: `git diff` has nothing to
/// show for a file that didn't change, and a merged branch may be gone.
pub(super) fn still(args: &[&str], cwd: &Path) -> Vec<Need> {
    let (mut here, mut args) = (cwd.to_owned(), args);
    while let ["-C", dir, rest @ ..] = args {
        if unclear(dir) {
            return vec![];
        }
        here.push(dir);
        args = rest;
    }
    let Some((&verb, args)) = args.split_first() else { return vec![] };
    let dashes = args.iter().position(|a| *a == "--");
    let (front, back) = args.split_at(dashes.unwrap_or(args.len()));
    let (flags, names): (Vec<&str>, Vec<&str>) = front.iter().partition(|a| a.starts_with('-') && a.len() > 1);
    let files: Vec<&str> = back.iter().skip(1).copied().collect();
    let flag = |any: &[&str]| flags.iter().any(|f| any.contains(f));
    let only = |known: &[&str]| flags.iter().all(|f| known.contains(f));
    let paths = |list: fn(PathBuf) -> List, refs: bool, names: &[&str]| -> Vec<Need> { names.iter().filter_map(|n| need(&here, n, Some(list), refs)).collect() };
    match verb {
        "add" if only(&["-p", "--patch", "-v", "--verbose", "-A", "--all", "-u", "--update", "-N", "--intent-to-add"]) => paths(List::Changed, false, &[names, files].concat()),
        // These say what to look for in another word, or compare any two files
        "diff" if flag(&["-S", "-G", "-O", "-U", "-l", "--output", "--no-index"]) => vec![],
        "diff" => {
            // Two versions are compared, and what's changed now has no part in it
            let version = |n: &&str| expression(n);
            if names.iter().any(version) {
                return vec![];
            }
            let staged = flag(&["--cached", "--staged"]);
            if staged && names.is_empty() && files.is_empty() {
                // All of it, wherever you are, so there has to be something
                let top = crate::sources::cache::roots(&here.to_string_lossy())[1].clone();
                return top.map(|t| Need { lists: vec![List::Staged(t.into())], path: None, fits: Box::new(|l, _| !l[0].is_empty()) }).into_iter().collect();
            }
            let list = if staged { List::Staged } else { List::Edited };
            let mut all = paths(list, true, &names);
            if names.is_empty() {
                all.extend(paths(list, false, &files));
            }
            all
        }
        "restore" if only(&["-S", "--staged"]) => paths(if flags.is_empty() { List::Edited } else { List::Staged }, false, &[names, files].concat()),
        "checkout" if flags.is_empty() && names.is_empty() => paths(List::Edited, false, &files),
        "checkout" if flags.is_empty() && dashes.is_none() && names.len() == 1 => paths(List::Edited, true, &names),
        "merge" | "rebase" if only(&["--no-ff", "--ff-only", "--squash", "-i", "--interactive", "--autostash"]) => names.iter().filter_map(|n| need(&here, n, None, true)).collect(),
        "branch" if flag(&["-d", "-D", "--delete"]) && flags.len() == 1 => names.iter().filter_map(|n| need(&here, n, None, true)).collect(),
        _ => vec![],
    }
}

/// Something that only the shell or git can make sense of.
fn unclear(name: &str) -> bool {
    name.contains(['$', '`', '*', '?', '[', '{', '\\']) || name.starts_with(['~', ':'])
}

/// `HEAD~2`, `main..dev`, `v1^`, `main:a.py`, a commit
fn expression(name: &str) -> bool {
    matches!(name, "HEAD" | "FETCH_HEAD" | "ORIG_HEAD" | "MERGE_HEAD" | "@" | "-")
        || name.contains(['^', '~', ':']) || name.contains("@{") || name.contains("..") && !name.split('/').any(|p| p == "..")
        || name.len() >= 7 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The name has to be a file or folder in the list, or with `refs` a branch or tag.
fn need(here: &Path, name: &str, list: Option<fn(PathBuf) -> List>, refs: bool) -> Option<Need> {
    if name.is_empty() || unclear(name) || refs && expression(name) {
        return None;
    }
    let mut lists = vec![];
    let mut file = None;
    if let Some(list) = list {
        // Git lists what's in a folder and below it, so for `../a.py` ask in the top one
        let plain = !name.starts_with('/') && !name.split('/').any(|p| p == "..");
        let (at, path) = if plain { (here.to_owned(), tidy(Path::new(name))) } else {
            let top = PathBuf::from(crate::sources::cache::roots(&here.to_string_lossy())[1].clone()?);
            let path = tidy(&here.join(name)).strip_prefix(&top).ok()?.to_owned();
            (top, path)
        };
        if path.as_os_str().is_empty() {
            return None; // all of it
        }
        lists.push(list(at));
        file = Some(path);
    }
    if refs {
        lists.push(List::Refs(here.to_owned()));
    }
    let path = file.is_some().then(|| here.join(name).to_string_lossy().into_owned());
    let name = name.to_owned();
    let fits = move |lists: &[Vec<Name>], exists: bool| {
        let mut lists = lists.iter();
        let changed = file.as_ref().is_some_and(|f| lists.next().is_some_and(|all| all.iter().any(|n| {
            let n_path = Path::new(&n.text);
            // The folder it's in is listed instead if all of that is new
            n_path.starts_with(f) || n.text.ends_with('/') && exists && f.starts_with(n_path)
        })));
        // `git checkout x` makes a branch from origin/x
        changed || refs && lists.next().is_some_and(|all| all.iter().any(|n| n.text == name || file.is_some() && n.text.split_once('/').is_some_and(|x| x.1 == name)))
    };
    Some(Need { lists, path, fits: Box::new(fits) })
}

/// Without `.` and `..`
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            p => out.push(p),
        }
    }
    out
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
