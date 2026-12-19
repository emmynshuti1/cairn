//! Embedded terminal: shells running in a pseudo console (or Azure Cloud
//! Shell over a web socket), drawn by Cairn through [`screen::Screen`].

pub mod profiles;
pub mod screen;

pub use crate::platform::pty::Pty;

/// Where a terminal tab's bytes go to and come from.
pub enum Session {
    Local(Pty),
    #[cfg(windows)]
    Cloud(crate::platform::cloudshell::CloudShell),
}

impl Session {
    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        match self {
            Session::Local(p) => p.write(data),
            #[cfg(windows)]
            Session::Cloud(c) => c.write(data),
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        match self {
            Session::Local(p) => p.resize(cols, rows),
            #[cfg(windows)]
            Session::Cloud(c) => c.resize(cols, rows),
        }
    }
}

/// Bytes to send for a key pressed in the terminal panel (Slint key text,
/// with modifiers). Returns None for keys the terminal ignores.
///
/// `app_cursor`: the program asked for application cursor keys (vim, less…).
pub fn key_bytes(text: &str, ctrl: bool, shift: bool, alt: bool, app_cursor: bool) -> Option<Vec<u8>> {
    let special = |s: &str| Some(s.as_bytes().to_vec());
    // xterm modifier number: 1 + Shift(1) + Alt(2) + Ctrl(4).
    let m = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;
    let arrow = |c: char| {
        Some(if m > 1 {
            format!("\x1b[1;{m}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        })
    };
    let tilde = |n: u8| Some(if m > 1 { format!("\x1b[{n};{m}~") } else { format!("\x1b[{n}~") }.into_bytes());
    match text {
        "\n" | "\r" => return special("\r"),
        "\u{8}" => return special("\x7f"),
        "\t" if shift => return special("\x1b[Z"),
        "\t" => return special("\t"),
        "\u{19}" => return special("\x1b[Z"),
        "\u{1b}" => return special("\x1b"),
        "\u{7f}" => return tilde(3),
        "\u{F700}" => return arrow('A'),
        "\u{F701}" => return arrow('B'),
        "\u{F702}" => return arrow('D'),
        "\u{F703}" => return arrow('C'),
        "\u{F729}" => return arrow('H'),
        "\u{F72B}" => return arrow('F'),
        "\u{F72C}" => return tilde(5),
        "\u{F72D}" => return tilde(6),
        "\u{F727}" => return tilde(2),
        _ => {}
    }
    let mut chars = text.chars();
    let c = chars.next()?;
    if chars.next().is_none() {
        if ('\u{F704}'..='\u{F70F}').contains(&c) {
            // F1–F12
            return match c as u32 - 0xF704 {
                n @ 0..=3 => special(["\x1bOP", "\x1bOQ", "\x1bOR", "\x1bOS"][n as usize]),
                n => tilde([15, 17, 18, 19, 20, 21, 23, 24][n as usize - 4]),
            };
        }
        if ('\u{F700}'..='\u{F8FF}').contains(&c) || ('\u{10}'..='\u{18}').contains(&c) {
            return None; // other function keys, bare modifiers
        }
        if ctrl && c.is_ascii_alphabetic() {
            return Some(vec![(c.to_ascii_lowercase() as u8) - b'a' + 1]);
        }
        if ctrl {
            match c {
                ' ' | '@' => return Some(vec![0]),
                '[' => return Some(vec![0x1b]),
                '\\' => return Some(vec![0x1c]),
                ']' => return Some(vec![0x1d]),
                '/' | '_' => return Some(vec![0x1f]),
                _ => {}
            }
        }
        if alt {
            let mut v = vec![0x1b];
            v.extend(c.to_string().as_bytes());
            return Some(v);
        }
    }
    Some(text.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        let k = |t: &str, c: bool| key_bytes(t, c, false, false, false);
        assert_eq!(k("\n", false), Some(b"\r".to_vec()));
        assert_eq!(k("c", true), Some(vec![3]));
        assert_eq!(k("\u{F700}", false), Some(b"\x1b[A".to_vec()));
        assert_eq!(key_bytes("\u{F700}", false, false, false, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(k("\u{F703}", true), Some(b"\x1b[1;5C".to_vec()));
        assert_eq!(k("é", false), Some("é".as_bytes().to_vec()));
        assert_eq!(k("\u{F704}", false), Some(b"\x1bOP".to_vec()));
        assert_eq!(k("\u{F708}", false), Some(b"\x1b[15~".to_vec()));
        assert_eq!(k("\u{11}", true), None);
    }
}
