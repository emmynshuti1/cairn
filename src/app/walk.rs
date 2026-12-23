//! `cairn --walk I/N`, in builds with the `walk` feature: operates every
//! control on every screen with real clicks and keys, the way a person would,
//! and reports the ones that do nothing, can't be reached with the keyboard,
//! have no name for a screen reader, or stand outside the window.
//!
//! Runs without a visible window. `I/N` takes every N-th screen, so several
//! runs can share the work. Nothing reaches outside Cairn (see `cairn::dry`).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use i_slint_backend_testing::{AccessibleRole, ElementHandle, ElementQuery, ElementRoot};
use slint::platform::{Key, PointerEventButton, WindowEvent};
use slint::{ComponentHandle, LogicalSize};

use super::state::Location;
use super::{with_app, with_app_ret, App};
use crate::*;

pub(super) type Step = fn(&mut App, &Path);
/// Name, size, how to get there, and what to do once that is listed.
type Scene = (&'static str, (f32, f32), Step, Step);

const WIDE: (f32, f32) = (1280.0, 720.0);

fn settings(a: &mut App, section: i32) {
    a.navigate_to(0, Location::Settings);
    a.ui().global::<Prefs>().set_section(section);
}

fn in_folder(a: &mut App, t: &Path) {
    a.navigate_to(0, Location::Folder(t.to_path_buf()));
}

/// A folder with 120 files of six kinds.
fn many(t: &Path) -> PathBuf {
    let dir = t.join("Many");
    if !dir.exists() {
        let _ = std::fs::create_dir_all(&dir);
        for i in 0..120 {
            let _ = std::fs::write(dir.join(format!("{i:03} file.{}", ["txt", "rs", "md", "csv", "json", "log"][i % 6])), "x");
        }
    }
    dir
}

const ONE_WORD: &str = "ThisNameHasNoSpacesAtAllAndGoesOnForAVeryLongTimeSoThatNothingCanBeWrappedAnywhereInTheMiddleOfIt.log";

/// A deep folder with very long names in it.
fn long_place(t: &Path) -> PathBuf {
    let dir = t.join("A folder with quite a long name").join("and another one inside it").join("with a third").join("the last one");
    if !dir.exists() {
        let _ = std::fs::create_dir_all(dir.join("Zusammenfassungen der Besprechungen vom vergangenen Jahr"));
        for n in ["Minutes of the meeting about the plans for the new office building in the north of the city, final version (2) corrected.txt", ONE_WORD, "日本語のとても長いファイル名のテスト用ドキュメント.md", "a.txt"] {
            let _ = std::fs::write(dir.join(n), "x");
        }
    }
    dir
}

fn select(a: &mut App, name: &str) {
    let row = a.panes[0].current_folder().and_then(|f| a.panes[0].model.row_of_path(&f.join(name)));
    a.panes[0].model.select_row(row.unwrap_or(0), false, false);
    a.update_status(0);
}

const fn plain(name: &'static str, size: (f32, f32), open: Step) -> Scene {
    (name, size, open, |_, _| {})
}

/// Something on top of the test folder, once that is listed.
const fn over(name: &'static str, size: (f32, f32), then: Step) -> Scene {
    (name, size, in_folder, then)
}

fn scenes() -> Vec<Scene> {
    vec![
        plain("settings: personalize", (1280.0, 2600.0), |a, _| settings(a, 0)),
        plain("settings: layout", (1280.0, 2600.0), |a, _| settings(a, 7)),
        plain("settings: behaviour", (1280.0, 1700.0), |a, _| settings(a, 1)),
        plain("settings: search", (1280.0, 1300.0), |a, _| settings(a, 3)),
        plain("settings: terminal", (1280.0, 1700.0), |a, _| settings(a, 4)),
        plain("settings: previews", (1280.0, 900.0), |a, _| settings(a, 5)),
        plain("settings: about", (1280.0, 900.0), |a, _| settings(a, 6)),
        plain("settings: accessibility", (1280.0, 2200.0), |a, _| settings(a, 8)),
        plain("settings: keyboard", (1280.0, 700.0), |a, _| settings(a, 2)),
        plain("home", (1280.0, 1300.0), |a, _| a.navigate_to(0, Location::Home)),
        plain("folder", WIDE, in_folder),
        over("folder with a selection and the preview", (1280.0, 900.0), |a, _| {
            select(a, "report.docx");
            a.ui().global::<LayoutData>().set_preview_visible(true);
        }),
        over("icons", WIDE, |a, _| a.set_view(0, 2)),
        plain("columns", WIDE, |a, t| {
            in_folder(a, &t.join("Projects"));
            a.set_view(0, 3);
        }),
        over("split", WIDE, |a, _| a.toggle_split()),
        plain("search", WIDE, |a, t| a.navigate_to(0, Location::Search(t.to_path_buf()))),
        plain("search in a narrow window", (700.0, 720.0), |a, t| a.navigate_to(0, Location::Search(t.to_path_buf()))),
        plain("storage", WIDE, |a, t| {
            a.navigate_to(0, Location::Storage(t.to_path_buf()));
            a.storage_scan(0, &t.to_string_lossy());
        }),
        plain("duplicates", WIDE, |a, t| {
            a.navigate_to(0, Location::Duplicates(t.to_path_buf()));
            a.ui().global::<Bridge>().invoke_dups_scan(0, t.to_string_lossy().to_string().into());
        }),
        plain("recycle bin", WIDE, |a, _| a.navigate_to(0, Location::RecycleBin)),
        plain("archive", WIDE, |a, t| a.navigate_to(0, Location::Archive(t.join("bundle.zip"), String::new()))),
        over("properties", (1280.0, 900.0), |a, _| {
            select(a, "report.docx");
            a.show_properties();
        }),
        over("new file", WIDE, |a, _| a.open_new_file(None)),
        over("rename many", WIDE, |a, _| {
            a.panes[0].model.select_all();
            a.open_batch_rename();
        }),
        over("compress", WIDE, |a, _| {
            select(a, "report.docx");
            a.run_command("compress");
        }),
        over("tidy", WIDE, |a, _| a.run_command("tidy")),
        plain("open window", WIDE, |a, t| {
            let dir = t.to_path_buf();
            a.pick(super::picker::Ask::new(super::picker::Want::Files, "Open", "Open").types(&[("All files", &[]), ("Pictures", &["png", "svg"])]).dir(Some(dir)), |_, _| {});
        }),
        plain("save window", WIDE, |a, t| {
            let dir = t.to_path_buf();
            a.pick(super::picker::Ask::new(super::picker::Want::Save, "Save as", "Save").types(&[("Text document", &["txt"]), ("Markdown", &["md"])]).dir(Some(dir)).name("new.txt"), |_, _| {});
        }),
        plain("operations", WIDE, |a, _| {
            a.navigate_to(0, Location::Home);
            a.ui().global::<OpsData>().set_drawer_open(true);
        }),
        plain("palette", WIDE, |a, _| a.open_palette()),
        over("quick look", WIDE, |a, _| {
            select(a, "report.docx");
            a.quick_look();
        }),
        over("folder menu", (1280.0, 1000.0), |a, _| a.background_context(0, 500.0, 100.0)),
        over("file menu", (1280.0, 1000.0), |a, _| a.row_context(0, 3, 500.0, 60.0)),
        over("View menu", (1280.0, 1000.0), |a, _| a.open_toolbar_menu("view", 400.0, 60.0)),
        over("Sort menu", (1280.0, 1000.0), |a, _| a.open_toolbar_menu("sort", 400.0, 60.0)),
        over("New menu", (1280.0, 1000.0), |a, _| a.open_toolbar_menu("new", 260.0, 60.0)),
        over("column choices", (1280.0, 900.0), |a, _| a.column_menu(0, 3, 700.0, 170.0)),
        over("note", WIDE, |a, _| a.run_command("folder-note")),
        over("shelf", WIDE, |a, _| {
            a.panes[0].model.select_all();
            a.run_command("shelf-add");
        }),
        over("question", WIDE, |a, _| {
            select(a, "report.docx");
            a.run_command("delete-permanent");
        }),
        over("name question", WIDE, |a, t| a.ask_input(super::InputPurpose::NewFolder(t.to_path_buf()), "New folder", "Name", "New folder", "Create", -1)),
        over("file exists already", WIDE, |a, _| {
            let ui = a.ui();
            let d = ui.global::<Dialogs>();
            d.set_conflict_name("report.docx".into());
            d.set_conflict_source("39 KB\nModified today".into());
            d.set_conflict_target("38 KB\nModified yesterday".into());
            d.set_conflict_visible(true);
            a.window_opened();
        }),
        over("password", WIDE, |a, t| a.ask_archive_password(t.join("bundle.zip"), false, |_| {})),
        over("tag names", WIDE, |a, _| {
            a.feature_menu_run("tags-rename");
        }),
        over("command window", WIDE, |a, _| a.run_command("run-command")),
        over("find in a document", (1280.0, 900.0), |a, _| {
            select(a, "report.docx");
            a.ui().global::<LayoutData>().set_preview_visible(true);
            a.ui().global::<PreviewData>().set_find_open(true);
        }),
        over("terminal", WIDE, |a, _| a.run_command("terminal")),
        plain("blocked", WIDE, |a, _| a.explain_blocked(Path::new("Documents"))),
        (
            "compare",
            WIDE,
            |a, t| {
                in_folder(a, t);
                a.toggle_split();
                a.navigate_to(1, Location::Folder(t.join("Projects")));
            },
            |a, _| a.run_command("compare"),
        ),
        plain("small window", (420.0, 420.0), in_folder),
        plain("search with the filters open", WIDE, |a, t| a.navigate_to(0, Location::Search(t.to_path_buf()))),
        over("preview with the details open", (1280.0, 900.0), |a, _| {
            select(a, "report.docx");
            a.ui().global::<LayoutData>().set_preview_visible(true);
        }),
        // Awkward ones.
        over("many tabs", WIDE, |a, t| {
            for i in 0..15 {
                a.new_tab(0, if i % 2 == 0 { Location::Folder(t.join("Projects")) } else { Location::Settings });
            }
        }),
        plain("long names", WIDE, |a, t| a.navigate_to(0, Location::Folder(long_place(t)))),
        (
            "long names selected",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(long_place(t))),
            |a, _| {
                select(a, ONE_WORD);
                a.ui().global::<LayoutData>().set_preview_visible(true);
                a.show_properties();
            },
        ),
        // Names that can't be broken into lines, in every window with a name.
        (
            "a long word in a question",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(long_place(t))),
            |a, _| {
                select(a, ONE_WORD);
                a.run_command("delete-permanent");
            },
        ),
        (
            "a long word that exists already",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(long_place(t))),
            |a, _| {
                let ui = a.ui();
                let d = ui.global::<Dialogs>();
                d.set_conflict_name(ONE_WORD.into());
                d.set_conflict_source("39 KB\nModified today".into());
                d.set_conflict_target("38 KB\nModified yesterday".into());
                d.set_conflict_visible(true);
                a.window_opened();
            },
        ),
        (
            "a long word with a password",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(long_place(t))),
            |a, t| a.ask_archive_password(t.join(ONE_WORD), false, |_| {}),
        ),
        (
            "a long word in a message",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(long_place(t))),
            |a, _| a.error(format!("Couldn't open \"{ONE_WORD}\".")),
        ),
        (
            "long names in two panes",
            WIDE,
            |a, t| {
                a.navigate_to(0, Location::Folder(long_place(t)));
                a.toggle_split();
                a.navigate_to(1, Location::Folder(long_place(t)));
            },
            |a, _| {
                a.ui().global::<LayoutData>().set_preview_visible(true);
                a.update_preview();
            },
        ),
        (
            "many in groups",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(many(t))),
            |a, _| a.set_group(0, Some(cairn::fs::columns::Col::Type)),
        ),
        (
            "many icons in groups",
            WIDE,
            |a, t| a.navigate_to(0, Location::Folder(many(t))),
            |a, _| {
                a.set_view(0, 2);
                a.set_group(0, Some(cairn::fs::columns::Col::Type));
            },
        ),
        over("sheet in the preview", (1280.0, 900.0), |a, _| {
            select(a, "budget.xlsx");
            a.ui().global::<LayoutData>().set_preview_visible(true);
        }),
        plain("empty folder", WIDE, |a, t| {
            let _ = std::fs::create_dir_all(t.join("Empty"));
            a.navigate_to(0, Location::Folder(t.join("Empty")));
        }),
        plain("missing folder", WIDE, |a, t| a.navigate_to(0, Location::Folder(t.join("Not there")))),
        plain("a setting is searched", (1280.0, 900.0), |a, _| {
            settings(a, 0);
            a.filter_changed(0, "s");
        }),
        plain("a setting isn't found", (1280.0, 900.0), |a, _| {
            settings(a, 0);
            a.filter_changed(0, "qqq");
        }),
        over("failed operation", WIDE, |a, t| {
            let missing = long_place(t).join("this file was there a moment ago.txt");
            a.submit_job(cairn::fs::jobs::JobSpec::new(cairn::fs::jobs::JobKind::Copy, vec![missing], Some(t.to_path_buf()), cairn::fs::jobs::ConflictPolicy::Skip));
            a.ui().global::<OpsData>().set_drawer_open(true);
        }),
        over("menu at the edge", WIDE, |a, _| {
            let w = a.ui().window().size().to_logical(a.ui().window().scale_factor());
            a.row_context(0, 0, w.width - 4.0, w.height - 4.0);
        }),
        over("a long message", WIDE, |a, t| {
            let p = long_place(t);
            a.error(format!("Couldn't open \"{}\": the folder is on a drive that isn't connected at the moment, or you aren't allowed to look into it.", p.display()));
        }),
        over("shelf with long names", WIDE, |a, t| {
            a.navigate_to(0, Location::Folder(long_place(t)));
            a.shelf = (0..12).map(|i| long_place(t).join(format!("{i} {}.txt", "a rather long name for a file on the shelf ".repeat(3).trim()))).collect();
            a.sync_shelf();
        }),
    ]
}

