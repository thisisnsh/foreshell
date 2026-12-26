//! Upgrade through the installation's owner. Never rewrite startup files or import history.
use crate::{config::Home, daemon, Done};
use std::path::{Path, PathBuf};
use std::process::Command;

fn version(s: &str) -> Result<&str, &'static str> {
    let s = s.strip_prefix('v').unwrap_or(s);
    if s.split('.').count() == 3 && s.split('.').all(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit())) {
        Ok(s)
    } else {
        Err("Use a release version like 0.2.0 or leave it out for the latest.")
    }
}

/// The tap this was installed from. Before thisisnsh/tap, the formulas were only in the main repository.
fn tap(exe: &Path) -> &'static str {
    let receipt = exe.ancestors().nth(2).and_then(|keg| std::fs::read(keg.join("INSTALL_RECEIPT.json")).ok());
    let receipt: serde_json::Value = receipt.and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default();
    if receipt["source"]["tap"] == "thisisnsh/tap" { "thisisnsh/tap" } else { "thisisnsh/foreshell" }
}

fn brew(tap: &str, old: &str, wanted: Option<&str>) -> Result<PathBuf, String> {
    let name = wanted.map_or("foreshell".into(), |v| format!("foreshell@{v}"));
    let target = format!("{tap}/{name}");
    let run = |args: &[&str]| -> Result<(), String> {
        match Command::new("brew").args(args).status() {
            Ok(s) if s.success() => Ok(()),
            _ => Err(format!("brew {} failed", args.join(" "))),
        }
    };
    run(&["update"])?;
    if name == old {
        if wanted.is_none() {
            run(&["upgrade", &target])?;
        }
    } else {
        // Check availability before switching. Keep the old keg for recovery.
        run(&["fetch", &target])?;
        run(&["unlink", old])?;
        let switch = run(&["install", &target]).and_then(|_| run(&["link", &target]));
        if let Err(e) = switch {
            let _ = run(&["unlink", &name]);
            run(&["link", old])?;
            return Err(e);
        }
    }
    let prefix = Command::new("brew").args(["--prefix", &target]).output().map_err(|e| e.to_string())?;
    if !prefix.status.success() {
        return Err("Homebrew could not locate the updated program".into());
    }
    let new = Path::new(String::from_utf8_lossy(&prefix.stdout).trim()).join("bin/foreshell");
    if !new.is_file() {
        return Err("Homebrew did not install foreshell".into());
    }
    Ok(new)
}

pub fn run(home: &Home, requested: Option<&str>) -> Done {
    let wanted = requested.map(version).transpose()?;
    let exe = std::env::current_exe()?.canonicalize()?;
    let entry = home.bin().join("foreshell");
    let new = if let Some((_, rest)) = exe.to_string_lossy().split_once("/Cellar/") {
        let old = rest.split('/').next().unwrap_or_default();
        if old != "foreshell" && !old.starts_with("foreshell@") {
            return Err("Unknown Homebrew formula".into());
        }
        let new = brew(tap(&exe), old, wanted)?;
        if entry.is_symlink() {
            let tmp = home.bin().join(format!("upgrade-{}", std::process::id()));
            std::os::unix::fs::symlink(&new, &tmp)?;
            std::fs::rename(tmp, &entry)?;
        }
        new
    } else {
        if entry.is_symlink() || entry.canonicalize().ok().as_ref() != Some(&exe) {
            return Err("This binary was built outside the installer. Update it from its source checkout.".into());
        }
        // The embedded installer verifies the archive before atomically replacing the binary.
        let ok = Command::new("/bin/sh")
            .args(["-c", include_str!("../install.sh"), "foreshell", "--update"])
            .env("FORESHELL_VERSION", wanted.unwrap_or(""))
            .env_remove("FORESHELL_URL")
            .env("FORESHELL_HOME", home.dir())
            .status()?;
        if !ok.success() {
            return Ok(1);
        }
        entry
    };
    daemon::stop(home);
    if !Command::new(&new).args(["start", "--quiet"]).status()?.success() {
        return Err("Updated, but the background process did not start. Run foreshell to check it.".into());
    }
    Command::new(new).arg("--version").status()?;
    println!("Open a new tab for updated shell bindings.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_versions_only() {
        assert_eq!(version("v0.2.0"), Ok("0.2.0"));
        assert_eq!(version("0.10.13"), Ok("0.10.13"));
        for bad in ["", "1.2", "1..0", "/tmp/x", "1.2.3/../", "1.2.3;echo"] {
            assert!(version(bad).is_err());
        }
    }
}
