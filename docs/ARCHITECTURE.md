# Cairn — Architecture

*Phase 1 deliverable; kept current as the code evolves.*

## 1. Goals that shape the architecture
1. **The UI thread never touches the disk for anything that can be slow.** Listing, searching, scanning, hashing, copying, thumbnails and previews run on worker threads.
2. **The filesystem engine is UI-independent.** Everything under `src/fs`, `src/search`, `src/analysis` and `src/preview` is plain Rust with unit tests that run without a window.
3. **Small dependency surface.** Rust std, Slint, `windows`, `rusqlite` (bundled SQLite), `image` (decoders only), `regex-lite`, `xxhash-rust`. No async runtime: work is done by a handful of long-lived threads with channels.
4. **Native Windows behaviour** where it matters: Recycle Bin, the clipboard (`CF_HDROP`), shell thumbnails, the property system, `CopyFileExW`, long paths.

## 2. Technology choices

| Concern | Choice | Reason |
| --- | --- | --- |
| Language | Rust 2024 edition | Memory safety, performance, single static binary. |
| UI | Slint 1.19, `fluent` widget style for inputs, custom Cairn components elsewhere | Native rendering (no web view), declarative markup compiled to Rust, virtualised lists, small footprint. |
| Renderer | FemtoVG (OpenGL) with the software renderer as fallback | Hardware-accelerated where available, works everywhere. |
| Windows integration | `windows` crate 0.101 | Official Microsoft bindings for Win32 and WinRT. |
| Persistence | SQLite via `rusqlite` (bundled) | Settings, bookmarks, recent items, history, workspaces and the optional search index in one transactional file. |
| Image decoding | `image` crate (PNG, JPEG, GIF, BMP, WebP, ICO, TIFF only) | Pure Rust, decode-and-downscale on a worker. |
| Hashing | XXH3-128 (`xxhash-rust`) | Fast, pure Rust, adequate collision resistance for duplicate detection (partial hashes group candidates first). |
| Regex | `regex-lite` | Small and fast to compile; enough for rename and search patterns. |

