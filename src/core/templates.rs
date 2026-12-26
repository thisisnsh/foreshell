//! Which words can vary? This describes individual invocations, never which
//! command should come next. Only an observed transition supplies that.
use crate::shellparse::{self as sp, Tok};

pub struct Shape {
    pub when: String,
    slots: Vec<(usize, &'static str)>,
    // A new name isn't a good default the next time someone creates a file.
    fresh: Option<usize>,
}

impl Shape {
    pub fn accepts(&self, index: usize) -> bool {
        self.slots.iter().any(|s| s.0 == index)
    }

    pub fn start<'a>(&self, cmd: &'a str, tokens: &[Tok]) -> Option<&'a str> {
        Some(cmd[..tokens[self.fresh?].start].trim_end())
    }
}

// Keep shell expressions, globs, options and special operands out of new
// contexts. Preserve the user's original quoting for actual filenames.
pub fn literal(t: &Tok, cmd: &str) -> bool {
    !t.op && !matches!(t.value.as_str(), "" | "." | ".." | "~" | "/" | "...")
        && !t.value.starts_with('-')
        && !t.value.contains(['$', '`', '*', '?', '[', ']', '{', '}', '!'])
        && !t.value.chars().any(char::is_control)
        && !t.raw(cmd).ends_with('\\')
}

/// Only recognize layouts we understand. In particular, option values like
/// `head -n 10`, modes like `+x` and interpreter switches aren't paths.
pub fn shape(cmd: &str, tokens: &[Tok]) -> Option<Shape> {
    let program = tokens.first()?.value.as_str();
    let words: Vec<_> = tokens.iter().map(|t| t.value.as_str()).collect();
    let mut slots = vec![];
    let mut fresh = None;
    let mut add = |index: usize, name| {
        if literal(&tokens[index], cmd) {
            slots.push((index, name));
        }
    };
    if tokens.iter().any(|t| t.op) {
        // A single output redirection at the end. Don't carry across a
        // pipeline or treat any of the payload as a filename.
        if !matches!(&words[..], [_, .., ">" | ">>", _])
            || !tokens[tokens.len() - 2].op || tokens[..tokens.len() - 2].iter().any(|t| t.op)
        {
            return None;
        }
        add(words.len() - 1, "file");
        if slots.is_empty() { return None; }
        return Some(Shape {
            when: format!("{} ... {} {{file}}", tokens[0].raw(cmd), words[words.len() - 2]),
            slots, fresh: None,
        });
    }
    let last = words.len() - 1;
    let flags = |from: usize, to: usize| words[from..to].iter().all(|s| s.starts_with('-'));
    match words.as_slice() {
        ["cp" | "mv" | "ln" | "diff" | "cmp", _, _, ..] if flags(1, last - 1) => {
            add(last - 1, "from");
            add(last, "to");
            if matches!(program, "cp" | "mv" | "ln") { fresh = Some(last); }
        }
        ["chmod" | "chown" | "grep" | "rg" | "sed" | "jq", _, _, ..] if flags(1, last - 1) => add(last, "file"),
        ["head" | "tail", "-n" | "-c", _, _] => add(last, "file"),
        ["python" | "python3" | "node" | "ruby" | "bash" | "sh" | "zsh" | "source", _] => add(last, "file"),
        ["git", "add" | "diff", _, ..] if flags(2, last) => add(last, "file"),
        ["git", "checkout" | "switch" | "branch" | "merge", _, ..] if flags(2, last) => add(last, "branch"),
        ["git", "push", _, _, ..] if flags(2, last - 1) => add(last, "branch"),
        ["gh", "pr" | "issue", "view" | "checkout" | "diff" | "edit", _] => add(last, "number"),
        ["brew", "info" | "install" | "search" | "upgrade", _] => add(last, "package"),
        ["docker", "logs" | "start" | "stop" | "restart" | "inspect", _, ..] if flags(2, last) => add(last, "container"),
        ["ssh" | "ssh-copy-id" | "ping", _] => add(last, "host"),
        ["touch" | "mkdir" | "cd" | "rmdir" | "pushd" | "cat" | "bat" | "less" | "more" | "head" | "tail" |
         "wc" | "stat" | "file" | "du" | "ls" | "rm" | "vim" | "vi" | "nvim" | "nano" | "emacs" | "code" |
         "cursor" | "subl" | "zed" | "open" | "xdg-open", _, ..] if flags(1, last) => {
            let directory = matches!(program, "mkdir" | "cd" | "rmdir" | "pushd");
            add(last, if directory { "dir" } else { "file" });
            if matches!(program, "touch" | "mkdir") { fresh = Some(last); }
        }
        // These are meaningful choices, even when the same word appeared
        // in another command (e.g. a file called "test").
        ["npm" | "pnpm" | "bun" | "yarn", "run", ..] | ["make" | "just" | "cargo", ..]
        | ["docker", "compose", ..] | ["python" | "python3", "-m" | "-c", ..]
        | ["node" | "ruby", "-e", ..] | ["bash" | "sh" | "zsh", "-c", ..] => {}
        _ => return None,
    }
    if !slots.iter().any(|(i, _)| Some(*i) == fresh) { fresh = None; }
    let when = tokens.iter().enumerate().map(|(i, t)| {
        match slots.iter().find(|s| s.0 == i) {
            Some((_, name)) => format!("{{{name}}}"),
            None => crate::links::esc(t.raw(cmd)),
        }
    }).collect::<Vec<_>>().join(" ");
    Some(Shape { when, slots, fresh })
}