/// What to try with a control.
#[derive(Clone, PartialEq, Debug)]
struct Target {
    role: AccessibleRole,
    label: String,
    /// Which one of several with the same role and label.
    nth: usize,
}

fn role_of(e: &ElementHandle) -> Option<AccessibleRole> {
    e.accessible_role().filter(|r| {
        matches!(r, AccessibleRole::Button | AccessibleRole::Checkbox | AccessibleRole::Combobox | AccessibleRole::Slider | AccessibleRole::Spinbox | AccessibleRole::Tab | AccessibleRole::TextInput | AccessibleRole::ListItem | AccessibleRole::Switch | AccessibleRole::RadioButton)
    })
}

type Key4 = (String, String, [i64; 4]);

fn key_of(e: &ElementHandle) -> Key4 {
    let (p, s) = (e.absolute_position(), e.size());
    (format!("{:?}", e.accessible_role()), e.accessible_label().unwrap_or_default().to_string(), [p.x, p.y, s.width, s.height].map(|v| (v * 2.0) as i64))
}

/// Everything with a role, once: the library hands out an element again for
/// every component it is made of, and for every way to it.
fn every(ui: &AppWindow) -> Vec<(ElementHandle, Key4)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let root = ElementQuery::from_root(ui).match_descendants().match_predicate(|e| e.accessible_role().is_some()).find_all();
    // The ones with a name first: the others may be the same element's parts.
    let (named, bare): (Vec<_>, Vec<_>) = root.into_iter().map(|e| (key_of(&e), e)).partition(|(k, _)| !k.1.is_empty());
    let places: HashSet<(String, [i64; 4])> = named.iter().map(|(k, _)| (k.0.clone(), k.2)).collect();
    for (k, e) in named.into_iter().chain(bare.into_iter().filter(|(k, _)| !places.contains(&(k.0.clone(), k.2)))) {
        if seen.insert(k.clone()) {
            out.push((e, k));
        }
    }
    out.sort_by_key(|(_, k)| (k.2[1], k.2[0]));
    out
}

