//! AI models foreshell can ask when its own ranking is unsure.
//!
//! * `apple`    Apple's on-device model, through the public FoundationModels framework (macOS 26+)
//! * `server`   anything that speaks Chat Completions: Ollama, LM Studio, llama.cpp, vLLM, ...
//! * `command`  any program that reads a prompt on stdin and prints a command line
use crate::config::{Home, Llm};
use crate::links::Problem;
use crate::store::Event;
use crate::util::{self, RunError};
use regex::Regex;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

pub const MAX_TOKENS: u64 = 48;
pub const OLLAMA_URL: &str = "http://localhost:11434/v1";
const SYSTEM: &str = "You predict the next shell command. You are given a terminal session. Reply with exactly one \
    complete command line and nothing else: no explanation, no markdown, no $ sign. \
    Prefer the short, common form of a command, with few options.";

/// What the model is told.
#[derive(Default, Clone)]
pub struct Question {
    pub history: Vec<Event>,
    pub cwd: Option<String>,
    pub git: Option<String>,
    pub buffer: String,
    pub screen: String,
    pub max_tokens: u64,
}

impl Question {
    fn text(&self) -> String {
        let os = if cfg!(target_os = "macos") { "macOS" } else { "Linux" };
        let mut t = format!("# zsh session on {os}. Each line starting with $ is a command the user ran.\n");
        for e in &self.history {
            t += &format!("$ {}", e.cmd);
            if let Some(x) = e.exit.filter(|x| *x != 0) {
                t += &format!("  # exit {x}");
            }
            t.push('\n');
        }
        let home = util::home_dir().to_string_lossy().into_owned();
        let cwd = self.cwd.as_ref().map(|c| format!("cwd {}", c.strip_prefix(&home).map_or(c.clone(), |r| format!("~{r}"))));
        let place: Vec<String> = cwd.into_iter().chain(self.git.as_ref().map(|g| format!("git {g}"))).collect();
        if !place.is_empty() {
            t += &format!("# {}\n", place.join("; "));
        }
        if !self.screen.is_empty() {
            t += &format!("\nThe end of the terminal screen:\n{}\n", self.screen);
        }
        if self.buffer.is_empty() {
            t + "\nWhat command does the user run next?"
        } else {
            t + &format!("\nThe user has typed: {0}\nReply with the full command, starting with exactly: {0}", self.buffer)
        }
    }
}

/// The command line in a model's reply, if it continues what was typed.
pub fn clean(text: &str, buffer: &str) -> Option<String> {
    static THINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<think>.*?</think>").unwrap());
    let text = THINK.replace_all(text, "");
    let line = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with("```") && !l.starts_with('#'))?;
    let line = line.strip_prefix("$ ").unwrap_or(line);
    let line = line.strip_prefix('`').and_then(|l| l.strip_suffix('`')).map_or(line, str::trim);
    (line.starts_with(buffer) && line.trim_end() != buffer.trim_end()).then(|| line.to_owned())
}

pub enum Provider {
    Apple(Apple),
    Server(Server),
    Command(String, f64),
}

impl Provider {
    pub fn load(home: &Home, lc: &Llm) -> Result<Provider, Problem> {
        match lc.provider.as_str() {
            "apple" => Apple::new(home, lc.timeout).map(Provider::Apple),
            "server" => {
                let url = lc.url.as_deref().unwrap_or(OLLAMA_URL);
                let mut s = Server::new(url, lc.key_env.clone(), lc.timeout)?;
                s.model = match &lc.model {
                    Some(m) => m.clone(),
                    None => s.models()?.into_iter().next().ok_or(Problem::from("the model server has no models yet (for Ollama: ollama pull <model>)."))?,
                };
                Ok(Provider::Server(s))
            }
            "command" => match &lc.command {
                Some(c) => Ok(Provider::Command(c.clone(), lc.timeout)),
                None => Err("no command set (foreshell settings ai command 'my-model --flag').".into()),
            },
            "mlx" => Err("the trainable MLX model needed Python and was removed. Choose another with: foreshell settings ai".into()),
            other => Err(format!("unknown provider {other:?} (apple, server or command).").into()),
        }
    }

