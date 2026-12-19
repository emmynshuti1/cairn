# Cairn — User Guide

## The window

* **Sidebar** (Ctrl+B): Home, Quick access (your pinned folders), drives with free space, saved workspaces and tools. Drop files on a Quick access folder or drive to copy/move them there. Right-click a pinned folder to reorder or unpin it.
* **Command bar**: New, Cut/Copy/Paste, Rename, Delete, Sort and View menus, Terminal, split view and preview toggles, and *More*. Hide groups you don't use in *Settings → Layout & startup*.
* **Panes and tabs**: each pane has its own tabs. Ctrl+T new tab, Ctrl+W close, Ctrl+Tab next, middle-click a folder to open it in a new tab. **Ctrl+\\** splits the window into two panes; **F6** switches between them.
* **Navigation bar**: Back (Alt+Left), Forward (Alt+Right), Up (Alt+Up or Backspace), Refresh (Ctrl+R). Click a breadcrumb to jump there, or click the empty part of the bar (or press Ctrl+L) to type a path — Tab completes folder names.
* **Status bar**: item counts, selection size, free space, running operations (click to open the Operations drawer), hidden-file and theme toggles.

## Paths you can type or paste

`C:\Users`, `C:/Users`, `"C:\Program Files"`, `%APPDATA%\Code`, `$env:USERPROFILE\Desktop`, `~/Downloads`, `/c/Users` (Git Bash), `/mnt/c/Users` (WSL), `file:///C:/My%20Files`, `\\server\share`, and relative paths such as `..\other`. Typing a file's path opens the file.

## Working with files

| Action | How |
| --- | --- |
| Select | Click, Ctrl+click, Shift+click, Ctrl+A; arrows with Shift; type the first letters of a name to jump to it |
| Open | Double-click or Enter. Folders open in place; files with their default app |
| Rename | F2 or right-click → Rename. The name is pre-selected without its extension; Enter saves, Esc cancels |
| Rename many | Select several and press F2 or Ctrl+Shift+R: find/replace (with regex), templates such as `Holiday {n:3}` or `{date} {name}`, letter case, live preview with conflicts highlighted |
| Copy / move | Ctrl+C / Ctrl+X then Ctrl+V — works with Explorer and other apps too. In split view: F5 copies and Shift+F5 moves to the other pane. Or drag: the label shows *Move to …* or *Copy to …* before you drop (Ctrl forces copy, Shift forces move) |
| Delete | Delete moves to the Recycle Bin. Shift+Delete deletes permanently after a clear confirmation. Drives without a Recycle Bin (USB sticks, network shares) always ask first |
| New folder / file | Ctrl+Shift+N / Ctrl+Alt+N or the *New* menu |
| Properties | Alt+Enter: size (folders are measured in the background), dates, attributes (Read-only and Hidden can be changed) and permissions; *Windows Properties…* opens the system dialog |
| Windows menu | Right-click → *More options (Windows menu)* or Shift+F10 for the full Explorer menu (7-Zip, Git, …) |
| Folder sizes | Right-click a folder → *Calculate size*, or *More → Calculate folder sizes* for the whole listing |

### When a file already exists

Cairn stops and asks: **Skip**, **Keep both** (adds " (2)" to the new copy) or **Replace**. Replace sends the existing file to the Recycle Bin first, so it can be restored. Tick *Do this for all conflicts* to apply your choice to the rest of the operation. You can set a default in *Settings → Behaviour*.

### Operations and undo

All copies, moves and deletions run in a queue (**Ctrl+Shift+O**). Each shows progress, speed and time left and can be paused, resumed or cancelled. Items that fail are skipped and listed when the operation ends; *Retry failed* runs them again.

The **History** tab lists every change. **Undo** (or Ctrl+Z for the latest) is offered only when a change can really be reversed: renames, moves, copies (the copies go to the Recycle Bin), new items and Recycle Bin deletions (restored to where they were). Before undoing, Cairn checks that nothing has changed in the meantime; if something has, it tells you instead of guessing. Permanent deletions are marked *Cannot be undone*.

## Views

