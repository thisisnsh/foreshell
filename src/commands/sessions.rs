use super::completion::Input;
use super::completion::Kind;
use crate::sources::names::List;
use crate::{
    shellparse as sp,
    sources::sessions::{self, Query},
};

pub(super) fn complete(input: &Input) -> Vec<(List, Kind)> {
    let flags: &[&str] = match input.program {
        "claude" if input.value().starts_with('-') => &["--resume ", "--continue", "-r "],
        "codex" if input.given.is_empty() => &["resume ", "fork "],
        _ => return vec![],
    };
    vec![(List::Keywords(flags), Kind::Keyword)]
}

pub struct Slot<'a> {
    pub query: Query,
    pub prefix: &'a str,
    pub partial: &'a str,
}
pub fn slot<'a>(buf: &'a str, cwd: &str) -> Option<Slot<'a>> {
    if !(buf.contains("claude") || buf.contains("codex")) {
        return None;
    }
    let tokens = sp::lex(buf);
    let start = tokens.iter().rposition(|t| t.op).map_or(0, |i| i + 1);
    let args = sp::without_prefix(&tokens[start..]);
    let tool = args.first()?.value.as_str();
    if !matches!(tool, "claude" | "codex") {
        return None;
    }
    let mut waiting = false;
    let mut value = false;
    let mut all = false;
    let mut include_exec = false;
    let mut dir = std::path::PathBuf::from(cwd);
    let mut cd = false;
    let mut at = buf.len();
    for t in &args[1..] {
        let arg = t.value.as_str();
        if value {
            if cd {
                dir.push(arg);
            }
            value = false;
            cd = false;
            continue;
        }
        if tool == "claude" && matches!(arg, "--resume" | "-r")
            || tool == "codex" && matches!(arg, "resume" | "fork") && !waiting
        {
            if t.end == buf.len() {
                return None;
            }
            waiting = true;
        } else if tool == "codex" && arg == "--all" {
            all = true;
        } else if tool == "codex" && arg == "--include-non-interactive" {
            include_exec = true;
        } else if matches!(arg, "--last" | "--continue" | "--remote" | "--") {
            return None;
        } else if matches!(
            arg,
            "--model"
                | "--config"
                | "--profile"
                | "--sandbox"
                | "--permission-mode"
                | "--settings"
                | "--agent"
                | "--name"
                | "--cd"
                | "-C"
                | "-m"
                | "-p"
                | "-c"
        ) {
            value = true;
            cd = matches!(arg, "-C" | "--cd");
        } else if !arg.starts_with('-') || waiting && t.end == buf.len() && tool == "codex" {
            if !waiting || t.end != buf.len() {
                return None;
            }
            at = t.start;
        }
    }
    if !waiting || value {
        return None;
    }
    if at == buf.len() && !buf.ends_with([' ', '\t']) {
        return None;
    }
    let (prefix, partial) = buf.split_at(at);
    Some(Slot {
        query: Query {
            tool: tool.into(),
            cwd: dir.to_str()?.into(),
            all,
            include_exec,
        },
        prefix,
        partial,
    })
}

pub fn literal(cmd: &str) -> Option<(&str, &str)> {
    let s = slot(cmd, "")?;
    sessions::uuid(s.partial).then_some((s.prefix, s.partial))
}

impl Slot<'_> {
    pub fn resolve(&self, pinned: Option<&str>) -> Option<Vec<String>> {
        let codex = self.query.tool == "codex";
        let mut ids = match sessions::read(self.query.clone()) {
            Some(ids) => ids,
            None if codex => vec![],
            None => return None,
        };
        if let Some(i) = ids.iter().position(|id| Some(id.as_str()) == pinned) {
            ids[..=i].rotate_right(1)
        }
        if codex {
            ids.push("--last".into());
        }
        Some(
            ids.into_iter()
                .filter(|id| id.starts_with(self.partial) && id != self.partial)
                .take(100)
                .map(|id| format!("{}{id}", self.prefix))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claim_the_session_argument() {
        for cmd in [
            "claude --resume",
            "claude --resume named-session prompt",
            "codex resume --last ",
            "codex resume --all",
            "codex exec resume ",
            "echo claude --resume ",
            "codex resume abc ",
            "claude --resume abc && echo ",
        ] {
            assert!(slot(cmd, "/repo").is_none(), "{cmd}");
        }
        let request = slot("env X=y codex -C app resume --all 01", "/repo").unwrap();
        assert!(request.query.all);
        assert_eq!(request.query.cwd, "/repo/app");
        assert_eq!(request.partial, "01");
        assert_eq!(request.prefix, "env X=y codex -C app resume --all ");
        assert_eq!(
            slot("claude --model sonnet -r ", "/repo").unwrap().partial,
            ""
        );
    }
}
