# Cairn — Product Research

*Phase 1 deliverable. Covers where Windows File Explorer falls short and what existing alternatives get right. The improvement plan that follows from it is in [PRODUCT_IMPROVEMENTS.md](PRODUCT_IMPROVEMENTS.md).*

## 1. Method

The findings below combine:

* Long-standing, widely reported Explorer behaviour on Windows 10 and Windows 11 (including the 22H2+ tabbed Explorer and the XAML-based "Home" page).
* Feature analysis of established alternatives: Directory Opus, Total Commander, XYplorer, Files (open source, WinUI), OneCommander, FreeCommander, Q-Dir, plus single-purpose tools people install *because* Explorer is weak: Everything (search), WizTree / WinDirStat / TreeSize (storage), TeraCopy / FastCopy (copying), PowerToys PowerRename and Bulk Rename Utility (renaming), and dupeGuru / AllDup (duplicates).
* The target users named in the brief: ordinary users, developers and professionals.

The most telling signal is how many *separate* utilities a power user has to install to make Explorer usable. Each of those utilities marks a gap that Cairn should close inside one coherent application.

## 2. Windows File Explorer: major weaknesses

### 2.1 Responsiveness
* **UI-thread blocking.** Opening a folder on a slow or disconnected network drive, an unresponsive USB device or a folder containing many media files can freeze the whole window ("Working on it…"). Shell extensions (cloud providers, archivers, version-control overlays) run in-process, and one slow extension stalls every window.
* **Slow large folders.** Folders with tens of thousands of entries load slowly, especially with "Details" columns that need property-handler reads (media duration, dimensions).
* **The Windows 11 Home page and command bar** are noticeably slower to appear than the classic ribbon, and the modern context menu is slower again when "Show more options" has to load the legacy menu.

### 2.2 Search and indexing
* **Unindexed search is very slow** and walks the disk on every query, with no result streaming that users can act on early.
* **Indexed search covers only selected locations** (by default user libraries) and is opaque: users cannot easily see what is indexed, why a file is missing, or whether indexing is finished.
* **Query syntax (Advanced Query Syntax) is powerful but undiscoverable.** `size:>1GB`, `datemodified:lastweek` and `kind:` filters exist, but nothing in the UI teaches them, and they behave differently in indexed and unindexed locations.
* **Content search** depends on registered IFilters and indexing options per extension; source-code files are often not content-indexed by default.
* **Results lack context.** Matching path, match snippet and reasons ("matched content" vs "matched name") are weak or missing; results cannot be refined incrementally while the search runs.

### 2.3 File operations
* **One opaque dialog per operation.** Multiple copies run concurrently and compete for the same disk, which is slower on HDDs and harder to follow. There is no queue.
* **No reliable pause/resume.** Pause exists but is not persistent and does not survive errors.
* **Error handling interrupts the whole job.** A single locked or permission-denied file stops the operation with a modal prompt, sometimes after hours of copying. There is no "skip and report at the end".
* **Conflict resolution is coarse.** "Replace / Skip / Compare" exists, but the comparison information is limited and "Replace" destroys the old file permanently.
* **Limited undo.** Ctrl+Z exists but is invisible (no history list), only goes back a short way, and is easy to trigger by accident — users regularly undo a rename or move without noticing.
* **Ambiguous drag-and-drop.** Dragging moves on the same drive and copies across drives; the difference is shown only as a small cursor tooltip, and accidental moves into neighbouring folders are common.

### 2.4 Navigation and tabs
* **Tabs arrived late (Windows 11 22H2) and are basic.** There is no split view, tabs cannot be pinned, sessions are not reliably restored, and tab sets cannot be saved as named workspaces.
* **No dual-pane mode**, so copy and move between two places relies on two windows or drag-and-drop.
* **The address bar is not developer-friendly.** It rejects or mishandles forward-slash paths, WSL paths (`/mnt/c/...`), `file://` URIs and quoted paths copied from terminals. Copying a path in other formats (POSIX, escaped, URI) is not offered; "Copy as path" always adds quotes.
* **The navigation pane is cluttered and hard to customise** (OneDrive, Gallery, Network, Linux, Home and Quick access all compete), and Quick access mixes pinned and automatically added folders.

### 2.5 Storage management
* **No built-in folder sizes.** Explorer never shows the size of a folder in the list; users open Properties folder by folder or install TreeSize/WizTree.
* **No visual space analysis**: no treemap, no largest-files view, no file-type breakdown.
* **No duplicate detection.**
* **Drive usage** is shown only on "This PC", as a small bar.

