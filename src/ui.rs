//! `foreshell ui`: stats, connections and settings in the browser, from this machine only.
//!
//! Bound to 127.0.0.1 and guarded by a random token plus a Host check, so neither other users
//! nor web pages you visit can read your history or edit connections.
use crate::config::{self, Cfg, Home, Llm};
use crate::links::{self, Links, Problem};
use crate::store::Store;
use crate::util::{self, lock};
use crate::{board, providers, settings, stats};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub type Ask = Box<dyn Fn(&Value) -> Option<Value> + Send>;

pub struct App {
    pub home: Home,
    pub ask: Ask,                  // the daemon
    pub reload: Box<dyn Fn() + Send>, // have it read the settings again
}

type Answer = Result<Value, Problem>;

impl App {
    fn call(&self, path: &str, q: &Value) -> Option<Answer> {
        Some(match path {
            "/api/state" => self.state(),
            "/api/save" => self.save(q),
            "/api/delete" => self.delete(q),
            "/api/preview" => self.preview(q),
            "/api/test" => self.test(q),
            "/api/setting" => self.setting(q),
            "/api/ai" => self.ai(q),
            _ => return None,
        })
    }

    fn state(&self) -> Answer {
        let failed = |e: rusqlite::Error| Problem(format!("Couldn't read the history: {e}"));
        let store = Store::open(&self.home.db()).map_err(failed)?;
        let (mine, cfg) = (Links::open(&self.home.links()), self.home.load());
        let (events, llm) = (store.all().map_err(failed)?, &cfg["llm"]);
        let rows = links::learned(&stats::transitions(&events), 2);
        let finals = |c: &[String]| (self.ask)(&json!({"after": c}))?["after"].as_array().cloned();
        let typed = Cfg::of(&cfg);
        Ok(json!({
            "stats": stats::compute(&events, &store.usage().map_err(failed)?, util::now(), 30, 10),
            "groups": board::build(&rows, &mine.items, typed.starters, &finals),
            "problem": mine.error,
            "cutoff": (typed.min_next * 100.0).round() as i64,
            "settings": settings::as_json(&cfg),
            "ai": providers::status(&self.home, &typed.llm),
            "llm": {"enabled": llm["enabled"], "provider": llm["provider"], "url": llm["url"],
                    "model": llm["model"], "key_env": llm["key_env"]},
        }))
    }

    fn id(q: &Value) -> Result<Option<i64>, Problem> {
        match &q["id"] {
            Value::Null => Ok(None),
            v => v.as_i64().map(Some).ok_or("Bad request.".into()),
        }
    }

    fn save(&self, q: &Value) -> Answer {
        let score = q.get("score").cloned().unwrap_or(json!(links::DEFAULT_SCORE));
        Ok(Links::open(&self.home.links()).put(&q["when"], &q["then"], &score, Self::id(q)?)?.json())
    }

    fn delete(&self, q: &Value) -> Answer {
        let id = Self::id(q)?.ok_or(Problem::from("Bad request."))?;
        Ok(Links::open(&self.home.links()).remove(id)?.json())
    }

    /// What an unsaved connection would suggest after an example command.
    fn preview(&self, q: &Value) -> Answer {
        let (when, then, _) = links::validate(&q["when"], &q["then"], &json!(1))?;
        let example = util::head(q["example"].as_str().unwrap_or(""), 400);
        Ok(json!({"suggestion": links::suggest(&when, &then, example, &mut || Some("update readme".into()))}))
    }

    /// What foreshell would really offer, everything considered.
    fn test(&self, q: &Value) -> Answer {
        let text = |k: &str| util::head(q[k].as_str().unwrap_or(""), 400);
        (self.ask)(&json!({"history": [text("after")], "buffer": text("typed"), "k": 5}))
            .ok_or("The foreshell daemon isn't running. Start it with: foreshell start".into())
    }

    fn store(&self, cfg: &Value) -> Answer {
        self.home.save(cfg).map_err(|e| Problem(format!("Couldn't save the settings: {e}")))?;
        (self.reload)();
        Ok(json!({}))
    }

    fn setting(&self, q: &Value) -> Answer {
        let mut cfg = self.home.load();
        settings::put(&mut cfg, &q["name"], &q["value"])?;
        self.store(&cfg)
    }

    /// Switch the AI model, if the new one answers. Running a program of your own can only be
    /// set up on the command line: this page shouldn't be able to start programs.
    fn ai(&self, q: &Value) -> Answer {
        let mut cfg = self.home.load();
        let text = |k: &str| q[k].as_str().map(str::trim).filter(|s| !s.is_empty());
        match q["what"].as_str().unwrap_or("") {
            "off" => config::set(&mut cfg, "llm.enabled", json!(false)),
            what @ ("apple" | "ollama" | "server") => {
                let url = text("url").filter(|_| what == "server");
                let new = providers::choose(&cfg["llm"], what, url, text("model"), text("key_env"))?;
                let lc = Llm::of(&new);
                if providers::is_remote(&lc) && q["remote_ok"] != true {
                    return Ok(json!({"ask": providers::remote_warning(&lc)}));
                }
                providers::try_out(&self.home, &lc)?;
                cfg["llm"] = new;
            }
            _ => return Err("Choose Apple, Ollama, a server, or off.".into()),
        }
        self.store(&cfg)
    }
}