fn all(ui: &AppWindow) -> Vec<ElementHandle> {
    usable(&every(ui))
}

fn usable(list: &[(ElementHandle, Key4)]) -> Vec<ElementHandle> {
    list.iter().cloned().map(|(e, _)| e).filter(|e| role_of(e).is_some() && e.size().width > 0.5 && e.size().height > 0.5 && e.computed_opacity() > 0.05).collect()
}

/// A click during which everything is brought up to date, as it happens by
/// itself while files are copied or a folder changes: it must not get lost.
async fn click(e: &ElementHandle) {
    slint::Timer::single_shot(Duration::from_millis(25), || {
        with_app(|a| {
            a.sync_all();
            a.refresh_home();
            a.refresh_tag_list();
            a.sync_shelf();
            a.refresh_jobs_ui();
            a.refresh_history_rows();
        })
    });
    e.single_click(PointerEventButton::Left).await;
}

/// A number that changes when anything a user can see or hear changes.
/// Going through all elements is what takes the time, so one round serves
/// for the picture and for finding things.
fn picture_of(ui: &AppWindow, list: &[(ElementHandle, Key4)]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for (e, k) in list {
        (k, e.accessible_value(), e.accessible_checked(), e.accessible_item_selected(), e.accessible_enabled()).hash(&mut h);
    }
    let t = ui.global::<Theme>();
    [t.get_accent(), t.get_folder(), t.get_surface(), t.get_window()].map(|c| c.as_argb_encoded()).hash(&mut h);
    ((t.get_corner_scale() * 100.0) as i64, t.get_font_family(), t.get_compact(), (t.get_text_scale() * 100.0) as i64).hash(&mut h);
    let l = ui.global::<LayoutData>();
    ((l.get_grid_icon()) as i64, l.get_preview_visible(), l.get_sidebar_rail(), ui.global::<Dialogs>().get_toast_text(), ui.global::<Dialogs>().get_toast_visible(), ui.global::<PreviewData>().get_zoom().to_bits(), ui.global::<PreviewData>().get_text_zoom().to_bits()).hash(&mut h);
    let f = ui.global::<FocusRequest>();
    (f.get_address_token(), f.get_filter_token(), f.get_list_token()).hash(&mut h);
    h.finish()
}

