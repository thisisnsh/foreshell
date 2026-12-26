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
    xcodebuild security defaults diskutil foreshell ";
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

/// A commit without its message, which is new each time: `git commit -m "fix it"` -> `git commit -m "`
pub fn bare(cmd: &str) -> String {
    match message_tokens(cmd).first().filter(|_| head(cmd) == "git commit") {
        Some(t) => cmd[..t.start].to_owned() + "\"",
        None => cmd.trim().to_owned(),
    }
}

/// The commands in what was run at once. One that goes on over several lines, after a `\\`, a `|`
/// or an open quote, is one command. Several that were pasted together are each their own.
/// Nothing for loops and other things that aren't worth suggesting.
pub fn commands(raw: &str) -> Vec<String> {
    const BLOCKS: [&str; 16] = ["for", "while", "until", "if", "case", "select", "function", "repeat", "do", "done", "then", "else", "elif", "fi", "esac", "{"];
    let raw = raw.trim_end_matches('\n');
    if !raw.contains('\n') {
        return vec![raw.to_owned()];
    }
    if raw.starts_with(' ') {
        return vec![]; // private
    }
    let blank = |c: &char| *c == ' ' || *c == '\t';
    let (mut out, mut cur): (Vec<String>, String) = (vec![], String::new());
    let (mut quote, mut depth) = (None::<char>, 0i32);
    let mut it = raw.chars().chain(['\n']).peekable();
    while let Some(c) = it.next() {
        match (quote, c) {
            (Some('\''), _) => {
                quote = quote.filter(|q| *q != c);
                cur.push(c);
            }
            (None, '\\') if it.peek() == Some(&'\n') => {
                it.next();
                let apart = cur.ends_with([' ', '\t']) || it.peek().is_some_and(blank);
                cur.truncate(cur.trim_end().len());
                while it.next_if(blank).is_some() {}
                cur.push_str(if apart { " " } else { "" });
            }
            (_, '\\') => {
                cur.push(c);
                cur.extend(it.next());
            }
            (Some(q), _) => {
                quote = quote.filter(|_| q != c);
                cur.push(c);
            }
            (None, '"' | '\'' | '`') => {
                quote = Some(c);
                cur.push(c);
            }
            (None, '#') if cur.is_empty() || cur.ends_with([' ', '\t']) => while it.next_if(|c| *c != '\n').is_some() {},
            (None, '\n') => {
                cur.truncate(cur.trim_end().len());
                if cur.ends_with('|') || cur.ends_with("&&") {
                    cur.push(' ');
                    while it.next_if(|c| c.is_whitespace()).is_some() {}
                } else if depth > 0 {
                    return vec![];
                } else if !cur.trim().is_empty() {
                    out.push(std::mem::take(&mut cur).trim().to_owned());
                }
            }
            _ => {
                depth += (c == '(') as i32 - (c == ')') as i32;
                cur.push(c);
            }
        }
    }
    let block = |c: &String| {
        let mut w = c.split_whitespace();
        BLOCKS.contains(&w.next().unwrap_or("")) || BLOCKS.contains(&w.next_back().unwrap_or("")) || c.contains("<<") || c == "}"
    };
    if quote.is_some() || !cur.trim().is_empty() || out.iter().any(block) { vec![] } else { out }
}

