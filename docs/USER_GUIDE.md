# Cairn — User Guide

## The window

* **Sidebar** (Ctrl+B): Home, Quick access (your pinned folders), drives with free space, saved workspaces and tools. Drop files on a Quick access folder or drive to copy/move them there. Right-click a pinned folder to reorder or unpin it.
* **Command bar**: New, Cut/Copy/Paste, Rename, Delete, Sort and View menus, Terminal, split view and preview toggles, and *More*. Hide groups you don't use in *Settings → Layout & startup*.
* **Panes and tabs**: each pane has its own tabs. Ctrl+T new tab, Ctrl+W close, Ctrl+Tab next, middle-click a folder to open it in a new tab. **Ctrl+\\** splits the window into two panes; **F6** switches between them.
* **Navigation bar**: Back (Alt+Left), Forward (Alt+Right), Up (Alt+Up or Backspace), Refresh (Ctrl+R). Click a breadcrumb to jump there, or click the empty part of the bar (or press Ctrl+L) to type a path — suggestions appear below. **×**, Esc, or a click anywhere else ends typing. The box on the right filters the page: files in a folder, settings on the Settings page, folders and drives on Home.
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
| New folder / file | Ctrl+Shift+N / Ctrl+Alt+N or the *New* menu. It offers the common types directly; *Other file…* lists about 40 (documents, code, data, web, pictures) — pick one or type the extension yourself. Files you put into *My templates* appear in the menu too |
| Paste text or a picture | Ctrl+V in a folder: copied text becomes a file of a fitting type (.txt, .json, .html, .url…), a copied picture a .png |
| Open / save with Cairn's window | Ctrl+O opens files with a full file window: places, filter, views, file types. *Copy to…*, *Move to…* and *Extract to…* use the same window to choose a folder |
| Shelf | Ctrl+Shift+S (or right-click → *Put on the shelf*) collects items from any number of folders in a bar at the bottom; *Copy here* / *Move here* then puts them all into the open folder |
| Quick Look | Space shows the selected file in large; arrow keys go to the next file, Space or Esc closes |
| Tags | Right-click → *Tags…*: seven colours you can rename. Tagged items are listed in the sidebar; `tag:red` filters and searches for them |
| What's using this? | Right-click a file that can't be deleted or renamed to see which program has it open |
| Properties | Alt+Enter, for one item or many. **General**: name (can be changed here), type, place, size and size on disk, dates, attributes, owner, default program, tags. **Edit**: change the dates and attributes — read-only, hidden, system, archive, compressed, not indexed — for a file, a selection, or a folder with everything in it; on Linux and macOS the permissions. **Details**: everything stored in the file (camera, author, length, pages…). **Security**, **Checksums** (CRC-32, MD5, SHA-1, SHA-256, SHA-512, with comparison) and **In use**. *Unblock* removes the mark of downloaded files |
| Windows menu | Right-click → *Windows menu* or Shift+F10 for the full Explorer menu (7-Zip, Git, …) |
| Folder sizes | Right-click a folder → *Calculate size*, or *More → Calculate folder sizes* for the whole listing |

### When a file already exists

Cairn stops and asks: **Skip**, **Keep both** (adds " (2)" to the new copy) or **Replace**. Replace sends the existing file to the Recycle Bin first, so it can be restored. Tick *Do this for all conflicts* to apply your choice to the rest of the operation. You can set a default in *Settings → Behaviour*.

### Operations and undo

All copies, moves and deletions run in a queue (**Ctrl+Shift+O**). Each shows progress, speed and time left and can be paused, resumed or cancelled. Items that fail are skipped and listed when the operation ends; *Retry failed* runs them again.

The **History** tab lists every change. **Undo** (or Ctrl+Z for the latest) is offered only when a change can really be reversed: renames, moves, copies (the copies go to the Recycle Bin), new items and Recycle Bin deletions (restored to where they were). Before undoing, Cairn checks that nothing has changed in the meantime; if something has, it tells you instead of guessing. Permanent deletions are marked *Cannot be undone*.

### When Windows blocks Cairn

Windows Security has a ransomware protection called *Controlled folder access*. While it is on, only apps it trusts may change Documents, Pictures, Videos, Music and other protected folders. Cairn isn't signed, so it has to be allowed once. Until then nothing can be created, renamed or deleted there, and Cairn shows *Windows is blocking Cairn here*:

1. Choose **Open Windows Security** and answer *Yes* when Windows asks.
2. Choose **Add an allowed app**, then **Recently blocked apps**.
3. Press **+** next to `cairn.exe`, then try again in Cairn.

Cairn never changes this setting itself. If your organisation manages it, ask your administrator.

## Views

*View* and *Sort* work on every page, including Home, Settings, Storage and the Recycle Bin. In folders, *View* (or Ctrl+Shift+1/2/3/4) offers **Details**, **List**, icons in four sizes and **Columns**; Ctrl+H shows hidden files (dimmed).

