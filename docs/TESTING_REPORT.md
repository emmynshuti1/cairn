# Cairn — Testing Report

_Machine: Windows 11 Enterprise (build 26300), 8 logical CPUs, 16 GB RAM, NVMe SSD, display scaling 150 %. Toolchain: Rust 1.100.1 (MSVC), Slint 1.19.1. All builds used two parallel jobs._

## 1. Summary (v0.6.0)

| Suite | Command | Result |
| --- | --- | --- |
| Engine unit tests (Windows) | `cargo test -j 2 --lib` | **178 passed**, 0 failed, 2 ignored (clipboard with files; copies through Office) |
| UI-controller unit tests | `cargo test -j 2 --bin cairn` | **23 passed**, 0 failed |
| Installer unit tests | `cargo test -p cairn-setup` | **3 passed** |
| End-to-end self-test (Windows, debug and release) | `cairn --self-test` | **180 / 180** |
| Every control (Windows, debug) | `cairn --walk` | **1,479 controls on 71 screens.** Two remarks are left, both misses of the test itself: it clicked where a control was half scrolled out of sight |
| End-to-end self-test (Linux, Ubuntu 24.04 in WSL, X11) | release build from the Linux package | **173 / 173** (seven checks are about Windows), three times in a row; `install.sh` and `--remove` tried in a temporary home folder |
| Windows, Linux and macOS (Apple silicon) | `.github/workflows/build.yml` on GitHub's machines | see the [workflow runs](https://github.com/emmynshuti1/cairn/actions) for this version |
| Full self-test of the installed program in the real Documents folder, after Cairn was allowed there | `CAIRN_TEST_DIR=<Documents> cairn --self-test` | **180 / 180** |
| Folder that Windows Security really protects | `CAIRN_BLOCKED_DIR=<folder in Documents> cairn --self-test` | **6 / 6**: creating, renaming, deleting and copying are explained, nothing in the folder changes |
| Installer | uninstall of the previous version and install of v0.6.0 | on the owner's PC |

### What was checked for v0.6.0

| What | How |
| --- | --- |
| Every control | `cairn --walk` (a build with the `walk` feature) opens 71 screens, clicks every button, switch, tick box and slider, chooses every value of every drop-down (the first nine of long lists), types into every field, and compares the screen before and after. 1,479 controls. After each click Escape has to close whatever is open. Lists are refreshed in the middle of every click, as happens while files are copied: no click may get lost. The first full run had 84 remarks |
| Search index | Unit test: interrupted after every folder, it ends like one built anew. On the owner's real index (2.3 million items, a journal that no longer reached back): closed on purpose after 40 s, it went on from there, ended after 6.5 minutes, then 0.1 s of processor time in 20 s; its log fell from 178 MB to 0 |
| Menus | The self-test opens 27 menus: none is empty, every entry has an icon. A unit test asks the same of every command. *Open terminal here* has to start a shell inside Cairn in the right folder |
| Keyboard | The same check presses Tab until it is round: every control has to be reached, has to have a name, and has to be in sight. In a window, Tab has to stay in it |
| Zoom | Self-test: one step, the largest step for the screen, and back; pictures at 150, 200 and 250 %; the real window with a real mouse wheel and Ctrl+0 |
| Nothing out of reach | `CAIRN_WALK_CUTS=1 cairn --walk` opens 71 screens at many window sizes, among them those a laptop window has at 150 and 200 % zoom, the least size, tall and flat, and again with the largest, bold text and large buttons. It turns the wheel over everything that scrolls and reports each control and text of which an edge never came into view, and each place where Tab leads out of sight. No remarks are left in either round. The screens changed last were repeated on their own |
| Chance | A "monkey" clicks, types, scrolls, zooms and drags at random on Linux, in a box without access to the computer's files; at random moments Escape has to close whatever is open. It found four ways in which a window or menu didn't hear the keyboard. After the fixes: five runs, 17,994 steps, no crash, no remark |
| Small windows | Pictures of 24 screens at 520×340, the least size |
| Movement | The opening filmed in the real window. Idle afterwards: 0 ms of processor time per second |
| Contrast | A test measures the high-contrast colours like those of all themes |

