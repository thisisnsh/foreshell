//! Small helpers shared by everything.
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Lock, even if another thread panicked while holding it: one failed request must not
/// take the daemon down with it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn len(s: &str) -> usize {
    s.chars().count()
}

/// The first `n` characters.
pub fn head(s: &str, n: usize) -> &str {
    s.char_indices().nth(n).map_or(s, |(i, _)| &s[..i])
}

/// Rounded to `digits` decimals.
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

pub fn commas(n: i64) -> String {
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| "/".into())
}

pub fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn which(name: &str) -> Option<PathBuf> {
    let ok = |p: &Path| p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false);
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| ok(p));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| ok(p))
}

pub struct Out {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub enum RunError {
    TimedOut,
    Failed,
}

/// Run a program to the end, or kill it and everything it started after `timeout`.
pub fn run(cmd: &mut Command, input: &str, timeout: Duration) -> Result<Out, RunError> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
    let mut child = cmd.spawn().map_err(|_| RunError::Failed)?;
    let pid = child.id() as i32;
    let mut stdin = child.stdin.take().unwrap();
    let input = input.to_owned();
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    fn drain<R: Read + Send + 'static>(mut r: R) -> std::sync::mpsc::Receiver<String> {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut b = Vec::new();
            let _ = r.read_to_end(&mut b);
            let _ = tx.send(String::from_utf8_lossy(&b).into_owned());
        });
        rx
    }
    let (out, err) = (drain(child.stdout.take().unwrap()), drain(child.stderr.take().unwrap()));
    let end = Instant::now() + timeout;
    let left = || end.saturating_duration_since(Instant::now());
    let result = (|| {
        let stdout = out.recv_timeout(left()).ok()?;
        let stderr = err.recv_timeout(left()).ok()?;
        loop {
            match child.try_wait() {
                Ok(Some(s)) => return Some(Out { code: s.code().unwrap_or(-1), stdout, stderr }),
                Ok(None) if left().is_zero() => return None,
                Ok(None) => std::thread::sleep(Duration::from_millis(1)),
                Err(_) => return None,
            }
        }
    })();
    result.ok_or_else(|| {
        unsafe { libc::kill(-pid, libc::SIGKILL) };
        let _ = child.wait();
        RunError::TimedOut
    })
}

/// What a program prints, or "" if it fails.
pub fn output(prog: &str, args: &[&str], secs: f64) -> String {
    match run(Command::new(prog).args(args), "", Duration::from_secs_f64(secs)) {
        Ok(o) if o.code == 0 => o.stdout.trim().to_owned(),
        _ => String::new(),
    }
}

/// Start a program that outlives this terminal.
pub fn detach(cmd: &mut Command) -> &mut Command {
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    }
}

pub fn random_token(bytes: usize) -> String {
    let mut b = vec![0u8; bytes];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).expect("no random numbers");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Quote for a shell, only when needed.
pub fn quote(s: &str) -> String {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c)) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

/// Write a whole file or nothing.
pub fn replace_file(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text)?;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    std::fs::rename(&tmp, path)
}

// ---------------------------------------------------------------- local dates
/// (day number, hour) in the local time zone. Day numbers count from 1970-01-01.
pub fn local(ts: f64) -> (i64, usize) {
    let t = ts as _;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    (day_number(tm.tm_year as i64 + 1900, tm.tm_mon as i64 + 1, tm.tm_mday as i64), tm.tm_hour as usize)
}

fn day_number(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

pub fn iso(day: i64) -> String {
    let z = day + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    format!("{:04}-{m:02}-{d:02}", yoe + era * 400 + (m <= 2) as i64)
}

pub fn log(msg: &str) {
    let ts = now();
    let t = ts as _;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    eprintln!("{} {:02}:{:02}:{:02} {msg}", iso(local(ts).0), tm.tm_hour, tm.tm_min, tm.tm_sec);
}