const PAGE: &str = include_str!("../web/index.html");

struct Site {
    app: Mutex<App>,
    token: String,
    port: u16,
}

fn send(s: &mut TcpStream, status: u16, kind: &str, extra: &str, body: &str) {
    let name = match status { 200 => "OK", 400 => "Bad Request", 403 => "Forbidden", _ => "Not Found" };
    let _ = write!(
        s,
        "HTTP/1.1 {status} {name}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n{extra}\r\n{body}",
        body.len()
    );
}

/// Equal, taking the same time wherever the difference is.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

impl Site {
    fn handle(&self, mut s: TcpStream) -> Option<()> {
        s.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        s.set_write_timeout(Some(Duration::from_secs(10))).ok()?;
        let mut input = BufReader::new(s.try_clone().ok()?);
        let mut head = String::new();
        let mut limited = input.by_ref().take(32_000);
        while !head.ends_with("\r\n\r\n") {
            if limited.read_line(&mut head).ok()? == 0 {
                return None;
            }
        }
        let mut lines = head.lines();
        let mut first = lines.next()?.split(' ');
        let (method, path) = (first.next()?, first.next()?);
        let headers: Vec<(String, &str)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.to_lowercase(), v.trim())).collect();
        let header = |k: &str| headers.iter().find(|h| h.0 == k).map_or("", |h| h.1);
        // DNS rebinding: a web page's own hostname pointing at us
        let ours = [format!("127.0.0.1:{}", self.port), format!("localhost:{}", self.port)].iter().any(|h| h == header("host"));
        let fail = |s: &mut TcpStream, status, why: &str| send(s, status, "application/json", "", &json!({"error": why}).to_string());
        if method == "GET" {
            if !ours || path.split('?').next() != Some("/") {
                send(&mut s, 404, "text/plain", "", "not found");
                return None;
            }
            // The page itself holds no data; the token is in the URL's #fragment.
            let nonce = util::random_token(12);
            let csp = format!(
                "Content-Security-Policy: default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; \
                 connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'\r\n"
            );
            send(&mut s, 200, "text/html; charset=utf-8", &csp, &PAGE.replace("__NONCE__", &nonce));
            return None;
        }
        // Read it all before refusing: closing early would lose the answer too.
        let n: u64 = header("content-length").parse().unwrap_or(0);
        let mut body = vec![];
        input.by_ref().take(n.min(100_000)).read_to_end(&mut body).ok()?;
        std::io::copy(&mut input.take(n.saturating_sub(100_000).min(1_000_000)), &mut std::io::sink()).ok()?;
        if method != "POST" || !ours || !same(header("x-foreshell-token"), &self.token) {
            fail(&mut s, 403, "Open the page again with: foreshell ui");
            return None;
        }
        if n > 100_000 {
            fail(&mut s, 404, "not found");
            return None;
        }
        let q: Value = if n == 0 { json!({}) } else { serde_json::from_slice(&body).unwrap_or_default() };
        if !q.is_object() {
            fail(&mut s, 400, "Bad request.");
            return None;
        }
        let answer = lock(&self.app).call(path, &q);
        match answer {
            None => fail(&mut s, 404, "not found"),
            Some(Ok(v)) => send(&mut s, 200, "application/json", "", &v.to_string()),
            Some(Err(e)) => fail(&mut s, 400, &e.0),
        }
        None
    }
}

/// Start answering. Returns the address to open.
pub fn serve(app: App, port: u16) -> std::io::Result<String> {
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    let port = listener.local_addr()?.port();
    let site = Arc::new(Site { app: Mutex::new(app), token: util::random_token(24), port });
    let url = format!("http://127.0.0.1:{port}/#{}", site.token);
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let site = site.clone();
            std::thread::spawn(move || site.handle(s));
        }
    });
    Ok(url)
}

