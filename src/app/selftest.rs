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

/// How many operations in the test folder were undone; the history may have
/// some from earlier runs.
fn undone_in(a: &App, t: &Path) -> usize {
    let name = t.file_name().unwrap().to_string_lossy().into_owned();
    a.history.iter().filter(|h| h.undone && format!("{:?}", h.effects).contains(&name)).count()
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
        // Zooming the icons used to take the columns away for good.
        act("smaller, bigger and smaller icons in a list", |a, _| {
            a.step_icon_size(-1);
            a.step_icon_size(1);
        }),
        expect("a list turned into icons", |a, _| a.panes[0].tab().look.view == 2),
        act("smaller icons again, below the smallest", |a, _| a.step_icon_size(-1)),
        expect("the columns are back", |a, _| a.panes[0].tab().look.view == 0),
        act("bigger icons where there is nothing to show", |a, t| {
            let empty = t.join("nothing here");
            std::fs::create_dir(&empty).unwrap();
            a.navigate_to(0, Location::Folder(empty));
        }),
        expect("the empty folder is open", |a, _| !a.panes[0].loading && a.panes[0].model.visible_count() == 0),
        act("Ctrl+wheel in the empty folder", |a, _| a.step_icon_size(1)),
        expect("its columns stay", |a, _| a.panes[0].tab().look.view == 0),
        act("back to the test folder", |a, t| {
            std::fs::remove_dir(t.join("nothing here")).unwrap();
            a.navigate_to(0, Location::Folder(t.to_path_buf()));
        }),
        expect("its 3 files are listed again", |a, _| a.panes[0].model.visible_count() == 3),
        act("icons here, then the Recycle Bin", |a, _| {
            a.set_view(0, 2);
            a.navigate_to(0, Location::RecycleBin);
        }),
        expect("the bin has columns all the same", |a, _| a.panes[0].tab().look.view == 0),
        act("back to the folder", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("which still shows icons", |a, _| a.panes[0].tab().look.view == 2 && a.panes[0].model.visible_count() == 3),
        act("columns again", |a, _| a.set_view(0, 0)),
        act("zoom in with Ctrl+=", |a, _| {
            a.on_key("=", true, false, false);
        }),
        expect("everything is drawn at 110 %", |a, _| {
            let ui = a.ui();
            ui.global::<Prefs>().get_zoom() == 110 && (ui.window().scale_factor() / super::zoom::system_scale(ui.window()) - 1.1).abs() < 0.01 && a.db.get_i32("zoom", 0) == 110
        }),
        act("zoom far in", |a, _| a.set_zoom(5000)),
        expect("no further than the screen allows", |a, _| {
            let p = a.ui().global::<Prefs>().get_zoom();
            p > 110 && p == a.ui().global::<Prefs>().get_zoom_most()
        }),
        act("Ctrl+0", |a, _| {
            a.on_key("0", true, false, false);
        }),
        expect("back at 100 %", |a, _| a.ui().global::<Prefs>().get_zoom() == 100 && (a.ui().window().scale_factor() - super::zoom::system_scale(a.ui().window())).abs() < 0.01),
        act("high contrast", |a, _| {
            a.ui().global::<Prefs>().set_contrast(1);
            a.setting_changed("contrast");
        }),
        expect("black and white, saved", |a, _| a.ui().global::<Theme>().get_strong() && a.db.get_i32("contrast", 0) == 1),
        act("normal contrast", |a, _| {
            a.ui().global::<Prefs>().set_contrast(0);
            a.setting_changed("contrast");
        }),
        act("F6 through the window", |a, _| a.next_region(false)),
        expect("the sidebar is next", |a, _| a.ui().global::<FocusRequest>().get_region() == 2),
        act("F6 to the end and round", |a, _| {
            a.next_region(false);
            a.request_list_focus();
            a.ui().global::<FocusRequest>().set_region(0);
        }),
        expect("words for reading aloud", |a, _| {
            select(a, &["report.txt"]);
            let w = a.in_words();
            a.panes[0].model.select_none();
            w.contains("report.txt") || !w.is_empty()
        }),
        act("open 'New file' and type", |a, _| {
            a.open_new_file(None);
            type_text(&a.ui(), "typed");
        }),
        expect("the name field took the keys", |a, _| a.ui().global::<NewFileData>().get_name() == "typed"),
        act("choose another type with the arrow keys", |a, _| {
            let ui = a.ui();
            ui.global::<NewFileData>().set_filter("python".into());
            ui.global::<NewFileData>().invoke_action("next".into());
        }),
        expect("the filter left one, and it is chosen", |a, _| {
            let ui = a.ui();
            let o = ui.global::<NewFileData>();
            let found = super::model_vec(&o.get_types()).get(o.get_selected().max(0) as usize).is_some_and(|t| t.ext == "py");
            o.set_filter("".into());
            found
        }),
        act("close it, open 'Compress' and type", |a, _| {
            a.close_overlay();
            select(a, &["one.txt"]);
            a.run_command("compress");
            type_text(&a.ui(), "typed");
        }),
        expect("so did the name of the archive", |a, _| a.ui().global::<Overlays>().get_pack_name() == "typed"),
        act("close it, open the command palette and type", |a, _| {
            a.close_overlay();
            a.request_list_focus();
            a.open_palette();
            type_text(&a.ui(), "typed");
        }),
        expect("so did the palette", |a, _| a.ui().global::<Dialogs>().get_palette_query() == "typed"),
        act("close it", |a, _| {
            a.ui().global::<Dialogs>().set_palette_visible(false);
            a.request_list_focus();
            a.panes[0].model.select_none();
        }),
        act("change a shortcut in Settings, but press Tab", |a, _| {
            a.run_command("settings");
            let ui = a.ui();
            let p = ui.global::<Prefs>();
            p.set_section(2);
            p.set_recording_index(3);
            a.on_key("\t", false, false, false);
        }),
        expect("the change is off", |a, _| a.ui().global::<Prefs>().get_recording_index() == -1),
        act("start it again and leave the page", |a, _| {
            a.ui().global::<Prefs>().set_recording_index(3);
            a.ui().global::<Prefs>().set_section(0);
            a.on_key("q", false, false, false);
        }),
        expect("keys work again", |a, _| a.ui().global::<Prefs>().get_recording_index() == -1),
        act("close Settings", |a, _| a.run_command("close-tab")),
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
        expect("and nothing older was undone", |a, t| !a.undo_waits && a.undoing == 0 && a.latest_op.is_none() && t.join("Alpha").join("two (2).txt").exists() && a.panes[0].model.row_of_path(&t.join("one.txt")).is_some()),
        act("delete it and press Ctrl+Z in the same moment", |a, _| {
            select(a, &["one.txt"]);
            a.run_command("delete");
            a.run_command("undo");
        }),
        expect("the delete itself was undone", |a, t| !a.undo_waits && a.undoing == 0 && a.latest_op.is_none() && t.join("one.txt").exists() && t.join("Alpha").join("two (2).txt").exists() && undone_in(a, t) == 4),
        act("rename it twice", |a, t| {
            std::fs::write(t.join("first.txt"), "x").unwrap();
            std::fs::rename(t.join("first.txt"), t.join("second.txt")).unwrap();
            a.record(cairn::fs::history::OpKind::Rename, "Renamed \"first.txt\"".into(), vec![cairn::fs::jobs::Effect::Moved { from: t.join("first.txt"), to: t.join("second.txt") }]);
            std::fs::rename(t.join("second.txt"), t.join("third.txt")).unwrap();
            a.record(cairn::fs::history::OpKind::Rename, "Renamed \"second.txt\"".into(), vec![cairn::fs::jobs::Effect::Moved { from: t.join("second.txt"), to: t.join("third.txt") }]);
            a.run_command("undo");
            a.run_command("undo");
        }),
        expect("Ctrl+Z twice at once undoes both, one after the other", |a, t| a.undoing == 0 && t.join("first.txt").exists() && !t.join("second.txt").exists() && !t.join("third.txt").exists()),
        act("remove it", |_, t| std::fs::remove_file(t.join("first.txt")).unwrap()),
        expect("the list is as before", |a, t| a.panes[0].model.row_of_path(&t.join("first.txt")).is_none() && a.panes[0].model.row_of_path(&t.join("one.txt")).is_some()),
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
        expect("its Grid view was remembered", |a, _| a.panes[0].tab().look.view == 2 && !a.panes[0].loading),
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
        act("compress two files as 7z", |a, t| {
            a.navigate_to(0, Location::Folder(t.to_path_buf()));
        }),
        expect("back in the folder", |a, t| a.panes[0].current_folder().as_deref() == Some(t) && !a.panes[0].loading && a.panes[0].model.visible_count() > 3),
        act("choose 7z with a password", |a, _| {
            select(a, &["one.txt", "two.txt"]);
            a.run_command("compress");
            let ui = a.ui();
            let o = ui.global::<Overlays>();
            o.set_pack_format(1);
            o.invoke_pack_changed();
        }),
        expect("the name gets the right ending", |a, _| a.ui().global::<Overlays>().get_pack_target().ends_with(".7z")),
        act("compress", |a, _| {
            let ui = a.ui();
            let o = ui.global::<Overlays>();
            o.set_pack_name("locked.7z".into());
            o.set_pack_password("pass word".into());
            o.invoke_pack_result(true);
        }),
        expect("the archive is there", |a, t| t.join("locked.7z").is_file() && a.panes[0].model.row_of_path(&t.join("locked.7z")).is_some()),
        act("open it", |a, t| a.navigate_to(0, Location::Archive(t.join("locked.7z"), String::new()))),
        expect("Cairn asks for the password", |a, _| a.ui().global::<Overlays>().get_password_visible()),
        act("give the password", |a, _| a.ui().global::<Overlays>().invoke_password_result(true, "pass word".into())),
        expect("the protected files are listed", |a, _| a.panes[0].model.visible_count() == 2 && !a.panes[0].loading),
        act("back to the folder again", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("folder shown", |a, _| !a.panes[0].loading && a.panes[0].model.visible_count() > 3),
        act("filter for 'main', which is only in a subfolder", |a, _| a.filter_changed(0, "main")),
        expect("the subfolder's file is found", |a, t| a.panes[0].model.row_of_path(&t.join("bundle").join("src").join("main.rs")).is_some()),
        act("clear it", |a, _| a.filter_changed(0, "")),
        expect("only the folder's own items again", |a, t| a.panes[0].model.row_of_path(&t.join("bundle").join("src").join("main.rs")).is_none()),
        act("sort by size, then by name as well", |a, _| {
            a.sort_by(0, cairn::fs::columns::Col::Size as i32, false);
            a.sort_by(0, cairn::fs::columns::Col::Name as i32, true);
        }),
        expect("two sort keys are in use", |a, _| a.panes[0].tab().look.sort.len() == 2),
        act("sort by name only", |a, _| a.sort_by(0, cairn::fs::columns::Col::Name as i32, false)),
        act("tag 'one.txt' red", |a, t| a.toggle_tag(&[t.join("one.txt")], 0)),
        expect("the tag is shown and filtered for", |a, t| {
            if a.panes[0].tab().filter.is_empty() {
                a.filter_changed(0, "tag:red");
            }
            a.panes[0].model.visible_count() == 1 && a.panes[0].model.row_of_path(&t.join("one.txt")).is_some()
        }),
        act("take the tag off", |a, t| {
            a.toggle_tag(&[t.join("one.txt")], 0);
            a.filter_changed(0, "");
        }),
        act("new Python file from the window", |a, _| a.open_new_file(Some("py"))),
        expect("the window proposes a .py name", |a, _| a.ui().global::<NewFileData>().get_result().ends_with(".py")),
        act("create it", |a, _| {
            let ui = a.ui();
            let d = ui.global::<NewFileData>();
            d.set_name("tool".into());
            d.set_open_after(false);
            d.invoke_action("changed".into());
            d.invoke_action("ok".into());
        }),
        expect("tool.py exists", |_, t| t.join("tool.py").is_file()),
        act("open its properties", |a, t| a.open_properties(vec![t.join("tool.py")])),
        expect("there is much to read", |a, _| {
            let ui = a.ui();
            let d = ui.global::<PropsData>();
            d.get_general().row_count() >= 6 && d.get_attributes().row_count() >= 1 && !d.get_modified().is_empty()
        }),
        act("change the name and the date there", |a, _| {
            let ui = a.ui();
            let d = ui.global::<PropsData>();
            d.set_name("tool2.py".into());
            d.set_modified("2020-02-03 04:05:06".into());
            d.invoke_apply();
        }),
        expect("both are changed on disk", |_, t| std::fs::metadata(t.join("tool2.py")).and_then(|m| m.modified()).is_ok_and(|m| Some(m) == cairn::util::from_local(2020, 2, 3, 4, 5, 6))),
        act("ask for a file name with the save window", |a, t| {
            use super::picker::{Ask, Want};
            let to = t.join("picked.txt");
            a.pick(Ask::new(Want::Save, "Save", "Save").types(&[("Text", &["txt"])]).dir(Some(t.to_path_buf())).name("start"), move |_, v| {
                let _ = std::fs::write(&to, v[0].to_string_lossy().as_bytes());
            });
        }),
        expect("the window is open on the folder", |a, t| a.ui().global::<Overlays>().get_picker_visible() && a.panes[2].current_folder().as_deref() == Some(t) && !a.panes[2].loading),
        act("type a name and save", |a, _| {
            let ui = a.ui();
            ui.global::<PickerData>().set_name("report".into());
            ui.global::<PickerData>().invoke_action("ok".into());
        }),
        expect("the name got the chosen ending", |a, t| std::fs::read_to_string(t.join("picked.txt")).is_ok_and(|p| Path::new(&p) == t.join("report.txt")) && !a.ui().global::<Overlays>().get_picker_visible()),
        expect("both new files are listed", |a, t| ["tool2.py", "picked.txt"].iter().all(|n| a.panes[0].model.row_of_path(&t.join(n)).is_some())),
        act("put two files on the shelf", |a, _| {
            select(a, &["tool2.py", "picked.txt"]);
            a.run_command("shelf-add");
        }),
        act("go to 'Alpha' and move them there", |a, t| a.navigate_to(0, Location::Folder(t.join("Alpha")))),
        expect("'Alpha' is open", |a, t| a.panes[0].current_folder().as_deref() == Some(&t.join("Alpha")) && !a.panes[0].loading),
        act("move the shelf here", |a, _| a.run_command("shelf-move")),
        expect("both files arrived", |a, t| t.join("Alpha").join("tool2.py").exists() && t.join("Alpha").join("picked.txt").exists() && !t.join("tool2.py").exists() && a.shelf.is_empty()),
        act("tidy 'Alpha' by type", |a, _| a.run_command("tidy")),
        expect("a plan is shown", |a, _| a.ui().global::<Overlays>().get_tidy_visible() && a.ui().global::<TidyData>().get_count() >= 4),
        act("do it", |a, _| a.ui().global::<TidyData>().invoke_action("ok".into())),
        expect("files are in folders", |_, t| !t.join("Alpha").join("tool2.py").exists() && !t.join("Alpha").join("picked.txt").exists()),
        act("undo the tidying", |a, _| a.run_command("undo")),
        expect("everything is back, the new folders are gone", |_, t| t.join("Alpha").join("tool2.py").exists() && std::fs::read_dir(t.join("Alpha")).unwrap().flatten().all(|e| e.path().is_file())),
        act("write a note for the folder", |a, _| {
            a.run_command("folder-note");
            a.ui().global::<Overlays>().invoke_note_result(true, "Check these".into());
        }),
        expect("it stands above the files", |a, _| a.ui().global::<PaneData>().get_left().note == "Check these"),
        act("compare the two panes", |a, t| {
            a.navigate_to(0, Location::Folder(t.join("bundle")));
            a.navigate_to(1, Location::Folder(t.join("Alpha")));
            a.run_command("compare");
        }),
        expect("differences are listed", |a, _| a.ui().global::<Overlays>().get_compare_visible() && !a.ui().global::<CompareData>().get_running() && a.ui().global::<CompareData>().get_rows().row_count() > 3),
        act("close the comparison", |a, _| a.close_overlay()),
        act("open Home", |a, _| {
            a.activate_pane(0);
            a.navigate_to(0, Location::Home);
        }),
        expect("Home is shown", |a, _| a.ui().global::<PaneData>().get_left().kind == TabKind::Home),
        act("type in its address bar", |a, _| a.run_command("address")),
        expect("it is being edited", |a, _| a.ui().global::<FocusRequest>().get_field_active()),
        act("click inside it", |a, _| {
            let ui = a.ui();
            let (f, k) = (ui.global::<FocusRequest>(), ui.window().scale_factor());
            super::leave_field(ui.window(), ((f.get_field_x() + 20.0) * k, (f.get_field_y() + 8.0) * k));
        }),
        expect("it is still being edited", |a, _| a.ui().global::<FocusRequest>().get_field_active()),
        act("another program's window comes to the front", |a, _| super::window_activated(&a.ui(), false)),
        act("and Cairn again", |a, _| super::window_activated(&a.ui(), true)),
        expect("what was typed is still there", |a, _| a.ui().global::<FocusRequest>().get_field_active()),
        act("click somewhere else", |a, _| {
            let ui = a.ui();
            let (f, k) = (ui.global::<FocusRequest>(), ui.window().scale_factor());
            super::leave_field(ui.window(), ((f.get_field_x() + 20.0) * k, (f.get_field_y() + 300.0) * k));
        }),
        expect("it no longer asks for a path", |a, _| !a.ui().global::<FocusRequest>().get_field_active()),
        act("sort and view the Home page", |a, _| {
            a.navigate_to(0, Location::Home);
            a.set_view(0, 1);
        }),
        expect("Home follows", |a, _| a.ui().global::<HomeData>().get_view() == 1),
        act("back to cards", |a, _| a.set_view(0, 0)),
        act("look at an old Word file", |a, t| {
            let _ = std::fs::copy(super::tools::samples_dir().join("old.doc"), t.join("old.doc"));
            a.navigate_to(0, Location::Folder(t.to_path_buf()));
        }),
        expect("it is listed", |a, t| a.panes[0].model.row_of_path(&t.join("old.doc")).is_some()),
        act("preview it", |a, _| {
            a.ui().global::<LayoutData>().set_preview_visible(true);
            select(a, &["old.doc"]);
            a.update_preview();
        }),
        expect("its page is drawn without Office", |a, _| a.ui().global::<PreviewData>().get_kind() == 10 && a.preview_state().0 >= 1),
        // The pane is there and has its size before the document is.
        act("empty the pane", |a, _| a.clear_preview_content()),
        act("give it time to settle", |_, _| ()),
        act("a one-page document arrives", |a, t| {
            let doc = cairn::preview::paged::PagedDoc::open(&t.join("old.doc"), "doc").expect("sample");
            a.show_pages(std::sync::Arc::new(doc), false);
        }),
        expect("its page is drawn as well", |a, _| a.preview_state().0 >= 1),
        act("close the preview again", |a, _| a.ui().global::<LayoutData>().set_preview_visible(false)),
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
        act("\"Open terminal here\" of a place in the sidebar", |a, t| {
            a.place_context(&t.to_string_lossy(), "quick", 100.0, 100.0);
            a.menu_run("terminal-here");
        }),
        expect("opens in Cairn's own terminal, in that folder", |a, t| a.ui().global::<TermData>().get_visible() && a.terms.tabs.len() == 2 && a.terms.active == 1 && a.terms.tabs[1].dir == t),
        act("say where it is", |a, _| type_line(a, if cfg!(windows) { "cd" } else { "pwd" })),
        expect("the shell really is there", |a, t| a.term_text().replace(['\r', '\n'], "").contains(&*t.file_name().unwrap().to_string_lossy())),
        act("close that one and hide the terminal", |a, _| {
            a.term_close(1);
            a.term_command("close");
        }),
        act("open every menu", |a, t| {
            let mut bare = Vec::new();
            let mut opened = 0;
            let mut look = |a: &mut App, what: &str| {
                let n = a.menu.choices.len();
                opened += 1;
                bare.extend(a.menu.bare.drain(..).map(|b| format!("{what}: {b}")));
                assert!(n > 0, "{what} is empty");
            };
            let path = t.to_string_lossy().to_string();
            for kind in ["quick", "drive", "recent", "workspace", "saved-search", "tag-1", "storage-dir", "storage-file"] {
                a.place_context(&path, kind, 100.0, 100.0);
                look(a, kind);
            }
            for id in ["new", "sort", "view", "terminal", "more"] {
                a.open_toolbar_menu(id, 100.0, 100.0);
                look(a, id);
            }
            for row in 0..a.panes[0].model.visible_count().min(12) {
                a.row_context(0, row, 100.0, 100.0);
                look(a, "file");
            }
            for sub in ["menu:tags", "copy-path-as"] {
                a.row_context(0, 0, 100.0, 100.0);
                a.menu_run(sub);
                look(a, sub);
            }
            for sub in ["menu:new", "menu:sort", "menu:group", "menu:view", "menu:then"] {
                a.background_context(0, 100.0, 100.0);
                look(a, "folder");
                a.menu_run(sub);
                look(a, sub);
            }
            a.header_menu(0, 0, 100.0, 100.0);
            look(a, "column heads");
            a.term_menu(100.0, 100.0);
            look(a, "shells");
            println!("  {opened} menus; without an icon: {bare:?}");
            a.menu.bare = bare;
            a.ui().global::<Dialogs>().set_menu_visible(false);
        }),
        expect("every entry of every menu has its icon", |a, _| a.menu.bare.is_empty() && !a.ui().global::<Dialogs>().get_menu_visible()),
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

thread_local!(static HELD: RefCell<Option<std::fs::File>> = const { RefCell::new(None) });

/// Keeps a file open so that it can't be deleted.
#[cfg(windows)]
fn hold(path: &Path) {
    use std::os::windows::fs::OpenOptionsExt;
    HELD.set(Some(std::fs::OpenOptions::new().read(true).share_mode(1).open(path).expect("test file")));
}
#[cfg(not(windows))]
fn hold(_path: &Path) {}

fn says_blocked(a: &App) -> bool {
    let ui = a.ui();
    let d = ui.global::<Dialogs>();
    d.get_confirm_visible() && d.get_confirm_title().contains("Windows is blocking Cairn") && !d.get_toast_visible()
}

/// Operations that failed, as the Operations panel lists them.
fn failed_jobs(a: &App) -> Vec<(String, String)> {
    a.ui().global::<OpsData>().get_jobs().iter().filter(|j| j.state == 4).map(|j| (j.title.to_string(), j.detail.to_string())).collect()
}

/// What Cairn says when a change fails, and when Windows Security is why.
fn failure_steps() -> Vec<Step> {
    vec![
        act("open the test folder again", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("it is listed", |a, t| a.panes[0].current_folder().as_deref() == Some(t) && !a.panes[0].loading && a.panes[0].model.row_of_path(&t.join("notes.md")).is_some()),
        act("delete a file that is in use", |a, t| {
            a.clear_finished_jobs();
            hold(&t.join("notes.md"));
            select(a, &["notes.md"]);
            a.run_command("delete");
        }),
        expect("it says that nothing was moved, and why", |a, t| t.join("notes.md").exists() && failed_jobs(a).iter().any(|j| j.0 == "Couldn't move \"notes.md\" to the Recycle Bin" && j.1.starts_with("Nothing was changed: "))),
        act("try again while Windows Security protects the folder", |a, t| {
            cairn::fs::blocked::pretend(Some(t.to_path_buf()));
            let id = a.job_views[0].progress.id;
            a.retry_job(id);
        }),
        expect("it says that Windows is blocking Cairn", |a, t| t.join("notes.md").exists() && says_blocked(a)),
        expect("the new attempt replaced the old one", |a, _| failed_jobs(a).len() == 1 && failed_jobs(a)[0].1.contains("Windows Security")),
        act("cancel, then create a file that can't be made", |a, t| {
            a.confirm_result(false);
            a.create_file(t, "missing/file.txt", b"");
        }),
        expect("it says so again", |a, _| says_blocked(a)),
        act("allow it and try again", |a, _| {
            a.confirm_result(false);
            cairn::fs::blocked::pretend(None);
            HELD.set(None);
            let id = a.job_views[0].progress.id;
            a.retry_job(id);
        }),
        expect("now the file is deleted", |a, t| !t.join("notes.md").exists() && failed_jobs(a).is_empty() && a.latest_op.is_none()),
        act("undo it", |a, _| a.run_command("undo")),
        expect("and it is back", |_, t| t.join("notes.md").exists()),
    ]
}

/// A folder like a real project: nested, with Git's write-protected files.
fn make_project(at: &Path) {
    let objects = at.join(".git").join("objects").join("ab");
    std::fs::create_dir_all(&objects).unwrap();
    std::fs::create_dir_all(at.join("src").join("deep").join("er")).unwrap();
    std::fs::write(at.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(at.join("src").join("deep").join("er").join("main.js"), "let a = 1;").unwrap();
    let object = objects.join("cdef");
    std::fs::write(&object, "object").unwrap();
    let mut p = std::fs::metadata(&object).unwrap().permissions();
    p.set_readonly(true);
    std::fs::set_permissions(&object, p).unwrap();
}

fn project_is_whole(at: &Path) -> bool {
    at.join(".git").join("objects").join("ab").join("cdef").exists() && at.join("src").join("deep").join("er").join("main.js").exists()
}

fn quiet(a: &App) -> bool {
    a.latest_op.is_none() && !a.panes[0].loading && !a.ui().global::<Dialogs>().get_confirm_visible()
}

/// What people do every day, with folders like theirs.
fn everyday_steps() -> Vec<Step> {
    fn names(t: &Path) -> Vec<String> {
        std::fs::read_dir(t).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect()
    }
    vec![
        act("make a project folder", |a, t| {
            make_project(&t.join("project"));
            a.ui().global::<LayoutData>().set_preview_visible(true);
            a.navigate_to(0, Location::Folder(t.to_path_buf()));
        }),
        expect("the project is listed", |a, t| !a.panes[0].loading && a.panes[0].model.row_of_path(&t.join("project")).is_some()),
        act("open it in the other pane, deep inside", |a, t| {
            if !a.split {
                a.toggle_split();
            }
            a.navigate_to(1, Location::Folder(t.join("project").join("src").join("deep")));
            a.activate_pane(0);
        }),
        expect("the other pane shows it", |a, t| a.panes[1].current_folder() == Some(t.join("project").join("src").join("deep")) && !a.panes[1].loading),
        act("delete the project while it is open there", |a, _| {
            select(a, &["project"]);
            a.run_command("delete");
            // The other pane is read again all the while, as it happens when
            // something in it changes: it mustn't hold the folder again.
            for k in 0..80 {
                slint::Timer::single_shot(Duration::from_millis(k * 5), || {
                    with_app(|a| {
                        if a.split && a.panes[1].current_folder().is_some_and(|f| f.is_dir()) {
                            a.list_current(1, true);
                        }
                    })
                });
            }
        }),
        expect("it is in the Recycle Bin", |a, t| !t.join("project").exists() && quiet(a) && a.panes[0].model.row_of_path(&t.join("project")).is_none()),
        expect("the other pane went up to a folder that exists", |a, t| a.panes[1].current_folder().as_deref() == Some(t)),
        act("undo", |a, _| a.run_command("undo")),
        expect("the whole project is back", |a, t| project_is_whole(&t.join("project")) && a.panes[0].model.row_of_path(&t.join("project")).is_some()),
        act("open it in the other pane again", |a, t| {
            a.navigate_to(1, Location::Folder(t.join("project").join("src").join("deep")));
            a.activate_pane(0);
        }),
        expect("it is shown", |a, t| a.panes[1].current_folder() == Some(t.join("project").join("src").join("deep")) && !a.panes[1].loading),
        act("rename the project meanwhile", |a, _| {
            select(a, &["project"]);
            a.begin_rename();
            a.rename_commit(0, "renamed");
        }),
        expect("renamed, and the other pane follows", |a, t| project_is_whole(&t.join("renamed")) && a.panes[1].current_folder() == Some(t.join("renamed").join("src").join("deep")) && !a.panes[1].loading),
        act("add a file there", |_, t| std::fs::write(t.join("renamed").join("src").join("deep").join("new.js"), "1").unwrap()),
        expect("the other pane still notices changes", |a, t| a.panes[1].model.row_of_path(&t.join("renamed").join("src").join("deep").join("new.js")).is_some()),
        act("undo the rename", |a, _| a.run_command("undo")),
        expect("it has its name back", |a, t| project_is_whole(&t.join("project")) && quiet(a) && a.panes[1].current_folder() == Some(t.join("project").join("src").join("deep")) && a.panes[0].model.row_of_path(&t.join("project")).is_some()),
        act("copy it into the same folder", |a, t| a.submit_job(cairn::fs::jobs::JobSpec::new(cairn::fs::jobs::JobKind::Copy, vec![t.join("project")], Some(t.to_path_buf()), cairn::fs::jobs::ConflictPolicy::Ask))),
        expect("a second project appears beside it", |a, t| {
            if a.ui().global::<Dialogs>().get_conflict_visible() {
                a.conflict_result(1);
            }
            quiet(a) && project_is_whole(&t.join("project")) && names(t).iter().any(|n| n != "project" && n.starts_with("project") && project_is_whole(&t.join(n)))
        }),
        act("delete the original for good (Shift+Delete)", |a, _| {
            select(a, &["project"]);
            a.run_command("delete-permanent");
        }),
        expect("it asks first", |a, t| a.ui().global::<Dialogs>().get_confirm_visible() && t.join("project").exists()),
        act("yes", |a, _| a.confirm_result(true)),
        expect("write-protected files are gone as well", |a, t| !t.join("project").exists() && quiet(a)),
        act("new folder with Ctrl+Shift+N, while something else is selected", |a, _| {
            a.panes[0].model.select_row(0, false, false);
            assert!(a.panes[0].model.selection_count() == 1);
            a.run_command("new-folder");
        }),
        expect("it asks for a name", |a, _| a.ui().global::<Dialogs>().get_input_visible()),
        act("type one with accents and spaces", |a, _| a.input_result(true, "Été à Kigali 2026")),
        expect("the folder is there and it alone is selected", |a, t| t.join("Été à Kigali 2026").is_dir() && a.selected_paths() == [t.join("Été à Kigali 2026")]),
        act("create one file of every type in the New menu", |a, t| {
            a.navigate_to(0, Location::Folder(t.join("Été à Kigali 2026")));
            for ty in cairn::fs::templates::TYPES {
                a.feature_menu_run(&format!("new-type:{}", ty.ext));
            }
        }),
        expect("every file exists", |a, t| names(&t.join("Été à Kigali 2026")).len() == cairn::fs::templates::TYPES.len() && !a.panes[0].loading && a.panes[0].model.visible_count() == cairn::fs::templates::TYPES.len()),
        act("delete them all at once", |a, _| {
            a.panes[0].renaming = None;
            a.panes[0].model.select_all();
            a.run_command("delete");
        }),
        expect("the folder is empty", |a, t| names(&t.join("Été à Kigali 2026")).is_empty() && quiet(a)),
        act("undo", |a, _| a.run_command("undo")),
        expect("all of them are back", |a, t| names(&t.join("Été à Kigali 2026")).len() == cairn::fs::templates::TYPES.len() && quiet(a)),
        act("close the split view", |a, _| {
            a.toggle_split();
            a.ui().global::<LayoutData>().set_preview_visible(false);
        }),
    ]
}

/// A turn of the mouse wheel at a place in the window, once this step is over.
/// Types with real key events, once the window has been drawn.
fn type_text(ui: &AppWindow, text: &'static str) {
    let ui = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_millis(60), move || {
        let Some(ui) = ui.upgrade() else { return };
        for c in text.chars() {
            let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::KeyPressed { text: c.into() });
            let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::KeyReleased { text: c.into() });
        }
    });
}

fn wheel(ui: &AppWindow, x: f32, y: f32, dx: f32, dy: f32) {
    let ui = ui.clone_strong();
    slint::Timer::single_shot(Duration::from_millis(60), move || {
        let position = slint::LogicalPosition::new(x, y);
        let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::PointerMoved { position });
        let _ = ui.window().dispatch_event_with_result(slint::platform::WindowEvent::PointerScrolled { position, delta_x: dx, delta_y: dy });
    });
}

/// Every combination of window size and panels: nothing may stand outside
/// the window, and what doesn't fit can be scrolled to.
fn layout_steps() -> Vec<Step> {
    let mut v = vec![act("open the test folder for the layout checks", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf())))];
    for (w, h) in [(1280.0, 690.0), (1000.0, 640.0), (820.0, 560.0), (640.0, 420.0), (1900.0, 1000.0)] {
        for panels in 0..8u8 {
            v.push(act("set up the window", move |a, _| {
                let ui = a.ui();
                ui.window().set_size(slint::LogicalSize::new(w, h));
                let l = ui.global::<LayoutData>();
                l.set_sidebar_visible(panels & 1 != 0);
                l.set_preview_visible(panels & 2 != 0);
                // As left by an earlier version, or a larger screen.
                l.set_preview_width(900.0);
                l.set_sidebar_width(400.0);
                if a.split != (panels & 4 != 0) {
                    a.toggle_split();
                }
            }));
            v.push(expect("the panes fit the window or scroll", move |a, _| {
                let ui = a.ui();
                let k = ui.window().scale_factor();
                let win = ui.window().size().width as f32 / k;
                let l = ui.global::<LayoutData>();
                let (work, strip) = (l.get_work_width(), l.get_strip_width());
                let needed = if panels & 4 != 0 { 648.0 } else { 320.0 } + if panels & 2 != 0 { 258.0 } else { 0.0 };
                let preview = l.get_preview_shown();
                if panels & 2 != 0 && !(preview >= 249.0 && preview <= (work * 0.52).max(251.0) + 2.0) {
                    eprintln!("preview {preview} of {work}");
                }
                (panels & 2 == 0 || (preview >= 249.0 && preview <= (work * 0.52).max(251.0) + 2.0)) && work > 300.0 && work <= win && strip >= work - 1.0 && strip >= needed - 1.0 && (strip <= work + 1.0 || strip <= needed + 1.0) && a.panes[0].list_width >= 300.0
            }));
        }
    }
    // What doesn't fit is reached with the wheel.
    v.push(act("a small window with everything open", |a, _| {
        let ui = a.ui();
        ui.window().set_size(slint::LogicalSize::new(640.0, 420.0));
        ui.global::<LayoutData>().set_preview_visible(true);
        if !a.split {
            a.toggle_split();
        }
        a.activate_pane(0);
    }));
    v.push(expect("it starts at the first pane", |a, _| a.ui().global::<LayoutData>().get_strip_x() < 1.0));
    v.push(act("turn the wheel sideways over the files", |a, _| wheel(&a.ui(), 300.0, 300.0, -400.0, 0.0)));
    v.push(expect("the panes scroll together", |a, _| {
        let there = a.ui().global::<LayoutData>().get_strip_x() > 100.0;
        if !there {
            wheel(&a.ui(), 300.0, 300.0, -120.0, 0.0);
        }
        there
    }));
    v.push(act("work in the other pane", |a, _| a.activate_pane(1)));
    v.push(act("and in the first one again", |a, _| a.activate_pane(0)));
    v.push(expect("the one in use comes into view by itself", |a, _| a.ui().global::<LayoutData>().get_strip_x() < 1.0));
    v.push(act("open many tabs", |a, t| {
        for _ in 0..7 {
            a.new_tab(0, Location::Folder(t.to_path_buf()));
        }
        a.select_tab(0, 0);
    }));
    v.push(act("turn the wheel over the tabs", |a, _| {
        let ui = a.ui();
        ui.global::<LayoutData>().set_tabs_x(0.0);
        let x = if ui.global::<LayoutData>().get_sidebar_visible() { 130.0 } else { 80.0 };
        wheel(&ui, x, 62.0, 0.0, -300.0);
    }));
    v.push(expect("the tabs scroll", |a, _| a.ui().global::<LayoutData>().get_tabs_x() > 50.0));
    v.push(act("close them", |a, _| {
        while a.panes[0].tabs.len() > 1 {
            a.close_tab(0, 1);
        }
    }));
    v.push(act("back to a normal window", |a, _| {
        let ui = a.ui();
        ui.window().set_size(slint::LogicalSize::new(1180.0, 660.0));
        let l = ui.global::<LayoutData>();
        l.set_sidebar_visible(true);
        l.set_preview_visible(false);
        l.set_preview_width(330.0);
        l.set_sidebar_width(232.0);
        if a.split {
            a.toggle_split();
        }
    }));
    v
}

