//! Zooming the whole window: text, icons and spacing grow together, sharply,
//! because the window is drawn at another scale and not enlarged as a picture.
//!
//! Ctrl + mouse wheel, Ctrl+= and Ctrl+-, Ctrl+0, the View menu and Settings →
//! Accessibility. Documents in the preview and the terminal keep their own
//! zoom while the pointer is over them.

use std::cell::Cell;

use slint::platform::WindowEvent;
use slint::winit_030::WinitWindowAccessor;
use slint::{ComponentHandle, LogicalPosition, LogicalSize};

use super::App;
use crate::*;

/// Percent.
pub const STEPS: [i32; 13] = [50, 60, 70, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];
/// The least room Cairn's screens need, in its own units.
pub const LEAST: (f32, f32) = (520.0, 340.0);

thread_local! {
    static ZOOM: Cell<f32> = const { Cell::new(1.0) };
    /// The scale the system asks for, where no window can be asked.
    static PLAIN: Cell<f32> = const { Cell::new(0.0) };
    /// Parts of a step, from touchpads.
    static TURNED: Cell<f32> = const { Cell::new(0.0) };
}

/// The next larger or smaller step.
pub fn next(now: i32, dir: i32) -> i32 {
    let found = if dir > 0 { STEPS.iter().find(|&&s| s > now) } else { STEPS.iter().rev().find(|&&s| s < now) };
    found.copied().unwrap_or(now)
}

/// The largest step at which everything still fits on a screen of `w` × `h`.
pub fn largest(w: f32, h: f32) -> i32 {
    STEPS.iter().rev().copied().find(|&s| w / (s as f32 / 100.0) >= LEAST.0 && h / (s as f32 / 100.0) >= LEAST.1).unwrap_or(100).max(100)
}

/// How large text may get on a screen of `w` × `h` with buttons `roomy`
/// times as large: the window still has to show something of a page.
pub fn most_text(w: f32, h: f32, roomy: f32) -> f32 {
    ((w / LEAST.0).min(h / LEAST.1) / roomy).clamp(1.3, 2.4)
}

/// The system's own scale, without Cairn's zoom.
pub fn system_scale(w: &slint::Window) -> f32 {
    if let Some(s) = w.with_winit_window(|x| x.scale_factor() as f32) {
        return s;
    }
    PLAIN.with(|p| {
        if p.get() == 0.0 {
            p.set(w.scale_factor() / ZOOM.with(Cell::get));
        }
        p.get()
    })
}

/// Gives the window the scale it should have. Cheap when it has it already;
/// called before every drawing, because the system sets its own scale when
/// the window is made or moves to another screen.
pub fn keep(w: &slint::Window) {
    let want = system_scale(w) * ZOOM.with(Cell::get);
    if (w.scale_factor() - want).abs() < 0.001 {
        return;
    }
    let size = w.size();
    let _ = w.dispatch_event_with_result(WindowEvent::ScaleFactorChanged { scale_factor: want });
    let _ = w.dispatch_event_with_result(WindowEvent::Resized { size: LogicalSize::new(size.width as f32 / want, size.height as f32 / want) });
    w.request_redraw();
}

/// Whole notches of the wheel; the small movements of a touchpad add up.
pub fn whole_turns(lines: f32) -> f32 {
    TURNED.with(|t| {
        let v = if t.get() * lines < 0.0 { lines } else { t.get() + lines };
        let whole = v.trunc();
        t.set(v - whole);
        whole
    })
}

/// A turn of the wheel over a page that scrolls as a whole (see PageRoll).
pub fn roll_page(ui: &AppWindow, at: LogicalPosition, dy: f32) -> bool {
    let (o, d) = (ui.global::<Overlays>(), ui.global::<Dialogs>());
    if o.get_any() || d.get_menu_visible() || d.get_palette_visible() || d.get_confirm_visible() || d.get_conflict_visible() || d.get_input_visible() || d.get_rename_visible() || d.get_runner_visible() || ui.global::<ColumnMenu>().get_visible() {
        return false;
    }
    ui.global::<PageRoll>().invoke_push(at.x, at.y, dy)
}

