//! A tiny shell lexer that keeps spans, so that learned templates can splice arguments from the
//! previous command into the next one with the user's own quoting: `mkdir "my dir"` -> `cd "my dir"`.

const OP_CHARS: &str = "|&;<>()";
const OPS: [&str; 14] = ["&&", "||", ";;", "|&", ">>", "<<", "&>", "|", "&", ";", ">", "<", "(", ")"];

/// Tools whose first argument is a sub-command worth keeping in the command's "head":
/// `git commit` and `git push` behave very differently.
const SUBCOMMAND_TOOLS: &str = " git docker docker-compose podman kubectl helm npm pnpm yarn bun deno cargo \
    rustup brew go pip pip3 uv uvx poetry pipx conda mamba gh glab terraform \
    tofu make just systemctl launchctl xcrun swift gcloud aws az firebase \
    wrangler flutter dart pod fastlane heroku vercel netlify supabase mix rails \
    bundle rake dotnet mvn gradle ./gradlew nx turbo apt apt-get dnf yum pacman \
    port nix ollama tmux jj hg svn ansible vagrant minikube kind k9s cmake \
    xcodebuild security defaults diskutil ";
const PREFIX_WORDS: [&str; 8] = ["sudo", "time", "nohup", "command", "builtin", "exec", "noglob", "env"];
const VALUE_FLAGS: [&str; 9] = ["-C", "-c", "--git-dir", "--work-tree", "-f", "--file", "-n", "--namespace", "--context"];
const MSG_FLAGS: [&str; 5] = ["-m", "--message", "-am", "-sm", "-asm"];

#[derive(Clone, Debug, PartialEq)]
pub struct Tok {
    pub value: String, // unquoted
    pub start: usize,  // span in the raw string
    pub end: usize,
    pub quote: Option<char>, // the first quote used inside the token
    pub op: bool,
}

impl Tok {
    pub fn raw<'a>(&self, s: &'a str) -> &'a str {
        &s[self.start..self.end]
    }
}

pub fn lex(s: &str) -> Vec<Tok> {
    let n = s.len();
    let at = |i: usize| s[i..].chars().next().unwrap_or('\0');
    let mut toks = Vec::new();
    let mut i = 0;
    while i < n {
        let c = at(i);
        if c.is_whitespace() {
            i += c.len_utf8();
            continue;
        }
        if c == '#' && s[..i].chars().next_back().map_or(true, char::is_whitespace) {
            break; // comment
        }
        if OP_CHARS.contains(c) {
            let op = OPS.iter().find(|o| s[i..].starts_with(**o)).unwrap();
            toks.push(Tok { value: op.to_string(), start: i, end: i + op.len(), quote: None, op: true });
            i += op.len();
            continue;
        }
        let (start, mut buf, mut quote) = (i, String::new(), None);
        while i < n {
            let c = at(i);
            if c.is_whitespace() || OP_CHARS.contains(c) {
                break;
            }
            match c {
                '\'' => {
                    let j = s[i + 1..].find('\'').map_or(n, |k| i + 1 + k);
                    buf.push_str(&s[i + 1..j]);
                    quote = quote.or(Some('\''));
                    i = j + 1;
                }
                '"' => {
                    i += 1;
                    while i < n && at(i) != '"' {
                        if at(i) == '\\' && i + 1 < n && "\"\\$`".contains(at(i + 1)) {
                            i += 1;
                        }
                        buf.push(at(i));
                        i += at(i).len_utf8();
                    }
                    i += 1;
                    quote = quote.or(Some('"'));
                }
                '\\' if i + 1 < n => {
                    buf.push(at(i + 1));
                    i += 1 + at(i + 1).len_utf8();
                }
                _ => {
                    buf.push(c);
                    i += c.len_utf8();
                }
            }
        }
        toks.push(Tok { value: buf, start, end: i.min(n), quote, op: false });
    }
    toks
}

/// All tokens except operators.
pub fn words(s: &str) -> Vec<Tok> {
    lex(s).into_iter().filter(|t| !t.op).collect()
}

fn is_assignment(w: &str) -> bool {
    w.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty() && !name.starts_with(|c: char| c.is_ascii_digit()) && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// The command's verb: the program, plus the sub-command for tools that have them.
pub fn head(s: &str) -> String {
    let toks = lex(s);
    let ws: Vec<&str> = toks.iter().skip_while(|t| t.op).take_while(|t| !t.op).map(|t| t.value.as_str()).collect();
    let i = ws.iter().take_while(|w| is_assignment(w) || PREFIX_WORDS.contains(w)).count();
    let Some(prog) = ws.get(i) else { return String::new() };
    if !prog.contains(' ') && SUBCOMMAND_TOOLS.contains(&format!(" {prog} ")) {
        let mut j = i + 1;
        while let Some(w) = ws.get(j) {
            if !w.starts_with('-') {
                return format!("{prog} {w}");
            }
            j += 1 + VALUE_FLAGS.contains(w) as usize; // `git -C path status`: skip the value too
        }
    }
    prog.to_string()
}

// Templates: the next command written relative to the previous one. Slots look like
// \0name\0 inside the template:
//   last    the previous command's last argument (raw, so it keeps its quoting)
//   p3      the previous command's 3rd word
//   msg"    a free-text message (commit message) quoted with "
pub const SLOT: char = '\0';

fn is_msg(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].op && MSG_FLAGS.contains(&toks[i - 1].value.as_str())
}