pub fn open_browser(url: &str) {
    let opener = if cfg!(target_os = "macos") { "/usr/bin/open" } else { "xdg-open" };
    let _ = Command::new(opener).arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::Engine;
    use crate::store::Event;
    use crate::testing::{fake_server, Dir};
    use std::sync::atomic::{AtomicU32, Ordering};

    struct Site {
        base: String,
        token: String,
        reloads: Arc<AtomicU32>,
    }

    fn site(d: &Dir) -> Site {
        config::Home::ensure(&d.home());
        let ev = |ts: f64, c: &str| Event { ts, session: "s".into(), cmd: c.into(), exit: Some(0), source: "live".into(), ..Default::default() };
        let t = util::now() - 100.0;
        Store::open(&d.home().db()).unwrap().add_many(&[ev(t, "mkdir aa"), ev(t + 1.0, "cd aa"), ev(t + 2.0, "mkdir bb"), ev(t + 3.0, "cd bb")]).unwrap();
        let eng = Engine::open(d.home(), Cfg::of(&d.home().load()), false).unwrap();
        let reloads = Arc::new(AtomicU32::new(0));
        let r = reloads.clone();
        let app = App { home: d.home(), ask: Box::new(move |q| Some(eng.query(q))), reload: Box::new(move || { r.fetch_add(1, Ordering::Relaxed); }) };
        let url = serve(app, 0).unwrap();
        let (base, token) = url.split_once("/#").unwrap();
        Site { base: base.into(), token: token.into(), reloads }
    }

    impl Site {
        fn post(&self, path: &str, body: Value) -> (u16, Value) {
            self.raw(path, &body.to_string(), &self.token, None)
        }
        fn raw(&self, path: &str, body: &str, token: &str, host: Option<&str>) -> (u16, Value) {
            let mut r = ureq::post(&format!("{}{path}", self.base)).set("X-Foreshell-Token", token);
            if let Some(h) = host {
                r = r.set("Host", h);
            }
            let r = match r.send_string(body) {
                Ok(r) | Err(ureq::Error::Status(_, r)) => r,
                Err(e) => panic!("{e}"),
            };
            (r.status(), serde_json::from_str(&r.into_string().unwrap()).unwrap())
        }
    }

    #[test]
    fn only_the_owner_gets_in() {
        let d = Dir::new();
        let s = site(&d);
        let page = ureq::get(&s.base).call().unwrap();
        assert!(page.header("content-security-policy").unwrap().contains("default-src 'none'"));
        let text = page.into_string().unwrap();
        assert!(!text.contains(&s.token) && !text.contains("__NONCE__"));
        assert_eq!(s.raw("/api/state", "{}", "wrong", None).0, 403);
        assert_eq!(s.raw("/api/state", "{}", &s.token, Some("evil.com")).0, 403);
        assert!(ureq::get(&s.base).set("Host", "evil.com").call().is_err());
        assert!(ureq::get(&format!("{}/etc/passwd", s.base)).call().is_err());
        assert_eq!(s.raw("/api/state", "[1", &s.token, None).0, 400);
        assert_eq!(s.raw("/api/state", &"x".repeat(100_001), &s.token, None).0, 404);
        assert_eq!(s.post("/api/nope", json!({})).0, 404);
    }

    #[test]
    fn connections_and_settings() {
        let d = Dir::new();
        let s = site(&d);
        let (code, st) = s.post("/api/state", json!({}));
        assert!(code == 200 && st["stats"]["commands"] == 4 && st["cutoff"] == 30 && st["settings"].as_array().unwrap().len() == 10);
        assert!(st["groups"].as_array().unwrap().iter().any(|g| g["when"] == "mkdir {a}"));
        let (_, x) = s.post("/api/save", json!({"when": "mkdir {a}", "then": "ls {a}", "score": 95}));
        assert_eq!(x["id"], 1);
        assert_eq!(s.post("/api/test", json!({"after": "mkdir zz"})).1["candidates"][0]["cmd"], "ls zz");
        assert_eq!(s.post("/api/preview", json!({"when": "mkdir {a}", "then": "cd {a}", "example": "mkdir q"})).1["suggestion"], "cd q");
        assert!(s.post("/api/save", json!({"when": "mkdir {a}", "then": "cd {b}"})).1["error"].as_str().unwrap().contains("{b}"));
        assert_eq!(s.post("/api/delete", json!({"id": 1})).0, 200);
        assert_eq!(s.post("/api/delete", json!({"id": 1})).0, 400);
        assert_eq!(s.post("/api/setting", json!({"name": "options", "value": 7})).0, 200);
        assert!(Cfg::of(&d.home().load()).count == 7 && s.reloads.load(Ordering::Relaxed) == 1);
        assert_eq!(s.post("/api/setting", json!({"name": "options", "value": 70})).0, 400);
    }

    #[test]
    fn choosing_the_ai() {
        let (d, srv) = (Dir::new(), fake_server());
        let s = site(&d);
        assert_eq!(s.post("/api/ai", json!({"what": "command", "url": "touch /tmp/x"})).0, 400); // never from a web page
        let (_, r) = s.post("/api/ai", json!({"what": "server", "url": "https://ai.example.com/v1"}));
        assert!(r["ask"].as_str().unwrap().contains("not on this computer") && !d.home().config().exists());
        assert_eq!(s.post("/api/ai", json!({"what": "server", "url": srv.url})).0, 200);
        assert_eq!(Cfg::of(&d.home().load()).llm.url.unwrap(), srv.url);
        assert_eq!(s.post("/api/ai", json!({"what": "off"})).0, 200);
        assert!(!Cfg::of(&d.home().load()).llm.enabled);
    }
}
