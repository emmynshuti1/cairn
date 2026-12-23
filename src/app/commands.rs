//! Command registry and keyboard chords. Every action has an id, a title for
//! the command palette and Settings, and an optional default shortcut that
//! the user can remap.

use std::collections::HashMap;

pub struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub chord: &'static str,
}

/// A shortcut the way it is written on the keys.
pub fn shown(chord: &str) -> String {
    chord.replace("Return", "Enter")
}

macro_rules! commands {
    ($($id:literal, $title:literal, $chord:literal;)*) => {
        pub const COMMANDS: &[Command] = &[$(Command { id: $id, title: $title, chord: $chord }),*];
    };
}

commands! {
    "back", "Go back", "Alt+Left";
    "forward", "Go forward", "Alt+Right";
    "up", "Go up one level", "Alt+Up";
    "refresh", "Refresh", "Ctrl+R";
    "address", "Edit address", "Ctrl+L";
    "address-alt", "Edit address (alternative)", "Alt+D";
    "new-tab", "New tab", "Ctrl+T";
    "close-tab", "Close tab", "Ctrl+W";
    "next-tab", "Next tab", "Ctrl+Tab";
    "prev-tab", "Previous tab", "Ctrl+Shift+Tab";
    "toggle-split", "Toggle split view", "Ctrl+\\";
    "switch-pane", "Next part of the window", "F6";
    "switch-pane-back", "Previous part of the window", "Shift+F6";
    "read-aloud", "Read the selection aloud, or stop", "Ctrl+Alt+R";
    "copy", "Copy", "Ctrl+C";
    "cut", "Cut", "Ctrl+X";
    "paste", "Paste", "Ctrl+V";
    "copy-to-other", "Copy to other pane", "F5";
    "move-to-other", "Move to other pane", "Shift+F5";
    "rename", "Rename", "F2";
    "batch-rename", "Batch rename", "Ctrl+Shift+R";
    "delete", "Move to Recycle Bin", "Delete";
    "delete-permanent", "Delete permanently", "Shift+Delete";
    "new-folder", "New folder", "Ctrl+Shift+N";
    "new-file", "New file", "Ctrl+Alt+N";
    "select-all", "Select all", "Ctrl+A";
    "select-none", "Select none", "";
    "invert-selection", "Invert selection", "Ctrl+Shift+I";
    "properties", "Properties", "Alt+Return";
    "search", "Search", "Ctrl+F";
    "filter", "Filter this folder", "Ctrl+Shift+F";
    "open-file", "Open a file with Cairn's dialog", "Ctrl+O";
    "quick-look", "Quick Look: preview in large", "";
    "copy-to", "Copy to a folder you choose", "";
    "move-to", "Move to a folder you choose", "";
    "compress", "Compress", "";
    "extract-here", "Extract archives here", "";
    "compare", "Compare the two panes", "";
    "tidy", "Tidy up this folder", "";
    "shelf-add", "Put on the shelf", "Ctrl+Shift+S";
    "shelf-copy", "Copy the shelf here", "";
    "shelf-move", "Move the shelf here", "";
    "shelf-clear", "Clear the shelf", "";
    "locks", "What's using this file?", "";
    "folder-note", "Note for this folder", "";
    "save-search", "Save this search", "";
    "toggle-preview", "Toggle preview pane", "Alt+P";
    "toggle-sidebar", "Toggle sidebar", "Ctrl+B";
    "fullscreen", "Full screen", "F11";
    "find-in-preview", "Find in the previewed file", "Ctrl+Alt+F";
    "preview-goto", "Go to page in the preview", "Ctrl+G";
    "palette", "Command palette", "Ctrl+Shift+P";
    "terminal", "Built-in terminal", "Ctrl+`";
    "terminal-new", "New terminal tab", "Ctrl+Shift+T";
    "terminal-next", "Next terminal tab", "Ctrl+Shift+PageDown";
    "terminal-prev", "Previous terminal tab", "Ctrl+Shift+PageUp";
    "terminal-external", "Open terminal in its own window", "";
    "run-command", "Run command in this folder", "Ctrl+Shift+`";
    "undo", "Undo last change", "Ctrl+Z";
    "toggle-operations", "Show operations", "Ctrl+Shift+O";
    "copy-path", "Copy path", "Ctrl+Shift+C";
    "toggle-hidden", "Show or hide hidden files", "Ctrl+H";
    "settings", "Settings", "Ctrl+,";
    "home", "Go to Home", "Alt+Home";
    "storage", "Analyse storage", "";
    "duplicates", "Find duplicates", "";
    "view-details", "Details view", "Ctrl+Shift+1";
    "view-list", "List view", "Ctrl+Shift+2";
    "view-grid", "Grid view", "Ctrl+Shift+3";
    "view-columns", "Column view", "Ctrl+Shift+4";
    "zoom-in", "Zoom in", "Ctrl+=";
    "zoom-out", "Zoom out", "Ctrl+-";
    "zoom-reset", "Zoom to 100 %", "Ctrl+0";
    "icons-bigger", "Bigger icons", "Ctrl+Alt+=";
    "icons-smaller", "Smaller icons", "Ctrl+Alt+-";
    "calc-size", "Calculate folder sizes", "";
    "save-workspace", "Save tabs as workspace", "";
    "pin", "Pin to Quick access", "";
    "open-new-tab", "Open in new tab", "";
    "reveal", "Show in Windows Explorer", "";
    "toggle-theme", "Switch light/dark theme", "";
    "clear-recent", "Clear recent items", "";
}

