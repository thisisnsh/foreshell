use crate::{
    shellparse as sp,
    sources::sessions::{self, Query},
};

/// Each handler describes its own flags. The parser tracks token positions and quoting.
pub(super) enum Argument {
    Resume,
    All,
    IncludeExec,
    Stop,
    Value,
    Directory,
    Flag,
    Positional,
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
    let classify = match tool {
        "claude" => super::claude::argument,
        "codex" => super::codex::argument,
        _ => return None,
    };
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
        use Argument::*;
        match classify(arg, waiting && t.end == buf.len()) {
            Resume if t.end == buf.len() || waiting => return None,
            Resume => waiting = true,
            All => all = true,
            IncludeExec => include_exec = true,
            Stop => return None,
            Value => value = true,
            Directory => {
                value = true;
                cd = true;
            }
            Flag => (),
            Positional if waiting && t.end == buf.len() => at = t.start,
            Positional => return None,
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
        assert!(slot("claude --permission-mode plan --resume ", "/repo").is_some());
        assert!(
            slot(
                "codex --profile work fork --include-non-interactive ",
                "/repo"
            )
            .unwrap()
            .query
            .include_exec
        );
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