**Not checked:** a screen reader in use, dragging files with a real mouse, a Mac, mouse use inside terminal programs, and touch.

**What went wrong before:** drop-downs in *Settings* had only been looked at in pictures, never used. That is why the check above exists.

### What was checked for v0.5.0

| What | How |
| --- | --- |
| Nothing is cut off | Self-test: five window sizes (640×420 to 1900×1000) with every combination of sidebar, preview and split view, starting from far too wide saved sizes. The panes fit, or scroll |
| Scrolling | Self-test with real wheel events: the panes move together sideways, tabs move, and the pane in use comes back into view |
| Every screen | More than 150 pictures (`cairn --tour`) of 42 screens at 1280×720 and 760×520, in panes 320 wide, at 640×420, in light and dark, with text at 19 and 11 points; looked at one by one |
| Column view | Self-test: the way to the folder is marked, → and ← walk through folders, a changed folder is read again |
| Menus | Self-test: arrow keys skip dividers, letters jump |
| Go to anything | Self-test with an index: finds a file, shows it in its folder, offers only names with the text |
| Thumbnails | Unit test draws 14 kinds of files and checks that something is on the picture; damaged files are refused |
| Speed | Release build, nothing else running, until the visible window exists: 104 to 191 ms, 40 to 43 MB working set, 0 to 0.3 % of one core when idle, also with `C:\Windows\System32` open |

**What went wrong in v0.4.1:** with a split view, the preview and the sidebar open, the right side was cut off. Screens had only been checked one panel at a time. The self-test now tries all combinations.

**What went wrong in v0.4.0:** every test ran in the temporary folder, which *Controlled folder access* doesn't protect. On the owner's PC it is on, so nothing could be created or deleted in Documents, and the messages were misleading. v0.4.1 adds the test above, and 24 more self-test checks with folders like real ones. They found a second bug: a folder open in the other pane couldn't be deleted or renamed.

### What was checked for each v0.4.0 change

| Change | How |
| --- | --- |
| View and Sort on every page | Self-test on Home; snapshots of Home, Settings and folders |
| Address bar | Self-test: typing on Home, a click inside keeps it, a click elsewhere ends it |
| Properties | Self-test changes a name and a date and reads them back from the disk; unit tests for attributes, dates, download marks and checksums |
| File window | Self-test saves with a typed name, the chosen type's ending is added; snapshots of open and save |
| Columns | Self-test sorts by two columns; unit tests for every column's order, groups and stored layout; snapshots of the column menu and of groups |
| New file | Self-test creates a Python file through the window; unit tests open the new Word, Excel, PowerPoint and ZIP files again |
| Filter with subfolders | Self-test finds a file that exists only two folders down, and loses it when the filter is cleared |
| Archives | Unit tests create, list, change and unpack every format, with and without passwords, and exchange files with the system's `tar` in both directions (on a Mac without 7z, which Apple's `tar` refuses). 7-Zip's own test finds a 7z made by Cairn in order. Self-test makes a protected 7z and opens it with its password |
| Index | Unit tests on temporary folders, with the real change journal of drive C: new, renamed, changed and deleted files. **Not** repeated on a whole drive since the new format |
| Charts, SmartArt, equations, turned text, page sizes | Ten kinds of charts in two sizes; equations, SmartArt, turned table text and a landscape section made with Word; a turned box and upward text made with PowerPoint; looked at page by page |
| Old formats | Files saved by Word, Excel and PowerPoint in their 97–2003 formats; 120 damaged copies of them are refused or read in part, without a crash |
| Large sheets | Unit test with 30,000 rows read in pieces |
| Terminal mouse | Unit test of every mode against xterm's sequences. **Not** tried by hand in a full-screen program |
| Tidy up, compare, shelf, notes, tags | Self-test for each, including undo of tidying |