Rejected: Electron/Tauri/web front-ends (excluded by the brief, heavier), `tokio` (no benefit for disk-bound work on a few threads), `syntect` (large dependency for a preview highlighter; Cairn uses a small built-in lexer), `notify` (Cairn's watcher is a thin `ReadDirectoryChangesW` wrapper), `chrono` (local-time formatting uses Win32 `FileTimeToLocalFileTime`).

## 3. Module map

```
src/
  main.rs              startup: data dir, database, COM init, window, event loop
  app/                 UI controller (runs on the UI thread only)
    mod.rs             App: owns state, wires Slint callbacks, worker threads
    state.rs           Pane, Tab, Location (Home/Folder/Search/…), history
    model.rs           FileListModel (lazy Slint Model) and ThumbCache
    nav.rs             navigation, tabs, listing, address bar, sessions, Home
    ops.rs             keyboard, commands, clipboard, delete/create/rename, jobs, undo
    menus.rs           context menus, command-bar menus, command palette
    tools.rs           search, storage, duplicates, runner, settings, snapshots
    preview.rs         preview pane: workers, page layout and cache, find, go to, zoom
    theme.rs           colour themes, accents, terminal schemes
    personalize.rs     loading and saving the look, startup and shortcut options
    zoom.rs            zoom of the whole window: scale factor, steps, whose the wheel is
    access.rs          accessibility settings, reading aloud, F6 through the window
    window.rs          window placement, full screen, second start
    places.rs          Recycle Bin view, lasso, drag-out, folder sizes
    lists.rs           looks of lists: columns, sorting, groups, value filters, subfolder filter, tags
    archives.rs        browsing, extracting, changing and creating archives; passwords
    properties.rs      properties window: reading in the background, checking, applying
    picker.rs          open/save/choose-folder window (a third pane), also for `--pick`
    features.rs        new file, paste as file, shelf, tidy up, notes, saved searches, locks
    compare.rs         comparing and updating two folders
    terminal.rs        built-in terminal panel (lazy line model over the VT screen)
    selftest.rs        end-to-end self-test (`--self-test`)
    walk.rs            `--walk`, only with the `walk` feature: presses every control and reports
    commands.rs        command registry, default shortcuts, chord parsing
  dry.rs               for `--walk`: what would reach outside Cairn is noted, not done
  fs/                  filesystem engine (no Slint types)
    entry.rs           Entry, FileKind classification
    listing.rs         background directory loader with request ids
    paths.rs           input normalisation, copy-path formats, unique names
    jobs.rs            JobEngine: queue, copy/move/delete, pause/cancel, conflicts
    recycle.rs         send to Recycle Bin (long paths via IFileOperation), list/restore/purge/empty
    zip.rs, zipcrypt.rs  ZIP/ZIP64 reader and writer; ZipCrypto (read) and AES (read, write)
    archive.rs         one interface over ZIP, 7z, TAR and RAR; changes write a new file, then swap
    rar.rs             RAR 4/5 listing; unpacking through the system's tar, 7-Zip or UnRAR
    columns.rs         every column: text, order, groups, stored layout
    templates.rs       file types and their starting content
    tidy.rs, foldercmp.rs  plans for tidying and comparing (pure) and carrying them out
    git.rs             reads `.git/index` and `.gitignore`; never runs Git
    rename.rs          batch rename planner (pure) and executor
    watcher.rs         ReadDirectoryChangesW folder watcher
    history.rs         operation history and undo validation
  search/
    query.rs           query + filter parsing (`ext:`, `size:`, `modified:`)
    walker.rs          bounded parallel walker streaming matches
    content.rs         chunked content matching, binary detection, snippets
    index.rs           optional SQLite index: names, sizes, dates; parallel walk, changes one by one
    live.rs            keeps indexes current: NTFS change journal (no elevation) or folder watchers
    docx.rs            .docx text extraction (minimal ZIP reader + miniz_oxide)
  analysis/
    scan.rs            size tree scanner with progress/cancel
    treemap.rs         squarified treemap layout
    duplicates.rs      size → partial hash → full hash pipeline
  preview/
    mod.rs             preview worker and dispatch by type
    text.rs            encoding detection, bounded reads
    highlight.rs       lightweight multi-language lexer
    textdoc.rs         newline-offset index + on-demand line/hex reads (large files)
    office.rs          CSV/ODS tables, plain text for search, embedded thumbnails
    flow.rs            small word processor: paragraphs, tables, pictures → pages
    scene.rs           pages as drawing items; drawing to pixels; find with positions
    ooxml.rs           package, relationships, theme colours, numbering formats
    docx.rs, pptx.rs   Word → flow (with sections), PowerPoint → scenes; SmartArt
    chart.rs           charts of Word and PowerPoint files, drawn from their numbers
    math.rs            equations (Office's OMML)
    legacy.rs          .doc, .xls and .ppt from before 2007 (compound files)
    richdoc.rs         OpenDocument, RTF, HTML/e-books, Markdown, font samples
    sheet.rs           Excel workbooks: styles, number formats, merged cells
    pdfdoc.rs          PDF pages and text positions (hayro)
    paged.rs           one interface over everything shown as pages
    exact.rs           PDF copies through Office/LibreOffice, cached in %TEMP%
  term/
    mod.rs             sessions (local shell or Cloud Shell), key encoding
    profiles.rs        shells offered in the terminal menu, cd in each dialect
    screen.rs          VT/ANSI screen emulator: scrollback, 256/true colour, wide characters
  platform             src/win on Windows, src/unix elsewhere; same functions
    shell, clipboard, thumbs, props, security, context_menu, dragout, watcher
    pty.rs             ConPTY / forkpty
    shells.rs          finds installed shells (registry, PATH, /etc/shells)
    cloudshell.rs      Azure Cloud Shell over WinHTTP web sockets (Windows)
    hotkey.rs          Start menu shortcut key and Win+E (Windows)
    instance.rs        one window: named pipe / Unix socket
    office.rs          Office automation through a hidden, read-only instance (Windows)
    protection.rs      Controlled folder access: is it on, does it block a folder, its settings page
    speech.rs          reading aloud: Windows voices / say / Speech Dispatcher
    fileinfo.rs        attributes, dates, size on disk, marks of downloads, who uses a file
    trash.rs           FreeDesktop Trash, ~/.Trash (Unix)
  db.rs                SQLite schema, migrations, settings/bookmarks/recent/workspaces
  util.rs              formatting (sizes, dates, durations), small helpers
ui/
  app.slint            AppWindow: layout, global key handling, overlays
  workspace.slint      the panes side by side: sizes, dividers, scrolling
  motion.slint         every duration and curve, Tab stops, replays; off with one switch
  splash.slint, scenery.slint  the opening; the picture of the hour on Home
  controls.slint       check boxes, drop-downs, number and text fields in the theme's look
  columns.slint        the side lists of the column view
  theme.slint          Theme global (dark/light tokens, accent, density)
  icons.slint          Icons global referencing ui/icons/*.svg
  widgets.slint        Cairn buttons, chips, inputs, menus, progress bars
  sidebar.slint, tabs.slint, toolbar.slint, filelist.slint, home.slint,
  search.slint, storage.slint, preview.slint, settings.slint,
  operations.slint, dialogs.slint, palette.slint,
  overlays.slint (properties, file window, new file, compress, tidy, compare,
  Quick Look, column menu),
  tooltip.slint (single global tooltip layer), recycle.slint (Recycle Bin and
  archive views), terminal.slint (terminal panel)
```

## 4. Threads and data flow

```
                ┌──────────────────────── UI thread (Slint event loop) ────────────────────────┐
                │  App ── owns PaneState/TabState, FileListModels, settings cache              │
                │   ▲  invoke_from_event_loop(results)          │ send(request)                │
                └───┼───────────────────────────────────────────┼──────────────────────────────┘
                    │                                           ▼
   DirLoader ───────┤   (1 thread)   list folders, stream batches, drop stale request ids
   Watcher  ────────┤   (1 thread per watched folder, max 2 = one per pane)
   JobEngine ───────┤   (1 thread)   copy/move/delete queue, pause/cancel, conflict prompts
   SearchWorker ────┤   (1 coordinator + N walkers, N = 2 by default)
   Analyzer ────────┤   (1 thread)   storage scans, duplicate hashing
   Preview  ────────┤   (1 thread)   opens and lays out the selected file, newest request wins
   Pages    ────────┤   (1 thread)   draws the pages near the viewport at the current zoom
   Thumbs   ────────┘   (1 thread, COM STA)  shell thumbnails for grid view, LRU cache
```

* **Messages in:** each worker owns an `mpsc::Receiver<Request>`.
* **Messages out:** workers call `slint::invoke_from_event_loop` with a closure capturing plain `Send` data (`Vec<Entry>`, `SharedPixelBuffer`, strings). The closure upgrades a `Weak<AppWindow>` and hands the data to `App`.
* **Staleness:** every request carries a monotonically increasing id; results for superseded ids are ignored.
* **Cancellation:** long tasks check an `Arc<AtomicBool>`; copy jobs also honour a pause flag inside the `CopyFileExW` progress routine.

## 5. Key data structures

* `Entry { name, path, kind (Dir|File|Link), size, modified, created, attributes, ext }` — the unit of every listing, search result and analysis row.
* `FileListModel` — implements `slint::Model<Data = FileRow>`; holds `Vec<Entry>`, a sort order, a filter string and a selection bitset. `row_data()` formats one row on demand, so a 50 000-entry folder costs memory for entries only.
* `TabState { kind, history: Vec<PathBuf>, cursor, view: ViewMode, sort, filter, selection anchor }`.
* `Job { id, kind (Copy|Move|Delete|Recycle|Rename|...), sources, dest, policy, progress, state, failures, effects }`.

## 6. Persistence (SQLite, `cairn.db`)

| Table | Contents |
| --- | --- |
| `settings(key TEXT PRIMARY KEY, value TEXT)` | Theme, density, view defaults, behaviour flags, terminal choice, column widths. |
| `bookmarks(id, path, label, position)` | Pinned folders in the sidebar (Quick access). |
| `recent(path PRIMARY KEY, kind, last_used, uses)` | Recent folders and files. |
| `workspaces(name PRIMARY KEY, data, updated)` | Saved tab layouts; `__session__` holds the last session. |
| `shortcuts(command PRIMARY KEY, chord)` | User overrides of default shortcuts. |
| `op_history(id, time, summary, kind, effects, undoable, undone)` | Operation history. |
| `index_roots(path PRIMARY KEY, last_built)` and `file_index(path PRIMARY KEY, name, parent, size, modified, is_dir)` | Optional search index. |

Location: `%APPDATA%\Cairn\cairn.db`; portable mode (a `cairn.portable` file next to the executable) stores it beside the executable; development builds store it in `./.devdata/`.

### Page previews

`PagedDoc::open` runs on the preview worker and returns page sizes plus either laid-out scenes or an open PDF. The UI thread places pages itself (no list widget), so "go to page 300" is exact: `App::layout_pages` publishes only the pages near the viewport and asks the page worker for missing pictures. A `generation` number drops pictures of documents that are no longer shown. Searching returns boxes as fractions of the page, so highlights survive zooming.

## 7. Safety rules enforced in code
1. **No silent overwrite.** The job engine checks every target; on conflict it asks or applies the chosen policy. "Replace" recycles the old target before writing.
2. **Recycle Bin by default.** Delete goes to the Recycle Bin; permanent deletion requires Shift+Delete *and* a confirmation that says it cannot be undone.
3. **Cross-volume moves** delete the source only after the copy completes successfully.
4. **Undo validates state** before acting and refuses with a reason if files changed.
5. **Partial copies** are removed when a copy is cancelled or fails.
6. **Long paths** are converted to `\\?\` form for Win32 file APIs.
7. **System folders** (`$Recycle.Bin`, `System Volume Information`) are skipped by scanners and search.

8. **Ransomware protection is respected.** After a failure, `fs::blocked` finds out whether Controlled folder access is the reason (Windows answers "not found" or "access denied" otherwise). Cairn explains it and opens the settings page; it never changes the setting or works around it.
9. **Folders are let go before they change.** A watched folder is held by a handle, which keeps every folder around it from being moved or deleted. `fs::watcher::let_go` ends the watching first; `App::watch_again` resumes it, follows renamed folders and goes up from deleted ones.

### Layout

`ui/workspace.slint` gives every pane its size; a pane never asks for more than it gets, so nothing can be pushed out of the window. Below a usable minimum (320 for a file pane, 250 for the preview) the strip of panes scrolls instead, and `LayoutData.push-strip` sends sideways wheel movement to it before lists use it. `ui/controls.slint` holds Cairn's own inputs under the names of Slint's standard widgets. Sizes that depend on text are multiplied by `Theme.grow`, in Rust by `App::grow`.

The column view (`src/app/columns.rs`) keeps the pane's own list as the middle column and only reads the folders around it. Thumbnails (`src/preview/thumb.rs`) use the document engine of the previews.

### Zoom

`src/app/zoom.rs` zooms by giving the window another scale factor, so text and lines stay sharp and every layout simply sees a smaller window. The system sets its own factor when the window is made or moves to another screen; `zoom::keep` puts Cairn's back before each drawing. Ctrl+wheel first asks what lies under the pointer with an empty turn of the wheel: documents and the terminal answer through `ZoomGate` and keep the wheel.

### Motion

All durations and curves are in `ui/motion.slint` and become zero with one switch (the setting, the system's own setting, or while Cairn takes pictures of itself). Things move by position, size and opacity only: the software renderer can't turn or scale. Nothing moves while nobody does anything, so an idle window needs no processor time.

A control shows a value that is kept elsewhere. It must not assign that property itself, because in Slint this cuts the binding: use `<=>`, or `bound: true` and change the source in the callback.

## 8. Testing strategy
* `cairn --walk I/N`, in builds with the `walk` feature, operates every control on every screen with real clicks and keys and reports what does nothing, can't be reached with Tab, has no name for a screen reader, or stands outside the window. Every choice of every drop-down is taken with the mouse and the keyboard.
* Unit tests for every pure module (paths, query parsing, rename planning, treemap, highlighting, formatting, chord parsing).
* Integration tests for the job engine, scanner, search walker and duplicate finder, using small trees generated under the system temp folder (never real user data, never whole-disk scans).
* UI verification through `cairn --snapshot <screen> <file.png>`, which renders a screen with sample data and saves a PNG — this allows checking each screen visually without manual interaction.
* `cairn --tour <list>` takes many such pictures in one hidden window, in any size and with any panels open; a change of the interface is checked against all screens at 1280×720, 760×520 and 640×420, in narrow panes, and with large text.
* Manual test checklist for shell interoperability (clipboard, drag-and-drop, native menu), recorded in `docs/TESTING_REPORT.md`.

## 9. Portability

Code outside `src/win` and `src/unix` is the same on every system; `#[cfg]` appears elsewhere only for path syntax, time zones, file copying and the data folder. Dependencies are split per target in `Cargo.toml` (`windows` on Windows; `libc` and `arboard` elsewhere). `cargo-zigbuild check --target …` type-checks the other systems from Windows.