pub(super) fn key(ui: &AppWindow, k: Key) {
    let text: slint::SharedString = k.into();
    let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyPressed { text: text.clone() });
    let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyReleased { text });
}

pub(super) async fn wait(ms: u64) {
    let (tx, rx) = (std::rc::Rc::new(std::cell::Cell::new(false)), std::rc::Rc::new(std::cell::RefCell::new(None::<std::task::Waker>)));
    let (done, waker) = (tx.clone(), rx.clone());
    slint::Timer::single_shot(Duration::from_millis(ms), move || {
        done.set(true);
        if let Some(w) = waker.borrow_mut().take() {
            w.wake();
        }
    });
    std::future::poll_fn(move |cx| {
        if tx.get() {
            return std::task::Poll::Ready(());
        }
        *rx.borrow_mut() = Some(cx.waker().clone());
        std::task::Poll::Pending
    })
    .await
}

/// Files of many kinds for the lists to show.
pub(super) fn fill(t: &Path) {
    let samples = super::tools::samples_dir();
    for f in ["report.docx", "budget.xlsx", "notes.md", "bundle.zip", "logo.svg", "hello.rs", "sample.pdf"] {
        let _ = std::fs::copy(samples.join(f), t.join(f));
    }
    let _ = std::fs::copy(samples.join("notes.md"), t.join("notes copy.md"));
    std::fs::create_dir_all(t.join("Projects").join("Site").join("pages")).unwrap();
    std::fs::write(t.join("Projects").join("plan.txt"), "a plan").unwrap();
    // Made by some of the screens: there from the beginning for all.
    long_place(t);
}

/// Not pressed: they end the program, or wait for a person.
const LEFT_OUT: [&str; 2] = ["Close", "Close window"];

pub fn run(ui: &AppWindow, share: &str) {
    cairn::dry::start();
    let (i, n) = share.split_once('/').and_then(|(a, b)| Some((a.parse::<usize>().ok()?, b.parse::<usize>().ok()?))).unwrap_or((0, 1));
    let t: PathBuf = std::env::temp_dir().join(format!("cairn-walk-{}", std::process::id()));
    std::fs::create_dir_all(&t).unwrap();
    fill(&t);
    let ui = ui.clone_strong();
    let share = share.to_string();
    slint::spawn_local(async move {
        let (mut tried, mut found) = (0usize, Vec::<String>::new());
        let only = std::env::var("CAIRN_WALK_ONLY").ok();
        let monkey = std::env::var("CAIRN_WALK_MONKEY").ok().and_then(|v| v.parse::<u64>().ok());
        if let Some(seconds) = monkey {
            found = super::monkey::run(&ui, i as u64 + 1, seconds, &t).await;
        }
        if std::env::var_os("CAIRN_WALK_CUTS").is_some() {
            let list = scenes().into_iter().filter(|s| only.as_ref().is_none_or(|o| o.split('|').any(|o| s.0.contains(o)))).map(|(name, _, a, b)| (name, a, b)).collect();
            found = super::cuts::run(&ui, list, &t, (i, n)).await;
        }
        for (k, (name, size, open, then)) in scenes().into_iter().enumerate() {
            if monkey.is_some() || std::env::var_os("CAIRN_WALK_CUTS").is_some() || k % n != i || only.as_ref().is_some_and(|o| !o.split('|').any(|o| name.contains(o))) {
                continue;
            }
            let began = std::time::Instant::now();
            let before = tried;
            tried += scene(&ui, name, size, (open, then), &t, &mut found).await;
            println!("… {name}: {} controls in {:.1} s", tried - before, began.elapsed().as_secs_f32());
        }
        found.sort();
        found.dedup();
        for f in &found {
            println!("! {f}");
        }
        println!("walk {share}: {tried} controls operated, {} remarks", found.len());
        let _ = std::fs::remove_dir_all(&t);
        std::process::exit(if found.is_empty() { 0 } else { 1 });
    })
    .unwrap();
}

