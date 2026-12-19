//! Finds the shells installed on macOS and Linux.

use super::shell::which;
use crate::term::profiles::{CdStyle, Profile};

pub fn detect() -> Vec<Profile> {
    let mut v: Vec<Profile> = Vec::new();
    let mut add = |id: &str, name: &str, cmd: String, cd: CdStyle| {
        if !v.iter().any(|p| p.id == id) {
            v.push(Profile::new(id, name, &cmd, cd));
        }
    };
    let title = |exe: &str| match exe {
        "bash" => "Bash".to_string(),
        "zsh" => "Zsh".into(),
        "fish" => "Fish".into(),
        "sh" => "Shell (sh)".into(),
        "dash" => "Dash".into(),
        "ksh" => "KornShell".into(),
        "tcsh" | "csh" => "C shell".into(),
        "pwsh" => "PowerShell 7".into(),
        "nu" => "Nushell".into(),
        other => other.to_string(),
    };
    // The login shell first, then everything in /etc/shells.
    let login = std::env::var("SHELL").ok();
    let listed = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let known = listed.lines().map(str::trim).filter(|l| l.starts_with('/')).map(str::to_string);
    for path in login.into_iter().chain(known) {
        let exe = path.rsplit('/').next().unwrap_or("").to_string();
        if matches!(exe.as_str(), "" | "nologin" | "false" | "rbash" | "git-shell" | "screen" | "tmux") || !std::path::Path::new(&path).is_file() {
            continue;
        }
        let cd = if exe == "pwsh" { CdStyle::PowerShell } else { CdStyle::Posix };
        add(&exe, &title(&exe), if exe == "pwsh" { format!("{path} -NoLogo") } else { format!("{path} -l") }, cd);
    }
    for (exe, name, args, cd) in [
        ("pwsh", "PowerShell 7", " -NoLogo", CdStyle::PowerShell),
        ("fish", "Fish", "", CdStyle::Posix),
        ("nu", "Nushell", "", CdStyle::Posix),
        ("tmux", "tmux", "", CdStyle::None),
        ("python3", "Python", "", CdStyle::None),
        ("node", "Node.js", "", CdStyle::None),
    ] {
        if let Some(p) = which(exe) {
            add(exe, name, format!("\"{}\"{args}", p.display()), cd);
        }
    }
    if v.is_empty() {
        v.push(Profile::new("sh", "Shell (sh)", "/bin/sh", CdStyle::Posix));
    }
    v
}
