//! The background process that answers shells over a Unix socket, and talking to it.
//!
//! One request per line, fields separated by \x1f, newlines inside fields written as \x1e:
//!
//!     R <sid> <exit> <ms> <cwd> <cmd>    a command ran (no reply)
//!     P <sid> <reqid> <cwd> <buffer>     predict: "S <reqid> <suggestion> <list mode> <option>...",
//!                                        and a second "S" if the AI model finds something better
//!     p ...                              the same, but reply once and hang up (bash)
//!     w ...                              like p, but may wait for the AI model when there's
//!                                        nothing else to offer (bash: the right arrow)
//!     T <sid> <tmux socket> <pane>       where this shell's screen can be read
//!     A <sid> <typed length> <text>      a suggestion, or part of it, was accepted
//!     D <sid> <text>                     a suggestion was dismissed (zsh)
//!     C                                  how to behave: "C <key that dismisses> <flicker>" (zsh)
//!     F <token> <step>                   time the next frame of the flicker: "F <token> <step + 1>
//!                                        <strength>" when it's due, nothing when it's off (zsh)
//!     Q <json>                           a question from the command line, JSON reply
//!     PING                               reply PONG and the process id
use crate::config::{Cfg, Home};
use crate::engine::{Engine, Shell, RS, US};
use crate::util::{self, log};
use crate::store;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};
#[cfg(test)]
use std::sync::Arc;
use std::time::Duration;

/// When to draw the next frame of the flicker, and how strong it is then, 0 to 100. At 0 it's over.
/// The characters light up one after another during the first steps, see LIGHTING in the plugin.
fn flicker(how: &str, step: u32) -> Option<(Duration, u32)> {
    const LIGHTING: u32 = 16;
    const BRIEF: u32 = 22; // about two seconds: burns for half of it, then dies down
    const REST: u32 = 5 * 60 * 1000 / 120; // nobody is looking after five minutes without a key
    let burning = step.saturating_sub(LIGHTING);
    match how {
        "always" | "brief" if step < LIGHTING => Some((Duration::from_millis(30), 100)),
        "always" => Some((Duration::from_millis(120), if burning < REST { 100 } else { 0 })),
        "brief" => Some((Duration::from_millis(90), (BRIEF.saturating_sub(burning + 1) * 200 / BRIEF).min(100))),
        _ => None,
    }
}

fn handle(eng: &Engine, stream: UnixStream) {
    let Ok(out) = stream.try_clone() else { return };
    let shell = Shell::new(Box::new(out));
    let mut input = BufReader::new(stream);
    let mut raw = Vec::new();
    while { raw.clear(); input.read_until(b'\n', &mut raw).is_ok_and(|n| n > 0) } {
        let line = String::from_utf8_lossy(&raw);
        let f: Vec<String> = line.trim_end_matches(['\r', '\n']).split(US).map(|x| x.replace(RS, "\n")).collect();
        let rest = |i: usize| f[i..].join(&US.to_string());
        match (f[0].as_str(), f.len()) {
            ("R", 6..) => eng.record(&f[1], &f[2], &f[3], &f[4], &rest(5)),
            ("T", 4..) => eng.tmux(&f[1], &f[2], &f[3]),
            ("A", 4..) => eng.accepted(&f[1], &f[2], &rest(3)),
            ("D", 3..) => eng.dismissed(&f[1], &rest(2)),
            (kind @ ("P" | "p" | "w"), 5..) => {
                eng.answer(&shell, &f[1], &f[2], &f[3], &rest(4), kind);
                if kind != "P" {
                    return;
                }
            }
            ("C", _) => shell.send(&["C".into(), eng.cfg.dismiss.clone(), eng.cfg.flicker.clone()]),
            ("F", 3..) => {
                let step = f[2].parse().unwrap_or(0).min(1_000_000);
                if let Some((wait, strength)) = flicker(&eng.cfg.flicker, step) {
                    let (shell, token) = (shell.clone(), f[1].clone());
                    std::thread::spawn(move || {
                        std::thread::sleep(wait);
                        shell.send(&["F".into(), token, (step + 1).to_string(), strength.to_string()]);
                    });
                }
            }
            ("Q", 2..) => {
                let q: Value = serde_json::from_str(&rest(1)).unwrap_or_default();
                return shell.send(&[eng.query(&q).to_string()]);
            }
            ("PING", _) => shell.send(&["PONG".into(), std::process::id().to_string()]),
            _ => {}
        }
        if !shell.alive.load(Ordering::Relaxed) {
            return;
        }
    }
}