/// Columns, menus with the keyboard, and going to files by name.
fn browse_steps() -> Vec<Step> {
    vec![
        act("make folders in folders", |a, t| {
            std::fs::create_dir_all(t.join("one way").join("further").join("end")).unwrap();
            std::fs::write(t.join("one way").join("further").join("last.txt"), "x").unwrap();
            a.navigate_to(0, Location::Folder(t.join("one way")));
        }),
        expect("the folder is open", |a, t| a.panes[0].current_folder() == Some(t.join("one way")) && !a.panes[0].loading),
        act("switch to columns", |a, _| a.run_command("view-columns")),
        expect("the folders around it are shown, with the way marked", |a, t| {
            let p = &a.panes[0].parents;
            !p.is_empty() && p.last().is_some_and(|c| std::path::Path::new(c.path.as_str()) == t && c.current >= 0)
        }),
        act("select a folder", |a, _| {
            select(a, &["further"]);
            a.update_status(0);
        }),
        expect("its contents appear in the next column", |a, _| a.panes[0].peek.items.row_count() == 2),
        act("another program adds a file to it", |a, t| {
            std::fs::write(t.join("one way").join("further").join("more.txt"), "x").unwrap();
            a.refresh(0);
        }),
        expect("the next column shows it", |a, _| a.panes[0].peek.items.row_count() == 3),
        act("press →", |a, _| {
            a.on_key(&slint::SharedString::from(slint::platform::Key::RightArrow), false, false, false);
        }),
        expect("it is open and its first item selected", |a, t| a.panes[0].current_folder() == Some(t.join("one way").join("further")) && a.selected_paths() == [t.join("one way").join("further").join("end")]),
        act("press ←", |a, _| {
            a.on_key(&slint::SharedString::from(slint::platform::Key::LeftArrow), false, false, false);
        }),
        expect("back, with the folder selected", |a, t| a.panes[0].current_folder() == Some(t.join("one way")) && a.selected_paths() == [t.join("one way").join("further")]),
        act("click a file in a side column", |a, t| a.column_open(0, t.join("one way").join("further").join("last.txt"), false)),
        expect("its folder opens with the file selected", |a, t| a.selected_paths() == [t.join("one way").join("further").join("last.txt")]),
        act("back to details", |a, _| a.run_command("view-details")),
        expect("the side columns are gone", |a, _| a.panes[0].parents.is_empty()),
        act("open the context menu", |a, _| a.row_context(0, 0, 300.0, 200.0)),
        expect("arrow keys skip the lines between entries", |a, _| {
            let n = a.menu.choices.len() as i32;
            let mut at = -1;
            let mut seen = Vec::new();
            for _ in 0..n {
                at = a.menu_step(at, 1);
                seen.push(at);
            }
            a.menu.choices.iter().any(|c| c.is_none()) && seen.iter().all(|&i| a.menu.choices[i as usize].is_some()) && a.menu_step(0, -1) == a.menu_step(-1, -1)
        }),
        expect("a letter jumps to an entry", |a, _| a.menu.choices[a.menu_letter(-1, "r") as usize].as_ref().is_some_and(|t| t.starts_with('r'))),
        act("close it", |a, _| a.close_menu()),
        act("right-click one file, then at once another", |a, _| {
            a.row_context(0, 0, 300.0, 200.0);
            a.close_menu();
            a.row_context(0, 0, 320.0, 230.0);
            type_text(&a.ui(), "\u{1b}");
        }),
        expect("Escape closes the second menu", |a, _| !a.ui().global::<Dialogs>().get_menu_visible()),
        // Two questions so fast after each other that nothing is drawn in
        // between: the second one has the keyboard too.
        act("ask for a name", |a, t| a.ask_input(super::InputPurpose::NewFolder(t.to_path_buf()), "First", "Name", "first", "Create", -1)),
        act("and at once for another", |a, t| {
            a.ui().global::<Dialogs>().set_input_visible(false);
            a.request_list_focus();
            a.ask_input(super::InputPurpose::NewFolder(t.to_path_buf()), "Second", "Name", "second", "Create", -1);
            type_text(&a.ui(), "\u{1b}");
        }),
        expect("Escape closes the second question", |a, _| !a.ui().global::<Dialogs>().get_input_visible()),
        act("a question above the window to open files", |a, t| {
            let dir = t.to_path_buf();
            a.pick(super::picker::Ask::new(super::picker::Want::Files, "Open", "Open").dir(Some(dir)), |_, _| {});
            a.ask_confirm(super::ConfirmAction::RecycleOrDelete { paths: vec![], permanent: false }, "A question", "Only a test.", "", "OK", false);
        }),
        act("answer it", |a, _| {
            a.confirm_result(false);
            type_text(&a.ui(), "\u{1b}");
        }),
        expect("the window below has the keyboard again: Escape closes it", |a, _| !a.ui().global::<Overlays>().get_picker_visible() && a.picker.is_none()),
        act("index the test folder", |a, t| {
            let (db, root) = (a.data_dir.join("index.db"), t.to_path_buf());
            cairn::search::index::rebuild(&db, &root, &std::sync::atomic::AtomicBool::new(false), &|_| {}).unwrap();
            a.db.add_index_root(&root);
        }),
        act("type a file name in the palette", |a, _| {
            a.open_palette();
            a.palette_filter("last.txt");
        }),
        expect("the file is found anywhere", |a, t| a.palette.iter().any(|x| matches!(x, super::menus::PaletteAction::File(p) if *p == t.join("one way").join("further").join("last.txt")))),
        act("type the start of a command and of a file", |a, _| a.palette_filter("re")),
        expect("only names with the text are offered, files among them", |a, _| {
            let items = a.ui().global::<Dialogs>().get_palette_items();
            items.iter().any(|i| i.title == "Rename") && items.iter().all(|i| i.title.to_lowercase().contains("re")) && items.iter().any(|i| i.category >= 0)
        }),
        act("the file again", |a, _| a.palette_filter("last.txt")),
        expect("it is offered", |a, _| a.palette.iter().any(|x| matches!(x, super::menus::PaletteAction::File(p) if p.ends_with("last.txt")))),
        act("go to its folder (Ctrl+Enter)", |a, t| {
            let i = a.palette.iter().position(|x| matches!(x, super::menus::PaletteAction::File(p) if *p == t.join("one way").join("further").join("last.txt"))).unwrap_or(0);
            a.navigate_to(0, Location::Home);
            a.palette_run(i as i32, true);
        }),
        expect("the file is selected there", |a, t| a.selected_paths() == [t.join("one way").join("further").join("last.txt")]),
        act("forget the index", |a, t| a.db.remove_index_root(t)),
    ]
}