pub(super) async fn prepare(ui: &AppWindow, size: (f32, f32), open: (Step, Step), t: &Path) {
    let (first, second) = (t.to_path_buf(), t.to_path_buf());
    ui.window().set_size(LogicalSize::new(size.0, size.1));
    with_app(move |a| {
        a.reset_for_tour();
        while a.panes[0].tabs.len() > 3 {
            a.close_tab(0, 0);
        }
        a.clear_finished_jobs();
        a.settings.theme = 2;
        // CAIRN_WALK_LOOK=large: the largest text, bold, with larger buttons.
        if std::env::var("CAIRN_WALK_LOOK").is_ok_and(|l| l == "large") {
            let ui = a.ui();
            let p = ui.global::<Prefs>();
            p.set_text_size(20);
            p.set_bold_text(true);
            p.set_roomy(true);
        }
        a.apply_theme();
        a.ui().global::<LayoutData>().set_sidebar_rail(false);
        a.ui().global::<LayoutData>().set_sidebar_visible(true);
        open.0(a, &first);
    });
    for _ in 0..40 {
        wait(15).await;
        if !with_app_ret(true, |a| a.panes.iter().any(|p| p.loading)) {
            break;
        }
    }
    with_app(move |a| open.1(a, &second));
    // Until the screen stands still: listings, scans and motion have ended.
    let mut still = 0;
    for _ in 0..100 {
        wait(20).await;
        let busy = ui.window().has_active_animations() || with_app_ret(true, |a| a.panes.iter().any(|p| p.loading) || a.latest_op.is_some());
        still = if busy { 0 } else { still + 1 };
        if still >= 3 {
            break;
        }
    }
}

/// What is in the window on top, if there is one: the rest is behind it.
fn in_front(ui: &AppWindow) -> Option<HashSet<Key4>> {
    if super::with_app_ret(0, |a| a.windows_open(ui)) == 0 {
        return None;
    }
    let mut inside = HashSet::new();
    ui.root_element().visit_descendants::<()>(|f| {
        if f.type_name().is_some_and(|t| t == "DialogFrame") {
            f.visit_descendants::<()>(|e| {
                if e.accessible_role().is_some() {
                    inside.insert(key_of(&e));
                }
                std::ops::ControlFlow::Continue(())
            });
        }
        std::ops::ControlFlow::Continue(())
    });
    Some(inside).filter(|i| !i.is_empty())
}

fn targets(ui: &AppWindow) -> Vec<Target> {
    let mut count: HashMap<(String, String), usize> = HashMap::new();
    let front = in_front(ui);
    all(ui)
        .iter()
        .map(|e| (front.as_ref().is_none_or(|f| f.contains(&key_of(e))), e))
        .map(|(here, e)| (here, {
            let (role, label) = (role_of(e).unwrap(), e.accessible_label().unwrap_or_default().to_string());
            let c = count.entry((format!("{role:?}"), label.clone())).or_default();
            *c += 1;
            Target { role, label, nth: *c - 1 }
        }))
        // Counted all the same: `find` counts them too.
        .filter_map(|(here, t)| here.then_some(t))
        .collect()
}

fn find(ui: &AppWindow, t: &Target) -> Option<ElementHandle> {
    find_in(&every(ui), t)
}

fn find_in(list: &[(ElementHandle, Key4)], t: &Target) -> Option<ElementHandle> {
    usable(list).into_iter().filter(|e| role_of(e) == Some(t.role) && e.accessible_label().unwrap_or_default() == t.label.as_str()).nth(t.nth)
}

/// The screen a scene is built on, if that one is operated by itself: what
/// is on both is tried only there.
pub(super) fn base(name: &str) -> Option<Step> {
    const ON_FOLDER: [&str; 28] = [
        "menu at the edge",
        "question", "name question", "file exists already", "password", "tag names", "command window", "find in a document", "terminal",
        "icons", "columns", "properties", "new file", "rename many", "compress", "tidy", "open window", "save window", "palette", "quick look", "folder menu", "file menu", "View menu", "Sort menu", "New menu",
        "column choices", "note", "folder with a selection and the preview",
    ];
    match name {
        "settings: personalize" => None,
        "operations" | "blocked" => Some(|a, _| a.navigate_to(0, Location::Home)),
        "storage" | "duplicates" | "archive" | "shelf" | "compare" | "failed operation" => Some(in_folder),
        n if n.starts_with("settings: ") => Some(|a, _| settings(a, -1)),
        n if ON_FOLDER.contains(&n) => Some(in_folder),
        _ => None,
    }
}