**Columns.** Right-click a column header to choose from 18 columns (dates, type, size, dimensions, length, artist, tags, Git status…), drag headers to reorder them and their edges to resize; double-click an edge to fit. Click a header to sort, again to reverse; **Shift+click adds a second key**. The arrow in a header opens a menu as in Excel: sort, group, or **show only** certain values — several types, sizes or dates at once. *Sort → Group by* puts titles between the groups.

**Filter** (Ctrl+Shift+F) narrows the list as you type, and finds matches in **all subfolders** as well. The folder button in the box switches subfolders off. The typed filters of the search work here too: `*.png`, `size:>10mb`, `modified:<7d`, `tag:blue`.

**Notes.** Right-click empty space → *Add a note to this folder* — it is shown above the files. Only Cairn knows it; nothing is written into the folder.

**Git.** In a Git repository, changed (M) and new (N) files are marked and the status bar shows the branch. Cairn only reads; switch it off in *Settings → Behaviour*.

### Columns

Ctrl+Shift+4 opens every folder beside the one it is in. The middle column is the open folder, with everything lists can do; the columns before it show the way there, the one after it looks into the selected folder. **→** goes into the selected folder, **←** goes back. The view scrolls along as you go deeper. Drag a line between two columns to change their width; double-click it to reset.

### Small and large windows

Two folders, the preview, the sidebar and the terminal share whatever room there is:

* When everything doesn't fit, the sidebar shows icons only. You can also choose that with the arrow beside Cairn's name.
* If that isn't enough, the panes scroll sideways together: with the bar below them, or with Shift+mouse wheel. The pane you use comes into view by itself.
* The arrow in the preview's header gives the preview most of the window, and back. Double-click a dividing line to reset it.
* In a narrow pane the filter box is a button. *Settings*, *Search* and *Storage* rearrange themselves.

## Tidy up, compare

* **Tidy up this folder** (right-click empty space, or *More*) moves loose files into folders by kind, month, year, type or first letter. You see the plan first, and Ctrl+Z undoes it.
* **Compare the two panes** (*More*, split view open) lists what exists only on one side or differs — by size and date, or by contents — and can update one side, both, or make the right side equal to the left. Replaced and removed files go to the Recycle Bin.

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
| Archives (ZIP, 7z, RAR, TAR…) | Their contents |
| Old Word, Excel and PowerPoint files (.doc, .xls, .ppt) | Pages, sheets and slides, without Office |
| Anything else | The system's thumbnail and details, or the bytes (hex) |

* **Scroll** with the wheel, the scrollbar, by dragging a page, or with the arrow keys, Page Up/Down, Home and End after clicking the preview.
* **Go to** a page, slide, line or row: type its number in the box below the document and press Enter (Ctrl+G).
* **Find** (the magnifier, or Ctrl+Alt+F): matches are highlighted as you type; Enter or the arrows go through them, Esc closes.
* **Zoom** with −/+ or Ctrl+mouse wheel. Click the percentage to switch between *Fit* and 100 %.
* **Show exact layout** (Word, Excel, PowerPoint, OpenDocument): Cairn draws documents itself, quickly, including charts, SmartArt and equations, but lines may break elsewhere and rare details are simplified. This link asks your installed Office or LibreOffice for an exact copy and shows that. The file is opened read-only, with macros off, and isn't changed. The copy is kept in your temporary folder for up to a week, so it opens instantly next time.
* **‹/›** shows the source text of Markdown and web pages.

The arrow in the header widens the pane; drag the divider for any width. Online-only cloud files aren't downloaded for a preview — open them to download.

## Recycle Bin

*Recycle Bin* in the sidebar (with the number of items) lists everything deleted from your drives, with its original location and when it was deleted. Select items and choose **Restore** (back to where they were; if something now has that name, the restored item gets a "(2)" name), **Delete permanently** (asks first) or **Empty Recycle Bin** (asks first). Filter and sort work as in any folder.

## Archives

**ZIP, 7z, TAR (also .gz, .xz, .bz2, .zst) and RAR** open like folders. Open or preview files inside directly; **Extract selected**, **Extract all** (into a new folder next to the archive; nothing is overwritten) or **Extract to…**. In ZIP, 7z and TAR archives you can also paste files in, make folders, rename and delete. Every change is written to a new file first, so the archive is never left half-changed.

Protected archives ask for their password; it is kept only until you close Cairn. RAR archives are read-only, and unpacking them uses the program that comes with Windows 11 and macOS, or 7-Zip or UnRAR if installed.

**Compress…** (right-click) makes ZIP, 7z or TAR archives, ZIP and 7z also with a password (AES-256). Choose ZIP for people with a Mac: its built-in tools can't open these 7z files.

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

**Save a search** with the star next to the search box: it appears in the sidebar and runs again with one click.

*Indexed locations* searches the folders and drives you added in *Settings → Search & index* instantly, by name, size and date. *Index whole drive* lists every file on the drive you are browsing; this takes a few minutes once and needs no administrator approval. With *Keep the index up to date* on, new, renamed and deleted files appear within seconds — on NTFS drives also what changed while Cairn was closed. Nothing is indexed until you ask for it.

