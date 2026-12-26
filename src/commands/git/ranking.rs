use crate::tree::Signals;
pub fn adjust(cmd: &str, previous: &str, signals: Signals, failed: bool, p: &mut f64) {
    if cmd.starts_with("git commit -m")
        && (signals.staged == Some(false) || failed && previous == "git add")
    {
        *p *= 0.02;
    }
    if cmd == "git status"
        && ((failed && previous.starts_with("git "))
            || (previous == "git add" && signals.staged == Some(false)))
    {
        *p += 0.6;
    }
    if cmd == "git push" {
        if failed && previous == "git commit" {
            *p *= 0.05;
        } else if signals.ahead && previous == "git commit" {
            *p += 0.4;
        }
    }
    if cmd == "git pull" && signals.behind && previous == "git switch" {
        *p += 0.4;
    }
    if cmd == "git diff" && signals.dirty && previous == "git status" {
        *p += 0.25;
    }
}
