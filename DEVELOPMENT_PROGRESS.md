# Cairn — Development Progress

_Last updated: 2026-12-22_

## Phase status

| Phase | Status |
| --- | --- |
| 1. Research, requirements, architecture | ✅ `docs/RESEARCH.md`, `docs/PRODUCT_IMPROVEMENTS.md`, `docs/ARCHITECTURE.md` |
| 2. Product identity and complete UI design | ✅ `docs/UI_DESIGN.md`; every screen built in Slint and reviewed via snapshots (dark + light) |
| 3. Rust foundation and filesystem engine | ✅ engine library with 75 unit tests (+1 opt-in clipboard test) |
| 4. Core file management and navigation | ✅ tabs per pane, split view, history, breadcrumbs/address, Quick access, workspaces, sessions, clipboard, drag-and-drop, rename, batch rename, properties, context menus, shortcuts |
| 5. Advanced search and indexing | ✅ streaming parallel search, typed + visible filters, content search (text/code/.docx, regex), optional SQLite index |
| 6. Storage intelligence and previews | ✅ treemap, largest folders/files, by type, folder sizes, duplicates; previews for images, text/code (highlighted), PDF (Windows engine), .docx text, thumbnails + metadata |
| 7. Productivity and innovative features | ✅ operation queue (pause/resume/cancel/retry), safe Replace, honest undo, command palette, remappable shortcuts, terminal + command runner, path formats, native Windows menu, external drops |
| 8. Testing, debugging, optimisation | ✅ unit tests, end-to-end `--self-test`, performance check, visual review; bugs found and fixed are listed below |
| 9. Windows executable and installer | ✅ (v0.5.0) `dist\cairn.exe` (icon, version info, manifest), `dist\cairn-setup.exe` (18 MB, compressed payload), portable zip + SHA-256 sums via `scripts/package.ps1` |

## Version 0.6.0 (2026-12-23)

Reported by the owner: no zoom, too little accessibility, a static feel, drop-downs in *Settings* that kept their value, columns that vanished in the empty Recycle Bin, and an app that just appears.

**Faults and their causes**