## Storage and duplicates

**Storage** (sidebar or right-click a folder/drive → *Analyse storage*) measures a folder or drive in the background and shows a treemap — click a folder block to go into it — plus the largest folders, largest files and totals by type. Nothing is changed on disk.

**Duplicates** finds files with identical contents. Mark the copies you don't need (or use *Mark all but newest/oldest*; one copy in each group always stays unmarked) and move them to the Recycle Bin — the operation can be undone.

## Folder sizes, views and cloud files

* Folder sizes appear in the Size column automatically on local drives (measured quietly in the background). Turn this off in *Settings → Behaviour*; on network and USB drives use *Calculate size*.
* Each folder remembers its view, sort order, grouping and columns.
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
* Full-screen programs (vim, htop, Midnight Commander…) get mouse clicks, drags and the wheel if they ask for them. Hold Shift to select text as usual.
* The folder button types `cd` to the current folder in the right form for that shell (`/c/…` for Git Bash, `/mnt/c/…` for WSL).

**Azure Cloud Shell** signs in through the Azure CLI (`az`). If you aren't signed in, press Enter in the tab and your browser opens. The account needs to have used Cloud Shell once at shell.azure.com.

Add your own programs, choose colours (including Ubuntu and Kali) and a font in *Settings → Terminal*.

## Opening Cairn from anywhere

**Ctrl+Alt+E** opens Cairn from any program, even when it isn't running; if it is, its window comes to the front. Change or remove the shortcut in *Settings → Keyboard*. There you can also make **Win+E** open Cairn instead of File Explorer; turning that off, or uninstalling Cairn, gives Win+E back.

## Personalize

*Settings → Personalize* changes the look right away: 8 dark and 5 light themes, any accent colour (type `#RRGGBB`), folder colour, Cairn's or your system's icons, grid icon size (also Ctrl+wheel over the files), font, text size, corners, density and a background picture. *Reset look* puts it all back.

*Settings → Layout & startup* decides how Cairn opens (maximised, as last time, or a window; with your last tabs, Home or a folder), which side the sidebar is on, and which sections the sidebar, Home and command bar show. F11 switches to full screen.

## Accessibility

*Settings → Accessibility* gathers what makes Cairn easier to see, reach and follow.

* **Zoom**: Ctrl+mouse wheel, Ctrl+= and Ctrl+−, or *View → Zoom in*. Everything grows together, from 50 % to 300 % (as far as your screen allows). Ctrl+0 goes back to 100 %. Over a document in the preview or over the terminal, the wheel zooms only that.
* **Icon size**: Ctrl+Shift+mouse wheel, Ctrl+Alt+= and Ctrl+Alt+−. Below the smallest icons the list with its columns comes back. If you prefer, plain Ctrl+wheel can change the icons instead of zooming.
* **High contrast** (dark or light), by itself when it is on in Windows; **bold text**; **larger buttons and rows**; the **text size of Windows**; and **colours that everyone can tell apart**.
* **Less movement** switches Cairn's animations off. When animations are off in Windows, they are off in Cairn as well.
* **Open with a single click**, and messages that **stay longer** or until you close them.
* **Reading aloud**: Ctrl+Alt+R says what is selected, or stops. It can also speak at every selection.
* **Keyboard**: Tab goes to every button, Space presses it. F6 and Shift+F6 go from the files to the terminal, the sidebar and the command bar. In the terminal Tab belongs to the shell, and F6 leaves it (unless a program that fills the whole terminal is running; Ctrl+` always hides it). Escape goes back to the files.

## Developer tools

* **Open terminal here** (right-click a folder, a drive, a place in the sidebar or an empty spot): a new tab of the terminal inside Cairn, in that folder.
* **Open terminal in its own window**: a separate Windows Terminal, PowerShell, Command Prompt or your own command (*Settings → Terminal*, use `{path}` for the folder).
* **Run command here** (Ctrl+Shift+`): runs one command (e.g. `git status`, `cargo build`) in the current folder and shows its output. It is not an interactive terminal.
* **Copy path as…**: Windows, quoted, Git Bash (`/c/…`), WSL (`/mnt/c/…`), `file://` URI, escaped (`C:\\…`) or name only.

## Command palette and shortcuts

**Ctrl+Shift+P** goes to anything: type part of a name to find commands, pinned folders, recent items, workspaces and, once a drive is indexed (*Settings → Search & index*), every file and folder on it. **Enter** opens it, **Ctrl+Enter** shows it in its folder. Filters such as `ext:pdf` or `size:>10mb` work here too. The commands you used last come first.

Menus work with the keyboard: the menu key opens the menu of the selected item, arrow keys and first letters choose, Enter runs, Esc closes. Change any shortcut in *Settings → Keyboard*: click it, press the new keys (Esc cancels); conflicts are flagged.

## Where settings live

`%APPDATA%\Cairn\cairn.db` (and `index.db` if you use the index). *Settings → About* shows the folder and can open it. A portable copy keeps them in `data` next to `cairn.exe` when a `cairn.portable` file is present.