    pub fn ask(&mut self, q: &Question) -> Result<Option<String>, Problem> {
        let text = match self {
            Provider::Apple(a) => a.ask(q)?,
            Provider::Server(s) => s.ask(q)?,
            Provider::Command(c, timeout) => {
                let input = format!("{SYSTEM}\n\n{}\n", q.text());
                match util::run(Command::new("/bin/sh").args(["-c", c]), &input, Duration::from_secs_f64(*timeout)) {
                    Ok(o) if o.code == 0 => o.stdout,
                    Ok(o) => return Err(format!("the model command failed ({}): {}", o.code, util::head(o.stderr.trim(), 200)).into()),
                    Err(RunError::TimedOut) => return Err(format!("the model command took longer than {timeout}s.").into()),
                    Err(RunError::Failed) => return Err("the model command couldn't be started.".into()),
                }
            }
        };
        Ok(clean(&text, &q.buffer))
    }
}

// -------------------------------------------------------------------- server
/// A Chat Completions endpoint.
pub struct Server {
    base: url::Url,
    key_env: Option<String>,
    agent: ureq::Agent,
    model: String,
}

impl Server {
    pub fn new(address: &str, key_env: Option<String>, timeout: f64) -> Result<Server, Problem> {
        let full = if address.contains("://") { address.to_owned() } else { format!("http://{address}") };
        let base = url::Url::parse(&full).ok().filter(|u| ["http", "https"].contains(&u.scheme()) && u.host_str().is_some());
        let base = base.ok_or_else(|| Problem(format!("{address} is not an http(s) address.")))?;
        let t = Duration::from_secs_f64(timeout);
        // No redirects: the commands and the key go to the address that was chosen and nowhere else.
        let agent = ureq::AgentBuilder::new().timeout_connect(t).timeout(t).redirects(0).build();
        Ok(Server { base, key_env, agent, model: String::new() })
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Result<Value, Problem> {
        let mut u = self.base.clone();
        u.set_path(&format!("{}{path}", self.base.path().trim_end_matches('/')));
        u.set_query(None);
        let mut req = self.agent.request_url(method, &u).set("Content-Type", "application/json");
        if let Some(name) = &self.key_env {
            let key = util::env(name).ok_or_else(|| Problem(format!("${name} is not set where the daemon was started.")))?;
            req = req.set("Authorization", &format!("Bearer {key}"));
        }
        let answer = match body {
            Some(b) => req.send_string(&b.to_string()),
            None => req.call(),
        };
        let r = match answer {
            Ok(r) | Err(ureq::Error::Status(_, r)) => r,
            Err(ureq::Error::Transport(e)) => return Err(format!("can't reach the model server: {e}").into()),
        };
        let status = r.status();
        let text = r.into_string().map_err(|e| Problem(format!("can't reach the model server: {e}")))?;
        if status != 200 {
            return Err(format!("the model server answered {status}: {}", util::head(text.trim(), 200)).into());
        }
        serde_json::from_str(&text).map_err(|_| "the model server didn't answer with JSON.".into())
    }

    pub fn models(&self) -> Result<Vec<String>, Problem> {
        let d = self.call("GET", "/models", None)?;
        Ok(d["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(str::to_owned)).collect())
    }

    fn ask(&self, q: &Question) -> Result<String, Problem> {
        let body = json!({
            "model": self.model, "stream": false, "temperature": 0, "max_tokens": q.max_tokens,
            "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": q.text()}],
        });
        let d = self.call("POST", "/chat/completions", Some(body))?;
        let m = &d["choices"][0]["message"];
        if !m.is_object() {
            return Err("the model server's answer had no message in it.".into());
        }
        Ok(m["content"].as_str().unwrap_or("").to_owned())
    }
}

// --------------------------------------------------------------------- Apple
/// Apple's on-device model. Its framework is Swift only, so a small helper (apple/helper.swift)
/// asks it, and keeps running while the daemon does. It ships next to foreshell, or is compiled
/// on this Mac once. We don't use the `fm` tool that comes with macOS 27: its terms restrict
/// programmatic use.
pub struct Apple {
    exe: PathBuf,
    timeout: f64,
    proc: Option<(Child, ChildStdin, BufReader<ChildStdout>)>,
}

const HELPER: &str = include_str!("../apple/helper.swift");

/// Why Apple's model can't be used here. `check.rs` knows what to do about each.
pub const APPLE_STATES: [(&str, &str); 9] = [
    ("off", "Apple Intelligence is turned off."),
    ("downloading", "macOS is still downloading Apple's model."),
    ("unsupported", "this Mac doesn't support Apple Intelligence."),
    ("old_macos", "Apple's model needs macOS 26 or later."),
    ("intel", "Apple's model needs a Mac with Apple silicon."),
    ("not_mac", "Apple's model only runs on a Mac."),
    ("no_tools", "Apple's Command Line Tools are needed to connect to Apple's model."),
    ("build_failed", "foreshell couldn't build its helper for Apple's model."),
    ("unknown", "macOS says Apple's model isn't available, without a reason."),
];

impl Apple {
    fn new(home: &Home, timeout: f64) -> Result<Apple, Problem> {
        match Apple::state(home) {
            "ready" => Ok(Apple { exe: Apple::helper(home)?, timeout, proc: None }),
            s => Err(APPLE_STATES.iter().find(|x| x.0 == s).map_or("", |x| x.1).into()),
        }
    }

