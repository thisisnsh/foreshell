//! Does a command make sense in this folder? `npm run` needs the script in package.json, and `cd`
//! and a few others need the folder or file to be there.
use crate::shellparse as sp;
use crate::util;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const FILES: [&str; 8] = ["cd", "source", "cat", "vim", "open", "python3", "base64", "rm"];
/// Files can come and go without a command being run.
const FRESH: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Here {
    known: HashMap<String, HashMap<String, bool>>, // folder, command
    scripts: HashMap<String, Option<HashSet<String>>>,
    at: Option<Instant>,
}

/// The file or folder it's about, and where that starts in the command. None if there isn't one,
/// or no telling which.
fn target(cmd: &str) -> Option<(String, usize)> {
    let toks = sp::lex(cmd);
    let program = toks.first().filter(|t| !t.op && FILES.contains(&t.value.as_str()))?.value.as_str();
    for t in &toks[1..] {
        match t.value.as_str() {
            "<" if t.op => continue,
            _ if t.op => return None, // `cat > new.txt`, `cat | …`
            "-m" | "-c" if program == "python3" => return None,
            "-" => return None,
            v if v.starts_with('-') => continue,
            v => {
                let unclear = v.contains("://") || v.contains(['$', '`', '?', '[', '{']) || (v.starts_with('~') && !(v == "~" || v.starts_with("~/")));
                let file = program == "cd" || v.contains(['.', '/']);
                return (file && !unclear).then(|| (v.to_owned(), t.start));
            }
        }
    }
    None
}

fn exists(folder: &str, path: &str) -> bool {
    let full = match path.strip_prefix('~') {
        Some(rest) => util::home_dir().join(rest.trim_start_matches('/')),
        None => Path::new(folder).join(path),
    };
    let name = full.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match (name.split_once('*'), full.parent()) {
        (Some((a, b)), Some(dir)) if !b.contains('*') => std::fs::read_dir(dir).is_ok_and(|d| {
            d.flatten().map(|f| f.file_name().to_string_lossy().into_owned()).any(|n| n.len() >= a.len() + b.len() && n.starts_with(a) && n.ends_with(b))
        }),
        _ if path.contains('*') => true,
        _ => full.exists(),
    }
}

/// The scripts of the closest package.json, looking up to the top of the repository.
fn scripts(folder: &str) -> Option<HashSet<String>> {
    let mut at = Some(PathBuf::from(folder));
    while let Some(dir) = at {
        if let Ok(text) = std::fs::read(dir.join("package.json")) {
            let v: Value = serde_json::from_slice(&text).ok()?;
            return Some(v["scripts"].as_object().map(|s| s.keys().cloned().collect()).unwrap_or_default());
        }
        if dir.join(".git").exists() {
            break;
        }
        at = dir.parent().map(Path::to_owned);
    }
    Some(HashSet::new())
}

impl Here {
    /// Something ran, so there may be other files now.
    pub fn forget(&mut self) {
        *self = Here::default();
    }

    pub fn works(&mut self, cmd: &str, folder: &str) -> bool {
        if !folder.starts_with('/') {
            return true;
        }
        if self.at.map_or(true, |t| t.elapsed() > FRESH) {
            *self = Here { at: Some(Instant::now()), ..Default::default() };
        }
        let mut words = cmd.split_whitespace();
        if let (Some("npm" | "pnpm" | "yarn"), Some("run"), Some(script)) = (words.next(), words.next(), words.next()) {
            let all = self.scripts.entry(folder.to_owned()).or_insert_with(|| scripts(folder));
            return script.starts_with('-') || all.as_ref().map_or(true, |a| a.contains(script)); // can't read it: no telling
        }
        let Some((path, _)) = target(cmd) else { return true };
        let known = self.known.entry(folder.to_owned()).or_default();
        *known.entry(path.clone()).or_insert_with(|| exists(folder, &path))
    }

    /// The part before the file, to offer when the file isn't here: `base64 -i`
    pub fn start<'a>(&self, cmd: &'a str) -> Option<&'a str> {
        let (_, at) = target(cmd).filter(|_| !cmd.starts_with("cd ") && !cmd.starts_with("rm "))?;
        Some(cmd[..at].trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_works_in_the_folder() {
        let d = crate::testing::Dir::new();
        let sub = d.path().join("web/src");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::fs::write(d.path().join("web/package.json"), r#"{"scripts": {"dev": "x"}}"#).unwrap();
        std::fs::write(d.path().join("a b.p12"), "").unwrap();
        let (top, sub) = (d.path().to_str().unwrap(), sub.to_str().unwrap());
        let mut h = Here::default();
        for (cmd, folder, works) in [
            ("npm run dev", sub, true), ("npm run dev -- --host", sub, true), ("npm run gone", sub, false), ("npm run dev", top, false), ("npm run", top, true),
            ("pnpm run gone", sub, false), ("npm install", top, true),
            ("cd web", top, true), ("cd web", sub, false), ("cd ..", sub, true), ("cd -", top, true), ("cd ~", top, true), ("cd $X", top, true), ("cd nope", top, false),
            ("cat 'a b.p12'", top, true), ("cat a\\ b.p12 | wc", top, true), ("cat b.p12", top, false), ("cat > new.txt", top, true),
            ("base64 -i a.p12", top, false), ("base64 -i < 'a b.p12'", top, true), ("rm *.p12", top, true), ("rm *.txt", top, false), ("rm web/*.json", top, true),
            ("open -a Safari", top, true), ("open https://x.io/a.html", top, true), ("python3 -m http.server", top, true), ("python3 x.py", top, false),
            ("ls nope.txt", top, true), ("cd nope", "", true),
        ] {
            assert_eq!(h.works(cmd, folder), works, "{cmd} in {folder}");
        }
        assert_eq!(h.start("base64 -i a.p12 | gh secret set X"), Some("base64 -i"));
        assert!(h.start("cd nope").is_none() && h.start("rm a.txt").is_none());
        // Noticed as soon as something runs.
        assert!(!h.works("cd new", top));
        std::fs::create_dir(d.path().join("new")).unwrap();
        h.forget();
        assert!(h.works("cd new", top));
    }
}
