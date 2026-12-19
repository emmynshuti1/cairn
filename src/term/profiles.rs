//! Terminal profiles: the shells Cairn can open in a tab. The list is found
//! on this computer; popular shells that aren't installed are offered with
//! an install command instead of being hidden.

use std::path::Path;

/// How to move a running shell to another folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CdStyle {
    PowerShell,
    Cmd,
    /// Unix shells on macOS and Linux.
    Posix,
    /// Git Bash, MSYS2 and Cygwin: /c/Users/…
    MsysBash,
    /// WSL distributions: /mnt/c/Users/…
    Wsl,
    /// Programs that aren't shells (Python, Node.js) or remote shells.
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Launch {
    /// A command line; `{path}` is replaced by the folder.
    Command(String),
    /// Azure Cloud Shell, signed in through the Azure CLI.
    AzureCloudShell,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// Stable id stored in settings ("git-bash", "wsl:Ubuntu", "custom:My tool").
    pub id: String,
    pub name: String,
    pub launch: Launch,
    pub cd: CdStyle,
    /// Set when the shell isn't installed: the command that installs it.
    pub install: Option<String>,
}

impl Profile {
    pub fn new(id: &str, name: &str, command: &str, cd: CdStyle) -> Profile {
        Profile { id: id.into(), name: name.into(), launch: Launch::Command(command.into()), cd, install: None }
    }

    pub fn missing(id: &str, name: &str, command: &str, install: &str) -> Profile {
        Profile { install: Some(install.into()), ..Profile::new(id, name, command, CdStyle::None) }
    }

    pub fn installed(&self) -> bool {
        self.install.is_none()
    }

    /// The command line for opening this profile in `dir`.
    pub fn command_line(&self, dir: &Path) -> String {
        match &self.launch {
            Launch::Command(c) => {
                let mut d = dir.to_string_lossy().to_string();
                // A drive root ("C:\\") must not escape the closing quote.
                if d.ends_with('\\') {
                    d.push('\\');
                }
                c.replace("{path}", &d)
            }
            Launch::AzureCloudShell => String::new(),
        }
    }

    /// What to type into the running shell to move to `dir`.
    pub fn cd_command(&self, dir: &Path) -> Option<String> {
        let d = dir.to_string_lossy();
        let posix_quote = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        match self.cd {
            CdStyle::PowerShell => Some(format!("Set-Location -LiteralPath '{}'\r", d.replace('\'', "''"))),
            CdStyle::Cmd => Some(format!("cd /d \"{d}\"\r")),
            CdStyle::Posix => Some(format!("cd {}\r", posix_quote(&d))),
            CdStyle::MsysBash => Some(format!("cd {}\r", posix_quote(&crate::fs::paths::format_path(dir, crate::fs::paths::PathFormat::Posix)))),
            CdStyle::Wsl => Some(format!("cd {}\r", posix_quote(&crate::fs::paths::format_path(dir, crate::fs::paths::PathFormat::Wsl)))),
            CdStyle::None => None,
        }
    }
}

/// Custom terminals are stored one per line as `name=command`.
pub fn parse_custom(text: &str) -> Vec<Profile> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(n, c)| (n.trim(), c.trim()))
        .filter(|(n, c)| !n.is_empty() && !c.is_empty())
        .map(|(n, c)| Profile::new(&format!("custom:{n}"), n, c, CdStyle::None))
        .collect()
}

/// Every terminal for this computer: installed ones first, then the ones
/// that can be installed. Takes a few milliseconds (files and registry only).
pub fn detect(custom: &str) -> Vec<Profile> {
    let mut list = crate::platform::shells::detect();
    list.extend(parse_custom(custom));
    list.sort_by_key(|p| !p.installed());
    list
}

/// The profile to use when the user just wants "a terminal".
pub fn choose_default<'a>(list: &'a [Profile], wanted: &str) -> Option<&'a Profile> {
    list.iter().find(|p| p.id == wanted && p.installed()).or_else(|| list.iter().find(|p| p.installed()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_profiles() {
        let p = parse_custom("My server=ssh me@host\n\nbroken\n=x\nREPL = irb --simple-prompt");
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].id, "custom:My server");
        assert_eq!(p[1].launch, Launch::Command("irb --simple-prompt".into()));
    }

    #[test]
    fn default_skips_missing_shells() {
        let list = vec![Profile::missing("kali", "Kali Linux", "x", "y"), Profile::new("cmd", "Command Prompt", "cmd.exe", CdStyle::Cmd)];
        assert_eq!(choose_default(&list, "kali").unwrap().id, "cmd");
        assert_eq!(choose_default(&list, "").unwrap().id, "cmd");
    }

    #[cfg(windows)]
    #[test]
    fn folder_changes_are_quoted_for_each_shell() {
        let dir = Path::new(r"C:\My Files\it's");
        let cd = |s| Profile::new("x", "x", "x", s).cd_command(dir).unwrap();
        assert_eq!(cd(CdStyle::PowerShell), "Set-Location -LiteralPath 'C:\\My Files\\it''s'\r");
        assert_eq!(cd(CdStyle::Cmd), "cd /d \"C:\\My Files\\it's\"\r");
        assert_eq!(cd(CdStyle::MsysBash), "cd '/c/My Files/it'\\''s'\r");
        assert_eq!(cd(CdStyle::Wsl), "cd '/mnt/c/My Files/it'\\''s'\r");
    }

    #[test]
    fn this_computer_has_a_shell() {
        let list = detect("");
        assert!(list.iter().filter(|p| p.installed()).count() >= 1);
        let mut ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        let n = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), n, "profile ids are unique");
    }
}