| Reported or found | Cause | Now |
| --- | --- | --- |
| Drop-downs in *Settings* kept their value | The list closed on the click before the choice was taken. Earlier checks only took pictures of the controls | The choice is taken first; every choice of every drop-down is tried with mouse and keyboard |
| Columns gone in the empty Recycle Bin | Ctrl+wheel switched to icons, and nothing led back; the bin also took over the view of the folder before it | An empty list stays as it is, below the smallest icons the columns return, and bin, archives and search keep a view of their own |
| Switches, choice bars, lists and tick boxes could show an old value | A control that sets its own value cuts its tie to the setting | They only report the change; the value stays in one place |
| Switches reacted only on the knob | The title wasn't part of them | The whole line works |
| Passwords could be read by screen readers | The field gave its text as its value | It gives none |
| Tab wandered behind Cairn's own windows | Nothing told the controls below | They rest while a window lies above them |
| Controls drawn again while a window was open came back in front of it for Tab | They asked for their layer when they were made | Each control says itself whether it belongs to a window |
| Tab reached controls below the edge of a page without showing them | Pages didn't scroll along | The page follows |
| Every text field took two presses of Tab, the first of them invisible | The part that listens for Escape was a stop of its own | One press |
| Changing a shortcut and then leaving the page swallowed every key | The recording never ended | It ends with Tab, a click elsewhere or another page |
| Tab left an open menu and went on behind it | The menu didn't know the key | It goes through the menu |
| Choices of a drop-down couldn't be made by a screen reader | They had no action | They are items of a list, with one |
| A click could get lost while files were copied or a folder changed; on Duplicates each tick threw the keyboard back | Lists on screen (drives, tabs, path, operations, storage, duplicates, tags …) were thrown away and made anew with every refresh | They are brought up to date row by row |
| After making, pasting or renaming an item, what was selected before stayed selected with it: Delete would have taken both | The refresh added the new item to the old selection | The new item alone is selected |
| "Names of the tags" lost its title and its button in a low window | It had a fixed height | The names scroll |
| After days without Cairn the index caught up from the start again and again, and left a log of 385 MB | All changes were saved in one step at the end; closing Cairn before that threw them away | They are saved in portions, with how far it got, and the log is kept small |
| When the drive's journal no longer reached back far enough, the index was built again without end, with most of a processor core, as long as Cairn was open | The rebuilt index kept the old place in the journal, which was still too old | Folders are compared one by one and only differences written, saved every 400 folders; it goes on from the present place |
| Zoomed in, the list of pages in Settings lost its last entries, and colours ran out of the page | The list couldn't scroll, the colours stood in one line; the checks only ran in large windows | The list scrolls and shows the open page; colours take as many lines as they need |
| After scrolling, a larger window or a smaller zoom left the top of the sidebar or of a page out of reach | Nothing brought a page back when everything had room again | One scroll part for the whole app that never stays beyond its end |
| Search and Storage showed no results in low windows | Their boxes kept their height and the lists got what was left: nothing | These pages keep the height they need and scroll as a whole; the wheel brings the list up first |
| Messages ran out of narrow windows on both sides, their × with them | One line, whatever its length | They take several lines |
| With large text, the bars of the preview, Quick Look, Operations and Duplicates cut off their buttons, and pages kept their wide form for too long | Heights and limits in fixed numbers | Both grow with the text |
| The largest text together with 200 % left 76 pixels for a page | The limit of the zoom didn't know of the text size | It counts both |
| Tab went to column heads and panes that were out of sight | They only scrolled for the mouse | They come into sight |
| Lists with rows of different heights (files in groups, "New file", Duplicates, Operations, sheets) jumped back when scrolled up, and a selection frame in groups could catch the wrong files | The library's list only estimates where such rows lie, and its gliding wheel aims at a place that moves meanwhile | The file list, the icons and the sheets have rows of their own at exact places; short lists are drawn as a whole |
| "File already exists" didn't take the keyboard: Escape did nothing and typed keys went to the files or the terminal behind it | It opens by itself in the middle of a copy, and nothing gave it the keyboard (found by the monkey test) | It takes it: Escape skips the file, Enter keeps both |
| "Open terminal here" opened Windows Terminal outside of Cairn | Left from before Cairn had a terminal of its own | It opens a tab in Cairn's terminal, in that folder; entries that leave Cairn say so |
| "Move down" and a dozen other menu entries had no icon | Forgotten one by one; nothing checked them | All have one; the self-test opens 27 menus and a unit test goes through all commands |
| F6 and Tab went into the terminal and never came out | The shell got every key, F6 too | F6 leaves it (except while a program fills the terminal); Tab goes past the shell |
| Escape closed a window only from some of its controls | Tick boxes, drop-downs and some fields kept the key | It closes the window from everywhere in it |
| In the Open and Save windows the path, the filter and the column heads could not be reached with Tab | They are shared with the main window, which rests behind a window | They know which window they are in |
| A window that opened right after another closed lost the keyboard to the files | The closing window handed it back late | The files only take it when no window is open |
| Escape and Enter did nothing in a menu or question that followed another at once (a second right-click, the next *File already exists*) | Closed and opened before anything was drawn, a window stays the same one for the library, and nothing told it to take the keyboard | Every window is told when it opens (found by the monkey test and `--walk`) |
| After a question above another window was answered, the window below no longer heard the keyboard | It had only asked for it when it opened | It takes it again when nothing lies above it |
| In the Open window, Escape could stop working after a part of the path or an arrow was pressed | The pressed button was gone or switched off, and the keyboard with it | The list takes it, and keys nobody wants still close the window |
| The terminal could take the keyboard while a window or a menu was open: what was typed went to the shell | It asked for it whenever a shell started | It rests while anything lies above it |
| The wide preview pushed the folder 54 pixels out of a 1280 pixel window | It insisted on 760 pixels | It takes the room there is, and the panes only scroll where that is little |
| In the smallest window, going back through Duplicates with Tab led out of sight | The list and the page around it both scrolled, together too far | The list goes first, the page by where things are then |
| With previews turned off, the preview still offered to open the file, and nothing happened | The button only looked at what the preview showed | It is gone then |
| A folder that was open in the other pane sometimes couldn't be deleted, renamed or moved: "access denied" | If the other pane was read again meanwhile, Cairn watched the folder anew and held it (found by GitHub's slower machines, then forced in the self-test) | Nothing in it is watched until the operation is over, and a folder that is held for a moment is tried again |
| Ctrl+Z twice at once could fail with "Can't undo" | The second undo began before the first had ended | They run one after the other |
| A long line copied from the terminal was broken where it had been wrapped | Every line on screen was taken for a line of its own | It is copied as one line |
| With a long name without spaces, Properties and *File already exists* were wider than their frame: × and *Save* lay outside the window | A text that wraps still asked for the width of its longest word | It takes the width there is and breaks the word |
| Tab went to files on the shelf that were out of sight | The shelf only scrolled for the mouse | It comes along |
| A pane that was read again at the very moment its folder was deleted stayed on the deleted folder | Watching couldn't begin, and that was taken for "nothing has changed" | It counts as lost, and the pane goes up to a folder that exists |
| Tab brought column heads of the search page into sight sideways, but not upwards | The page was told the place from before | It is told again |
| "Run" could be pressed without a command, and did nothing | Never switched off | It is grey until there is one |
| Suggestions in the address bar only took a click or Tab | No arrow keys | Up, Down and Enter choose |