/// In a folder that Windows Security really protects (CAIRN_BLOCKED_DIR; it
/// holds "delete me.txt"). Nothing in it may change.
fn really_blocked_steps() -> Vec<Step> {
    let same = |t: &Path| std::fs::read_dir(t).unwrap().flatten().map(|e| e.file_name()).eq(["delete me.txt"]);
    vec![
        act("open the protected folder", |a, t| a.navigate_to(0, Location::Folder(t.to_path_buf()))),
        expect("its file is listed", |a, t| a.panes[0].model.row_of_path(&t.join("delete me.txt")).is_some()),
        act("new folder", |a, t| {
            a.input = Some(InputPurpose::NewFolder(t.to_path_buf()));
            a.input_result(true, "Alpha");
        }),
        expect("Windows' block is explained", move |a, t| says_blocked(a) && same(t)),
        act("new file", |a, _| {
            a.confirm_result(false);
            a.feature_menu_run("new-type:txt");
        }),
        expect("explained for a file as well", move |a, t| says_blocked(a) && same(t)),
        act("rename", |a, _| {
            a.confirm_result(false);
            select(a, &["delete me.txt"]);
            a.begin_rename();
            a.rename_commit(0, "first.txt");
        }),
        expect("explained for renaming", move |a, t| says_blocked(a) && same(t)),
        act("delete", |a, _| {
            a.confirm_result(false);
            select(a, &["delete me.txt"]);
            a.run_command("delete");
        }),
        expect("explained for deleting", move |a, t| says_blocked(a) && same(t) && failed_jobs(a).len() == 1),
        act("copy a file into it", |a, t| {
            a.confirm_result(false);
            let file = std::env::current_exe().unwrap();
            a.submit_job(cairn::fs::jobs::JobSpec::new(cairn::fs::jobs::JobKind::Copy, vec![file], Some(t.to_path_buf()), cairn::fs::jobs::ConflictPolicy::Skip));
        }),
        expect("explained for copying", move |a, t| says_blocked(a) && same(t) && failed_jobs(a).len() == 2),
        act("close the explanation", |a, _| a.confirm_result(false)),
    ]
}