/// Effective shortcut map: defaults overridden by user choices
/// (an empty override means "unassigned").
pub fn effective(overrides: &HashMap<String, String>) -> HashMap<&'static str, String> {
    COMMANDS.iter().map(|c| (c.id, overrides.get(c.id).cloned().unwrap_or_else(|| c.chord.to_string()))).collect()
}

/// Converts a Slint key event into a chord name ("Ctrl+Shift+N", "F2",
/// "Alt+Left"). Returns None for bare modifier presses.
pub fn chord_from_key(text: &str, ctrl: bool, shift: bool, alt: bool) -> Option<String> {
    let mut chars = text.chars();
    let c = chars.next()?;
    let key: String = match c {
        '\u{0008}' => "Backspace".into(),
        '\u{0009}' => "Tab".into(),
        '\u{0019}' => "Tab".into(), // Backtab = Shift+Tab
        '\u{000a}' | '\r' => "Return".into(),
        '\u{001b}' => "Escape".into(),
        '\u{007f}' => "Delete".into(),
        '\u{0020}' => "Space".into(),
        '\u{0010}'..='\u{0018}' => return None,
        '\u{F700}' => "Up".into(),
        '\u{F701}' => "Down".into(),
        '\u{F702}' => "Left".into(),
        '\u{F703}' => "Right".into(),
        '\u{F704}'..='\u{F71B}' => format!("F{}", c as u32 - 0xF704 + 1),
        '\u{F727}' => "Insert".into(),
        '\u{F729}' => "Home".into(),
        '\u{F72B}' => "End".into(),
        '\u{F72C}' => "PageUp".into(),
        '\u{F72D}' => "PageDown".into(),
        '\u{F735}' => "Menu".into(),
        c if (c as u32) < 32 => {
            // Ctrl+letter may arrive as a control character.
            (((c as u8) + b'A' - 1) as char).to_string()
        }
        c => c.to_uppercase().collect(),
    };
    // Shift is implied by shifted punctuation (e.g. '?' ) — keep it only for
    // letters, digits and named keys.
    let named = key.chars().count() > 1;
    let show_shift = shift && (named || key.chars().all(|c| c.is_ascii_alphanumeric()) || c == '\u{0019}');
    let mut out = String::new();
    if ctrl {
        out.push_str("Ctrl+");
    }
    if alt {
        out.push_str("Alt+");
    }
    if show_shift || c == '\u{0019}' {
        out.push_str("Shift+");
    }
    // Plus and minus mean the same with Shift, without it, and on the keypad.
    let key = if ctrl { key.replace('+', "=").replace('_', "-") } else { key };
    let shift = shift && !(ctrl && (key == "=" || key == "-"));
    // Ctrl+Shift+digit arrives as the shifted symbol on some layouts.
    let key = if ctrl && shift {
        match key.as_str() {
            "!" => "1".into(),
            "@" | "\"" => "2".into(),
            "#" | "£" => "3".into(),
            "~" => "`".into(),
            _ => key,
        }
    } else {
        key
    };
    if (ctrl && shift) && !out.contains("Shift+") {
        out.push_str("Shift+");
    }
    out.push_str(&key);
    Some(out)
}