/// Where this program will still be after an update: Homebrew keeps each version in its own
/// folder and points `opt` at the current one.
pub fn stable_exe() -> PathBuf {
    let exe = std::env::current_exe().and_then(|e| e.canonicalize()).unwrap_or_else(|_| "foreshell".into());
    let text = exe.to_string_lossy();
    if let Some((prefix, rest)) = text.split_once("/Cellar/") {
        let mut parts = rest.splitn(3, '/');
        if let (Some(name), Some(_), Some(tail)) = (parts.next(), parts.next(), parts.next()) {
            let opt = Path::new(prefix).join("opt").join(name).join(tail);
            if opt.exists() {
                return opt;
            }
        }
    }
    exe
}

/// Put the shell plugins where the startup files expect them.
pub fn install_shell_scripts(home: &Home) {
    for (shell, text) in PLUGINS {
        let to = home.script(shell);
        let _ = std::fs::create_dir_all(to.parent().unwrap());
        if std::fs::read_to_string(&to).ok().as_deref() != Some(text) {
            let _ = std::fs::write(&to, text);
        }
    }
}

pub const PLUGINS: [(&str, &str); 2] = [("zsh", include_str!("../shell/foreshell.zsh")), ("bash", include_str!("../shell/foreshell.bash"))];

static STOP: AtomicI32 = AtomicI32::new(-1);
extern "C" fn on_signal(_: libc::c_int) {
    unsafe { libc::write(STOP.load(Ordering::Relaxed), b"x".as_ptr().cast(), 1) };
}

