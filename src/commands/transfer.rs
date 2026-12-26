use crate::sources::cache::Probe;
use std::path::Path;
use super::completion::{Input, Kind};
use crate::shellparse as sp;
use crate::sources::names::List;

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let mut paths = input.path(false, false, &[]);
    if !input.plain.is_empty() && !input.flag(&["-t", "--target-directory"]) {
        if input.flag(&["-T", "--no-target-directory"]) {
            return vec![];
        }
        for (_, kind) in &mut paths {
            *kind = Kind::Destination;
        }
    }
    paths
}

pub fn operands(cmd: &str) -> Option<(Vec<String>, bool)> {
    let tokens = sp::lex(cmd);
    let words = sp::without_prefix(&tokens);
    let tool = words.first()?.value.as_str();
    if !matches!(tool, "mv" | "cp" | "ln") {
        return None;
    }
    let mut operands = Vec::new();
    let mut flags = true;
    let mut symbolic = false;
    for token in &words[1..] {
        let arg = token.value.as_str();
        if token.op || arg.contains(['$', '`', '*', '?', '[', '{']) {
            return None;
        }
        if flags && arg == "--" {
            flags = false;
            continue;
        }
        if flags && arg.starts_with('-') {
            if arg.starts_with("--") || arg.contains(['t', 'T']) {
                return None;
            }
            symbolic |= tool == "ln" && arg.contains('s');
        } else {
            operands.push(arg.to_owned())
        }
    }
    Some((operands, symbolic))
}

pub(crate) fn allows(cmd: &str, typed: &str, mut check: impl FnMut(String, Probe) -> bool) -> bool {
    if !["mv ", "cp ", "ln ", "sudo ", "env ", "command "]
        .iter()
        .any(|p| cmd.starts_with(p))
    {
        return true;
    }
    let Some((mut paths, symbolic)) = operands(cmd) else {
        return true;
    };
    let dest = if paths.len() >= 2 { paths.pop() } else { None };
    if !symbolic && paths.iter().any(|s| !check(s.clone(), Probe::Entry)) {
        return false;
    }
    if let Some(to) = dest {
        if paths
            .iter()
            .any(|s| s.trim_end_matches('/') == to.trim_end_matches('/'))
        {
            return false;
        }
        if check(to.clone(), Probe::Directory) {
            for path in paths {
                if let Some(name) = Path::new(&path).file_name() {
                    let target = Path::new(&to).join(name).to_string_lossy().into_owned();
                    if check(target, Probe::Entry) {
                        return false;
                    }
                }
            }
            return true;
        }
        return paths.len() == 1
            && !to.ends_with('/')
            && !check(to, Probe::Entry)
            && !typed.ends_with(' ');
    }
    true
}