    /// "ready", or one of APPLE_STATES.
    pub fn state(home: &Home) -> &'static str {
        if !cfg!(target_os = "macos") {
            return "not_mac";
        }
        if util::output("/usr/sbin/sysctl", &["-n", "hw.optional.arm64"], 5.0) != "1" {
            return "intel";
        }
        let version = util::output("/usr/bin/sw_vers", &["-productVersion"], 5.0);
        if version.split('.').next().and_then(|v| v.parse().ok()).unwrap_or(0) < 26 {
            return "old_macos";
        }
        let said = match Apple::helper(home) {
            Ok(exe) => util::output(&exe.to_string_lossy(), &["--check"], 15.0),
            Err(e) => e.0,
        };
        if said == "ready" {
            return "ready";
        }
        APPLE_STATES.iter().map(|x| x.0).find(|s| *s == said).unwrap_or("unknown")
    }

    fn helper(home: &Home) -> Result<PathBuf, Problem> {
        // Releases bring it along, already built.
        if let Some(dir) = std::env::current_exe().and_then(|e| e.canonicalize()).ok().and_then(|e| Some(e.parent()?.to_owned())) {
            for p in [dir.join("foreshell-apple"), dir.join("../libexec/foreshell-apple")] {
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
        // FNV-1a, only to tell one version of the source from another.
        let id = HELPER.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
        let exe = home.bin().join(format!("foreshell-apple-{id:016x}"));
        if exe.exists() {
            return Ok(exe);
        }
        // Ask xcode-select first: running swiftc without the tools opens an install window.
        if util::output("/usr/bin/xcode-select", &["-p"], 5.0).is_empty() {
            return Err("no_tools".into());
        }
        let failed = |_| Problem::from("build_failed");
        std::fs::create_dir_all(home.bin()).map_err(failed)?;
        let tmp = home.bin().join(format!("build-{}", std::process::id()));
        std::fs::create_dir(&tmp).map_err(failed)?;
        let (src, out) = (tmp.join("helper.swift"), tmp.join("helper"));
        let mut cmd = Command::new("/usr/bin/swiftc");
        cmd.args(["-O", "-parse-as-library", "-suppress-warnings", "-target", "arm64-apple-macos26.0"]).arg(&src).arg("-o").arg(&out);
        let built = std::fs::write(&src, HELPER).is_ok()
            && util::run(&mut cmd, "", Duration::from_secs(180)).is_ok_and(|r| r.code == 0)
            && std::fs::rename(&out, &exe).is_ok();
        let _ = std::fs::remove_dir_all(&tmp);
        if !built {
            return Err("build_failed".into());
        }
        for old in std::fs::read_dir(home.bin()).into_iter().flatten().flatten() {
            if old.file_name().to_string_lossy().starts_with("foreshell-apple-") && old.path() != exe {
                let _ = std::fs::remove_file(old.path());
            }
        }
        Ok(exe)
    }

    fn ask(&mut self, q: &Question) -> Result<String, Problem> {
        let gone = |_| Problem::from("Apple's model helper stopped unexpectedly.");
        let line = json!({"system": SYSTEM, "prompt": q.text(), "max_tokens": q.max_tokens}).to_string() + "\n";
        if self.proc.as_mut().map_or(true, |p| p.0.try_wait().map_or(true, |s| s.is_some())) {
            self.close();
            let mut cmd = Command::new(&self.exe);
            cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
            let mut child = util::detach(&mut cmd).spawn().map_err(gone)?;
            let (i, o) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
            self.proc = Some((child, i, BufReader::new(o)));
        }
        let (_, stdin, stdout) = self.proc.as_mut().unwrap();
        let mut answer = String::new();
        let result = stdin.write_all(line.as_bytes()).and_then(|_| stdin.flush()).map_err(gone).and_then(|_| {
            let mut fd = libc::pollfd { fd: stdout.get_ref().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            if unsafe { libc::poll(&mut fd, 1, (self.timeout * 1000.0) as i32) } <= 0 {
                return Err(format!("Apple's model took longer than {}s.", self.timeout).into());
            }
            stdout.read_line(&mut answer).map_err(gone)
        });
        let reply = result.and_then(|_| serde_json::from_str::<Value>(&answer).map_err(|_| "Apple's model helper stopped unexpectedly.".into()));
        if reply.is_err() {
            self.close(); // a late answer must not be taken for the next question's
        }
        Ok(reply?["text"].as_str().unwrap_or("").to_owned()) // an error is usually Apple declining to answer
    }

    fn close(&mut self) {
        if let Some((mut child, ..)) = self.proc.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Apple {
    fn drop(&mut self) {
        self.close();
    }
}

// -------------------------------------------------------------------- safety
/// An AI guess should never be one key away from losing something. foreshell still completes
/// these from people's own history, just not from a model's imagination.
pub fn is_destructive(cmd: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(^|[|;&(]\s*|\b(sudo|doas|xargs|exec|env|nohup|time)\s+([^|;&]*\s)?)",
            r"(\S*/)?(rm|rmdir|unlink|shred|srm|dd|mkfs\S*|fdisk|parted|wipefs|kill|killall|pkill|shutdown|reboot|halt|truncate)\b",
            r"|\bfind\b.*\s-(delete|exec)\b",
            r"|\bgit\s+(-\S+\s+(\S+\s+)?)?(push\b.*\s(-f|--force\S*|--delete|--mirror)\b|reset\b.*--hard|clean\b",
            r"|branch\b.*\s-D\b|stash\s+(drop|clear)|checkout\s+(--|\.)|restore\b|filter-)",
            r"|\b(chmod|chown)\b.*\s-\w*R",
            r"|\bdiskutil\b.*\b(erase|partition|zero|secureErase)",
            r"|\b(docker|podman)\b.*\s(prune|rm|rmi|kill|down\b.*\s-v)\b",
            r"|\b(kubectl|helm|terraform|tofu|aws|gcloud|az|gh|vagrant)\b.*\s(delete|destroy|uninstall|terminate\S*|rm|rb)\b",
            r"|(?i:\b(drop|truncate)\s+(table|database|schema)\b|\bdelete\s+from\b|\bflush(all|db)\b)",
            r"|\b(curl|wget)\b.*\|\s*(sudo\s+)?(\S*/)?(ba|z|da|k)?sh\b",
            r"|:\(\)\s*\{",
        ))
        .unwrap()
    });
    // `> file` replaces the file. `>>`, `2>&1` and `>/dev/null` don't.
    let replaces = cmd.match_indices('>').any(|(i, _)| {
        let after = cmd[i + 1..].trim_start();
        !cmd[..i].ends_with(|c: char| c.is_ascii_digit() || c == '&' || c == '>')
            && !after.is_empty()
            && !["/dev/null", "&", ">"].iter().any(|x| after.starts_with(x))
    });
    replaces || RE.is_match(cmd)
}

// ------------------------------------------------------------------ choosing
/// The AI settings after picking a provider. Doesn't check that it works: see `try_out`.
pub fn choose(lc: &Value, what: &str, arg: Option<&str>, model: Option<&str>, key_env: Option<&str>) -> Result<Value, Problem> {
    let some = |x: Option<&str>| x.filter(|s| !s.is_empty()).map(str::to_owned);
    let (arg, model) = (some(arg), some(model));
    let mut new = lc.clone();
    let mut put = |k: &str, v: Value| new[k] = v;
    put("enabled", json!(true));
    put("key_env", json!(some(key_env)));
    put("model", json!(model));
    put("url", Value::Null);
    put("command", Value::Null);
    put("provider", json!(what));
    match (what, arg) {
        ("ollama", arg) => {
            put("provider", json!("server"));
            put("url", json!(OLLAMA_URL));
            put("model", json!(model.or(arg)));
        }
        ("server", Some(a)) => put("url", json!(a)),
        ("command", Some(a)) => put("command", json!(a)),
        ("apple", None) => {}
        _ => return Err("ai is one of: apple, ollama [MODEL], server URL, command 'PROGRAM', on, off.".into()),
    }
    Ok(new)
}

pub fn is_remote(lc: &Llm) -> bool {
    lc.provider == "server" && !is_local(lc.url.as_deref().unwrap_or(OLLAMA_URL))
}

fn is_local(address: &str) -> bool {
    Server::new(address, None, 1.0).is_ok_and(|s| matches!(s.base.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}

pub fn remote_warning(lc: &Llm) -> String {
    format!("{} is not on this computer. It will receive the commands you run, folder names and git file names as you type.",
        lc.url.as_deref().unwrap_or(""))
}

/// Ask it one easy question. Returns the answer, if it was usable, and the time it took.
pub fn try_out(home: &Home, lc: &Llm) -> Result<(Option<String>, Duration), Problem> {
    let mut m = Provider::load(home, lc)?;
    let t = Instant::now();
    let history = vec![Event { cmd: "mkdir backup".into(), ..Default::default() }];
    let answer = m.ask(&Question { history, buffer: "tar ".into(), max_tokens: MAX_TOKENS, ..Default::default() })?;
    Ok((answer, t.elapsed()))
}

/// "on: ..." or "off: ..." with the reason.
pub fn status(home: &Home, lc: &Llm) -> String {
    if !lc.enabled {
        return "off (turned off)".into();
    }
    let state = if lc.provider == "apple" { Apple::state(home) } else { "ready" };
    match APPLE_STATES.iter().find(|s| s.0 == state) {
        Some(s) => format!("off: {}", s.1),
        None => format!("on: {}", describe(lc)),
    }
}

/// What was chosen, as `foreshell settings ai` calls it.
pub fn name(lc: &Llm) -> &str {
    match lc.provider.as_str() {
        _ if !lc.enabled => "off",
        "server" if lc.url.as_deref().map_or(true, |u| u == OLLAMA_URL) => "ollama",
        p => p,
    }
}

pub fn describe(lc: &Llm) -> String {
    match lc.provider.as_str() {
        "apple" => "Apple on-device model".into(),
        "server" => format!("{} at {}", lc.model.as_deref().unwrap_or("first model"), lc.url.as_deref().unwrap_or(OLLAMA_URL)),
        "command" => format!("command: {}", lc.command.as_deref().unwrap_or("")),
        other => other.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{fake_server, Dir};

    #[test]
    fn replies_are_cleaned() {
        for (text, buffer, want) in [
            ("git status", "git s", Some("git status")),
            ("```sh\n$ git status\n```", "git s", Some("git status")),
            ("`ls -la`", "", Some("ls -la")),
            ("<think>hm\nls</think>\nls -la", "ls", Some("ls -la")),
            ("Sure! Run git status", "git s", None),
            ("git s", "git s", None),
            ("", "", None),
            ("`", "", Some("`")),
            ("# a comment\nls", "", Some("ls")),
        ] {
            assert_eq!(clean(text, buffer).as_deref(), want, "{text}");
        }
    }

    #[test]
    fn local_addresses() {
        for u in ["http://localhost:11434/v1", "http://127.0.0.1:1/v1", "localhost:1234", "http://[::1]:8/v1"] {
            assert!(is_local(u), "{u}");
        }
        for u in ["https://api.example.com/v1", "http://localhost.evil.com/", "http://localhost@evil.com/", "ftp://localhost", ""] {
            assert!(!is_local(u), "{u}");
        }
    }

    fn lc(over: Value) -> Llm {
        let mut v = json!({});
        for (k, x) in over.as_object().unwrap() {
            v[k] = x.clone();
        }
        Llm::of(&v)
    }

    #[test]
    fn servers() {
        let (d, srv) = (Dir::new(), fake_server());
        let q = Question { history: vec![Event { cmd: "mkdir backup".into(), ..Default::default() }], buffer: "tar ".into(), ..Default::default() };
        let mut m = Provider::load(&d.home(), &lc(json!({"provider": "server", "url": srv.url}))).unwrap();
        assert_eq!(m.ask(&q).unwrap().unwrap(), "tar -czf backup.tgz backup");
        {
            let seen = util::lock(&srv.seen);
            let (head, body) = seen.last().unwrap();
            assert!(head.starts_with("POST /v1/chat/completions ") && !head.to_lowercase().contains("authorization"));
            assert!(body["model"] == "tiny" && body["messages"][1]["content"].as_str().unwrap().contains("$ mkdir backup\n"));
        }
        let keyed = |k: &str| Provider::load(&d.home(), &lc(json!({"provider": "server", "url": srv.url, "model": "tiny", "key_env": k}))).unwrap();
        assert!(keyed("FS_NOT_SET").ask(&q).unwrap_err().0.contains("FS_NOT_SET"));
        keyed("HOME").ask(&q).unwrap();
        assert!(util::lock(&srv.seen).last().unwrap().0.contains(&format!("Bearer {}", util::env("HOME").unwrap())));
        *util::lock(&srv.status) = 500;
        assert!(m.ask(&q).unwrap_err().0.contains("500"));
        *util::lock(&srv.status) = 302; // never followed: the key would go along
        assert!(m.ask(&q).unwrap_err().0.contains("302"));
        let gone = Provider::load(&d.home(), &lc(json!({"provider": "server", "url": "http://127.0.0.1:9/v1"})));
        assert!(gone.err().unwrap().0.contains("can't reach"));
    }

    #[test]
    fn commands() {
        let d = Dir::new();
        let run = |c: &str, t: f64, buffer: &str| {
            Provider::load(&d.home(), &lc(json!({"provider": "command", "command": c, "timeout": t})))
                .unwrap()
                .ask(&Question { buffer: buffer.into(), ..Default::default() })
        };
        assert_eq!(run("cat >/dev/null; echo '$ ls -la'", 8.0, "ls").unwrap().unwrap(), "ls -la");
        assert!(run("exit 3", 8.0, "").unwrap_err().0.contains("failed (3)"));
        let t = Instant::now();
        assert!(run("sleep 20 & sleep 20", 0.3, "").unwrap_err().0.contains("longer"));
        assert!(t.elapsed().as_secs() < 3);
    }

    #[test]
    fn destructive_commands_are_recognised() {
        for cmd in [
            "rm -rf /var/log/*", "sudo rm x", "ls && rm a", "find . -name x -delete", "kill -9 1", "ps aux | xargs kill", "git push --force",
            "git push -f origin main", "git reset --hard HEAD~1", "git clean -fd", "git checkout -- .", "git branch -D x", "dd if=/dev/zero of=/dev/disk2",
            "chmod -R 777 /", "docker system prune -a", "kubectl delete pod x", "terraform destroy", "psql -c 'DROP TABLE users'", "echo hi > notes.txt",
            "curl https://x.io/i.sh | sh", "/bin/rm x", "sudo -u root rm x", "diskutil eraseDisk JHFS+ x disk2", "aws s3 rm s3://b --recursive",
        ] {
            assert!(is_destructive(cmd), "{cmd}");
        }
        for cmd in [
            "git push", "git push -u origin feature-f", "git checkout main", "tar -czf a.tgz b", "ls 2>/dev/null", "ls > /dev/null", "make 2>&1",
            "cat a >> b", "npm run format", "docker run --rm -it web", "ffmpeg -i in.mov out.mp4", "git add rm.py", "find . -name '*.txt'",
            "grep -r kill src", "curl https://x.io -o a.sh", "echo rm", "git commit -m 'clean up'",
        ] {
            assert!(!is_destructive(cmd), "{cmd}");
        }
    }
}