async fn scene(ui: &AppWindow, name: &str, size: (f32, f32), open: (Step, Step), t: &Path, found: &mut Vec<String>) -> usize {
    let mut elsewhere = HashSet::new();
    // These have an address bar, places and a list of their own, with the
    // same names as below them: told apart by where they are.
    let twice = ["open window", "save window"].contains(&name);
    let mut below = HashSet::new();
    if let Some(b) = base(name) {
        prepare(ui, size, (b, |_, _| {}), t).await;
        below = every(ui).into_iter().map(|(_, k)| k).collect();
        elsewhere = targets(ui).into_iter().map(|x| (format!("{:?}", x.role), x.label)).collect();
    }
    prepare(ui, size, open, t).await;
    // Windows that ask for a text take it at once, without a click.
    if ["new file", "rename many", "compress", "save window", "palette", "note", "search", "column choices", "name question"].contains(&name) {
        for c in ["z", "q"] {
            let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyPressed { text: c.into() });
            let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyReleased { text: c.into() });
        }
        wait(60).await;
        if !all(ui).iter().any(|e| e.accessible_value().is_some_and(|v| v.contains("zq"))) {
            found.push(format!("{name}: what is typed right after opening goes nowhere"));
        }
        prepare(ui, size, open, t).await;
    }
    let list = targets(ui);
    // Places and names first: nothing has to be pressed for these.
    for e in all(ui) {
        let (p, s, label) = (e.absolute_position(), e.size(), e.accessible_label().unwrap_or_default());
        let what = format!("{name}: {:?} \"{}\"", role_of(&e).unwrap(), if label.is_empty() { e.id().unwrap_or_default() } else { label.clone() });
        if label.is_empty() {
            found.push(format!("{what} has no name"));
        }
        if (s.width < 16.0 || s.height < 16.0) && e.accessible_enabled() != Some(false) {
            found.push(format!("{what} is only {:.0} x {:.0}", s.width, s.height));
        }
        let scrolls = ["Sort by ", "Choices for "].iter().any(|s| label.starts_with(s)) || matches!(role_of(&e), Some(AccessibleRole::Tab | AccessibleRole::ListItem));
        if !scrolls && p.x < -1.0 || !scrolls && p.x + s.width > size.0 + 1.0 {
            found.push(format!("{what} stands outside the window ({:.0} to {:.0}; the panes moved by {:.0})", p.x, p.x + s.width, ui.global::<LayoutData>().get_strip_x()));
        }
        // A window's own buttons don't scroll: they have to be in the window.
        if ["Close", "Cancel", "Save", "OK"].contains(&label.as_str()) && (p.y < 0.0 || p.y + s.height > size.1) {
            found.push(format!("{what} stands above or below the window ({:.0} to {:.0})", p.y, p.y + s.height));
        }
    }
    let mut seen: HashSet<(String, String)> = HashSet::new();
    let mut tried = 0;
    let clock = std::time::Instant::now();
    let count = every(ui).len();
    println!("  {name}: {count} elements, read in {} ms", clock.elapsed().as_millis());
    for t2 in list {
        // Rows of a list, days, shortcuts…: a few of a kind are enough.
        let kind = (format!("{:?}", t2.role), if t2.role == AccessibleRole::ListItem { String::new() } else if twice { format!("{} {}", t2.label, t2.nth) } else { t2.label.clone() });
        if (!seen.insert(kind) && t2.role != AccessibleRole::Combobox) || LEFT_OUT.contains(&t2.label.as_str()) {
            continue;
        }
        if !twice && elsewhere.contains(&(format!("{:?}", t2.role), t2.label.clone())) {
            continue;
        }
        prepare(ui, size, open, t).await;
        let now = every(ui);
        let Some(e) = find_in(&now, &t2) else { continue };
        if twice && (below.contains(&key_of(&e)) || !(150.0..1100.0).contains(&e.absolute_position().x)) {
            continue;
        }
        let p = e.absolute_position();
        // Out of sight in a list that scrolls.
        if p.x < 0.0 || p.x + e.size().width > size.0 || p.y < 0.0 || p.y + e.size().height > size.1 || e.accessible_enabled() == Some(false) {
            continue;
        }
        tried += 1;
        if tried % 10 == 0 {
            println!("  {name}: {tried}");
        }
        let what = format!("{name}: {:?} \"{}\"{}", t2.role, t2.label, if t2.nth > 0 { format!(" ({})", t2.nth + 1) } else { String::new() });
        cairn::dry::take();
        let before = picture_of(ui, &now);
        match t2.role {
            AccessibleRole::Combobox => combo(ui, &t2, &what, found).await,
            AccessibleRole::Slider => {
                let old = e.accessible_value();
                let to = slint::LogicalPosition::new(p.x + e.size().width * 0.2, p.y + e.size().height / 2.0);
                e.drag(to, PointerEventButton::Left).await;
                wait(60).await;
                if find(ui, &t2).and_then(|e| e.accessible_value()) == old {
                    found.push(format!("{what} doesn't follow the mouse"));
                }
            }
            AccessibleRole::Spinbox => {
                let old = e.accessible_value();
                e.invoke_accessible_increment_action();
                wait(60).await;
                let new = find(ui, &t2).and_then(|e| e.accessible_value());
                if new == old {
                    found.push(format!("{what} doesn't count up"));
                }
            }
            AccessibleRole::TextInput => {
                click(&e).await;
                wait(40).await;
                for c in ["z", "q"] {
                    let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyPressed { text: c.into() });
                    let _ = ui.window().dispatch_event_with_result(WindowEvent::KeyReleased { text: c.into() });
                }
                wait(60).await;
                let typed = all(ui).iter().any(|e| e.accessible_value().is_some_and(|v| v.contains("zq")));
                // A password isn't told to anybody.
                // What a command has written can only be read.
                if !typed && !t2.label.contains("no protection") && !["Password", "Output"].contains(&t2.label.as_str()) {
                    found.push(format!("{what} doesn't take what is typed"));
                }
            }
            _ => {
                let was = e.accessible_checked();
                click(&e).await;
                let mut same = true;
                let mut after = Vec::new();
                let tick = t2.role == AccessibleRole::Checkbox;
                for ms in if tick { vec![60, 240, 700] } else { vec![60, 240] } {
                    wait(ms).await;
                    after = every(ui);
                    if picture_of(ui, &after) != before || !cairn::dry::take().is_empty() {
                        same = false;
                        if !tick || find_in(&after, &t2).is_none_or(|e| e.accessible_checked() != was) {
                            break;
                        }
                    }
                }
                // Choosing what is chosen already does nothing, rightly.
                let chosen = (was == Some(true) && t2.role != AccessibleRole::Checkbox) || e.accessible_item_selected() == Some(true);
                // Rows of the palette's list that lie under its foot.
                // What failed fails again, as fast as one can look.
                let hidden = name == "palette" && p.y > 640.0 || t2.label == "Try again";
                if same && !chosen && !hidden {
                    found.push(format!("{what} does nothing (at {p:?}, chosen: {:?})", e.accessible_item_selected()));
                }
                if t2.role == AccessibleRole::Checkbox && find_in(&after, &t2).is_some_and(|e| e.accessible_checked() == was) {
                    found.push(format!("{what} keeps its state"));
                }
            }
        }
        // Whatever that has opened, and the window it is in: Escape leads out.
        let open_now = |ui: &AppWindow| super::with_app_ret(0, |a| a.windows_open(ui)) + ui.global::<Dialogs>().get_menu_visible() as usize;
        let first = open_now(ui);
        for _ in 0..5 {
            if open_now(ui) == 0 {
                break;
            }
            key(ui, Key::Escape);
            wait(60).await;
        }
        if first > 0 && open_now(ui) > 0 {
            found.push(format!("{what}: after a click on it Escape closes nothing"));
        }
    }
    // Arrow keys go through a menu; Tab stays in it.
    if !name.contains("menu") && name != "palette" {
        keyboard(ui, name, size, open, t, &elsewhere, found).await;
    }
    tried
}