pub fn serve(home: Home) -> i32 {
    home.ensure();
    let Ok(guard) = std::fs::File::create(home.dir().join("daemon.lock")) else {
        log(&format!("can't write to {}", home.dir().display()));
        return 1;
    };
    if unsafe { libc::flock(guard.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        log("another daemon is running");
        return 0;
    }
    let sock = home.sock();
    if UnixStream::connect(&sock).is_ok() {
        log("socket already served");
        return 0;
    }
    let _ = std::fs::remove_file(&sock);
    let mut ends = [0; 2];
    unsafe {
        libc::pipe(ends.as_mut_ptr());
        for fd in ends {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        STOP.store(ends[1], Ordering::Relaxed);
        let handler = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGHUP, libc::SIG_IGN);
    }
    install_shell_scripts(&home);
    let eng = match Engine::open(home.clone(), Cfg::of(&home.load()), true) {
        Ok(e) => e,
        Err(e) => {
            log(&format!("can't open {}: {e}", home.db().display()));
            return 1;
        }
    };
    let old = unsafe { libc::umask(0o077) }; // only this user may connect
    let listener = UnixListener::bind(&sock);
    unsafe { libc::umask(old) };
    let listener = match listener {
        Ok(l) => l,
        Err(e) => {
            log(&format!("can't listen on {}: {e}", sock.display()));
            return 1;
        }
    };
    let _ = std::fs::write(home.pidfile(), std::process::id().to_string());
    log(&format!("foreshell {} listening on {}", env!("CARGO_PKG_VERSION"), sock.display()));

    let e = eng.clone();
    std::thread::spawn(move || {
        for s in listener.incoming() {
            match s {
                Ok(s) => {
                    let e = e.clone();
                    std::thread::spawn(move || handle(&e, s));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(100)),
            }
        }
    });
    let e = eng.clone();
    std::thread::spawn(move || {
        let id = |p: &Path| p.metadata().ok().map(|m| (m.ino(), m.mtime()));
        let exe = stable_exe();
        let started_as = id(&exe);
        loop {
            if e.cfg.all_tabs {
                e.follow_history_files(&store::default_history_files());
            }
            std::thread::sleep(Duration::from_secs(60));
            if id(&exe) != started_as {
                log("foreshell was updated, making way for the new version");
                on_signal(0); // the shells start it again
            }
        }
    });

    let mut b = [0u8];
    while unsafe { libc::read(ends[0], b.as_mut_ptr().cast(), 1) } < 0 {}
    log("shutting down");
    eng.save();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(home.pidfile());
    0 // leaving closes every connection, so the shells notice at once
}

// ------------------------------------------------------------- talking to it
pub fn request(sock: &Path, text: &str, secs: f64) -> Option<String> {
    let mut s = UnixStream::connect(sock).ok()?;
    let t = Some(Duration::from_secs_f64(secs));
    s.set_read_timeout(t).ok()?;
    s.set_write_timeout(t).ok()?;
    s.write_all(text.as_bytes()).ok()?;
    let mut line = Vec::new();
    BufReader::new(s).read_until(b'\n', &mut line).ok()?;
    line.ends_with(b"\n").then(|| String::from_utf8_lossy(&line).trim_end_matches('\n').to_owned())
}

pub fn query(home: &Home, q: &Value, secs: f64) -> Option<Value> {
    serde_json::from_str(&request(&home.sock(), &format!("Q{US}{q}\n"), secs)?).ok()
}

/// For bash: pass the lines on stdin to the daemon and print what it answers.
pub fn talk(sock: &str) -> i32 {
    let mut text = String::new();
    let answer = std::io::stdin().read_to_string(&mut text).ok().and_then(|_| request(Path::new(sock), &text, 10.0));
    match answer {
        Some(a) => {
            writeln!(std::io::stdout(), "{a}").is_err() as i32
        }
        None => 1,
    }
}

pub fn pid(home: &Home) -> Option<i32> {
    request(&home.sock(), "PING\n", 1.0)?.strip_prefix("PONG")?.trim_start_matches(US).parse().ok()
}

pub fn start(home: &Home) -> bool {
    if pid(home).is_some() {
        return true;
    }
    home.ensure();
    let path = home.log();
    let fresh = path.metadata().is_ok_and(|m| m.len() > 5_000_000);
    let log = std::fs::OpenOptions::new().create(true).write(true).append(!fresh).truncate(fresh).open(path);
    let Ok(log) = log else { return false };
    let Ok(err) = log.try_clone() else { return false };
    let mut cmd = Command::new(stable_exe());
    cmd.arg("daemon").current_dir("/").stdin(Stdio::null()).stdout(log).stderr(err);
    let Ok(mut child) = util::detach(&mut cmd).spawn() else { return false };
    for _ in 0..500 {
        std::thread::sleep(Duration::from_millis(10));
        if pid(home).is_some() {
            return true;
        }
        if child.try_wait().is_ok_and(|s| s.is_some_and(|s| !s.success())) {
            return false;
        }
    }
    false
}

pub fn stop(home: &Home) {
    let saved = || std::fs::read_to_string(home.pidfile()).ok()?.trim().parse().ok();
    let Some(id) = pid(home).or_else(saved).filter(|p| *p > 1) else { return };
    unsafe { libc::kill(id, libc::SIGTERM) };
    for _ in 0..300 {
        std::thread::sleep(Duration::from_millis(10));
        if pid(home).is_none() && !home.pidfile().exists() {
            return;
        }
    }
}

/// Have a running daemon read its settings again.
pub fn restart(home: &Home) {
    stop(home);
    start(home);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;

    #[test]
    fn flickers_then_stops() {
        let frames = |how: &str, n: u32| (0..n).map_while(|n| flicker(how, n)).map(|f| f.1).collect::<Vec<_>>();
        let brief = frames("brief", 38);
        assert!(brief[..17] == [100; 17] && brief[37] == 0 && brief[36] > 0 && brief.windows(2).all(|w| w[0] >= w[1]));
        assert!(frames("always", 2000) == [100; 2000] && flicker("always", 3000).unwrap().1 == 0);
        assert!(frames("off", 9).is_empty());
    }

    #[test]
    fn protocol() {
        let d = Dir::new();
        let mut v = d.home().load();
        crate::config::set(&mut v, "suggestions.starters", serde_json::json!(false));
        let eng: Arc<Engine> = Engine::open(d.home(), Cfg::of(&v), false).unwrap();
        let ask = |text: &str| {
            let (mut a, b) = UnixStream::pair().unwrap();
            a.write_all(text.replace('|', "\x1f").as_bytes()).unwrap();
            a.shutdown(std::net::Shutdown::Write).unwrap();
            handle(&eng, b);
            let mut out = String::new();
            a.read_to_string(&mut out).unwrap();
            out.replace('\x1f', "|")
        };
        assert_eq!(ask("PING\n"), format!("PONG|{}\n", std::process::id()));
        assert_eq!(ask("R|s|0|1|/w|echo a\nR|s|0|1|/w|echo a\x1eb\nR|s|0|1|/w| private\np|s|1|/w|ec\nPING\n"), "S|1|echo a||echo a\n");
        assert_eq!(ask("\nR\nP|x\nQ\nnonsense|\n\u{fffd}\nw|s|2|/w|zzz\n"), "S|2|||\n".replace("|||", "||"));
        assert!(ask("Q|{oops\n").contains("candidates"));
        assert_eq!(eng.store.count(None).unwrap(), 1);
    }
}