pub fn message_tokens(s: &str) -> Vec<Tok> {
    let toks = lex(s);
    (0..toks.len()).filter(|&i| !toks[i].op && is_msg(&toks, i)).map(|i| toks[i].clone()).collect()
}

/// `next` as a template whose arguments may point into `prev`.
pub fn abstracted(next: &str, prev: &str) -> String {
    let pw = words(prev);
    let toks = lex(next);
    let (mut out, mut last, mut first) = (String::new(), 0, true);
    for (i, t) in toks.iter().enumerate() {
        if t.op {
            continue;
        }
        if std::mem::take(&mut first) {
            continue; // never the program name
        }
        let slot = if is_msg(&toks, i) {
            let q = next[t.start..].chars().next().filter(|c| "\"'".contains(*c));
            format!("msg{}", q.map(String::from).unwrap_or_default())
        } else if t.value.chars().nth(1).is_some() && !t.value.starts_with('-') && pw.len() > 1 {
            if t.value == pw[pw.len() - 1].value {
                "last".into()
            } else if let Some(k) = pw[1..].iter().position(|p| p.value == t.value) {
                format!("p{}", k + 1)
            } else {
                continue;
            }
        } else {
            continue;
        };
        out.push_str(&next[last..t.start].replace(SLOT, ""));
        out.push_str(&format!("{SLOT}{slot}{SLOT}"));
        last = t.end;
    }
    out.push_str(&next[last..].replace(SLOT, ""));
    out
}

/// The names of a template's slots. They sit between pairs of \0.
pub fn slots(tmpl: &str) -> Vec<&str> {
    tmpl.split(SLOT).skip(1).step_by(2).collect()
}

fn quote_msg(msg: &str, q: &str) -> String {
    match q {
        "'" => format!("'{}'", msg.replace('\'', "'\\''")),
        _ if q == "\"" || msg.contains(' ') => format!("\"{}\"", escape_dq(msg)),
        _ => msg.to_owned(),
    }
}

/// Escape for the inside of double quotes.
pub fn escape_dq(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\"\\$`".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Fill a template from the previous command, or None if it can't be.
pub fn instantiate(tmpl: &str, prev: &str, msg: &mut dyn FnMut() -> Option<String>) -> Option<String> {
    if !tmpl.contains(SLOT) {
        return Some(tmpl.to_owned());
    }
    let pw = words(prev);
    let mut out = String::new();
    for (i, part) in tmpl.split(SLOT).enumerate() {
        if i % 2 == 0 {
            out.push_str(part);
        } else if part == "last" {
            out.push_str(pw[1.min(pw.len())..].last()?.raw(prev));
        } else if let Some(q) = part.strip_prefix("msg") {
            out.push_str(&quote_msg(&msg().filter(|m| !m.is_empty())?, q));
        } else {
            out.push_str(pw.get(part.strip_prefix('p')?.parse::<usize>().ok()?)?.raw(prev));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lex_keeps_quotes_and_spans() {
        let s = r#"git commit -m "fix: it's \"done\"" && echo 'a b' é\ x"#;
        let t = lex(s);
        let v: Vec<_> = t.iter().map(|t| t.value.as_str()).collect();
        assert_eq!(v, ["git", "commit", "-m", "fix: it's \"done\"", "&&", "echo", "a b", "é x"]);
        assert!(t[3].raw(s).starts_with('"') && t[3].quote == Some('"'));
        for odd in ["'open", "\"open", "a\\", "\"a\\", "'", "\"é"] {
            assert_eq!(lex(odd).len(), 1, "{odd}");
        }
    }

    #[test]
    fn heads() {
        for (cmd, want) in [
            ("git -C repo commit -m x", "git commit"),
            ("sudo FOO=1 make test", "make test"),
            ("ls -la", "ls"),
            ("docker compose up -d", "docker compose"),
            ("", ""),
        ] {
            assert_eq!(head(cmd), want);
        }
    }

    #[test]
    fn templates_bind_arguments_and_keep_quoting() {
        let none = &mut || None;
        let t = abstracted("cd \"my dir\"", "mkdir -p \"my dir\"");
        assert_eq!(t, "cd \0last\0");
        assert_eq!(instantiate(&t, "mkdir other", none).unwrap(), "cd other");
        assert_eq!(instantiate(&t, "mkdir 'x y'", none).unwrap(), "cd 'x y'");
        assert_eq!(instantiate(&t, "mkdir", none), None);
        let t = abstracted("git push -u origin feat/login", "git checkout -b feat/login");
        assert_eq!(instantiate(&t, "git checkout -b fix/bug", none).unwrap(), "git push -u origin fix/bug");
        let t = abstracted("git commit -m \"update readme\"", "git add README.md");
        assert_eq!(t, "git commit -m \0msg\"\0");
        assert_eq!(instantiate(&t, "git add x", &mut || Some("say \"hi\"".into())).unwrap(), r#"git commit -m "say \"hi\"""#);
        assert_eq!(instantiate(&t, "git add x", none), None);
    }
}
