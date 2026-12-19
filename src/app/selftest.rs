//! `cairn --self-test`: drives the real controller through common file
//! operations in a temporary folder and checks the disk after each step.
//! Prints a report and exits with code 0 (all passed) or 1.
//!
//! Only the temporary folder is touched (plus the Recycle Bin for the
//! recycle/undo steps, which restore what they recycle). The Windows
//! clipboard is not used.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Model};

use super::state::Location;
use super::{with_app, App, InputPurpose};
use crate::*;

enum Step {
    /// Performs an action.
    Act(&'static str, Box<dyn Fn(&mut App, &Path)>),
    /// Waits until the condition holds (or fails after the timeout).
    Expect(&'static str, Box<dyn Fn(&mut App, &Path) -> bool>),
}

fn act(name: &'static str, f: impl Fn(&mut App, &Path) + 'static) -> Step {
    Step::Act(name, Box::new(f))
}

fn expect(name: &'static str, f: impl Fn(&mut App, &Path) -> bool + 'static) -> Step {
    Step::Expect(name, Box::new(f))
}

fn select(app: &mut App, names: &[&str]) {
    let model = app.panes[0].model.clone();
    model.select_none();
    for (i, n) in names.iter().enumerate() {
        if let Some(row) = (0..model.visible_count()).find(|&r| model.entry_at(r).is_some_and(|e| e.name == *n)) {
            model.select_row(row, i > 0, false);
        }
    }
}

fn type_line(app: &mut App, line: &str) {
    for c in line.chars() {
        app.term_key(&c.to_string(), false, false, false);
    }
    app.term_key("\n", false, false, false);
}

fn steps() -> Vec<Step> {
    vec![
        act("open the test folder", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("folder lists 3 files", |a, _| a.panes[0].model.visible_count() == 3),
        act("create folder 'Alpha'", |a, t| {
            a.input = Some(InputPurpose::NewFolder(t.to_path_buf()));
            a.input_result(true, "Alpha");
        }),
        expect("'Alpha' exists and is listed", |a, t| t.join("Alpha").is_dir() && a.panes[0].model.row_of_path(&t.join("Alpha")).is_some()),
        act("rename 'one.txt' to 'first.txt'", |a, _| {
            select(a, &["one.txt"]);
            a.begin_rename();
            a.rename_commit(0, "first.txt");
        }),
        expect("renamed on disk", |_, t| t.join("first.txt").exists() && !t.join("one.txt").exists()),
        act("undo the rename (Ctrl+Z)", |a, _| a.run_command("undo")),
        expect("rename undone", |_, t| t.join("one.txt").exists() && !t.join("first.txt").exists()),
        act("open split view on 'Alpha'", |a, t| {
            a.toggle_split();
            a.navigate_to(1, Location::Folder(t.join("Alpha")));
            a.activate_pane(0);
        }),
        expect("right pane shows 'Alpha'", |a, t| a.panes[1].current_folder().as_deref() == Some(&t.join("Alpha"))),
        act("copy 'two.txt' to the other pane (F5)", |a, _| {
            select(a, &["two.txt"]);
            a.run_command("copy-to-other");
        }),
        expect("copy finished", |_, t| t.join("Alpha").join("two.txt").exists() && t.join("two.txt").exists()),
        act("copy 'two.txt' again (conflict → keep both)", |a, _| {
            select(a, &["two.txt"]);
            a.run_command("copy-to-other");
        }),
        act("answer the conflict prompt: keep both", |a, _| {
            if a.ui().global::<Dialogs>().get_conflict_visible() {
                a.conflict_result(1);
            }
        }),
        expect("both copies kept", |a, t| {
            if a.ui().global::<Dialogs>().get_conflict_visible() {
                a.conflict_result(1);
            }
            t.join("Alpha").join("two (2).txt").exists() && t.join("Alpha").join("two.txt").exists()
        }),
        act("move 'three.md' to the other pane (Shift+F5)", |a, _| {
            select(a, &["three.md"]);
            a.run_command("move-to-other");
        }),
        expect("moved", |_, t| t.join("Alpha").join("three.md").exists() && !t.join("three.md").exists()),
        act("undo the move", |a, _| a.run_command("undo")),
        expect("move undone", |_, t| t.join("three.md").exists() && !t.join("Alpha").join("three.md").exists()),
        act("delete 'one.txt' (Recycle Bin)", |a, _| {
            select(a, &["one.txt"]);
            a.run_command("delete");
        }),
        expect("deleted", |_, t| !t.join("one.txt").exists()),
        act("undo the delete", |a, _| a.run_command("undo")),
        expect("restored from the Recycle Bin", |_, t| t.join("one.txt").exists()),
        act("batch rename the .txt files", |a, _| {
            select(a, &["one.txt", "two.txt"]);
            a.open_batch_rename();
            let ui = a.ui();
            ui.global::<Dialogs>().set_rename_template("doc-{n:2}".into());
            a.rename_dialog_changed();
            a.rename_dialog_result(true);
        }),
        expect("batch renamed", |_, t| t.join("doc-01.txt").exists() && t.join("doc-02.txt").exists()),
        act("undo the batch rename", |a, _| a.run_command("undo")),
        expect("batch rename undone", |_, t| t.join("one.txt").exists() && t.join("two.txt").exists()),
        act("new file 'notes.md'", |a, t| {
            a.input = Some(InputPurpose::NewFile(t.to_path_buf()));
            a.input_result(true, "notes.md");
        }),
        expect("new file created", |_, t| t.join("notes.md").is_file()),
        act("filter the listing for 'one'", |a, _| a.filter_changed(0, "one")),
        expect("filter shows 1 item", |a, _| a.panes[0].model.visible_count() == 1),
        act("clear the filter", |a, _| a.filter_changed(0, "")),
        act("search for 'two' from here", |a, t| {
            a.navigate_to(0, Location::Search(t.to_path_buf()));
            let st = SearchState { query: "two".into(), ..Default::default() };
            a.search_run(0, st);
        }),
        expect("search finds 3 matches", |a, _| !a.panes[0].tab().search.state.running && a.panes[0].tab().search.results.len() == 3),
        act("back to the folder", |a, _| a.go_back(0)),
        expect("history back works", |a, t| a.panes[0].current_folder().as_deref() == Some(t)),
        act("add sample documents", |_, t| {
            // From the source tree, for previews and archives.
            let samples = super::tools::samples_dir();
            for f in ["report.docx", "bundle.zip", "budget.xlsx", "notes.md", "pitch.pptx", "sample.pdf"] {
                let _ = std::fs::copy(samples.join(f), t.join(f));
            }
        }),
        expect("they appear in the listing", |a, t| a.panes[0].model.row_of_path(&t.join("bundle.zip")).is_some()),
        act("rubber-band select the first two rows", |a, _| {
            a.lasso_begin(0, false);
            a.lasso_rows(0, 0, 1);
            a.lasso_end(0);
        }),
        expect("two rows selected", |a, _| a.panes[0].model.selection_count() == 2),
        act("switch this folder to Grid view", |a, _| a.set_view(0, 2)),
        act("leave the folder", |a, _| a.navigate_to(0, Location::Home)),
        act("come back to it", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("its Grid view was remembered", |a, _| a.panes[0].tab().view == 2 && !a.panes[0].loading),
        act("back to Details view", |a, _| a.set_view(0, 0)),
        act("preview the Word document", |a, t| {
            a.ui().global::<LayoutData>().set_preview_visible(true);
            select(a, &["report.docx"]);
            let _ = t;
            a.update_preview();
        }),
        expect("its first page is drawn", |a, _| a.ui().global::<PreviewData>().get_kind() == 10 && a.preview_state().0 >= 1),
        act("find 'quarterly' in it", |a, _| a.preview_find("quarterly")),
        expect("matches are found and marked", |a, _| {
            let pages = a.ui().global::<PreviewData>().get_pages();
            let marks: usize = (0..pages.row_count()).filter_map(|i| pages.row_data(i)).map(|p| p.marks.row_count()).sum();
            a.preview_state().1 >= 1 && marks >= 1
        }),
        act("zoom in on the page", |a, _| a.preview_zoom_step(1)),
        expect("the page is drawn larger", |a, _| a.ui().global::<PreviewData>().get_zoom() > 0.0 && a.preview_state().0 >= 1),
        act("preview the PDF and go to page 2", |a, _| {
            select(a, &["sample.pdf"]);
            a.update_preview();
        }),
        expect("page 2 is shown", |a, _| {
            let ui = a.ui();
            let pd = ui.global::<PreviewData>();
            if pd.get_kind() == 10 && pd.get_page_count() == 2 && pd.get_page() == 1 {
                a.preview_goto("2");
            }
            pd.get_page() == 2
        }),
        act("preview the presentation", |a, _| {
            select(a, &["pitch.pptx"]);
            a.update_preview();
        }),
        expect("its slides are drawn", |a, _| a.ui().global::<PreviewData>().get_unit() == "Slide" && a.preview_state().0 >= 1),
        act("preview the workbook", |a, _| {
            select(a, &["budget.xlsx"]);
            a.update_preview();
        }),
        expect("its cells are shown", |a, _| {
            let ui = a.ui();
            let pd = ui.global::<PreviewData>();
            pd.get_kind() == 8 && pd.get_sheet_lines().row_data(0).is_some_and(|l| l.cells.row_count() > 0)
        }),
        act("close the preview", |a, _| a.ui().global::<LayoutData>().set_preview_visible(false)),
        act("open bundle.zip like a folder", |a, t| {
            let e = cairn::fs::entry::Entry::from_path(&t.join("bundle.zip")).unwrap();
            a.open_entry(0, &e);
        }),
        expect("its contents are listed", |a, _| matches!(a.panes[0].tab().location(), Location::Archive(..)) && a.panes[0].model.visible_count() == 3),
        act("extract everything", |a, _| a.archive_extract(true)),
        expect("files extracted next to the archive", |_, t| t.join("bundle").join("src").join("main.rs").is_file() && t.join("bundle").join("readme.txt").is_file()),
        act("open the Recycle Bin", |a, _| a.navigate_to(0, Location::RecycleBin)),
        expect("the Recycle Bin is listed", |a, _| matches!(a.panes[0].tab().location(), Location::RecycleBin) && !a.panes[0].loading),
        act("show the built-in terminal", |a, _| {
            // Quick to start on every system.
            a.settings.terminal_default = if cfg!(windows) { "cmd" } else { "sh" }.into();
            a.toggle_terminal();
        }),
        act("type a command", |a, _| type_line(a, "echo cairn-terminal-ok")),
        expect("the shell answers", |a, _| a.term_text().lines().any(|l| l.trim().ends_with("cairn-terminal-ok") && !l.contains("echo"))),
        act("open a second shell in another tab", |a, t| {
            let wanted = if cfg!(windows) { ["git-bash", "powershell"] } else { ["bash", "sh"] };
            let list = a.term_profiles();
            if let Some(p) = wanted.iter().find_map(|w| list.iter().find(|p| p.id == *w && p.installed())).cloned() {
                a.term_open(p, t.to_path_buf());
            }
            type_line(a, "echo second-$((20+3))-ok");
        }),
        expect("it runs next to the first one", |a, _| a.terms.tabs.len() == 2 && (a.term_text().contains("second-23-ok") || a.terms.tabs[1].profile.id == "powershell")),
        act("switch back to the first tab", |a, _| a.term_cycle(-1)),
        expect("its output is still there", |a, _| a.terms.active == 0 && a.term_text().contains("cairn-terminal-ok")),
        act("close it", |a, _| a.term_close(0)),
        expect("the other tab stays", |a, _| a.terms.tabs.len() == 1),
        act("hide the terminal", |a, _| a.term_command("close")),
        act("change the theme, accent and corners", |a, _| {
            a.choose_theme("nord");
            a.choose_accent("#FF8800");
            a.ui().global::<Prefs>().set_corners(2);
            a.personal_setting_changed("corners");
        }),
        expect("the new look is applied", |a, _| {
            let ui = a.ui();
            let t = ui.global::<Theme>();
            t.get_accent() == slint::Color::from_rgb_u8(0xFF, 0x88, 0) && t.get_corner_scale() > 1.5 && t.get_dark()
        }),
        act("reset the look", |a, _| a.reset_personalization()),
        expect("the defaults are back", |a, _| a.ui().global::<Theme>().get_corner_scale() == 1.0),
        act("go Home", |a, _| a.navigate_to(0, Location::Home)),
        expect("home shows quick access", |a, _| a.ui().global::<HomeData>().get_quick().row_count() > 0),
    ]
}

pub fn run(ui: &AppWindow) {
    let base = std::env::temp_dir().join(format!("cairn-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("temp folder");
    std::fs::write(base.join("one.txt"), "one").unwrap();
    std::fs::write(base.join("two.txt"), "two two").unwrap();
    std::fs::write(base.join("three.md"), "# three").unwrap();

    let steps = Rc::new(steps());
    let index = Rc::new(RefCell::new(0usize));
    let started = Rc::new(RefCell::new(Instant::now()));
    let results: Rc<RefCell<Vec<(String, bool)>>> = Rc::new(RefCell::new(Vec::new()));
    let timer = Rc::new(slint::Timer::default());
    let weak = ui.as_weak();
    let t2 = timer.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(150), move || {
        let i = *index.borrow();
        if i >= steps.len() {
            t2.stop();
            let res = results.borrow();
            let passed = res.iter().filter(|(_, ok)| *ok).count();
            println!("\nCairn self-test: {passed}/{} checks passed", res.len());
            for (name, ok) in res.iter() {
                println!("  [{}] {name}", if *ok { "PASS" } else { "FAIL" });
            }
            let _ = std::fs::remove_dir_all(&base);
            let code = if passed == res.len() { 0 } else { 1 };
            let _ = weak.upgrade().map(|ui| ui.hide());
            std::process::exit(code);
        }
        let base = base.clone();
        let steps = steps.clone();
        let index = index.clone();
        let started = started.clone();
        let results = results.clone();
        with_app(move |app| match &steps[i] {
            Step::Act(name, f) => {
                f(app, &base);
                println!("  … {name}");
                *index.borrow_mut() += 1;
                *started.borrow_mut() = Instant::now();
            }
            Step::Expect(name, f) => {
                if f(app, &base) {
                    results.borrow_mut().push((name.to_string(), true));
                    *index.borrow_mut() += 1;
                    *started.borrow_mut() = Instant::now();
                } else if started.borrow().elapsed() > Duration::from_secs(8) {
                    results.borrow_mut().push((name.to_string(), false));
                    *index.borrow_mut() += 1;
                    *started.borrow_mut() = Instant::now();
                }
            }
        });
    });
    // Keep the timer alive for the lifetime of the event loop.
    std::mem::forget(timer);
}