/// The words of a command from its program on: without `sudo` and `A=b`.
pub fn without_prefix(toks: &[Tok]) -> &[Tok] {
    &toks[toks.iter().take_while(|t| is_assignment(&t.value) || PREFIX_WORDS.contains(&t.value.as_str())).count()..]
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
//   base    the name in its last argument: app for git@github.com:me/app.git
pub const SLOT: char = '\0';

fn is_msg(toks: &[Tok], i: usize) -> bool {
    i > 0 && !toks[i - 1].op && MSG_FLAGS.contains(&toks[i - 1].value.as_str())
}

pub fn message_tokens(s: &str) -> Vec<Tok> {
    let toks = lex(s);
    (0..toks.len()).filter(|&i| !toks[i].op && is_msg(&toks, i)).map(|i| toks[i].clone()).collect()
}

/// The name in a path, a web address or an archive.
pub fn base(s: &str) -> &str {
    let s = s.trim_end_matches('/');
    let name = s.rsplit(['/', ':']).next().unwrap_or(s);
    [".git", ".tar.gz", ".tgz", ".zip"].iter().find_map(|e| name.strip_suffix(e)).unwrap_or(name)
}

/// `next` as a template whose arguments may point into `prev`.
pub fn abstracted(next: &str, prev: &str) -> String {
    let pw = words(prev);
    let (mut out, mut at, mut first) = (String::new(), 0, true);
    for t in lex(next).iter().filter(|t| !t.op) {
        if std::mem::take(&mut first) || t.value.chars().nth(1).is_none() || t.value.starts_with('-') || pw.len() < 2 {
            continue; // never the program name
        }
        let last = &pw[pw.len() - 1].value;
        let slot = if t.value == *last {
            "last".into()
        } else if let Some(k) = pw[1..].iter().position(|p| p.value == t.value) {
            format!("p{}", k + 1)
        } else if t.value == base(last) {
            "base".into()
        } else {
            continue;
        };
        out.push_str(&next[at..t.start].replace(SLOT, ""));
        out.push_str(&format!("{SLOT}{slot}{SLOT}"));
        at = t.end;
    }
    out.push_str(&next[at..].replace(SLOT, ""));
    out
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
pub fn instantiate(tmpl: &str, prev: &str) -> Option<String> {
    if !tmpl.contains(SLOT) {
        return Some(tmpl.to_owned());
    }
    let pw = words(prev);
    let mut out = String::new();
    for (i, part) in tmpl.split(SLOT).enumerate() {
        match part {
            _ if i % 2 == 0 => out.push_str(part),
            "last" => out.push_str(pw[1.min(pw.len())..].last()?.raw(prev)),
            "base" => out.push_str(&crate::util::quote(base(&pw[1.min(pw.len())..].last()?.value))),
            _ => out.push_str(pw.get(part.strip_prefix('p')?.parse::<usize>().ok()?)?.raw(prev)),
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
        let t = abstracted("cd \"my dir\"", "mkdir -p \"my dir\"");
        assert_eq!(t, "cd \0last\0");
        assert_eq!(instantiate(&t, "mkdir other").unwrap(), "cd other");
        assert_eq!(instantiate(&t, "mkdir 'x y'").unwrap(), "cd 'x y'");
        assert_eq!(instantiate(&t, "mkdir"), None);
        let t = abstracted("git push -u origin feat/login", "git checkout -b feat/login");
        assert_eq!(instantiate(&t, "git checkout -b fix/bug").unwrap(), "git push -u origin fix/bug");
        let t = abstracted("cd app", "git clone git@github.com:me/app.git");
        assert_eq!(instantiate(&t, "git clone https://x.io/you/other").unwrap(), "cd other");
    }

    #[test]
    fn a_commit_is_the_same_whatever_it_says() {
        for (cmd, want) in [
            ("git commit -m \"fix it\"", "git commit -m \""), ("git commit -m 'fix it'", "git commit -m \""), ("git commit -m fix && git push", "git commit -m \""),
            ("git commit -am \"x", "git commit -am \""), ("git commit", "git commit"), ("git tag -m 'x'", "git tag -m 'x'"), ("ls ", "ls"),
        ] {
            assert_eq!(bare(cmd), want);
        }
    }

    #[test]
    fn several_lines() {
        for (raw, want) in [
            ("ls  -la", vec!["ls  -la"]),
            ("gh api x |\n  jq -s '[.[] |\n    .a]'\n", vec!["gh api x | jq -s '[.[] |\n    .a]'"]),
            ("curl -s \\\n  -o a \\\n  b", vec!["curl -s -o a b"]),
            ("echo a\\\nb", vec!["echo ab"]),
            ("npm test &&\n\n  git push", vec!["npm test && git push"]),
            ("cd web\n\nnpm install\n# start it\nnpm run dev # here", vec!["cd web", "npm install", "npm run dev"]),
            ("echo \"it's\nfine\"\nls", vec!["echo \"it's\nfine\"", "ls"]),
        ] {
            assert_eq!(commands(raw), want, "{raw}");
        }
        for raw in ["for i in 1 2\ndo\necho $i\ndone", "cat <<X\nhi\nX", "echo 'open\nls", "(cd a\nls)", "f() {\nls\n}", " private\nls", "ls | while read x; do\necho $x\ndone"] {
            assert!(commands(raw).is_empty(), "{raw}");
        }
    }
}