**New**

- Zoom of the whole window, 50 % to 300 %: Ctrl+wheel, Ctrl+=, Ctrl+−, Ctrl+0, menu, settings, status bar.
- *Settings → Accessibility*: high contrast, bold text, larger buttons, the system's text size, colours that everyone can tell apart, less movement, single click, how long messages stay, reading aloud.
- Every button can be reached with Tab; F6 goes from part to part.
- An opening, a picture of the hour on *Home* with the files used last, and movement that shows where things come from. All of it stops with one switch, or with the system's.

**Checks:** `--walk` operates every control on 71 screens with real clicks and keys, and Escape has to lead out of whatever a click opened. `CAIRN_WALK_CUTS` looks for anything out of reach at many window sizes. A monkey clicks and types at random in a closed Linux box.

## Version 0.5.0 (2026-12-20)

Reported by the owner: with a split view, the preview and the sidebar open, the right side was cut off and nothing could be scrolled. Instead of fixing only that, every screen was looked at in many sizes.

**Layout**

| Found | Now |
| --- | --- |
| Panes pushed each other out of the window, sideways and downwards | Every pane gets a computed size; what doesn't fit scrolls as one strip, and the pane in use comes into view |
| The sidebar took a third of small windows | Becomes a column of icons when room is short, or by choice |
| Many tabs were cut off | They shrink, then scroll (wheel or arrows); the open one stays in view |
| *Settings*, *Search*, *Storage*, *Duplicates*, archives and the Recycle Bin unusable in a narrow pane | Each has a narrow form |
| Rename and Compare windows overflowed in small windows | They scroll or shorten their labels |
| Large text was cut off in bars and columns | Bars, rows, columns and crumbs grow with the text |

**Finish**

- Own check boxes, drop-downs, number boxes, sliders and text fields in the colours of the theme.
- Menus have icons, ticks and full keyboard control. Before, they could only be used with the mouse.
- The sidebar marks where you are.
- The name column fills the list until you size it yourself.
- The save window no longer says *Only hidden items* when a folder just has no files of that type.

**New**

- Column view.
- Thumbnails of documents, sheets, slides, code, text, CSV and SVG, drawn by Cairn.
- Ctrl+Shift+P finds files and folders on indexed drives, and puts the commands you use first.

**Tests:** 58 more self-test checks, 40 of them for every combination of five window sizes and the open panels, and others with real wheel events. Those showed that a list would have kept the wheel to itself, so that the panes never moved.

## Version 0.4.1 (2026-12-20)

Reported by the owner: deleting and creating didn't work in Documents.

