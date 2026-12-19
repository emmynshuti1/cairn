//! Finds the shells installed on this Windows computer.

use std::path::{Path, PathBuf};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::System::Registry::{RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ};

use super::shell::which;
use crate::fs::paths::wide_str;
use crate::term::profiles::{CdStyle, Launch, Profile};

/// Names of the installed WSL distributions (without Docker's internal ones).
pub fn wsl_distros() -> Vec<String> {
    let mut out = Vec::new();
    let root = wide_str(r"Software\Microsoft\Windows\CurrentVersion\Lxss");
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(root.as_ptr()), None, KEY_READ, &mut key).is_err() {
            return out;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(key, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None).is_err() {
                break;
            }
            let value = wide_str("DistributionName");
            let mut buf = [0u16; 256];
            let mut size = (buf.len() * 2) as u32;
            if RegGetValueW(key, PCWSTR(name.as_ptr()), PCWSTR(value.as_ptr()), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).is_ok() {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let s = String::from_utf16_lossy(&buf[..end]);
                if !s.is_empty() && !s.to_ascii_lowercase().starts_with("docker-desktop") && !s.starts_with("rancher-desktop") {
                    out.push(s);
                }
            }
        }
        let _ = RegCloseKey(key);
    }
    out
}

fn program_files() -> Vec<PathBuf> {
    ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)", "LOCALAPPDATA"].iter().filter_map(std::env::var_os).map(PathBuf::from).collect()
}

fn first_file(candidates: impl IntoIterator<Item = PathBuf>) -> Option<PathBuf> {
    candidates.into_iter().find(|p| p.is_file())
}

fn git_bash() -> Option<PathBuf> {
    // git.exe lives in <Git>\cmd or <Git>\bin.
    let from_path = which("git.exe").and_then(|g| g.parent()?.parent().map(|r| r.join(r"bin\bash.exe")));
    let mut c: Vec<PathBuf> = from_path.into_iter().collect();
    for p in program_files() {
        c.push(p.join(r"Git\bin\bash.exe"));
        c.push(p.join(r"Programs\Git\bin\bash.exe"));
    }
    first_file(c)
}

fn quoted(p: &Path) -> String {
    format!("\"{}\"", p.display())
}

/// Pretty names for distributions whose internal name is terse.
fn distro_title(d: &str) -> String {
    match d.to_ascii_lowercase().as_str() {
        "kali-linux" => "Kali Linux".into(),
        "debian" => "Debian".into(),
        l if l.starts_with("ubuntu-") => format!("Ubuntu {}", &d[7..]),
        _ => d.to_string(),
    }
}

const WINGET: &str = "winget install --accept-source-agreements --id";

pub fn detect() -> Vec<Profile> {
    let mut v = Vec::new();
    let pwsh = which("pwsh.exe").or_else(|| first_file(program_files().into_iter().map(|p| p.join(r"PowerShell\7\pwsh.exe"))));
    if let Some(p) = &pwsh {
        v.push(Profile::new("pwsh", "PowerShell 7", &format!("{} -NoLogo", quoted(p)), CdStyle::PowerShell));
    }
    v.push(Profile::new("powershell", "Windows PowerShell", "powershell.exe -NoLogo", CdStyle::PowerShell));
    v.push(Profile::new("cmd", "Command Prompt", "cmd.exe", CdStyle::Cmd));
    match git_bash() {
        Some(p) => v.push(Profile::new("git-bash", "Git Bash", &format!("{} --login -i", quoted(&p)), CdStyle::MsysBash)),
        None => v.push(Profile::missing("git-bash", "Git Bash", "", &format!("{WINGET} Git.Git -e"))),
    }
    let distros = wsl_distros();
    for d in &distros {
        v.push(Profile::new(&format!("wsl:{d}"), &distro_title(d), &format!("wsl.exe -d {d} --cd \"{{path}}\""), CdStyle::Wsl));
    }
    for (id, name, distro) in [("Ubuntu", "Ubuntu", "Ubuntu"), ("kali-linux", "Kali Linux", "kali-linux"), ("Debian", "Debian", "Debian")] {
        let have = distros.iter().any(|d| d.to_ascii_lowercase().starts_with(&id.to_ascii_lowercase()));
        if !have {
            v.push(Profile::missing(&format!("wsl:{id}"), name, &format!("wsl.exe -d {distro} --cd \"{{path}}\""), &format!("wsl.exe --install -d {distro}")));
        }
    }
    // Cloud Shell signs in through the Azure CLI.
    let mut azure = Profile { launch: Launch::AzureCloudShell, ..Profile::new("azure", "Azure Cloud Shell", "", CdStyle::None) };
    if azure_cli().is_none() {
        azure.install = Some(format!("{WINGET} Microsoft.AzureCLI -e"));
    }
    v.push(azure);
    // Visual Studio's developer prompts (compilers on the PATH).
    for (root, edition) in visual_studios() {
        let bat = root.join(r"Common7\Tools\VsDevCmd.bat");
        if bat.is_file() {
            v.push(Profile::new(&format!("vs:{edition}"), &format!("Developer Prompt ({edition})"), &format!("cmd.exe /k \"{}\"", bat.display()), CdStyle::Cmd));
        }
    }
    // CHERE_INVOKING keeps these login shells in the folder they start in.
    for (id, name, root, system) in [("msys2", "MSYS2", r"C:\msys64\usr\bin", "MSYSTEM=UCRT64 "), ("cygwin", "Cygwin", r"C:\cygwin64\bin", "")] {
        let env = Path::new(root).join("env.exe");
        if env.is_file() && Path::new(root).join("bash.exe").is_file() {
            let cd = if id == "msys2" { CdStyle::MsysBash } else { CdStyle::None };
            v.push(Profile::new(id, name, &format!("{} CHERE_INVOKING=1 {system}/usr/bin/bash --login -i", quoted(&env)), cd));
        }
    }
    if let Some(p) = which("nu.exe") {
        v.push(Profile::new("nu", "Nushell", &quoted(&p), CdStyle::None));
    }
    // The Microsoft Store's placeholder python.exe only opens the Store.
    if let Some(p) = which("python.exe").filter(|p| !p.to_string_lossy().contains(r"\WindowsApps\")) {
        v.push(Profile::new("python", "Python", &quoted(&p), CdStyle::None));
    }
    if let Some(p) = which("node.exe") {
        v.push(Profile::new("node", "Node.js", &quoted(&p), CdStyle::None));
    }
    if pwsh.is_none() {
        v.push(Profile::missing("pwsh", "PowerShell 7", "pwsh.exe -NoLogo", &format!("{WINGET} Microsoft.PowerShell -e")));
    }
    v
}

pub fn azure_cli() -> Option<PathBuf> {
    which("az.cmd").or_else(|| first_file(program_files().into_iter().map(|p| p.join(r"Microsoft SDKs\Azure\CLI2\wbin\az.cmd"))))
}

fn visual_studios() -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    for base in program_files() {
        let Ok(years) = std::fs::read_dir(base.join("Microsoft Visual Studio")) else { continue };
        for y in years.flatten() {
            let year = y.file_name().to_string_lossy().to_string();
            if year.len() > 4 || !year.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            let Ok(eds) = std::fs::read_dir(y.path()) else { continue };
            for e in eds.flatten() {
                let name = format!("{} {year}", e.file_name().to_string_lossy());
                if !out.iter().any(|(_, n)| *n == name) {
                    out.push((e.path(), name));
                }
            }
        }
    }
    out.sort_by(|a, b| b.1.cmp(&a.1));
    out
}