pub fn run(ui: &AppWindow) {
    let blocked = std::env::var_os("CAIRN_BLOCKED_DIR").map(std::path::PathBuf::from);
    let keep = blocked.is_some();
    // CAIRN_TEST_DIR: another place for the test folder than the temporary one.
    let place = std::env::var_os("CAIRN_TEST_DIR").map(std::path::PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let base = blocked.unwrap_or_else(|| place.join(format!("cairn-selftest-{}", std::process::id())));
    if !keep {
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("temp folder");
        std::fs::write(base.join("one.txt"), "one").unwrap();
        std::fs::write(base.join("two.txt"), "two two").unwrap();
        std::fs::write(base.join("three.md"), "# three").unwrap();
    }

    let mut steps = if keep { really_blocked_steps() } else { steps() };
    if !keep {
        steps.extend(everyday_steps());
        steps.extend(browse_steps());
        steps.extend(layout_steps());
    }
    if cfg!(windows) && !keep {
        steps.extend(failure_steps());
    }
    let steps = Rc::new(steps);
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
            if !keep {
                // A shell that is in the folder holds it, and so does the list.
                with_app(|a| {
                    a.terms.tabs.clear();
                    for p in 0..2 {
                        a.navigate_to(p, Location::Home);
                    }
                });
                for _ in 0..50 {
                    if std::fs::remove_dir_all(&base).is_ok() || !base.exists() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                if base.exists() {
                    println!("  left behind: {}", base.display());
                }
            }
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
                } else if started.borrow().elapsed() > Duration::from_secs(if std::env::var_os("CI").is_some() { 25 } else { 8 }) {
                    println!("  state: {}", app.preview_debug());
                    println!("  message: {:?}, last operation: {:?}", app.ui().global::<Dialogs>().get_toast_text(), app.history.first().map(|h| &h.summary));
                    println!("  history: {:?}, at work: {:?}, undo waits: {}", app.history.iter().take(9).map(|h| (h.undone, &h.summary)).collect::<Vec<_>>(), app.latest_op, app.undo_waits);
                    if name.contains("shell") {
                        println!("  terminal: {:?}", app.term_text());
                    }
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

