use super::completion::{Input, Kind};
use crate::{shellparse as sp, sources::names::List};
const FOLDERS: [&str; 2] = ["cd", "pushd"];
/// Programs whose arguments are files.
const FILES: &str = " cat less more head tail bat vim vi nvim nano emacs code cursor subl zed open xdg-open source . \
    cp mv rm ls stat wc file diff tree du touch tar gzip gunzip python python3 node ruby bash sh zsh scp rsync unzip ";
/// The same, but the first argument is something else: a pattern, or a mode.
const FILES_LATER: &str = " grep rg sed awk jq chmod chown ";
/// Programs that open one kind of file.
const ENDINGS: [(&str, &[&str]); 5] = [
    ("python python3", &["py"]),
    ("node", &["js", "mjs", "cjs", "ts"]),
    ("ruby", &["rb"]),
    ("bash sh zsh", &["sh", "bash", "zsh"]),
    ("unzip", &["zip"]),
];
pub fn endings(program: &str) -> &'static [&'static str] {
    ENDINGS
        .iter()
        .find(|e| e.0.split(' ').any(|p| p == program))
        .map_or(&[][..], |e| e.1)
}

fn listed(list: &str, program: &str) -> bool {
    !program.contains(' ') && list.contains(&format!(" {program} "))
}

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let (v, to) = (input.value(), input.path_start());
    let path = |folders, programs, endings| input.path(folders, programs, endings);
    match input.program {
        "mkdir" | "touch" if v.is_empty() => vec![],
        "mkdir" | "rmdir" => input
            .path(false, false, &[])
            .into_iter()
            .map(|(l, _)| (l, Kind::Destination))
            .collect(), // wait for the start of a new name
        _ if FOLDERS.contains(&input.program) => {
            if input.plain.is_empty() {
                path(true, false, &[])
            } else {
                vec![]
            }
        }
        _ => {
            let endings = endings(input.program);
            let first = input.plain.is_empty();
            if !endings.is_empty() && !first && to == 0 {
                return vec![]; // for the script, and only it knows
            }
            if to > 0
                || listed(FILES, input.program)
                || !first && listed(FILES_LATER, input.program)
            {
                // `python3 -m`, `bash -c`: not a file
                if !endings.is_empty() && input.flag(&["-m", "-c", "-e"]) {
                    return vec![];
                }
                return path(false, false, if first { endings } else { &[] });
            }
            vec![]
        }
    }
}

const CHECK_PATH: &[&str] = &[
    "cd", "source", "cat", "bat", "less", "more", "head", "tail", "wc", "vim", "open", "python3",
    "base64", "rm", "rmdir",
];
const READERS: &[&str] = &["cat", "bat", "less", "more", "head", "tail", "wc"];

pub(crate) fn probe(cmd: &str) -> crate::sources::cache::Probe {
    use crate::sources::cache::Probe;
    let mut words = cmd.split_whitespace();
    match words.next() {
        Some("cd") => Probe::Directory,
        Some("rmdir") => Probe::DirectoryEntry,
        Some("rm") => {
            let recursive = words
                .take_while(|w| w.starts_with('-') && *w != "--")
                .any(|w| {
                    matches!(w, "--recursive" | "--dir")
                        || !w.starts_with("--") && w.contains(['r', 'R', 'd'])
                });
            if recursive {
                Probe::Entry
            } else {
                Probe::NonDirectory
            }
        }
        Some(p) if READERS.contains(&p) => Probe::File,
        _ => Probe::Any,
    }
}

/// The file or folder it's about, and where that starts in the command. None if there isn't one,
/// or no telling which.
pub(crate) fn target(cmd: &str) -> Option<(String, usize)> {
    if !CHECK_PATH.contains(&cmd.split_whitespace().next()?) {
        return None;
    }
    let toks = sp::lex(cmd);
    let program = toks
        .first()
        .filter(|t| !t.op && CHECK_PATH.contains(&t.value.as_str()))?
        .value
        .as_str();
    let mut skip = false;
    for t in &toks[1..] {
        if std::mem::take(&mut skip) {
            continue;
        }
        match t.value.as_str() {
            "<" if t.op => continue,
            _ if t.op => return None, // `cat > new.txt`, `cat | …`
            "-m" | "-c" if program == "python3" => return None,
            "-n" | "-c" if matches!(program, "head" | "tail") => skip = true,
            "-" => return None,
            v if v.starts_with('-') => continue,
            v => {
                let unclear = v.contains("://")
                    || v.contains(['$', '`', '?', '[', '{'])
                    || (v.starts_with('~') && !(v == "~" || v.starts_with("~/")));
                let file = matches!(program, "cd" | "rm" | "rmdir")
                    || READERS.contains(&program)
                    || v.contains(['.', '/']);
                return (file && !unclear).then(|| (v.to_owned(), t.start));
            }
        }
    }
    None
}