*View* menu or Ctrl+Shift+1/2/3: **Details** (sortable, resizable columns — drag the header dividers), **List** (compact), **Grid** (thumbnails for photos, videos and PDFs). Sort from the column headers or the *Sort* menu. Ctrl+H shows hidden files (dimmed). The filter box (Ctrl+Shift+F) narrows the current folder as you type.

## Preview pane (Alt+P)

Shows the selected item without opening it:

| File | Shown as |
| --- | --- |
| Word, OpenDocument text, RTF, e-books, Markdown, web pages, PDF | Pages, with fonts, colours, tables, pictures, headers and footers |
| PowerPoint, OpenDocument slides | Slides |
| Excel, CSV, TSV, OpenDocument sheets | A sheet with lettered columns, formats, colours and merged cells. Workbooks have a tab per sheet |
| Fonts | A sample in several sizes |
| Pictures, SVG | Zoom and pan |
| Text and code | Line numbers and colours, up to 200 MB (change the limit in *Settings → Previews*) |
| ZIP-family archives | Their contents |
| Anything else | The system's thumbnail and details, or the bytes (hex) |

* **Scroll** with the wheel, the scrollbar, by dragging a page, or with the arrow keys, Page Up/Down, Home and End after clicking the preview.
* **Go to** a page, slide, line or row: type its number in the box below the document and press Enter (Ctrl+G).
* **Find** (the magnifier, or Ctrl+Alt+F): matches are highlighted as you type; Enter or the arrows go through them, Esc closes.
* **Zoom** with −/+ or Ctrl+mouse wheel. Click the percentage to switch between *Fit* and 100 %.
* **Show exact layout** (Word, Excel, PowerPoint, OpenDocument): Cairn draws documents itself, quickly, but leaves out some things (charts and diagrams appear as labelled boxes, and lines may break elsewhere). This link asks your installed Office or LibreOffice for an exact copy and shows that. The file is opened read-only, with macros off, and isn't changed. The copy is kept in your temporary folder for up to a week, so it opens instantly next time.
* **‹/›** shows the source text of Markdown and web pages.

The arrow in the header widens the pane; drag the divider for any width. Online-only cloud files aren't downloaded for a preview — open them to download.

## Recycle Bin

*Recycle Bin* in the sidebar (with the number of items) lists everything deleted from your drives, with its original location and when it was deleted. Select items and choose **Restore** (back to where they were; if something now has that name, the restored item gets a "(2)" name), **Delete permanently** (asks first) or **Empty Recycle Bin** (asks first). Filter and sort work as in any folder.

## Archives (ZIP)

Opening a .zip shows it like a folder (read-only). Open or preview files inside it directly; **Extract selected…** or **Extract all…** copies them into a new folder next to the archive (existing files are never overwritten).

## Selecting with the mouse

Drag from empty space — or, in Details, from any column other than Name — to draw a selection rectangle. Hold Ctrl to add to the selection. The list scrolls automatically when you reach its edge, as it does while dragging files.

## Dragging files to other apps

Drag files out of Cairn's window into Explorer, the desktop, an email, a chat or an editor; the other app decides whether to copy or move them, just as with Explorer.

## Search (Ctrl+F)

Searches the current folder and everything below it; results appear while the search runs. Use the drop-downs for type, size and date, *Contains text* to look inside text files, code and Word documents (with *Match case* and *Regex*), and *Include hidden*. You can also type filters:

```
invoice ext:pdf          size:>500mb          modified:<7d          modified:>1y
type:image               *.log                "exact phrase"
```

*Indexed locations* searches the folders you added in *Settings → Search & index* instantly; rebuild the index there whenever you like (it never runs on its own).

**Whole-drive index:** *Settings → Search & index → Index whole drive…* reads the NTFS file table of the drive you're browsing and indexes every file name, usually within a minute. Windows asks for administrator approval for this one step (Cairn itself never runs as administrator). Rebuild it the same way when you want it fresh.

## Storage and duplicates

**Storage** (sidebar or right-click a folder/drive → *Analyse storage*) measures a folder or drive in the background and shows a treemap — click a folder block to go into it — plus the largest folders, largest files and totals by type. Nothing is changed on disk.