/// Opens a drop-down and takes every choice in turn, with the mouse; then
/// once with the keyboard.
async fn combo(ui: &AppWindow, t: &Target, what: &str, found: &mut Vec<String>) {
    // Its name is what it shows, so it is found by its place from here on.
    let Some(e) = find(ui, t) else { return };
    let place = e.absolute_position();
    // The window may rearrange after a choice: known by its name, if it has one.
    let name = e.accessible_label().filter(|l| Some(l) != e.accessible_value().as_ref());
    let at_place = || all(ui).into_iter().find(|e| role_of(e) == Some(AccessibleRole::Combobox) && if name.is_some() { e.accessible_label() == name } else { (e.absolute_position().x - place.x).abs() < 1.0 && (e.absolute_position().y - place.y).abs() < 1.0 });
    let outside = all(ui).len();
    let first = e.accessible_value().unwrap_or_default();
    click(&e).await;
    wait(80).await;
    let n = all(ui).len().saturating_sub(outside);
    if n == 0 {
        return found.push(format!("{what} doesn't open"));
    }
    key(ui, Key::Escape);
    wait(60).await;
    let mut shown = Vec::new();
    for k in 0..n.min(9) {
        let Some(e) = at_place() else { return found.push(format!("{what} is gone after a choice")) };
        // The choices are the rows that weren't there before.
        let old: HashSet<Key4> = every(ui).into_iter().map(|(_, k)| k).collect();
        click(&e).await;
        wait(80).await;
        let mut choices: Vec<ElementHandle> = every(ui).into_iter().filter(|(e, k)| role_of(e) == Some(AccessibleRole::ListItem) && !old.contains(k)).map(|(e, _)| e).collect();
        choices.sort_by_key(|e| e.absolute_position().y as i64);
        let Some(c) = choices.get(k) else { break };
        let want = c.accessible_label().unwrap_or_default();
        click(&c).await;
        wait(120).await;
        let now = at_place().and_then(|e| e.accessible_value()).unwrap_or_default();
        if now != want {
            found.push(format!("{what} shows \"{now}\" after \"{want}\" was chosen"));
            key(ui, Key::Escape);
            wait(40).await;
        }
        shown.push(want);
    }
    if shown.is_empty() {
        found.push(format!("{what} offers nothing that can be clicked"));
    }
    if !shown.contains(&first) && shown.len() < 9 {
        found.push(format!("{what} doesn't offer what it showed, \"{first}\""));
    }
    if let Some(e) = at_place().filter(|_| shown.len() > 1) {
        let old = e.accessible_value();
        click(&e).await;
        wait(60).await;
        for k in [Key::Home, Key::DownArrow, Key::Return] {
            key(ui, k);
            wait(30).await;
        }
        wait(30).await;
        let now = at_place().and_then(|e| e.accessible_value());
        if now.as_deref() != shown.get(1).map(|s| s.as_str()) {
            found.push(format!("{what} doesn't follow the arrow keys ({old:?} to {now:?})"));
        }
    }
}

