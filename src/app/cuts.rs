//! `CAIRN_WALK_CUTS=1 cairn --walk`: nothing may be out of reach, at any zoom.
//!
//! Every screen is opened at the size a window has at each step of the zoom,
//! and at a few awkward shapes. The mouse wheel is turned over everything that
//! scrolls. A control or a text of which an edge never came into view is
//! reported.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementRoot};
use slint::platform::{Key, WindowEvent};
use slint::ComponentHandle;

use super::walk::{key, prepare, wait, Step};
use crate::*;

/// Sizes to try, with the zoom at which a window on a common laptop
/// (1280 × 688) becomes that small.
pub const SIZES: [(f32, f32, &str); 9] = [
    (1280.0, 688.0, "100 %"),
    (1024.0, 550.0, "125 %"),
    (853.0, 459.0, "150 %"),
    (731.0, 393.0, "175 %"),
    (640.0, 344.0, "200 %"),
    (520.0, 340.0, "the least size"),
    (520.0, 900.0, "tall"),
    (1700.0, 340.0, "flat"),
    (960.0, 688.0, "half a screen"),
];

/// Components that show nothing outside of themselves, or shouldn't.
const FRAMES: [&str; 33] = [
    "PaneView", "PreviewPane", "TerminalPanel", "Workspace", "DialogFrame", "Sidebar", "OperationsDrawer", "SearchView", "SettingsView", "StorageView", "HomeView", "RecycleView", "DuplicatesView", "ShelfBar", "TextEdit", "AddressBar", "FilterBox", "CommandBar", "StatusBar", "NavBar", "TabStrip", "TextButton",
    "Segmented", "ComboBox", "Card", "SettingRow", "ContextMenu", "ContinueCard", "PlaceCard", "HistoryView", "JobView", "ColumnsView", "SideList",
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Box4 {
    l: f32,
    t: f32,
    r: f32,
    b: f32,
}

impl Box4 {
    fn of(e: &ElementHandle) -> Box4 {
        let (p, s) = (e.absolute_position(), e.size());
        Box4 { l: p.x, t: p.y, r: p.x + s.width, b: p.y + s.height }
    }
    fn and(self, o: Box4) -> Box4 {
        Box4 { l: self.l.max(o.l), t: self.t.max(o.t), r: self.r.min(o.r), b: self.b.min(o.b) }
    }
    fn empty(self) -> bool {
        self.r - self.l < 1.0 || self.b - self.t < 1.0
    }
}

/// The same element in two lists.
type Same = (String, String, [i32; 4]);

fn same(e: &ElementHandle) -> Same {
    let b = Box4::of(e);
    (e.type_name().unwrap_or_default().into(), e.id().unwrap_or_default().into(), [b.l, b.t, b.r, b.b].map(|v| (v * 4.0) as i32))
}

fn scrolls(e: &ElementHandle) -> bool {
    const ALL: [&str; 3] = ["Flickable", "ListView", "ScrollView"];
    e.type_name().is_some_and(|t| ALL.contains(&t.as_str())) || e.bases().is_some_and(|mut b| b.any(|t| ALL.contains(&t.as_str())))
}

/// What of an element has been seen so far: left, top, right and bottom edge.
#[derive(Clone, Default)]
struct Seen {
    edges: [bool; 4],
    /// How much at best was missing.
    where_: String,
    control: bool,
}

/// Role, name, id and which part of the window it is in.
type Kind = (String, String, String, String);

struct Look {
    seen: BTreeMap<Kind, Seen>,
    done: HashSet<String>,
    whole: Box4,
    /// What the screen below a window has.
    behind: HashSet<(String, String)>,
}

/// Everything that says what it is, once, and all that cuts something off.
fn list(ui: &AppWindow) -> (Vec<ElementHandle>, Vec<ElementHandle>) {
    let (mut had, mut shown, mut frames) = (HashSet::new(), Vec::new(), Vec::new());
    let mut had_frames = HashSet::new();
    ElementHandle::visit_descendants::<()>(&ui.root_element(), |e| {
        if e.accessible_role().is_some_and(|r| is_control(r) || r == AccessibleRole::Text) && had.insert((same(&e), e.accessible_label())) {
            shown.push(e.clone());
        }
        if (scrolls(&e) || e.type_name().is_some_and(|t| FRAMES.contains(&t.as_str()))) && had_frames.insert(same(&e)) {
            frames.push(e);
        }
        std::ops::ControlFlow::Continue(())
    });
    (shown, frames)
}

/// For every element the visible part of all it lies in.
fn windows(frames: &[ElementHandle], whole: Box4) -> HashMap<Same, (Box4, String)> {
    let mut m: HashMap<Same, (Box4, String)> = HashMap::new();
    for f in frames {
        let b = Box4::of(f);
        let part = f.type_name().filter(|t| ["Sidebar", "PaneView", "PreviewPane", "TerminalPanel", "DialogFrame", "OperationsDrawer", "SettingsView", "SideList"].contains(&t.as_str())).map(|t| if t == "PaneView" { format!("{t}{}", (b.l > 400.0) as i32) } else { t.to_string() });
        // Frames that have no size of their own.
        if b.empty() {
            continue;
        }
        let mut had = HashSet::new();
        f.visit_descendants::<()>(|d| {
            if d.accessible_role().is_some_and(|r| is_control(r) || r == AccessibleRole::Text) || scrolls(&d) {
                let k = same(&d);
                if had.insert(k.clone()) {
                    let e = m.entry(k).or_insert((whole, String::new()));
                    e.0 = e.0.and(b);
                    if let Some(p) = &part {
                        e.1.push_str(p);
                    }
                }
            }
            std::ops::ControlFlow::Continue(())
        });
    }
    m
}

fn is_control(r: AccessibleRole) -> bool {
    matches!(r, AccessibleRole::Button | AccessibleRole::Checkbox | AccessibleRole::Combobox | AccessibleRole::Slider | AccessibleRole::Spinbox | AccessibleRole::Tab | AccessibleRole::TextInput | AccessibleRole::ListItem | AccessibleRole::Switch | AccessibleRole::RadioButton)
}

impl Look {
    fn fresh(&self, role: AccessibleRole, label: &str) -> bool {
        !self.behind.contains(&(format!("{role:?}"), label.to_string()))
    }

    fn look(&mut self, ui: &AppWindow) -> Vec<(ElementHandle, Box4)> {
        let (all, frames) = list(ui);
        let views = windows(&frames, self.whole);
        let top = super::with_app_ret(0, |a| a.windows_open(ui)) > 0 || ui.global::<Dialogs>().get_menu_visible() || ui.global::<OpsData>().get_drawer_open();
        for e in &all {
            let Some(role) = e.accessible_role() else { continue };
            let (label, b) = (e.accessible_label().unwrap_or_default().to_string(), Box4::of(e));
            // What lies behind a window rests.
            if top && !self.fresh(role, &label) {
                continue;
            }
            // Says something else as soon as the pointer moves.
            if label.starts_with("Hover a block") || label.contains(" free of ") {
                continue;
            }
            if !(is_control(role) || role == AccessibleRole::Text) || label.trim().is_empty() || b.empty() || e.computed_opacity() < 0.05 {
                continue;
            }
            let (v, part_of) = views.get(&same(e)).cloned().unwrap_or((self.whole, String::new()));
            // The folders around the open one can have thousands of items.
            if part_of.contains("SideList") {
                continue;
            }
            let s = self.seen.entry((format!("{role:?}"), label, e.id().unwrap_or_default().to_string(), part_of)).or_default();
            // The start of a long path is behind "…".
            s.control = role != AccessibleRole::Text && e.type_name().is_none_or(|t| t != "CrumbButton");
            let part = b.and(v);
            if part.empty() {
                if s.where_.is_empty() {
                    s.where_ = format!("never in sight: at {:.0},{:.0} size {:.0}×{:.0}, room {:.0},{:.0}–{:.0},{:.0}", b.l, b.t, b.r - b.l, b.b - b.t, v.l, v.t, v.r, v.b);
                }
                continue;
            }
            // Shadows and rounding are not worth a word.
            for (i, ok) in [part.l - b.l < 1.5, part.t - b.t < 1.5, b.r - part.r < 1.5, b.b - part.b < 1.5].into_iter().enumerate() {
                s.edges[i] |= ok;
            }
            if s.edges != [true; 4] {
                s.where_ = format!("at {:.0},{:.0} size {:.0}×{:.0}, room {:.0},{:.0}–{:.0},{:.0}", b.l, b.t, b.r - b.l, b.b - b.t, v.l, v.t, v.r, v.b);
            }
        }
        frames.iter().filter(|e| scrolls(e)).map(|e| (e.clone(), Box4::of(e).and(views.get(&same(e)).map_or(self.whole, |v| v.0)))).filter(|(_, b)| b.r - b.l > 20.0 && b.b - b.t > 14.0).collect()
    }
}

/// Where everything in a scrolling part lies.
fn places(e: &ElementHandle) -> Vec<Same> {
    let mut v = Vec::new();
    e.visit_descendants::<()>(|d| {
        if d.accessible_role().is_some() {
            v.push(same(&d));
        }
        std::ops::ControlFlow::Continue(())
    });
    v
}

fn wheel(ui: &AppWindow, b: Box4, dx: f32, dy: f32) {
    let position = slint::LogicalPosition::new((b.l + b.r) / 2.0, (b.t + b.b) / 2.0);
    let _ = ui.window().dispatch_event_with_result(WindowEvent::PointerMoved { position });
    if dx == 0.0 && super::zoom::roll_page(ui, position, dy) {
        return;
    }
    let _ = ui.window().dispatch_event_with_result(WindowEvent::PointerScrolled { position, delta_x: dx, delta_y: dy });
}

/// Scrolling glides: until it has come to rest.
async fn still(e: &ElementHandle) {
    let mut last = Vec::new();
    for _ in 0..40 {
        wait(16).await;
        let now = places(e);
        if now == last {
            break;
        }
        last = now;
    }
}

async fn turn(ui: &AppWindow, look: &mut Look, depth: usize) {
    let parts = look.look(ui);
    // A scroll view is a frame with a flickable of the same size in it.
    let inner: Vec<Box4> = parts.iter().filter(|(e, _)| e.type_name().is_some_and(|t| t == "Flickable")).map(|p| p.1).collect();
    // A list on a page that scrolls itself can be just as wide as the page:
    // told apart by how many others it lies in.
    let mut within: HashMap<Same, usize> = HashMap::new();
    for (p, _) in parts.iter().filter(|(e, _)| e.type_name().is_some_and(|t| t == "Flickable")) {
        let (me, mut had) = (same(p), HashSet::new());
        p.visit_descendants::<()>(|d| {
            if scrolls(&d) && same(&d) != me && had.insert(same(&d)) {
                *within.entry(same(&d)).or_default() += 1;
            }
            std::ops::ControlFlow::Continue(())
        });
    }
    for (e, b) in parts {
        if e.type_name().is_some_and(|t| t != "Flickable") && inner.contains(&b) {
            continue;
        }
        // Known by where it begins; its height may change.
        let name = format!("{} {:?} {:?} {:.0} {:.0}", within.get(&same(&e)).copied().unwrap_or(0), e.type_name(), e.id(), Box4::of(&e).l, Box4::of(&e).r - Box4::of(&e).l);
        if !e.is_valid() || !look.done.insert(name) {
            continue;
        }
        // Every row and every column has to fit in between two steps.
        let step = |room: f32| (room * 0.45).min(room - 36.0).max(14.0);
        let (dx, dy) = (-step(b.r - b.l), -step(b.b - b.t));
        // To the beginning first, then every column of every line.
        roll(ui, &e, b, -dx * 1.4, 0.0, 40).await;
        roll(ui, &e, b, 0.0, -dy * 1.4, 40).await;
        let mut across = 0;
        // The panes side by side only move sideways.
        let sideways = e.id().is_some_and(|i| i == "Workspace::strip");
        loop {
            look.look(ui);
            let mut down = 0;
            while down < (if sideways { 0 } else if e.id().is_some_and(|i| i.starts_with("SideList")) { 8 } else { 150 }) && roll(ui, &e, b, 0.0, dy, 1).await > 0 {
                down += 1;
                if depth < 2 {
                    Box::pin(turn(ui, look, depth + 1)).await;
                } else {
                    look.look(ui);
                }
            }
            roll(ui, &e, b, 0.0, -dy, down).await;
            if across >= (if down == 0 { 60 } else { 12 }) || roll(ui, &e, b, dx, 0.0, 1).await == 0 {
                break;
            }
            across += 1;
        }
        roll(ui, &e, b, -dx, 0.0, across).await;
    }
}

/// Turns the wheel up to `most` times; returns how often something moved.
async fn roll(ui: &AppWindow, e: &ElementHandle, b: Box4, dx: f32, dy: f32, most: usize) -> usize {
    for n in 0..most {
        let before = places(e);
        wheel(ui, b, dx, dy);
        still(e).await;
        if e.is_valid() && places(e) == before {
            // A busy computer may only be starting.
            wait(90).await;
            still(e).await;
        }
        let now = if e.is_valid() { places(e) } else { vec![] };
        if std::env::var_os("CAIRN_WALK_TELL").is_some() {
            let mut rows = Vec::new();
            e.visit_descendants::<()>(|d| {
                if d.accessible_role() == Some(AccessibleRole::ListItem) {
                    rows.push(format!("{} {:.1}", d.accessible_label().unwrap_or_default(), d.absolute_position().y));
                }
                std::ops::ControlFlow::Continue(())
            });
            rows.dedup();
            println!("    wheel {dx:.0} {dy:.0} in {:?} {:.0},{:.0}: moved {}, {:?}", e.type_name(), b.l, b.t, now != before, rows.iter().take(4).collect::<Vec<_>>());
        }
        if !e.is_valid() || now == before {
            if std::env::var_os("CAIRN_WALK_TELL").is_some() && e.is_valid() {
                for _ in 0..3 {
                    wheel(ui, b, dx, dy);
                    wait(400).await;
                    println!("      once more: moved {}", places(e) != before);
                }
            }
            return n;
        }
    }
    most
}

/// Not there where there is little room, but to be had in another way.
fn elsewhere(label: &str) -> bool {
    // In the menu "…" of the command bar.
    ["Cut (", "Copy (", "Paste (", "Rename (F2)", "Move to Recycle Bin ("].iter().any(|p| label.starts_with(p))
        // The start of a path, behind "…"; the same box with fewer words.
        // Free space, which changes all the time.
        || label.contains(" free of ")
        || label.ends_with(':') || label.starts_with("Filter") || std::env::temp_dir().components().any(|c| c.as_os_str() == label)
        // The sidebar shows only signs already.
        || label == "Show icons only"
        // Back to how it is already; in the sidebar; less pressing buttons of
        // a narrow pane, which have keys and stand in the menus.
        || ["Reset to default", "Analyse storage", "Forward (Alt+Right)", "Refresh (Ctrl+R)", "Next page", "Previous page", "Show the start of the path", "Find a setting"].contains(&label)
        || label.starts_with("Looks in ")
        // Behind the filter button of the search page; looked at by itself.
        || ["Any date", "Any size", "Any type", "Contains text (text, code, .docx)", "Include hidden", "Indexed locations", "Match case", "Regex", "This folder & subfolders"].contains(&label)
        // Shorter words or a sign for the same thing.
        || ["Delete permanently", "Empty Recycle Bin", "Restore", "Clear marks", "Mark all but newest", "Mark all but oldest", "Move marked to Recycle Bin", "Largest folders", "Largest files", "By type", "Folders", "Files", "Types", "Extract selected", "Extract to…"].contains(&label)
        || label.starts_with("Leave files from")
        // The button "Details" of a low preview.
        || (label.starts_with("Show all ") && label.ends_with(" details"))
}

/// `all`: the controls the screen has where there is room for everything.
pub async fn scene(ui: &AppWindow, name: &str, size: (f32, f32), open: (Step, Step), t: &Path, all: &mut Vec<String>, behind: &mut HashSet<(String, String)>) -> Vec<(String, String)> {
    if let Some(b) = super::walk::base(name) {
        prepare(ui, size, (b, |_, _| {}), t).await;
        behind.extend(list(ui).0.iter().filter_map(|e| Some((format!("{:?}", e.accessible_role()?), e.accessible_label()?.to_string()))));
    }
    // A page made anew: nothing stays scrolled from the size before.
    prepare(ui, size, (|a, _| a.navigate_to(0, super::state::Location::Settings), |_, _| {}), t).await;
    if let Some(b) = super::walk::base(name) {
        prepare(ui, size, (b, |_, _| {}), t).await;
    }
    prepare(ui, size, open, t).await;
    wait(60).await;
    // Below a window that isn't built on a known screen: what comes first.
    if behind.is_empty() && super::with_app_ret(0, |a| a.windows_open(ui)) + ui.global::<Dialogs>().get_menu_visible() as usize > 0 {
        prepare(ui, size, (open.0, |_, _| {}), t).await;
        behind.extend(list(ui).0.iter().filter_map(|e| Some((format!("{:?}", e.accessible_role()?), e.accessible_label()?.to_string()))));
        prepare(ui, size, open, t).await;
    }
    // Screens with a part that is opened by a button in them.
    if name.ends_with("filters open") {
        if let Some(e) = list(ui).0.iter().find(|e| e.accessible_label().is_some_and(|l| l.starts_with("Filters:"))) {
            e.invoke_accessible_default_action();
            wait(60).await;
        }
    }
    if name.ends_with("details open") {
        if let Some(e) = list(ui).0.iter().find(|e| e.accessible_label().is_some_and(|l| l == "Details of the file")) {
            e.invoke_accessible_default_action();
            wait(60).await;
        }
    }
    let mut look = Look { behind: behind.clone(), seen: BTreeMap::new(), done: HashSet::new(), whole: Box4 { l: 0.0, t: 0.0, r: size.0, b: size.1 } };
    turn(ui, &mut look, 0).await;
    let mut out: Vec<(String, String)> = Vec::new();
    for ((role, label, id, _), s) in &look.seen {
        if s.edges == [true; 4] {
            continue;
        }
        let missing: Vec<&str> = ["left", "top", "right", "bottom"].into_iter().zip(s.edges).filter(|(_, ok)| !ok).map(|(n, _)| n).collect();
        let short: String = label.chars().take(60).collect();
        out.push((format!("{role} \"{short}\" {id}"), format!("{} never seen; {}", missing.join(", "), s.where_)));
    }
    let here: Vec<String> = look.seen.iter().filter(|(_, s)| s.control).map(|((_, label, ..), _)| label.clone()).collect();
    if all.is_empty() {
        *all = here;
    } else {
        for gone in all.iter().filter(|l| !here.contains(l) && !elsewhere(l)) {
            out.push((format!("\"{}\"", gone.chars().take(60).collect::<String>()), "isn't anywhere".into()));
        }
    }
    // With the keyboard: whatever has it must be in sight.
    let mut last = String::new();
    let mut names = HashSet::new();
    for n in 0..150 {
        key(ui, Key::Tab);
        wait(4).await;
        let at = ui.global::<FocusRequest>().get_focus_name().to_string();
        if at.is_empty() || at == last || !names.insert(at.clone()) {
            if n > 60 && names.contains(&at) {
                break;
            }
            continue;
        }
        last = at.clone();
        if n % 3 != 0 {
            continue;
        }
        wait(40).await;
        let (all, frames) = list(ui);
        let views = windows(&frames, look.whole);
        let found: Vec<(Box4, Box4)> = all.iter().filter(|e| e.accessible_role().is_some_and(is_control) && e.accessible_label().is_some_and(|l| l == at.as_str())).map(|e| (Box4::of(e), views.get(&same(e)).map_or(look.whole, |v| v.0))).collect();
        // Most of it: of a long row the last line of words may be cut.
        let seen = |(b, v): &(Box4, Box4)| {
            let p = b.and(*v);
            !p.empty() && (p.b - p.t) >= 0.7 * (b.b - b.t).min(v.b - v.t) && (p.r - p.l) >= 0.7 * (b.r - b.l).min(v.r - v.l)
        };
        if !found.is_empty() && !found.iter().any(seen) {
            let (b, v) = found[0];
            out.push((format!("Tab \"{at}\""), format!("the keyboard goes there out of sight: at {:.0},{:.0} size {:.0}×{:.0}, room {:.0},{:.0}–{:.0},{:.0}", b.l, b.t, b.r - b.l, b.b - b.t, v.l, v.t, v.r, v.b)));
        }
    }
    out
}

pub async fn run(ui: &AppWindow, scenes: Vec<(&'static str, Step, Step)>, t: &Path, share: (usize, usize)) -> Vec<String> {
    let mut lines = Vec::new();
    let sizes: Vec<_> = match std::env::var("CAIRN_WALK_SIZE").ok().and_then(|s| s.parse::<usize>().ok()) {
        Some(i) => vec![SIZES[i]],
        // CAIRN_WALK_SIZE=few: the ones where something is likely to be amiss.
        None if std::env::var_os("CAIRN_WALK_SIZE").is_some() => [2, 4, 5, 6, 7].map(|i| SIZES[i]).to_vec(),
        // Large text needs a larger window; these are the least it can have.
        None if std::env::var_os("CAIRN_WALK_LOOK").is_some() => vec![(1280.0, 688.0, "100 %"), (980.0, 640.0, "the least size"), (980.0, 1000.0, "tall"), (1700.0, 640.0, "flat")],
        None => SIZES.to_vec(),
    };
    for (k, (name, a, b)) in scenes.into_iter().enumerate() {
        if k % share.1 != share.0 {
            continue;
        }
        // Each fault once, with all the sizes where it is.
        let mut found: BTreeMap<String, (Vec<&str>, String)> = BTreeMap::new();
        let began = std::time::Instant::now();
        let (mut all, mut behind) = (Vec::new(), HashSet::new());
        for (w, h, zoom) in std::iter::once(&(1700.0, 1400.0, "plenty of room")).chain(&sizes) {
            for (what, how) in scene(ui, name, (*w, *h), (a, b), t, &mut all, &mut behind).await {
                let e = found.entry(what).or_insert((vec![], how));
                if !e.0.contains(zoom) {
                    e.0.push(zoom);
                }
            }
        }
        println!("… cuts of {name}: {} remarks in {:.1} s", found.len(), began.elapsed().as_secs_f32());
        for (what, (at, how)) in found {
            let line = format!("{name}: {what} at {}: {how}", at.join(", "));
            println!("? {line}");
            lines.push(line);
        }
    }
    lines
}
