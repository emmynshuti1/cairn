//! `CAIRN_WALK_MONKEY=SECONDS cairn --walk SEED/1`: clicks, types, scrolls,
//! resizes and changes tabs at random. Nothing may crash, and every so often
//! the window has to be usable again: Escape gets out of everything.
//!
//! It presses "Delete" as gladly as anything else, so it refuses to run
//! outside of the box made for it (`.devdata/linux-monkey.sh`): a Linux
//! namespace in which the computer's own drives and folders are hidden.

use std::path::Path;
use std::time::{Duration, Instant};

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, LogicalSize};

use super::walk::{key, wait};
use crate::*;

/// Small, repeatable numbers (xorshift).
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }
}

/// Only in the box: the marker lies on a file system made for this run, and
/// none of the computer's drives can be seen.
fn boxed() -> bool {
    cfg!(target_os = "linux") && Path::new("/tmp/cairn-monkey-box").is_file() && !Path::new("/mnt/c").exists() && std::fs::read_dir("/mnt").is_ok_and(|mut d| d.next().is_none())
}

pub async fn run(ui: &AppWindow, seed: u64, seconds: u64, t: &Path) -> Vec<String> {
    if !boxed() {
        return vec!["the monkey only runs in its box".into()];
    }
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let until = Instant::now() + Duration::from_secs(seconds);
    let (mut done, mut found) = (0u32, Vec::new());
    let send = |e| {
        let _ = ui.window().dispatch_event_with_result(e);
    };
    while Instant::now() < until {
        done += 1;
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        let what = dice.roll(100);
        // Said before it is done: the last line names what crashed.
        let say = |s: String| println!("{done} {s}");
        match what {
            0..=44 => {
                let mut all: Vec<ElementHandle> = Vec::new();
                ui.root_element().visit_descendants::<()>(|e| {
                    if e.accessible_role().is_some_and(|r| !matches!(r, AccessibleRole::Text | AccessibleRole::None)) && e.size().width > 1.0 && e.size().height > 1.0 {
                        all.push(e);
                    }
                    std::ops::ControlFlow::Continue(())
                });
                if all.is_empty() {
                    continue;
                }
                let e = all[dice.roll(all.len())].clone();
                let label = e.accessible_label().unwrap_or_default();
                if ["Close window"].contains(&label.as_str()) {
                    continue;
                }
                let button = if dice.roll(5) == 0 { PointerEventButton::Right } else { PointerEventButton::Left };
                say(format!("{button:?} click on {:?} {label:?}", e.accessible_role()));
                let (p, s) = (e.absolute_position(), e.size());
                let position = LogicalPosition::new(p.x + s.width * (0.1 + dice.roll(80) as f32 / 100.0), p.y + s.height / 2.0);
                send(WindowEvent::PointerMoved { position });
                send(WindowEvent::PointerPressed { position, button });
                if dice.roll(8) == 0 {
                    // Dragged somewhere.
                    for k in 1..6 {
                        let position = LogicalPosition::new(position.x + k as f32 * 20.0, position.y + k as f32 * (dice.roll(30) as f32 - 15.0));
                        send(WindowEvent::PointerMoved { position });
                        wait(4).await;
                    }
                }
                send(WindowEvent::PointerReleased { position, button });
            }
            45..=64 => {
                let keys = [Key::Tab, Key::Escape, Key::Return, Key::UpArrow, Key::DownArrow, Key::LeftArrow, Key::RightArrow, Key::Home, Key::End, Key::PageUp, Key::PageDown, Key::Delete, Key::Backspace, Key::F2, Key::F5, Key::F6, Key::F10, Key::F11, Key::Backtab, Key::Menu];
                let k = keys[dice.roll(keys.len())];
                say(format!("key {k:?}"));
                key(ui, k);
            }
            65..=74 => {
                let hold = [Key::Control, Key::Shift, Key::Alt];
                let letters = "abcdefghijklmnopqrstuvwxyz0123456789,.-=+`\\ ";
                let c = letters.chars().nth(dice.roll(letters.len())).unwrap();
                let mask = dice.roll(8);
                if mask == 4 && c == 'f' {
                    continue;
                }
                let with: Vec<Key> = hold.into_iter().enumerate().filter(|(i, _)| mask >> i & 1 == 1).map(|(_, k)| k).collect();
                say(format!("{with:?} + {c:?}"));
                for k in &with {
                    send(WindowEvent::KeyPressed { text: (*k).into() });
                }
                send(WindowEvent::KeyPressed { text: c.into() });
                send(WindowEvent::KeyReleased { text: c.into() });
                for k in &with {
                    send(WindowEvent::KeyReleased { text: (*k).into() });
                }
            }
            75..=79 => {
                let words = ["report", "ext:pdf size:>1kb", "Été à Kigali", "../..", "a*b?c", "\"", "日本語", "  ", "con", "x".repeat(300).leak()];
                let w = words[dice.roll(words.len())];
                say(format!("types {w:?}"));
                for c in w.chars() {
                    send(WindowEvent::KeyPressed { text: c.into() });
                    send(WindowEvent::KeyReleased { text: c.into() });
                }
            }
            80..=89 => {
                let position = LogicalPosition::new(dice.roll(size.width as usize) as f32, dice.roll(size.height as usize) as f32);
                let (delta_x, delta_y) = [(0.0, -120.0), (0.0, 120.0), (0.0, -2000.0), (0.0, 2000.0), (-120.0, 0.0), (120.0, 0.0)][dice.roll(6)];
                say(format!("wheel {delta_x} {delta_y} at {position:?}"));
                if !super::zoom::roll_page(ui, position, delta_y) {
                    send(WindowEvent::PointerScrolled { position, delta_x, delta_y });
                }
            }
            90..=93 => {
                let (w, h, _) = super::cuts::SIZES[dice.roll(super::cuts::SIZES.len())];
                say(format!("window {w} x {h}"));
                ui.window().set_size(LogicalSize::new(w, h));
            }
            94..=95 => {
                let z = [50, 75, 100, 125, 150, 200][dice.roll(6)];
                say(format!("zoom {z}"));
                super::with_app(move |a| a.set_zoom(z));
            }
            96..=97 => {
                // Something else changes the files meanwhile.
                let n = dice.roll(5);
                say(format!("files change ({n})"));
                let f = t.join(format!("other {n}.txt"));
                if f.exists() {
                    let _ = std::fs::remove_file(f);
                } else {
                    let _ = std::fs::write(f, "x");
                }
            }
            _ => {
                let base = t.to_path_buf();
                say("back to the test folder".into());
                if !base.exists() {
                    let _ = std::fs::create_dir_all(&base);
                    super::walk::fill(&base);
                }
                super::with_app(move |a| a.navigate_to(0, super::state::Location::Folder(base)));
            }
        }
        wait([0, 5, 30, 120][dice.roll(4)]).await;
        // Now and then at once, so that what went before is known.
        if done % 150 == 0 || dice.roll(12) == 0 {
            // Escape has to lead out of whatever is open.
            for _ in 0..12 {
                key(ui, Key::Escape);
                wait(30).await;
            }
            let open = super::with_app_ret(0, |a| a.windows_open(ui));
            if open > 0 || ui.global::<Dialogs>().get_menu_visible() {
                let o = ui.global::<Overlays>();
                let d = ui.global::<Dialogs>();
                let which = [("menu", d.get_menu_visible()), ("rename", d.get_rename_visible()), ("command", d.get_runner_visible()), ("palette", d.get_palette_visible()), ("input", d.get_input_visible()), ("confirm", d.get_confirm_visible()), ("conflict", d.get_conflict_visible()), ("properties", o.get_props_visible()), ("quick look", o.get_quick_visible()), ("open window", o.get_picker_visible()), ("columns", ui.global::<ColumnMenu>().get_visible()), ("tidy", o.get_tidy_visible()), ("new file", o.get_newfile_visible()), ("compare", o.get_compare_visible()), ("compress", o.get_pack_visible()), ("password", o.get_password_visible()), ("note", o.get_note_visible()), ("users of a file", o.get_locks_visible()), ("tag names", o.get_tagnames_visible())];
                found.push(format!("step {done}: twelve times Escape doesn't close {:?} (keyboard in part {}, last on \"{}\")", which.iter().filter(|w| w.1).map(|w| w.0).collect::<Vec<_>>(), ui.global::<FocusRequest>().get_region(), ui.global::<FocusRequest>().get_focus_name()));
                super::with_app(|a| a.reset_for_tour());
            }
            if super::with_app_ret(true, |a| a.panes.iter().take(2).any(|p| p.tabs.is_empty())) {
                found.push(format!("step {done}: a pane without a tab"));
            }
        }
        if done % 400 == 0 {
            super::with_app(|a| a.reset_for_tour());
        }
    }
    println!("{done} steps");
    found
}
