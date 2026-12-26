//! Hooking into the shell's startup files, and undoing it.
use crate::config::Home;
use crate::{daemon, util};
use std::io;
use std::path::{Path, PathBuf};

const BEGIN: &str = "# >>> foreshell >>>";
const END: &str = "# <<< foreshell <<<";

pub fn tilde(path: &Path) -> String {
    match path.strip_prefix(util::home_dir()) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// `~/.foreshell/bin/foreshell`, which the plugins call, leads to this program.
pub fn write_entry(home: &Home) -> io::Result<PathBuf> {
    let (entry, exe) = (home.bin().join("foreshell"), daemon::stable_exe());
    std::fs::create_dir_all(home.bin())?;
    let is_us = |p: &Path| p.canonicalize().ok() == std::env::current_exe().and_then(|e| e.canonicalize()).ok();
    let link = std::fs::read_link(&entry).ok();
    if link.as_deref() == Some(&exe) || (link.is_none() && is_us(&entry)) {
        return Ok(entry); // the installer put the program itself here
    }
    let tmp = home.bin().join(format!("link-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(&exe, &tmp)?;
    std::fs::rename(&tmp, &entry)?;
    Ok(entry)
}

pub fn rc_files(shell: &str) -> Vec<PathBuf> {
    let home = util::home_dir();
    if shell == "zsh" {
        return vec![util::env("ZDOTDIR").map_or(home, PathBuf::from).join(".zshrc")];
    }
    let (rc, profile) = (home.join(".bashrc"), home.join(".bash_profile"));
    let mut files: Vec<_> = Some(rc).filter(|f| f.exists()).into_iter().collect();
    // macOS terminals start bash as a login shell, which reads .bash_profile
    if cfg!(target_os = "macos") || profile.exists() || files.is_empty() {
        files.push(profile);
    }
    files
}

pub fn is_hooked(rc: &Path) -> bool {
    std::fs::read(rc).is_ok_and(|b| b.split(|c| *c == b'\n').any(|l| l.trim_ascii() == BEGIN.as_bytes()))
}

fn block(home: &Home, shell: &str) -> String {
    let q = |p: &Path| util::quote(&p.to_string_lossy());
    let script = q(&home.script(shell));
    let custom = util::env("FORESHELL_HOME").map_or(String::new(), |_| format!("export FORESHELL_HOME={}\n", q(home.dir())));
    format!(
        "{BEGIN}\n# AI next-command suggestions. Remove with: foreshell uninstall\n{custom}\
         export FORESHELL_BIN={}\n[ -f {script} ] && . {script}\n{END}\n",
        q(&home.bin().join("foreshell"))
    )
}

/// The file without our block. Works on bytes: startup files aren't always valid UTF-8.
fn strip(text: &[u8]) -> Vec<u8> {
    let (mut out, mut held): (Vec<u8>, Option<Vec<&[u8]>>) = (vec![], None);
    // Someone removed the end marker: only take out the lines that are clearly ours.
    let rescue = |out: &mut Vec<u8>, held: Option<Vec<&[u8]>>| {
        for l in held.into_iter().flatten() {
            if !String::from_utf8_lossy(l).to_lowercase().contains("foreshell") {
                out.extend(l);
            }
        }
    };
    for line in text.split_inclusive(|c| *c == b'\n') {
        let mark = line.trim_ascii();
        if mark == BEGIN.as_bytes() {
            rescue(&mut out, held.replace(vec![line]));
        } else if held.is_some() && mark == END.as_bytes() {
            held = None;
        } else if let Some(h) = &mut held {
            h.push(line);
        } else {
            out.extend(line);
        }
    }
    rescue(&mut out, held);
    out
}

fn add_to(rc: &Path, block: &str) -> io::Result<()> {
    let text = match std::fs::read(rc) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => vec![],
        Err(e) => return Err(e),
    };
    let backup = PathBuf::from(format!("{}.foreshell-backup", rc.display()));
    if !text.is_empty() && !is_hooked(rc) && !backup.exists() {
        std::fs::write(&backup, &text)?;
    }
    let mut new = strip(&text);
    new.truncate(new.trim_ascii_end().len());
    if !new.is_empty() {
        new.extend(b"\n\n");
    }
    new.extend(block.as_bytes());
    if new == text { Ok(()) } else { std::fs::write(rc, new) }
}

pub fn hook(home: &Home, shell: &str) -> Result<(), String> {
    for rc in rc_files(shell) {
        add_to(&rc, &block(home, shell)).map_err(|e| format!("couldn't change {}: {e}", tilde(&rc)))?;
    }
    Ok(())
}

/// Returns the files that were changed.
pub fn unhook() -> Vec<PathBuf> {
    let one = |rc: &PathBuf| {
        let text = std::fs::read(rc).ok()?;
        let mut new = strip(&text);
        new.truncate(new.trim_ascii_end().len());
        if !new.is_empty() {
            new.push(b'\n');
        }
        std::fs::write(rc, new).ok()
    };
    ["zsh", "bash"].iter().flat_map(|sh| rc_files(sh)).filter(|rc| is_hooked(rc) && one(rc).is_some()).collect()
}

/// The command that removes the program, by how it was installed.
pub fn how_to_remove(home: &Home) -> Option<String> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    if let Some((_, rest)) = exe.to_string_lossy().split_once("/Cellar/") {
        return Some(format!("brew uninstall {}", rest.split('/').next()?)); // or foreshell@0.2.0
    }
    let link = util::home_dir().join(".local/bin/foreshell");
    let mut files = vec![exe.clone()];
    if home.bin().canonicalize().ok().as_deref() == exe.parent() {
        files.extend(std::fs::read_link(&link).ok().filter(|to| to.starts_with(home.bin())).map(|_| link));
    }
    let files: Vec<_> = files.iter().filter(|f| f.symlink_metadata().is_ok()).map(|f| util::quote(&f.to_string_lossy())).collect();
    Some(format!("rm {}", files.join(" ")))
}

/// Delete everything foreshell stored.
pub fn purge(home: &Home) -> Result<(), String> {
    let dir = home.dir().canonicalize().map_err(|e| e.to_string())?;
    if util::home_dir().canonicalize().is_ok_and(|h| h.starts_with(&dir)) {
        return Err(format!("{} holds more than foreshell's data, so it wasn't deleted", dir.display()));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Dir;

    #[test]
    fn startup_files_come_back_as_they_were() {
        let d = Dir::new();
        let rc = d.path().join(".zshrc");
        for before in [&b"export A=1\nalias x='\xff'\n"[..], b"no newline at the end", b""] {
            std::fs::write(&rc, before).unwrap();
            add_to(&rc, &block(&d.home(), "zsh")).unwrap();
            let once = std::fs::read(&rc).unwrap();
            add_to(&rc, &block(&d.home(), "zsh")).unwrap();
            assert_eq!(once, std::fs::read(&rc).unwrap()); // installing twice changes nothing
            assert!(is_hooked(&rc) && once.starts_with(before));
            assert_eq!(strip(&once).trim_ascii_end(), before.trim_ascii_end());
        }
    }

    #[test]
    fn a_lost_end_marker_loses_nothing_else() {
        let text = format!("a\n{BEGIN}\nexport FORESHELL_BIN=x\nalias keep=me\nb\n");
        assert_eq!(strip(text.as_bytes()), b"a\nalias keep=me\nb\n");
        let twice = format!("{text}{BEGIN}\nx\n{END}\nc\n");
        assert_eq!(strip(twice.as_bytes()), b"a\nalias keep=me\nb\nc\n");
    }
}
