//! Main window placement: always opens fully on screen, remembers where it
//! was, and can start maximised (the default).

use slint::{ComponentHandle, LogicalPosition, LogicalSize};

use super::App;

/// Settings → Appearance → "When Cairn opens".
pub const START_MAXIMIZED: i32 = 0;
pub const START_REMEMBER: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

const PREFERRED: (f32, f32) = (1320.0, 820.0);

/// A comfortable window centred in the usable screen area.
pub fn centred(work: Rect) -> Rect {
    let w = PREFERRED.0.min(work.w * 0.94);
    let h = PREFERRED.1.min(work.h * 0.92 - 32.0);
    // The title bar (about 32 px) sits above the content area.
    Rect { x: work.x + (work.w - w) / 2.0, y: work.y + (work.h - h - 32.0).max(0.0) / 2.0, w, h }
}

/// Shrinks and moves `r` so the whole window is inside the work area.
pub fn fit(r: Rect, work: Rect) -> Rect {
    let w = r.w.clamp(400.0_f32.min(work.w), work.w);
    let h = r.h.clamp(300.0_f32.min(work.h), (work.h - 32.0).max(200.0));
    let x = r.x.clamp(work.x, (work.x + work.w - w).max(work.x));
    let y = r.y.clamp(work.y, (work.y + work.h - h - 32.0).max(work.y));
    Rect { x, y, w, h }
}

impl App {
    /// Sizes and places the window before it is first shown.
    pub fn place_window(&self) {
        let ui = self.ui();
        let win = ui.window();
        let mode = self.db.get_i32("window-start", START_MAXIMIZED);
        let max = mode == START_MAXIMIZED || (mode == START_REMEMBER && self.db.get_bool("window.maximized", true));
        let Some((x, y, w, h)) = cairn::platform::shell::work_area() else {
            // The system places windows itself.
            win.set_maximized(max);
            return;
        };
        let work = Rect { x, y, w, h };
        let saved = self.db.get("window.geometry").and_then(|s| {
            let v: Vec<f32> = s.split(',').filter_map(|p| p.parse().ok()).collect();
            (v.len() == 4).then(|| Rect { x: v[0], y: v[1], w: v[2], h: v[3] })
        });
        let r = match saved {
            Some(r) if mode == START_REMEMBER => fit(r, work),
            _ => centred(work),
        };
        // Set even when maximised: this is the size "restore down" returns to.
        win.set_size(LogicalSize::new(r.w, r.h));
        win.set_position(LogicalPosition::new(r.x, r.y));
        win.set_maximized(max);
    }

    /// Cairn was started again while this window is open: come to the front
    /// and show the folder that was asked for, if any.
    pub fn activated_again(&mut self, folder: &str) {
        use slint::winit_030::WinitWindowAccessor;
        let ui = self.ui();
        let win = ui.window();
        if win.is_minimized() {
            win.set_minimized(false);
        }
        win.with_winit_window(|w| w.focus_window());
        let path = std::path::PathBuf::from(folder);
        if !folder.is_empty() && path.is_dir() {
            let p = self.active;
            let here = self.panes[p].current_folder().is_some_and(|f| cairn::fs::paths::eq_ignore_case(&f, &path));
            if !here {
                self.new_tab(p, super::Location::Folder(path));
            }
        }
    }

    /// For screenshots: a normal window that fits the screen.
    pub fn fit_for_snapshot(&self) {
        if let Some((x, y, w, h)) = cairn::platform::shell::work_area() {
            let r = centred(Rect { x, y, w, h });
            self.ui().window().set_size(LogicalSize::new(r.w, r.h));
        }
    }

    pub fn save_window(&self) {
        let ui = self.ui();
        let win = ui.window();
        self.db.set_bool("window.maximized", win.is_maximized());
        if win.is_maximized() || win.is_minimized() || win.is_fullscreen() {
            return;
        }
        // In the system's units: Cairn's zoom doesn't change where the window is.
        let k = super::zoom::system_scale(win);
        let (p, s) = (win.position(), win.size());
        if s.width > 200 && s.height > 200 {
            let v = [p.x as f32 / k, p.y as f32 / k, s.width as f32 / k, s.height as f32 / k];
            self.db.set("window.geometry", &v.map(|f| format!("{f:.0}")).join(","));
        }
    }

    pub fn toggle_fullscreen(&self) {
        let ui = self.ui();
        let win = ui.window();
        win.set_fullscreen(!win.is_fullscreen());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The size reported by the user: 1920×1080 at 150 % is 1280×720.
    const SMALL: Rect = Rect { x: 0.0, y: 0.0, w: 1280.0, h: 720.0 };

    fn inside(r: Rect, work: Rect) -> bool {
        r.x >= work.x && r.y >= work.y && r.x + r.w <= work.x + work.w + 0.5 && r.y + r.h + 32.0 <= work.y + work.h + 0.5
    }

    #[test]
    fn opens_fully_on_small_screens() {
        assert!(inside(centred(SMALL), SMALL));
        assert!(inside(centred(Rect { x: 0.0, y: 40.0, w: 1024.0, h: 600.0 }), Rect { x: 0.0, y: 40.0, w: 1024.0, h: 600.0 }));
        let big = Rect { x: 0.0, y: 0.0, w: 2560.0, h: 1400.0 };
        assert_eq!((centred(big).w, centred(big).h), PREFERRED);
    }

    #[test]
    fn saved_positions_are_pulled_back_on_screen() {
        // Saved on a second monitor that is no longer connected.
        assert!(inside(fit(Rect { x: 2600.0, y: -300.0, w: 1320.0, h: 820.0 }, SMALL), SMALL));
        let ok = Rect { x: 50.0, y: 40.0, w: 900.0, h: 560.0 };
        assert_eq!(fit(ok, SMALL), ok);
    }
}