/// Ctrl + wheel at a place. False: what lies there zooms by itself and
/// should get the event.
pub fn wheel(ui: &AppWindow, at: LogicalPosition, lines: f32) -> bool {
    // An empty turn of the wheel asks whoever is there.
    let gate = ui.global::<ZoomGate>();
    gate.set_taken(false);
    let _ = ui.window().dispatch_event_with_result(WindowEvent::PointerScrolled { position: at, delta_x: 0.0, delta_y: 0.0 });
    if gate.get_taken() {
        return false;
    }
    let turned = whole_turns(lines);
    if turned != 0.0 {
        super::with_app(move |a| a.zoom_step(if turned > 0.0 { 1 } else { -1 }));
    }
    true
}

impl App {
    pub fn init_zoom(&mut self) {
        let z = self.db.get_i32("zoom", 100).clamp(STEPS[0], STEPS[STEPS.len() - 1]).min(self.zoom_limit());
        self.put_zoom(z);
    }

    fn zoom_limit(&self) -> i32 {
        // Large text and buttons need more room as well.
        let g = self.ui().global::<Theme>().get_grow();
        cairn::platform::shell::work_area().map(|(_, _, w, h)| largest(w / g, (h - 32.0) / g)).unwrap_or(300)
    }

    /// After the text or the buttons became larger: no more zoom than fits.
    pub fn fit_zoom(&self) {
        let most = self.zoom_limit();
        let ui = self.ui();
        let p = ui.global::<Prefs>();
        p.set_zoom_most(most);
        // What was chosen comes back when there is room for it again.
        let want = self.db.get_i32("zoom", 100).clamp(STEPS[0], STEPS[STEPS.len() - 1]).min(most);
        if want != p.get_zoom() {
            self.put_zoom(want);
        }
    }

    pub(super) fn put_zoom(&self, percent: i32) {
        let ui = self.ui();
        // Known before the zoom changes, where there is no real window.
        let _ = system_scale(ui.window());
        ZOOM.with(|z| z.set(percent as f32 / 100.0));
        let p = ui.global::<Prefs>();
        p.set_zoom(percent);
        p.set_zoom_most(self.zoom_limit());
        keep(ui.window());
    }

    pub fn set_zoom(&mut self, percent: i32) {
        let most = self.zoom_limit();
        let to = percent.clamp(STEPS[0], most);
        let now = self.ui().global::<Prefs>().get_zoom();
        if to != now {
            self.hide_tip();
            self.put_zoom(to);
            self.db.set("zoom", &to.to_string());
        }
        let end = if percent > most && to == now { " — the largest that fits this screen" } else { "" };
        self.toast(format!("Zoom {to} %{end}"), 0, if to == 100 { None } else { Some(("100 %", super::ToastAction::Command("zoom-reset"))) });
    }

    pub fn zoom_step(&mut self, dir: i32) {
        let now = self.ui().global::<Prefs>().get_zoom();
        self.set_zoom(if dir > 0 && now >= self.zoom_limit() { now + 1 } else { next(now, dir) });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_go_up_and_down() {
        assert_eq!(next(100, 1), 110);
        assert_eq!(next(100, -1), 90);
        assert_eq!(next(104, -1), 100);
        assert_eq!(next(300, 1), 300);
        assert_eq!(next(50, -1), 50);
    }

    #[test]
    fn never_larger_than_the_screen_allows() {
        assert_eq!(largest(1280.0, 688.0), 200);
        assert_eq!(largest(2560.0, 1400.0), 300);
        // Text twice as large on a laptop: no room for zoom on top of it.
        assert_eq!(largest(1280.0 / 1.88, 688.0 / 1.88), 100);
        assert!(most_text(1280.0, 688.0, 1.22) < 1.7 && most_text(2560.0, 1400.0, 1.0) == 2.4);
        // A tiny screen can still be used as it is.
        assert_eq!(largest(400.0, 200.0), 100);
    }
}