**Duplicates** finds files with identical contents. Mark the copies you don't need (or use *Mark all but newest/oldest*; one copy in each group always stays unmarked) and move them to the Recycle Bin — the operation can be undone.

## Folder sizes, views and cloud files

* Folder sizes appear in the Size column automatically on local drives (measured quietly in the background). Turn this off in *Settings → Behaviour*; on network and USB drives use *Calculate size*.
* Each folder remembers its view (Details/List/Grid), sort order and column widths.
* Files kept online by OneDrive (or another cloud service) show a blue cloud; files set to *Always keep on this device* show a green tick.

## Workspaces and sessions

Your tabs are restored when Cairn starts (change this in *Settings → Layout & startup*). To keep a set of tabs for later, use *More → Save tabs as workspace…*; open it from Home, the sidebar or the command palette.

## Built-in terminal (Ctrl+`)

The **Terminal** button or Ctrl+` opens a shell under the file panes, in the folder you're looking at. Shells run side by side in tabs:

* **Shells ▾** lists everything on your computer: PowerShell, Command Prompt, Git Bash, Ubuntu and other WSL systems, Azure Cloud Shell, Visual Studio prompts, MSYS2, Python, Node.js… Click one and it opens at once; nothing needs restarting.
* Shells that aren't installed (Kali Linux, Debian, PowerShell 7…) are listed as **Install …**. Cairn asks, then runs the official installer in a tab.
* **+** (Ctrl+Shift+T) opens another tab with your usual shell. Choose it with *Always start with …* in the same menu, or in *Settings → Terminal*.
* Ctrl+Shift+PageDown/PageUp switch tabs; Ctrl+Shift+W or a middle-click closes one.
* Drag to select text, then Ctrl+C or right-click copies it. Without a selection Ctrl+C interrupts the program and right-click pastes. Ctrl+V pastes. Ctrl+wheel changes the text size.
* The folder button types `cd` to the current folder in the right form for that shell (`/c/…` for Git Bash, `/mnt/c/…` for WSL).

**Azure Cloud Shell** signs in through the Azure CLI (`az`). If you aren't signed in, press Enter in the tab and your browser opens. The account needs to have used Cloud Shell once at shell.azure.com.

Add your own programs, choose colours (including Ubuntu and Kali) and a font in *Settings → Terminal*.

## Opening Cairn from anywhere

**Ctrl+Alt+E** opens Cairn from any program, even when it isn't running; if it is, its window comes to the front. Change or remove the shortcut in *Settings → Keyboard*. There you can also make **Win+E** open Cairn instead of File Explorer; turning that off, or uninstalling Cairn, gives Win+E back.

## Personalize

*Settings → Personalize* changes the look right away: 8 dark and 5 light themes, any accent colour (type `#RRGGBB`), folder colour, Cairn's or your system's icons, grid icon size (also Ctrl+wheel over the files), font, text size, corners, density and a background picture. *Reset look* puts it all back.

*Settings → Layout & startup* decides how Cairn opens (maximised, as last time, or a window; with your last tabs, Home or a folder), which side the sidebar is on, and which sections the sidebar, Home and command bar show. F11 switches to full screen.

## Developer tools

* **Open terminal window here**: a separate Windows Terminal, PowerShell, Command Prompt or your own command (*Settings → Terminal*, use `{path}` for the folder).
* **Run command here** (Ctrl+Shift+`): runs one command (e.g. `git status`, `cargo build`) in the current folder and shows its output. It is not an interactive terminal.
* **Copy path as…**: Windows, quoted, Git Bash (`/c/…`), WSL (`/mnt/c/…`), `file://` URI, escaped (`C:\\…`) or name only.

## Command palette and shortcuts

**Ctrl+Shift+P** lists every command with its shortcut, plus pinned folders, recent items and workspaces as you type. Change any shortcut in *Settings → Keyboard*: click it, press the new keys (Esc cancels); conflicts are flagged.

## Where settings live

`%APPDATA%\Cairn\cairn.db` (and `index.db` if you use the index). *Settings → About* shows the folder and can open it. A portable copy keeps them in `data` next to `cairn.exe` when a `cairn.portable` file is present.