/// How far back a matching operand can still be relevant. Only look past
/// simple inspections, never across a change of directory or another edit.
pub fn recent(before: &[String]) -> Option<&str> {
    let (prev, rest) = before.split_last()?;
    let inspection = |s: &str| {
        let words = sp::lex(s);
        words.first().is_some_and(|w| matches!(w.value.as_str(), "ls" | "pwd" | "clear"))
            && words[1..].iter().all(|w| w.value.starts_with('-'))
    };
    if !inspection(prev) { return None; }
    let earlier = rest.iter().rev().find(|c| !inspection(c))?;
    let s = shape(earlier, &sp::lex(earlier))?;
    (!s.slots.is_empty()).then_some(earlier)
}

/// The only destructive completion allowed for a *new* name. Both commands
/// must refer to the same single local entry, with no flags or shell syntax.
pub fn removal(prev: &str, cmd: &str, typed: &str) -> Option<(String, bool)> {
    let dir = if typed.starts_with("rmdir ") { true }
        else if typed.starts_with("rm ") { false } else { return None };
    let tokens = sp::lex(prev);
    let s = shape(prev, &tokens)?;
    let [(i, role)] = s.slots.as_slice() else { return None };
    let expected = if dir { "dir" } else { "file" };
    if *role != expected || tokens.iter().any(|t| t.op) {
        return None;
    }
    let path = &tokens[*i];
    let raw = path.raw(prev);
    let local = path.value.strip_prefix("./").unwrap_or(&path.value);
    let simple = |c: char| c.is_alphanumeric() || " ._-".contains(c);
    if !local.chars().all(simple) || matches!(local, "" | "." | "..")
        || !(raw == path.value || raw == format!("'{}'", path.value) || raw == format!("\"{}\"", path.value))
    {
        return None;
    }
    let verb = if dir { "rmdir" } else { "rm" };
    (cmd == format!("{verb} {raw}")).then(|| (path.value.clone(), dir))
}

/// Apply the same file filters as completion. Editing a Python script
/// followed by running it doesn't make a text file a Python script.
pub fn suitable(cmd: &str) -> bool {
    let endings = crate::commands::completion::endings(cmd.split_whitespace().next().unwrap_or_default());
    if endings.is_empty() { return true; }
    let words = sp::lex(cmd);
    let [_, file] = words.as_slice() else { return true };
    let name = file.value.rsplit('/').next().unwrap_or_default();
    name.rsplit_once('.').map_or(true, |(_, ext)| endings.contains(&ext))
}