- **Cause:** *Controlled folder access* of Windows Security was on and Cairn wasn't allowed. Windows answers "file not found" to creating and "access denied" to renaming and deleting, and Cairn passed that on (*"New text document.txt" no longer exists*). All earlier tests ran in Temp and on the Desktop, which aren't protected.
- **Now:** Cairn recognises the block, explains it and opens the page where it can be allowed. It doesn't change the setting and doesn't work around it.
- An operation that did nothing no longer says *Moved … (1 problem(s))* but *Couldn't move …*, with the reason. *Retry failed* replaces the old entry instead of adding one each time.
- **Second bug, found by the new tests:** a folder couldn't be deleted, renamed or moved while a folder inside it was open in Cairn's other pane, because Cairn itself held it. The other pane now follows a renamed folder and goes up from a deleted one.
- Cairn no longer holds the folder it was started from.
- The self-test has 24 more checks: a project folder with write-protected Git files, permanent deletion, copies into the same folder, names with accents, every type of the *New* menu, and failures. With `CAIRN_BLOCKED_DIR` it runs in a folder that Windows really protects.

## Version 0.4.0 (2026-12-20)

**Asked for**

| Request | Done |
| --- | --- |
| View and Sort greyed out on Home, Settings, Recycle Bin, Storage | Both, and *New*, work on every page with choices that fit it |
| Address bar keeps asking for a path | ×, Esc, a click anywhere else, or opening another page ends it |
| Few properties | Six pages: general, edit (dates, attributes or permissions, also for many items and whole folders), details, security, checksums, in use |
| A file-open window like Explorer's | Own window for open, save and choose folder; used by *Open file*, *Copy to*, *Move to*, *Extract to* and, from scripts, `cairn --pick` |
| Sorting columns behind Explorer | 18 columns, reorder, fit, several sort keys, groups, and value filters from the header |
| *New* has three options | Common types in the menu, about 40 in a window with a type list, own templates, any extension |
| Filter stops at the current folder | Looks into all subfolders (can be switched off), with the typed filters of the search |

**Limitations removed**

- Charts, SmartArt and equations are drawn. Text runs up, down or at an angle; every section has its own page size.
- Limits: 2,000 pages (was 400), Excel's full 1,048,576 × 16,384 grid with at most 4 million cells (was 20,000 × 256).
- `.doc`, `.xls` and `.ppt` open without Office.
- The index has sizes and dates, is built without administrator approval and keeps itself up to date.
- The terminal reports the mouse to programs that ask for it.
- 7z, RAR and TAR; passwords; archives can be changed and created.

**New ideas**: tags · saved searches · compare and update two folders · shelf · Quick Look · tidy up · what's using this file · Git status · paste text or pictures as a file · folder notes.

## Version 0.3.1 (2026-12-19)

- Undo of a delete works in folders opened by their 8.3 short name, and never restores a "~" file under another name.
- Quick access shows the home folder on systems without Desktop, Documents and similar folders.
- The automatic tests run on Windows, macOS and Linux for every release.

## Version 0.3.0 (second update round, 2026-12-18/19)

| Request | What was done |
| --- | --- |
| Window opens partly off screen | Cairn asked for 1320×820 on a 1280×720 (150 % scaled) screen. It now fits the window to the screen's usable area and starts maximised; *As last time* and *Window* are options. Saved positions on a disconnected monitor are pulled back |
| Shortcuts look wrong | Programs and shortcuts show their real high-resolution icon with the arrow badge and without ".lnk"; renaming keeps the hidden ending. Icon size 40–176 px. Switching to system icons now applies at once (it used to need a navigation) |
| Switching terminals needs Settings and a restart | Terminal tabs with a *Shells* menu; every installed shell opens in one click |
| Only two terminals | Found automatically: PowerShell 5/7, Command Prompt, Git Bash, every WSL system, Azure Cloud Shell, Visual Studio prompts, MSYS2, Cygwin, Nushell, Python, Node.js, plus the user's own. Missing ones (Kali, Debian, PowerShell 7…) are offered for installation. 256/true colour, wide characters, mouse selection, bracketed paste |
| Previews only show text | A layout engine draws Word, OpenDocument, RTF, e-books, Markdown and HTML as pages and PowerPoint/ODP as slides; Excel and CSV as styled sheets; fonts as samples; PDF with a Rust engine. *Show exact layout* uses Office/LibreOffice |
| Scroll, search, go to a page | Continuous pages, keyboard and drag scrolling, find with highlights in documents, text and sheets, and a page/slide/line/row box |
| More personalization | Settings → Personalize (13 themes, accents, folder colours, icons, fonts, sizes, corners, background picture) and Layout & startup |
| Open with a shortcut | Ctrl+Alt+E through the Start menu shortcut (works when Cairn is closed), optional Win+E; a second start uses the open window |
| macOS and Linux | System layer split into `src/win` and `src/unix`; packaging scripts and a CI workflow |
| Whole-drive index | Run for real on C: (2,375,722 items). It needed 788 MB and 2 minutes, so the index now stores each folder path once: 137 MB, and half-second searches. The Recycle Bin and system folders are left out. Also available as `--index-drive C:` |

