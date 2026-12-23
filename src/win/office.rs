//! Exact PDF copies through an installed Microsoft Office.

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use windows::core::{GUID, PCWSTR};
use windows::Win32::System::Com::CLSIDFromProgID;

fn program(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "doc" | "docx" | "docm" | "dot" | "dotx" | "rtf" | "odt" => "Word.Application",
        "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" => "Excel.Application",
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "odp" => "PowerPoint.Application",
        _ => return None,
    })
}

/// Is the Office program for this file type installed?
pub fn available(ext: &str) -> bool {
    let Some(id) = program(ext) else { return false };
    let w = crate::fs::paths::wide_str(id);
    let r: windows::core::Result<GUID> = unsafe { CLSIDFromProgID(PCWSTR(w.as_ptr())) };
    r.is_ok()
}

/// Opens the file read-only in a separate, hidden Office instance with
/// macros disabled, saves a PDF copy to `target` and closes it again.
pub fn to_pdf(path: &Path, ext: &str, target: &Path, timeout: Duration) -> Result<(), String> {
    if crate::dry::held("office") {
        return Err("held".into());
    }
    // Paths travel as environment variables: nothing in a file name can be
    // taken for a command. 3 = msoAutomationSecurityForceDisable.
    let script = match program(ext).ok_or("Unsupported document type")? {
        "Word.Application" => {
            "$a = New-Object -ComObject Word.Application; try { $a.Visible = $false; $a.DisplayAlerts = 0; $a.AutomationSecurity = 3; \
             $d = $a.Documents.Open($env:CAIRN_IN, $false, $true, $false, 'x'); try { $d.SaveAs2($env:CAIRN_OUT, 17) } finally { $d.Close([ref]0) } } finally { $a.Quit([ref]0) }"
        }
        "Excel.Application" => {
            "$a = New-Object -ComObject Excel.Application; try { $a.Visible = $false; $a.DisplayAlerts = $false; $a.AutomationSecurity = 3; \
             $d = $a.Workbooks.Open($env:CAIRN_IN, 0, $true, 5, 'x'); try { $d.ExportAsFixedFormat(0, $env:CAIRN_OUT) } finally { $d.Close($false) } } finally { $a.Quit() }"
        }
        // PowerPoint shares one instance: quit only if nothing else is open.
        _ => {
            "$a = New-Object -ComObject PowerPoint.Application; try { $a.AutomationSecurity = 3; \
             $d = $a.Presentations.Open($env:CAIRN_IN, -1, 0, 0); try { $d.SaveCopyAs($env:CAIRN_OUT, 32) } finally { $d.Close() } } finally { if ($a.Presentations.Count -eq 0) { $a.Quit() } }"
        }
    };
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &format!("$ErrorActionPreference = 'Stop'; try {{ {script} }} catch {{ [Console]::Error.WriteLine($_.Exception.Message); exit 1 }}")])
        .env("CAIRN_IN", path)
        .env("CAIRN_OUT", target);
    crate::preview::exact::run(&mut cmd, timeout)
}