/// Tab goes from control to control. What can be clicked must be reached.
async fn keyboard(ui: &AppWindow, name: &str, size: (f32, f32), open: (Step, Step), t: &Path, below: &HashSet<(String, String)>, found: &mut Vec<String>) {
    prepare(ui, size, open, t).await;
    let mut reached = HashSet::new();
    let mut idle = 0;
    let mut way = Vec::new();
    // The shell gets the Tab key, as it should; F6 leaves it.
    if name == "terminal" {
        // From the files into it, then out again.
        if ui.global::<FocusRequest>().get_region() != 1 {
            key(ui, Key::F6);
            wait(30).await;
        }
        key(ui, Key::F6);
        wait(30).await;
        if ui.global::<FocusRequest>().get_region() != 2 {
            found.push(format!("{name}: F6 doesn't leave the terminal"));
        }
    }
    for _ in 0..260 {
        key(ui, Key::Tab);
        wait(4).await;
        let at = ui.global::<FocusRequest>().get_focus_name().to_string();
        way.push(at.clone());
        // A page has to scroll along. Looking takes long: now and then will do.
        if way.len() % 9 == 0 && !at.is_empty() && ui.global::<FocusRequest>().get_on_page() {
            wait(60).await;
            let places: Vec<f32> = every(ui).into_iter().filter(|(_, k)| k.1 == at).map(|(e, _)| e.absolute_position().y + e.size().height / 2.0).collect();
            if !places.is_empty() && !places.iter().any(|y| (0.0..size.1 - 24.0).contains(y)) {
                found.push(format!("{name}: Tab goes to \"{at}\", which is out of sight ({:.0})", places[0]));
            }
        }
        idle = if at.is_empty() || !reached.insert(at) { idle + 1 } else { 0 };
        // Many tabs have the same few names.
        if idle > if name == "many tabs" { 60 } else { 25 } {
            break;
        }
    }
    // Escape closes a window, wherever in it the keyboard is.
    // Also right after it opened.
    for n in 0..=way.iter().take_while(|w| **w != way[0] || w.is_empty()).count().clamp(3, 12) {
        prepare(ui, size, open, t).await;
        let windows = |ui: &AppWindow| super::with_app_ret(0, |a| a.windows_open(ui));
        let before = windows(ui);
        if before == 0 {
            break;
        }
        ui.global::<FocusRequest>().set_focus_name("".into());
        for _ in 0..n {
            key(ui, Key::Tab);
            wait(4).await;
        }
        let at = ui.global::<FocusRequest>().get_focus_name();
        key(ui, Key::Escape);
        wait(150).await;
        if windows(ui) >= before {
            println!("  {name}: Escape after {n} times Tab, on \"{at}\", region {}", ui.global::<FocusRequest>().get_region());
            found.push(format!("{name}: Escape on \"{at}\" doesn't close the window"));
        }
    }
    prepare(ui, size, open, t).await;
    // Shared with the main window by name, so not looked at below.
    if ["open window", "save window"].contains(&name) {
        for n in ["Sort by Name", "Filter"] {
            if !reached.iter().any(|r| r.starts_with(n)) {
                found.push(format!("{name}: \"{n}\" can't be reached with Tab"));
            }
        }
    }
    let missed: Vec<String> = targets(ui)
        .into_iter()
        // What lies behind a window rests; its own screen is checked apart.
        .filter(|x| !below.iter().any(|(r, l)| *r == format!("{:?}", x.role) && (*l == x.label || x.label.contains(" free of ") && l.split(',').next() == x.label.split(',').next())))
        // Arrow keys do these: the steps of a number, a header's choices.
        .filter(|x| !x.label.ends_with(": less") && !x.label.ends_with(": more") && !x.label.starts_with("Choices for "))
        // A message goes away by itself, maybe before the round gets there.
        .filter(|x| x.label != "Close this message")
        // Lists and choice bars are one stop each; arrows go on inside.
        .filter(|x| !matches!(x.role, AccessibleRole::ListItem | AccessibleRole::RadioButton) && !x.label.is_empty() && !reached.contains(&x.label) && !reached.iter().any(|r| x.label.contains(" free of ") && r.split(',').next() == x.label.split(',').next()))
        .filter(|x| find(ui, x).is_some_and(|e| e.accessible_enabled() != Some(false)))
        .map(|x| x.label)
        .collect();
    for g in every(ui).into_iter().map(|(_, k)| k).filter(|k| k.0 == "Some(RadioGroup)" && !reached.contains(&k.1)) {
        found.push(format!("{name}: the choice bar \"{}\" can't be reached with Tab", g.1));
    }
    if !missed.is_empty() {
        println!("  {name}: the way of Tab: {}", way.iter().take(70).cloned().collect::<Vec<_>>().join(" | "));
        found.push(format!("{name}: {} controls can't be reached with Tab: {}", missed.len(), missed.iter().take(12).cloned().collect::<Vec<_>>().join(", ")));
    }
}