/// Ranks `title` against a palette query: subsequence match with bonuses
/// for word starts and contiguity. None = no match.
pub fn fuzzy_score(query: &str, title: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    let t: Vec<char> = title.to_lowercase().chars().collect();
    let mut score = 0;
    let mut ti = 0;
    let mut prev_match: Option<usize> = None;
    for qc in q {
        let mut found = None;
        while ti < t.len() {
            if t[ti] == qc {
                found = Some(ti);
                break;
            }
            ti += 1;
        }
        let i = found?;
        score += 1;
        if i == 0 || !t[i - 1].is_alphanumeric() {
            score += 8; // word start
        }
        if prev_match.is_some_and(|p| p + 1 == i) {
            score += 5; // contiguous
        }
        prev_match = Some(i);
        ti = i + 1;
    }
    Some(score * 10 - t.len() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_an_icon() {
        let bare: Vec<&str> = COMMANDS.iter().map(|c| c.id).filter(|id| crate::app::menus::icon(id) == 0).collect();
        assert!(bare.is_empty(), "{bare:?}");
        assert_eq!(shown("Alt+Return"), "Alt+Enter");
    }

    #[test]
    fn chords() {
        assert_eq!(chord_from_key("c", true, false, false).as_deref(), Some("Ctrl+C"));
        for (text, shift) in [("=", false), ("+", true), ("+", false)] {
            assert_eq!(chord_from_key(text, true, shift, false).as_deref(), Some("Ctrl+="));
        }
        assert_eq!(chord_from_key("_", true, true, false).as_deref(), Some("Ctrl+-"));
        assert_eq!(chord_from_key("+", false, true, false).as_deref(), Some("+"));
        assert_eq!(chord_from_key("N", true, true, false).as_deref(), Some("Ctrl+Shift+N"));
        assert_eq!(chord_from_key("\u{F705}", false, false, false).as_deref(), Some("F2"));
        assert_eq!(chord_from_key("\u{F702}", false, false, true).as_deref(), Some("Alt+Left"));
        assert_eq!(chord_from_key("\u{007f}", false, true, false).as_deref(), Some("Shift+Delete"));
        assert_eq!(chord_from_key("\u{0019}", true, true, false).as_deref(), Some("Ctrl+Shift+Tab"));
        assert_eq!(chord_from_key("\\", true, false, false).as_deref(), Some("Ctrl+\\"));
        assert_eq!(chord_from_key("\u{0010}", false, true, false), None);
        assert_eq!(chord_from_key("\u{000a}", false, false, true).as_deref(), Some("Alt+Return"));
    }

    #[test]
    fn defaults_are_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in COMMANDS {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
        }
        let mut chords = std::collections::HashSet::new();
        for c in COMMANDS.iter().filter(|c| !c.chord.is_empty()) {
            assert!(chords.insert(c.chord), "duplicate chord {}", c.chord);
        }
    }

    #[test]
    fn fuzzy() {
        assert!(fuzzy_score("nf", "New folder").unwrap() > fuzzy_score("nf", "Find duplicates").unwrap_or(-1000));
        assert!(fuzzy_score("xyz", "New folder").is_none());
        assert!(fuzzy_score("ren", "Rename").unwrap() > fuzzy_score("ren", "Batch rename").unwrap());
    }
}