### 2.6 Previews
* **The preview pane depends on installed preview handlers.** Source code, Markdown, JSON and many plain-text formats often show nothing unless a third-party handler is installed (PowerToys adds some).
* **No syntax highlighting, no line numbers, no encoding information.**
* **No media metadata at a glance**: duration, resolution, bit rate and codec are spread across Properties dialogs.
* **Large files** can stall the preview, which reads more of the file than it needs.

### 2.7 Customisation
* **Toolbar is fixed** in Windows 11 (the ribbon and its Quick Access Toolbar were removed).
* **Keyboard shortcuts cannot be remapped.**
* **Column layouts per folder are hard to control**: folder-type detection ("Pictures", "Music") overrides user choices, and view settings are forgotten (the "bag" limit).
* **Theme follows the system only** — there is no per-app light/dark choice or density control.

### 2.8 Reliability and safety
* **Overwrites are destructive.** Replacing a file in a copy conflict deletes the old version without going to the Recycle Bin.
* **Permanent deletes (Shift+Delete) and Recycle Bin deletes look alike** apart from the dialog text.
* **Long paths** (> 260 characters) still fail in many Explorer operations even when the system long-path policy is enabled.

## 3. Alternatives: their strongest features

| Product | Strongest ideas worth learning from |
| --- | --- |
| **Directory Opus** | Dual pane plus tabs per pane; named layouts (workspaces); a powerful rename with presets and preview; a job queue; folder-size column; fully customisable toolbars and hotkeys. The power-user benchmark — but complex and paid. |
| **Total Commander** | Keyboard-first dual-pane model (F5 copy, F6 move to the other pane); fast and lightweight; multi-rename tool; directory synchronisation. Dated look. |
| **XYplorer** | Tabs with saved tab sets; "mini tree"; scripting; powerful search with saved templates; colour filters (rules that colour files by pattern). |
| **Files (open source)** | Modern Windows look; tabs and dual pane; tags; Git integration (branch, status). Commonly criticised for memory use and startup time (WinUI/.NET). |
| **OneCommander** | Column (Miller) view; theming; dual pane; built-in previews; history panel. |
| **Everything** | Near-instant filename search over the whole machine, built by reading the NTFS Master File Table and following the USN change journal. Results update live as you type. Very small memory footprint. |
| **WizTree / WinDirStat / TreeSize** | Treemap visualisation; largest files and folders; file-type statistics. WizTree is fast because it reads the MFT directly. |
| **TeraCopy / FastCopy** | Copy queue; pause/resume; skip failed files and report at the end; optional verification after copying; clear per-file error lists. |
| **PowerRename / Bulk Rename Utility** | Search/replace with regular expressions; enumeration and date tokens; live preview before committing. |
| **dupeGuru / AllDup** | Size grouping, then hashing; review groups and choose which copy to keep. |

### Lessons
1. **Speed is a feature.** Users choose Everything and WizTree purely because they are fast. Cairn must never block its UI thread on the filesystem, and must stream results.
2. **Power must be discoverable.** Directory Opus and Total Commander are powerful but intimidating. Cairn should expose power through visible filters, chips, previews and command palettes, not hidden syntax.
3. **Safety builds trust.** TeraCopy's "skip and report" plus verification, and rename tools' previews, are loved because they prevent mistakes. Cairn should preview, queue and log every bulk change.
4. **Developers are underserved** by the Windows shell: path formats, terminal launch, Git awareness and source-code previews are cheap to add and save time daily.
5. **Footprint matters on modest hardware.** Several modern alternatives use hundreds of MB of RAM. A Rust + Slint application can stay much lighter.

## 4. Constraints discovered during research

* **MFT/USN-journal indexing** (Everything's approach) needs administrator rights or a privileged service. Cairn will start with an unprivileged, user-scoped SQLite index plus fast parallel scanning, and document MFT indexing as a future optional component.
* **Preview handlers and thumbnail providers** are COM components already installed on the system. Cairn can reuse the shell's thumbnail cache (`IShellItemImageFactory`) for images, video frames, PDFs and Office documents without bundling codecs, and the Windows Property System for media metadata.
* **PDF page rendering** is available natively through the WinRT `Windows.Data.Pdf` API on Windows 10/11, so no PDF engine needs to be bundled.
* **Full shell context-menu compatibility** (third-party verbs such as 7-Zip or Git) requires hosting `IContextMenu`. Cairn will provide its own fast menu, with the native menu available as "More options".
* **An embedded interactive terminal** would require a ConPTY host plus a VT parser and renderer — effectively a second product. Cairn will launch the user's terminal at the current folder and provide a non-interactive command runner with streamed output.
