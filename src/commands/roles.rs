//! Argument positions shared by learning and template substitution.
/// Returns the position of a new destination. Unknown layouts skip template learning.
pub fn roles(words: &[&str], mut add: impl FnMut(usize, &'static str)) -> Option<Option<usize>> {
    let program = *words.first()?;
    let mut fresh = None;
    let last = words.len() - 1;
    let flags = |from: usize, to: usize| words[from..to].iter().all(|s| s.starts_with('-'));
    match words {
        ["cp" | "mv" | "ln" | "diff" | "cmp", _, _, ..] if flags(1, last - 1) => {
            add(last - 1, "from");
            add(last, "to");
            if matches!(program, "cp" | "mv" | "ln") {
                fresh = Some(last);
            }
        }
        ["chmod" | "chown" | "grep" | "rg" | "sed" | "jq", _, _, ..] if flags(1, last - 1) => {
            add(last, "file")
        }
        ["head" | "tail", "-n" | "-c", _, _] => add(last, "file"),
        ["python" | "python3" | "node" | "ruby" | "bash" | "sh" | "zsh" | "source", _] => {
            add(last, "file")
        }
        ["git", "add" | "diff", _, ..] if flags(2, last) => add(last, "file"),
        ["git", "checkout" | "switch" | "branch" | "merge", _, ..] if flags(2, last) => {
            add(last, "branch")
        }
        ["git", "push", _, _, ..] if flags(2, last - 1) => add(last, "branch"),
        ["gh", "pr" | "issue", "view" | "checkout" | "diff" | "edit", _] => add(last, "number"),
        ["brew", "info" | "install" | "search" | "upgrade", _] => add(last, "package"),
        ["docker", "logs" | "start" | "stop" | "restart" | "inspect", _, ..] if flags(2, last) => {
            add(last, "container")
        }
        ["ssh" | "ssh-copy-id" | "ping", _] => add(last, "host"),
        ["touch" | "mkdir" | "cd" | "rmdir" | "pushd" | "cat" | "bat" | "less" | "more" | "head"
        | "tail" | "wc" | "stat" | "file" | "du" | "ls" | "rm" | "vim" | "vi" | "nvim" | "nano"
        | "emacs" | "code" | "cursor" | "subl" | "zed" | "open" | "xdg-open", _, ..]
            if flags(1, last) =>
        {
            let directory = matches!(program, "mkdir" | "cd" | "rmdir" | "pushd");
            add(last, if directory { "dir" } else { "file" });
            if matches!(program, "touch" | "mkdir") {
                fresh = Some(last);
            }
        }
        // These are meaningful choices, even when the same word appeared
        // in another command (e.g. a file called "test").
        ["npm" | "pnpm" | "bun" | "yarn", "run", ..]
        | ["make" | "just" | "cargo", ..]
        | ["docker", "compose", ..]
        | ["python" | "python3", "-m" | "-c", ..]
        | ["node" | "ruby", "-e", ..]
        | ["bash" | "sh" | "zsh", "-c", ..] => {}
        _ => return None,
    }
    Some(fresh)
}
