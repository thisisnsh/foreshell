use regex::Regex;
use std::sync::LazyLock;
// -------------------------------------------------------------------- safety
/// Something should be lost only by commands that people run themselves again and again.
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