### What was checked for each v0.3.0 change

| Change | How |
| --- | --- |
| Window placement | Unit tests for a 1280×720 screen and a disconnected monitor. A real start: maximised; "restore down" gives 1827×1002 px inside the 1920×1080 screen; a second start brings the minimised window back and exits after 1 s; one process remains |
| Shortcuts and icons | Snapshot of the desktop in Grid view: real icons, arrow badge, no ".lnk"; unit test for trimming small icons |
| Terminals | Unit tests for keys, colours, wide characters, selection, quoting `cd` for each shell, profile detection. Snapshots with Git Bash, PowerShell, cmd and Ubuntu in tabs. Self-test opens, switches and closes tabs |
| Azure Cloud Shell | Full conversation (settings, console, terminal, web socket, typing, resizing) against a stand-in server on this computer. **Not** tried with a real Azure account |
| Document previews | Unit tests for styles, numbering, number formats, dates, Markdown, RTF, page breaks, tables. Samples made with python-docx, python-pptx and openpyxl, compared side by side with Word's, PowerPoint's and Excel's own PDF copies: `report.docx` has the same line breaks on page 1 and the same page count |
| Exact copies | Word, Excel and PowerPoint scripts run on the samples: copies made, originals unchanged, no leftover processes, another open Word untouched |
| Find, go to, scrolling | Self-test (matches marked on pages, "go to page 2"), unit tests, snapshots |
| Themes | A test checks text contrast (≥ 7:1 body, ≥ 4.2:1 secondary) on every surface of all 13 themes; snapshots of four |
| Shortcut key | Written to and read back from a shortcut file in the temp folder |
| Drive index search | 2.4 million items, debug build: names 0.44–0.54 s, `ext:docx` 0.47 s (was 12 s) |
| ZIP fix | 700 KB entry that packs below 64 KB extracts completely; a truncated one is refused |

## 1a. What v0.2.0 added to the tests

