# Cairn

**A fast, safe, developer-friendly file manager — written in Rust with Slint. Made for Windows; also builds for Linux and macOS.**

Cairn keeps the familiar Windows way of browsing files and fixes what Explorer gets wrong: it never freezes on slow drives, it queues and reports file operations instead of failing halfway, it never overwrites anything silently, it shows what's using your disk, it previews source code and PDFs without add-ons, and it speaks the path formats developers actually paste.

![Columns: every folder opens beside the last](docs/images/column-view.png)

| Two folders and a preview, side by side | Thumbnails of what is really inside | Go to any file by name |
| --- | --- | --- |
| ![Split view with preview and terminal](docs/images/three-panes.png) | ![Thumbnails](docs/images/thumbnails.png) | ![Go to anything](docs/images/go-to.png) |

**[Download Cairn](https://github.com/emmynshuti1/cairn/releases/latest)** for Windows 10/11 or Linux (x64). The Windows installer isn't code-signed, so SmartScreen may show *Windows protected your PC*; compare the file with `SHA256SUMS.txt` before choosing *More info → Run anyway*.

**If Windows blocks Cairn in Documents or Pictures:** with *Controlled folder access* (ransomware protection) switched on, Windows lets only apps it trusts change those folders. Cairn then says so and opens the right page of Windows Security, where you can allow `cairn.exe` once.

| Home, with a picture of the hour | Settings → Accessibility | High contrast |
| --- | --- | --- |
| ![Home](docs/images/home.png) | ![Accessibility settings](docs/images/accessibility.png) | ![High contrast](docs/images/high-contrast.png) |

| Slides, with the Nord theme | Personalize | Shells |
| --- | --- | --- |
| ![PowerPoint preview](docs/images/preview-slides.png) | ![Themes and colours](docs/images/personalize.png) | ![Shells menu](docs/images/shells-menu.png) |

| Charts, equations and SmartArt | Sort, group and filter from a column | Tidy up, with a plan first |
| --- | --- | --- |
| ![Charts and equations](docs/images/charts-equations.png) | ![Column menu](docs/images/columns.png) | ![Tidy up](docs/images/tidy.png) |

## Highlights

| | |
| --- | --- |
| **Tabs and split view** | Tabs in each of two panes, F5/Shift+F5 to copy/move to the other pane, saved *workspaces*, session restore. |
| **Columns** | Every folder opens beside the last, as far as you go; the view scrolls along. ← and → walk through them (Ctrl+Shift+4). |
| **Fits every window** | Two folders, preview, sidebar and terminal share any window size. What has no room scrolls instead of being cut off, the pane you use comes into view, and everything grows with the text size. |
| **Zoom** | Ctrl + mouse wheel, Ctrl+= and Ctrl+− make the whole window larger or smaller, from 50 % to 300 %; Ctrl+0 goes back. |
| **For more people** | High contrast, bold text, larger buttons, the text size of your system, colours that everyone can tell apart, less movement, single click, reading aloud, and every button within reach of the keyboard. |
| **Real thumbnails** | Word, Excel, PowerPoint, OpenDocument, PDF, SVG, CSV, Markdown and source code show their contents in the icon view. Cairn draws them itself; Office isn't needed. |
| **Never blocks** | Folders load on a background thread and stream in; slow or disconnected drives can't freeze the window. |
| **Safe operations** | One queue with pause/resume/cancel, speed and time left; failed items are skipped and listed with *Retry*; conflicts ask *Skip / Keep both / Replace*, and Replace sends the old file to the Recycle Bin first. |
| **Honest undo** | Operation history with Undo only where a change is truly reversible (rename, move, copy, new item, Recycle Bin). Undo re-checks the disk first and refuses with a reason if things changed. |
| **Search and filter** | The filter box looks into all subfolders as you type. Full search with visible filters (type, size, date), typed filters (`ext:rs size:>10mb modified:<7d tag:red`), wildcards and *contains text* with regex. Searches can be saved in the sidebar. |
| **Storage** | Treemap of any folder or drive, largest folders and files, totals by type, folder-size calculation, and a duplicate finder (size → partial hash → full XXH3-128). |
| **Previews** | Word, PowerPoint, OpenDocument, RTF, e-books, Markdown, web pages and PDFs as real scrolling pages, with charts, SmartArt and equations; Excel and CSV as styled sheets; the old `.doc`, `.xls` and `.ppt` without Office; pictures, SVG, fonts, text and code up to 200 MB, hex for anything else. Find in the file, go to a page, zoom. *Space* shows a file in large (Quick Look). |
| **Archives** | ZIP, 7z, TAR (gz, xz, bz2, zst) and RAR open like folders, also with a password. ZIP, 7z and TAR can be changed in place and created, ZIP and 7z with AES-256. |
| **Sorting like a spreadsheet** | 18 columns to choose from, drag to reorder, sort by several at once, group, and *show only* certain types, sizes or dates from the column header. |
| **Organise** | Colour tags, notes on folders, a *shelf* that collects files from many folders, *Tidy up* with a plan you see first, and comparing two folders with one-way or two-way updates. |
| **New files of any type** | About 40 types with fitting content, your own templates, or any extension you type. Pasting copied text or a picture makes a file of it. |
| **Full properties** | Name, dates, attributes, owner, permissions, details, checksums and *what is using this file*, for one item, many, or a whole folder. |
| **Own file windows** | Open, save and choose-folder windows with everything Cairn can do; scripts can use them too (`cairn --pick`). |
| **Recycle Bin** | Restore, delete permanently or empty, with sorting and filtering. |
| **Built-in terminal** | Ctrl+` opens shells in tabs under the file panes: PowerShell, Command Prompt, Git Bash, Ubuntu and other WSL systems, Azure Cloud Shell, Visual Studio prompts, MSYS2, Python, Node.js or your own. Switch or open another with one click; shells that are missing (such as Kali Linux) can be installed from the same menu. |
| **Yours to personalize** | 13 colour themes, any accent colour, folder colours, fonts, text size, corners, icon sizes, a background picture, and a choice of what the sidebar, Home and command bar show and how Cairn opens. |
| **One key away** | Ctrl+Alt+E opens Cairn from anywhere, even when it is closed; optionally Win+E opens Cairn instead of File Explorer. Starting it again brings back the open window. |
| **Developer tools** | Git status in lists and status bar (read-only); the address bar accepts `C:/x`, `"C:\x"`, `%VAR%`, `$env:VAR`, `~`, `/c/x`, `/mnt/c/x`, `file:///…`; *Copy path as* Windows/quoted/POSIX/WSL/URI/escaped; a command runner with live output; mouse support in the terminal. |
| **Go to anything** | Ctrl+Shift+P finds any file or folder on an indexed drive as you type, next to every command. Enter opens, Ctrl+Enter shows it in its folder. |
| **Keyboard first** | Menus, lists and dialogs work without a mouse; every shortcut can be changed in Settings, with conflict warnings. |
| **Fits in** | Copy/cut/paste interoperate with Explorer and other apps through the Windows clipboard; drag files in from Explorer and out to any app; the full Windows context menu (including *Send to*) is one click away (*More options*); OneDrive online-only files are marked and never downloaded behind your back. |
| **Find anything** | Folder sizes fill in automatically, views are remembered per folder, and *Index whole drive* lists every file with size and date for instant searching. The index keeps itself up to date and needs no administrator approval. |

See [docs/PRODUCT_IMPROVEMENTS.md](docs/PRODUCT_IMPROVEMENTS.md) for the reasoning behind each feature.

## Install

* **Installer:** run `cairn-setup.exe` from the [releases page](https://github.com/emmynshuti1/cairn/releases/latest). It installs for your user account into `%LOCALAPPDATA%\Programs\Cairn` (no administrator rights), adds a Start menu shortcut, an *Apps & features* entry and optionally *Open in Cairn* on folders. Uninstall from *Apps & features*; your settings are kept. Options (`/x` or `--x`): `silent`, `dry-run`, `dir=<folder>`, `no-context-menu`, `log=<file>`, `uninstall`.
* **Linux:** unpack `cairn-0.6.0-linux-x86_64.tar.gz` and run `./install.sh` (installs for your user only).
* **macOS:** no download yet. The automatic tests pass on an Apple-silicon Mac, but nobody has used Cairn on one by hand, and the app isn't notarised by Apple.
* **Portable:** copy `cairn.exe` anywhere. Put an empty file named `cairn.portable` next to it to keep settings in a `data` folder beside the executable instead of `%APPDATA%\Cairn`.

Requirements: Windows 10 (1809+) or Windows 11, x64. Cairn uses a lightweight software renderer by default; *Settings → Behaviour → Use GPU acceleration* switches to OpenGL.

## Build from source

Prerequisites: Rust (stable, MSVC toolchain) and the Visual Studio C++ build tools with a Windows 10/11 SDK.

```powershell
# Development build (settings go to .\.devdata)
cargo build -j 2
cargo run -j 2

# Tests: engine + UI controller unit tests, then the end-to-end self-test
cargo test -j 2 --workspace --exclude cairn-setup
cargo run -j 2 -- --self-test

# Release executable (target\release\cairn.exe)
cargo build --release -j 2 --bin cairn

# Installer (embeds the release executable) → target\release\cairn-setup.exe
cargo build --release -j 2 -p cairn-setup

# Or everything at once: release build, installer, portable zip in .\dist
powershell -ExecutionPolicy Bypass -File scripts\package.ps1
```

### Linux and macOS

```sh
sh scripts/package-unix.sh     # → dist/cairn-<version>-linux-<arch>.tar.gz or Cairn-<version>-macos-<arch>.zip
```

Linux needs a C compiler (`gcc`); macOS needs the Xcode command-line tools. The Linux package contains `install.sh` (installs for the current user, `--remove` undoes it). `.github/workflows/build.yml` builds and tests all three systems when the project is on GitHub.

Only on Windows: the Explorer right-click menu, dragging files out to other programs, media details, Azure Cloud Shell, index updates for changes made while Cairn was closed, and the system-wide shortcut (assign one to `cairn` in your desktop's keyboard settings instead). See [docs/TESTING_REPORT.md](docs/TESTING_REPORT.md) for what has been tested on which system.

`.cargo/config.toml` limits builds to two parallel jobs so they stay usable on laptops.

### Command-line options

| Option | Meaning |
| --- | --- |
| `cairn.exe <folder>` | Open a folder (as a new tab if Cairn is already open). |
| `--new-window` | Open a second window instead of using the one that is open. |
| `--index <folder or drive>` | Add it to the search index and build the index, then exit. |
| `--pick [--multiple\|--folder\|--save] [--dir <folder>] [--name <name>] [--title <text>] [--types "Pictures:png,jpg;All:"] [--out <file>]` | Show Cairn's file window and print the chosen path. Exit code 1 if cancelled. |
| `--help` | List the options. |
| `--self-test` | Run the end-to-end self-test in a temporary folder and exit (code 0 = all passed). |
| `--snapshot <screen>=<file.png>` | Render one screen (`home`, `folder`, `grid`, `split`, `preview`, `preview-pdf`, `search`, `storage`, `duplicates`, `settings`, `keyboard`, `palette`, `operations`, `rename`, `menu`) to a PNG and exit. Set `CAIRN_SNAPSHOT_LIGHT=1` for the light theme. |
| `--version` | Print the version. |
| `CAIRN_DATA_DIR` (environment) | Use another settings folder. |

## Project layout

```
src/            engine library (no UI): fs, search, analysis, preview, term, db, util
src/win, src/unix  the two versions of the system layer (`platform`)
src/app/        UI controller: state, list model, navigation, operations, tools, menus
src/main.rs     entry point
ui/             Slint interface (theme, icons, widgets, screens, dialogs)
installer/      cairn-setup (Rust, per-user installer)
docs/           research, improvement plan, architecture, UI design, user guide, testing report
samples/        small files for previews and tests
tests/          performance check (ignored by default)
examples/       make_icon (renders assets/cairn.ico)
```

Read [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for how the pieces fit together and [DEVELOPMENT_PROGRESS.md](DEVELOPMENT_PROGRESS.md) for status, decisions and known limitations.

## Licence

Cairn is [MIT-licensed](LICENSE). It is built with Slint under the Slint Royalty-free Desktop licence (attribution is shown in *Settings → About*); see [LICENSES.md](LICENSES.md) for all third-party notices.