**Serious bug found and fixed:** the ZIP reader reported files that are small when packed but larger than 128 KB unpacked as damaged (it asked the decompressor to finish in one buffer). Extracting such archives in v0.2 skipped those files with an error. Extraction now also checks the final size.

## Version 0.2.0 (update round, 2026-12-18)
Everything reported after v0.1.0 was investigated, fixed and re-verified:

| Report | Cause found | What changed |
| --- | --- | --- |
| Tooltips stuck on screen ("Open", "Hidden fil…", "Switch light/dark theme", "…commands"), surviving clicks and theme changes | Every button drew its own bubble and showed it imperatively; a bubble whose button stopped receiving hover (click, overlay, theme rebuild) never got the "hide" event, and bubbles were clipped by their parents | One global tooltip layer (`ui/tooltip.slint`): a single bubble owned by whichever control is hovered, hidden on leave, press, navigation, menus, dialogs and after 6 s; clamped to the window. Every icon has a hover title (toolbar, sidebar, tabs, breadcrumbs, column headers, rows, preview, terminal) |
| Preview couldn't zoom | — | Zoom bar (−, %, +, Fit) and Ctrl+wheel for pictures, PDFs (re-rendered sharper when zoomed), text, tables and documents; double-click toggles Fit/100 %; wider preview button |
| Preview only handled PDF/code | — | Word (.docx/.docm/.dotx), Excel (.xlsx/.xlsm, real table), PowerPoint (.pptx, per-slide text), OpenDocument (.odt/.ods/.odp), RTF, CSV/TSV (table), EPUB, SVG, ZIP-family contents (.zip/.jar/.apk/.nupkg/.vsix/…), embedded document thumbnails, and a hex view for any other file |
| 256 KB text preview limit | Whole text loaded into memory | Line-indexed lazy reader: files up to the limit (default **200 MB**, settable 1–1024 MB) are fully scrollable; lines are read from disk as they scroll into view (152 MB log: 1.8 M lines, 53 MB peak memory) |
| Operations drawer clipped the window badly; app felt unresponsive with it open | The drawer was part of the layout and squeezed the panes | Floating Operations panel above the panes (size-capped, shadowed); panes keep their full size and stay interactive |
| Too little automatic scrolling | No horizontal scrolling in Details; no edge scrolling during drags | Details scroll sideways when columns are wider than the pane (header follows); edge auto-scroll while dragging or rubber-band selecting; Home stacks its sections in narrow windows; header buttons collapse to icons with titles |
| Recycle Bin needed | — | Recycle Bin view (sidebar, with count): original location, date deleted, size; Restore, Delete permanently (confirmed), Empty (confirmed), filter and sort |
| Limitation: native "More options" submenus empty | Menu messages weren't forwarded | Window subclassed while the menu is open; `WM_INITMENUPOPUP`/`WM_DRAWITEM`/`WM_MEASUREITEM`/`WM_MENUCHAR` go to `IContextMenu3/2` ("Send to", "Open with", "New" fill in) |
| Limitation: no drag-out | Slint only drags inside its window | When a drag leaves the window, Cairn hands it to OLE (`SHDoDragDrop`) with the shell's own data object — drop into Explorer, mail, chat, editors |
| Limitation: very long paths couldn't be recycled | `SHFileOperation` stops at 260 characters | Long paths go through `IFileOperation` (with the 8.3 short path as fallback); tested with a 300-character path |
| Limitation: fixed detail columns | — | View, sort and column widths are remembered per folder (SQLite, last 5,000 folders) |
| Limitation: folder sizes only on request | — | Folder sizes fill in automatically on local drives (background, low I/O priority, cancelled on navigation, cached 5 min); setting to turn off; network/USB only on request |
| Limitation: thumbnails depend on providers | — | Cairn renders images, PDFs and embedded Office/OpenDocument thumbnails itself; providers are used for the rest |
| Future: rubber-band selection | — | Drag from empty space (or outside the Name column in Details) to lasso; Ctrl adds; edge auto-scroll; grid view too |
| Future: archive browsing | — | ZIP opens like a folder (ZIP64, deflate), read-only, with Extract selected / Extract all (path-traversal safe, never overwrites) and open/preview of entries |
| Future: embedded terminal | — | Built-in terminal panel (Ctrl+`): real PowerShell/cmd in a ConPTY pseudo console with a VT emulator (colours, cursor, scrollback, resize, paste, cd to current folder) |
| Future: cloud status | — | Online-only / always-available badges (OneDrive and other Cloud Files providers); Cairn never reads online-only files for thumbnails, previews or content search (no surprise downloads) |
| Future: whole-disk search | — | *Settings → Search & index → Index whole drive*: reads the NTFS file table via `FSCTL_ENUM_USN_DATA` in a short-lived helper that Windows asks you to approve (UAC); the main app never runs elevated |
| UI-thread stalls | Disk-space, folder-count, known-folder and network existence checks ran on the UI thread | Moved to workers or cached; network paths are never probed on the UI thread |

## Completed (highlights)
- **Toolchain:** Rust 1.100.1 (MSVC) per-user via official rustup; builds limited to 2 jobs (`.cargo/config.toml`).
- **UI (Slint, `ui/`):** original design system (stone neutrals + Glacier/Ember/Dusk accents, 80 original SVG icons, Cairn logo), sidebar, command bar with customisable groups, per-pane tab strips, breadcrumb/address bar with folder completion and overflow collapsing, details/list/grid views with lazy rows and resizable sortable columns, inline rename, drop targets (rows, pane, breadcrumbs, tabs, sidebar), Home, Search, Storage, Duplicates, Settings (7 sections), Preview pane, Operations drawer, dialogs (confirm, input, conflict, batch rename, properties with permissions, command palette, context menu, toast with Undo, command runner).
- **Engine (`src/`):** see `docs/ARCHITECTURE.md` — listing, watcher, jobs, Recycle Bin restore, rename, history/undo, search (query, walker, content, docx, index), analysis (scan, treemap, duplicates), previews (text, highlight, images), Windows integration (shell, thumbnails, property metadata, PDF, clipboard, permissions, native context menu), SQLite store.
- **Controller (`src/app/`):** wires every callback; worker threads for listing, jobs, thumbnails, previews, search, scans, duplicates, drives, completion, command runner.
- **Tooling:** `--self-test` (end-to-end), `--snapshot` (renders any screen to PNG), `examples/make_icon.rs` (icon generation), `tests/perf.rs`, `scripts/package.ps1`.
- **Docs:** README, user guide, research, improvement plan, architecture, UI design, testing report, licences.

## Current tasks
- None in progress. See *Remaining* for follow-up ideas.

## Remaining / future work
- Try the macOS version by hand (only the automatic tests have run on a Mac) and publish packages from the CI workflow.
- Azure Cloud Shell was tested against a local stand-in for the service, not with a real Azure account.
- A hands-on pass with mouse and keyboard (checklist in `docs/TESTING_REPORT.md` §7).
- Code signing of the executable and installer (needs a certificate).

## Building notes
- The build cache in `target\` is large; `cargo clean` frees it (the next build then takes about 30 minutes on a laptop).
- `scripts/package.ps1` removes local folder names from the programs, so builds don't reveal who made them.

## Known bugs / limitations
- **Document pages** are Cairn's own layout: line and page breaks can differ from Word's. Text in columns runs in one column. 3-D charts are drawn flat. Pictures and charts inside Excel sheets aren't shown.
- **Old formats:** password-protected files and those from before Office 97 can't be read. `.ppt` shapes other than the common ones are drawn as boxes.
- **RAR** is read-only and needs Windows 11, macOS, 7-Zip or UnRAR to unpack.
- **7z files made by Cairn** open in 7-Zip, Windows 11 and Cairn itself, but the `tar` that comes with macOS (and other old versions of libarchive) calls them damaged. Use ZIP for people with a Mac.
- **Index:** changes made while Cairn was closed are found on NTFS drives; elsewhere at the next rebuild.
- **Linux/macOS:** no Explorer menu, drag-out, media details, Cloud Shell or system-wide shortcut.

## Bugs found during testing and fixed
| Found by | Bug | Fix |
| --- | --- | --- |
| GitHub test run (Linux) | Quick access was empty on a system without Desktop, Documents and similar folders | It shows the home folder then |
| GitHub test run (Windows) | Undo of a delete couldn't find the item when its folder was opened by its 8.3 short name, such as `%TEMP%` with a long user name | Both folder paths are written out in full before they are compared |
| Code review after that run | Undo could restore Word's `~$report.docx` under the name `report.docx`, because any name with a `~` counted as a short name | Only names Windows could really have made count, and the exact name always wins |
| Unit test | Walker tests shared a temp folder and raced | Per-test folders |
| Snapshot review | Split view stopped repainting (layout feedback loop from breadcrumb self-positioning) | Rust pre-computes crumb widths; leading crumbs collapse to "…" |
| Snapshot review | Preview metadata rows stretched to fill the pane | Fixed row heights / no vertical stretch |
| Snapshot review | Enlarged 32-px shell icons looked blurry in grid view | Grid uses Cairn icons unless system icons are chosen; PDFs render real thumbnails |
| Snapshot review | Status bar on Home said "0 drives" | Pane state refreshes when drives arrive; shows total free space |
| Snapshot review | Durations under 1 s shown as "0 s" | Milliseconds / one decimal below 10 s |
| Code review | Refreshing a folder with > 2,000 entries could briefly duplicate rows | Refreshes buffer the new listing and swap it in when complete |
| Code review | Quitting during a cancelled copy could exit before the partial file was removed | Quit waits (≤ 5 s) for cancelled jobs to finish |
| Compiler | `gen` is a reserved keyword in Rust 2024 | Renamed |
| Perf test | Wrong expected match count in the test itself | Corrected |
| Memory measurement | 165 MB private memory with the OpenGL renderer (graphics driver) | Software renderer by default (15 MB private); GPU opt-in setting |
| Installer test | `/dry-run` lost by Git Bash path rewriting → a real per-user install happened | Unknown options rejected; `--flag` forms accepted; only explicit Yes/No proceeds; uninstall limited to the registered location |
| v0.2 unit test | `IFileOperation` rejected `\\?\` long paths ("The parameter is incorrect") | Plain path first, 8.3 short path as fallback |
| v0.2 unit test | Long-path recycle test left its file in the real Recycle Bin | Test deletes its own Recycle Bin item afterwards |
| v0.2 unit test | ConPTY child inherited the test runner's redirected output | `STARTF_USESTDHANDLES` with empty handles |
| v0.2 unit test | Terminal resize dropped the wrong lines when shrinking | Blank rows below the cursor go first, then lines move to scrollback |
| v0.2 snapshot | Recycle Bin showed `\\?\` in original locations | Display strips the prefix; restore still uses the long form |
| v0.2 snapshot | Document text shown as monospace code with cut-off lines | Wrapped proportional document view; slide titles as headings |
| v0.2 snapshot | Duplicate "Dimensions" row in image metadata | Metadata keys de-duplicated |
| v0.2 snapshot | Hex view wasted a column on line numbers | Offset column only |
| v0.2 compile | Terminal height bound to window height (layout loop) | Height clamped while dragging instead |
| v0.4 snapshot | A file selected in a long or grouped list wasn't scrolled into view | The list scrolls once more after its new rows are laid out |
| v0.4 snapshot | Column headings stood 12 px right of their cells; the preview said "Nothing selected" while a document loaded | Same widths; the name with a loading mark |
| v0.4 self-test | Typing `name.7z` made `name.7z.7z`; view shortcuts did nothing on Home; General properties had five facts | All corrected |
| v0.4 self-test (release) | Ctrl+Z pressed in the instant a file disappeared undid the operation *before* the delete | Undo waits for the newest operation to be entered in the history |
| Code review after a failed self-test | The preview forgot the size of its view if it was reported before the document was read (not seen to happen) | The size is remembered |
| v0.4 self-test (Linux package) | Switching to another program while typing in the address bar ended the typing | Only losing the keyboard inside Cairn ends it |
| v0.4 page review | SmartArt text too high, subtitles of old slides with bullets, hyphens for minus signs | Space after the last paragraph ignored; derived text styles; real minus signs |

## Testing results
See `docs/TESTING_REPORT.md`. Latest (v0.6.0): engine 178/178 on Windows (+2 opt-in), controller 23/23, installer 3/3, end-to-end self-test 180/180 on Windows and 173/173 on Linux (Ubuntu 24.04; seven checks are about Windows). Every version is also tested on GitHub's Windows, Linux and Apple-silicon machines.

## Architectural decisions
1. **Rust + Slint + windows crate + SQLite**, no async runtime; long-lived worker threads with channels; results return to the UI thread with `invoke_from_event_loop` and a thread-local controller (`with_app`/`post`).
2. **Engine as a library crate** (`src/lib.rs`) so it is tested without the UI; the binary holds the controller.
3. **Lazy list model** (`FileListModel`) — entries stored once, rows formatted on demand; selection changes notify only changed rows.
4. **Custom menus and overlays in Slint** for predictable selection and keyboard behaviour; the native Explorer menu is available as *More options*.
5. **CopyFileExW** for copies (attributes, timestamps, ADS; pause/cancel in the progress routine; `COPY_FILE_FAIL_IF_EXISTS` so nothing is overwritten by accident).
6. **Replace = recycle first.** On drives without a Recycle Bin the conflict prompt says replacing is permanent.
7. **Undo through validation** — every undo re-checks the disk and refuses with a reason if things changed. Recycle Bin restore reads `$I` records.
8. **One operation at a time** in the queue to avoid disk contention; queued jobs can be cancelled before they start.
9. **Index is opt-in and manual** (laptop-friendly): no background indexing.
10. **Windows-native previews**: shell thumbnails, property system metadata and `Windows.Data.Pdf` — no bundled codecs or PDF engine.
11. **Minimal ZIP reader + miniz_oxide** for `.docx` text instead of a full ZIP crate.
12. **Self-test and snapshot modes** in the product binary so the real UI code paths are testable without manual clicking.
13. **Rust installer** (per-user, no admin, Apps & features entry, optional folder menu, dry-run mode) instead of a third-party installer toolkit.
14. **Development data** in `.devdata/` inside the project (`CAIRN_DEV_DATA_DIR`), so development runs never write outside the workspace.
15. **Software renderer by default** — the OpenGL path costs ~150 MB of driver memory; the software renderer looks the same and keeps Cairn at ~40 MB. GPU rendering is a setting.
16. **Installer safety** — strict argument parsing (unknown options abort), explicit answers only, uninstall limited to the registered installation, dry-run and log modes.
17. **One tooltip layer** instead of per-widget bubbles, so a tooltip can never outlive its owner or be clipped.
18. **Lazy, disk-backed text preview** (newline offset index + on-demand line reads) instead of loading text; the same model renders hex for binaries.
19. **Office formats parsed directly** (OOXML/ODF XML inside ZIP) — no Office installation, COM automation or external converter.
20. **No elevation at all** (since 0.4.0): the index walks the drive and follows the NTFS change journal, which Windows lets every user read. The earlier helper that read the file table as administrator is gone.
21. **No new RAR decoder:** Cairn reads the list itself and leaves unpacking to programs that are already on the computer.
22. **Git is read, not run:** Cairn compares the index file with the folder, so opening a folder never starts a program from a repository's settings.
21. **ConPTY + own VT emulator** for the terminal, drawn with the same lazy-model technique as file lists.