| Area | Test | Kind |
| --- | --- | --- |
| Tooltips | Hover titles appear once, hide on leave/press/navigation/menus/dialogs; verified in snapshots (a hovered row's title shows; no stale bubbles after screen changes) | snapshot |
| Long paths → Recycle Bin | 300-character path recycled through `IFileOperation`, then its Recycle Bin item removed again | unit (real Recycle Bin) |
| ZIP | List + extract (stored/deflate), ZIP64 fields, children of a folder, DOS times | unit |
| Office | XML entities, RTF control words, CSV quoting/delimiter sniffing, spreadsheet cell references, HTML to text | unit |
| Large text | Line index, UTF-16, binary detection, hex rows; **152 MB / 1.8 M-line log previewed in full with a 53 MB peak** | unit + measured |
| Per-folder views | Save/load, case-insensitive paths | unit |
| Cloud status | Attribute → online-only / always-available | unit |
| Drag-out | Shell data object offers `CF_HDROP` like Explorer's | unit |
| Native menu | Shell handler supports `IContextMenu2/3` (needed for *Send to*) | unit |
| Terminal | VT screen (wrap, scrollback, cursor movement, erase, colours, titles, UTF-8, alternate screen, resize), key encoding, **a real cmd.exe in a pseudo console echoing output** | unit |
| MFT index | USN record parsing, sequence-number masking, path resolution, orphan/metadata skipping, truncated buffers, clear "needs administrator" error; helper refuses a folder that isn't a Cairn data folder (exit 3) | unit + run |
| End to end | Rubber-band selection, per-folder view remembered, Word preview text, ZIP opened as a folder and extracted, Recycle Bin view, built-in terminal answering a command | `--self-test` checks 18–25 |

**Not executed:** the elevated *Index whole drive* run (it reads the entire drive and needs your UAC approval — the brief rules out whole-disk scans in testing), and real drag-out and native-menu clicks (they need a person; see §7).

## 2. Engine unit tests (75 + 1 ignored in v0.1; 98 + 1 in v0.2)

Real filesystem operations in per-test temporary folders; nothing outside `%TEMP%` is touched except where stated.

* **Formatting** — sizes, counts, natural sort, durations, local time.
* **Paths** — every accepted address format (`C:/x`, quotes, `%VAR%`, `$env:VAR`, `~`, `file:///` with escapes, `/c/x`, `/mnt/c/x`, `/cygdrive/x`, UNC, relative, drive-relative), copy formats, name validation (reserved names, invalid characters, trailing dots), unique "(2)" naming, breadcrumbs.
* **Listing** — background loader on 51 entries plus an unreadable path; two panes never cancel each other.
* **Watcher** — 20 new files produce a small number of debounced notifications.
* **Jobs** — tree copy with effect recording; copy into the same folder keeps both; conflicts: Skip keeps the old file, Keep both numbers the new one, **Replace sends the old file to the real Recycle Bin and it is restored afterwards**; move with folder merge removes the emptied source; refusing to copy a folder into itself; missing sources reported without stopping the job; cancelling a queued job; permanent delete of read-only files.
* **Recycle Bin** — `$I` record parsing (v2, garbage rejection) and a **real send-to-Recycle-Bin and restore round trip**.
* **Batch rename** — templates and numbering, plain and regex find/replace, case modes, duplicate/invalid-name detection, **an on-disk swap (a↔b)** through the two-phase executor.
* **History/undo** — effect serialisation round trip; permanent delete is not undoable; rename undo; **undo refuses when the disk changed**; new-folder undo only if still empty; Recycle Bin undo restores the file.
* **Search** — query parsing (terms, `ext:`, `size:`, `modified:`, `type:`, globs, quotes), hidden-file exclusion, UI filters; parallel walker (recursive name match, content match with snippet, immediate cancellation); content matching across 256 KB chunk boundaries, binary skipping, UTF-16, size limit; `.docx` text extraction from a generated ZIP; SQLite index build, query, literal `_`, root removal.
* **Storage** — bottom-up size aggregation with per-folder file capping; treemap areas proportional and non-overlapping; duplicate finder rejects same-size, same-head, same-tail files that differ in the middle.
* **Previews** — encoding detection (UTF-8, BOM, UTF-16, truncated UTF-8, Windows-1252), bounded reads, syntax highlighter (Rust, JSON, Markdown, Python, block comments across lines), image decode and downscale.
* **Windows integration** — drive list and known folders, terminal command lines, folder icon via `IShellItemImageFactory`, ACL reading and access-mask descriptions, **PDF page rendering through Windows.Data.Pdf**, construction of the native Explorer context menu for a file.
* **Database** — settings, Quick access ordering, recent items, workspaces (internal ones hidden), history round trip.

## 3. End-to-end self-test (`cairn --self-test`)

Starts the real application window and drives the same controller code the buttons and shortcuts use, in a temporary folder, verifying the disk after each step:

| # | Step | Result |
| --- | --- | --- |
| 1 | Open the test folder; 3 files listed | PASS |
| 2 | Create folder "Alpha" (dialog path) | PASS |
| 3 | Rename (F2 path) | PASS |
| 4 | Undo rename (Ctrl+Z) | PASS |
| 5 | Split view, right pane on Alpha | PASS |
| 6 | Copy to other pane (F5) | PASS |
| 7 | Copy again → conflict prompt → Keep both | PASS |
| 8 | Move to other pane (Shift+F5) | PASS |
| 9 | Undo the move | PASS |
| 10 | Delete to Recycle Bin | PASS |
| 11 | Undo → restored from the Recycle Bin | PASS |
| 12 | Batch rename with template `doc-{n:2}` | PASS |
| 13 | Undo the batch rename | PASS |
| 14 | New file | PASS |
| 15 | Filter the listing | PASS |
| 16 | Recursive search streams 3 matches | PASS |
| 17 | History back | PASS |
| 18 | Sample documents appear in the listing | PASS |
| 19 | Rubber-band selection of two rows | PASS |
| 20 | Grid view remembered for the folder after leaving and returning | PASS |
| 21 | Word document preview shows its text | PASS |
| 22 | bundle.zip opens like a folder (3 entries) | PASS |
| 23 | Extract all → files next to the archive | PASS |
| 24 | Recycle Bin view lists | PASS |
| 25 | Built-in terminal (cmd) answers a typed command | PASS |
| 26 | Home shows Quick access | PASS |

## 4. Performance (lightweight, 20,000 empty files)

Debug build of Cairn with optimised dependencies:

| Operation | Time |
| --- | --- |
| Background listing of 20,000 entries | 151 ms |
| Natural sort of 20,000 names | 31 ms |
| Recursive name search over 20,000 entries | 50 ms |
| Storage scan of 20,000 files | 90 ms |

All of these run off the UI thread; the list model formats only visible rows, so scrolling cost does not grow with folder size. Memory for a listing is one `Entry` per item (~150 bytes plus the name and path).

### Memory and idle CPU (release build, a folder open)

| Renderer | Working set | Private memory |
| --- | --- | --- |
| OpenGL (FemtoVG) | 254 MB | 165 MB |
| **Software (default)** | **39 MB** | **15 MB** |

Almost all of the OpenGL figure is the graphics driver. Because the brief targets a laptop with limited resources, Cairn now uses Slint's software renderer by default (visually identical in the snapshot comparison) and offers *Settings → Appearance → Use GPU acceleration* for very large or high-refresh screens. Idle CPU with the window open: 0.09 s over 10 s (< 1 % of one core).

## 5. Visual verification

Each screen was rendered with `--snapshot` and inspected: Home, folder (details), grid, list, split view, preview (code), preview (PDF), search with results, storage treemap, duplicates, settings (appearance and keyboard), command palette, operations drawer, batch rename dialog, context menu — in the dark theme, plus the light theme for the main view. Issues found this way and fixed: a layout feedback loop that stopped redrawing in split view (breadcrumb overflow), stretched preview metadata rows, blurry enlarged shell icons in grid view, sub-second durations shown as "0 s", cramped storage list rows.

## 6. Installer

* **Dry runs** (`--dry-run`, `--uninstall --dry-run`, both with `--log=<file>`) list the exact steps and change nothing (verified: the target folder was not created).
* **Unknown options are rejected** with exit code 2 — including the mangled form `C:/Program Files/Git/dry-run` that Git Bash produces from `/dry-run`.
* **Uninstall only touches the registered installation** (Apps & features `InstallLocation`) and only if both `cairn.exe` and `uninstall.exe` are there; it never deletes the folder it happens to run from.
* **Payload integrity**: the embedded, deflate-compressed `cairn.exe` decompresses to its exact original size and is a valid executable.
* **Real install — happened once, unintentionally.** An early dry-run attempt from Git Bash lost its `/dry-run` flag (Git Bash rewrites `/…` arguments into paths) and the installer, which then still accepted unknown arguments, ran a real per-user install into `%LOCALAPPDATA%\Programs\Cairn` (files, Start menu shortcut, Apps & features entry, "Open in Cairn" menu entries) and started Cairn from there. That run showed that every install step works. It also exposed the two flaws fixed above, plus a third: a confirmation box that fails to show (returns 0) was treated as "No, install without the menu entry"; now anything but an explicit *Yes*/*No* cancels. The test installation is still present; remove it with *Apps & features → Cairn → Uninstall* (settings in `%APPDATA%\Cairn` are kept), or keep it.

## 7. Manual checks still recommended

These need a person at the keyboard and mouse (they can't be driven by the automated tests):

* Drag-and-drop between panes, onto folders, breadcrumbs, tabs and sidebar items; the Move/Copy label; Ctrl/Shift modifiers.
* Dropping files from Explorer or the desktop into Cairn.
* Copy in Cairn → paste in Explorer, and the reverse (clipboard interoperability; the automated clipboard test is ignored by default because it overwrites the user's clipboard: `cargo test --lib clipboard -- --ignored`).
* The native Windows context menu (*More options*) — menu construction and the IContextMenu2/3 interfaces are tested; opening *Send to* and choosing an entry is not.
* Dragging files out of Cairn into Explorer, Outlook, Teams or an editor (the data object is tested; the OLE drag loop needs a real mouse).
* Rubber-band selection with the mouse, and the built-in terminal with interactive programs (git, ssh, vim).
* Azure Cloud Shell with a real account, and installing Kali Linux from the *Shells* menu.
* Win+E opening Cairn after turning the option on.
* Pause/resume/cancel on a large real copy; behaviour on a USB stick (no Recycle Bin → permanent-delete confirmation).
* Screen reader announcement of rows and buttons (accessible roles and labels are set on all interactive elements).

## 8. Raw output (final run)

v0.3.0:

```
cargo test -j 2 --lib                     test result: ok. 135 passed; 0 failed; 3 ignored
cargo test -j 2 --bin cairn               test result: ok. 12 passed; 0 failed; 0 ignored
cargo test --release -j 2 -p cairn-setup  test result: ok. 3 passed; 0 failed; 0 ignored
dist\cairn.exe --self-test                Cairn self-test: 36/36 checks passed   (exit 0)
dist\cairn.exe <samples>                  window after 136 ms, working set 51.2 MB, private 17.9 MB
                                          CPU 0.15 % of the machine with the pointer still, about 1 % while moving it over the window
cairn.exe --index-drive C:                ok 2378951
```

v0.2.0 (release build in `dist\`, data folder redirected into the project):

```
cargo test -j 2 --lib                   test result: ok. 98 passed; 0 failed; 1 ignored
cargo test -j 2 --bin cairn             test result: ok. 5 passed; 0 failed; 0 ignored
cargo test --release -j 2 -p cairn-setup  test result: ok. 3 passed; 0 failed; 0 ignored
dist\cairn.exe --self-test             Cairn self-test: 26/26 checks passed   (exit 0)
dist\cairn-setup.exe --dry-run --dir=<scratch>\install-test-02
                                        exit 0, folder not created, planned steps logged
dist\cairn-setup.exe --bogus-option     refused with an error dialog (nothing installed)
cairn --mft-index C: --data-dir <not a Cairn folder>   exit 3, drive not read
dist\cairn.exe <samples>                working set 37.6 MB, private 14.8 MB, idle CPU 0.00 % (5 s)
152 MB log in the preview (debug build) peak private 52.7 MB, all 1,800,000 lines scrollable
```

v0.1.0:

```
cargo test -j 2 --lib                 test result: ok. 75 passed; 0 failed; 1 ignored
cargo test -j 2 --bin cairn           test result: ok. 5 passed; 0 failed; 0 ignored
cargo test --release -p cairn-setup   test result: ok. 3 passed; 0 failed; 0 ignored
dist\cairn.exe --self-test           Cairn self-test: 18/18 checks passed

cairn-setup --dry-run --dir=<scratch>\install-test
  Create folder <scratch>\install-test
  Write <scratch>\install-test\cairn.exe (32304 KB)
  Write <scratch>\install-test\README.md
  Write <scratch>\install-test\LICENSES.md
  Copy the uninstaller to <scratch>\install-test\uninstall.exe
  Create Start menu shortcut %APPDATA%\Microsoft\Windows\Start Menu\Programs\Cairn.lnk
  Register in Apps & features (HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Cairn)
  Add "Open in Cairn" to folder, drive and folder-background menus
Install: OK            (folder not created — dry run)

dist\SHA256SUMS.txt
  Cairn-0.1.0-portable.zip   12,878 KB
  cairn-setup.exe            13,159 KB
  cairn.exe                  32,304 KB
```
