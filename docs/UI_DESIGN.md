# Cairn — UI Design

*Phase 2 deliverable: identity, navigation structure and the design of every screen. The implementation lives in `ui/*.slint`.*

## 1. Identity

**Name:** Cairn — a stack of stones that marks the path. The product's promise is the same: *always know where you are, and never lose your way (or your files).*

**Voice:** calm, precise, honest. Labels say exactly what will happen ("Move 3 items to Projects", "Delete permanently — cannot be undone").

**Logo:** three stacked, slightly offset rounded stones in the accent colour (`ui/icons/cairn.svg`), also used as the window icon.

**Visual language:**
* Stone-grey neutrals, one accent colour (default *Glacier* teal `#1FA393`; alternatives *Ember* amber `#D9912B` and *Dusk* indigo `#6D7CF0`).
* Flat surfaces separated by 1 px hairlines rather than shadows; shadows only on floating layers (menus, dialogs, palette).
* 6 px corner radius on controls, 10 px on cards and dialogs.
* Monochrome line icons drawn on a 24-px grid, tinted by the theme. File-type icons share one silhouette and are tinted by category (folders amber, images violet, code blue, audio pink, video red, archives brown, documents slate-blue, executables green).
* Typography: the system UI font (Segoe UI Variable). 13 px body, 12 px secondary, 15 px section titles, 22 px page titles.
* Density: *Comfortable* (28 px rows) or *Compact* (23 px rows).

### Colour tokens

| Token | Dark | Light |
| --- | --- | --- |
| `window` | `#141619` | `#F2F3F5` |
| `sidebar` | `#101214` | `#E9EBEE` |
| `surface` | `#1A1D21` | `#FFFFFF` |
| `surface-alt` | `#21252A` | `#F6F7F9` |
| `border` | `#2B3036` | `#DCE0E5` |
| `text` | `#E7E9EC` | `#1B1F24` |
| `text-muted` | `#9AA3AD` | `#5A636D` |
| `hover` | `#262B31` | `#ECEFF2` |
| `selection` | accent @ 24 % | accent @ 16 % |
| `danger` | `#F0675D` | `#C8372D` |
| `warning` | `#E8B04A` | `#A86E00` |
| `success` | `#4CC38A` | `#1E8A57` |

## 2. Navigation structure

```
Cairn window
├── Sidebar (collapsible, Ctrl+B)
│   ├── Home
│   ├── Quick access (pinned folders; drag to reorder; right-click to unpin)
│   ├── Drives (label, free space bar)
│   ├── Workspaces (saved tab layouts)
│   └── Tools: Search · Storage · Duplicates · Operations · Settings
├── Command bar (acts on the active pane; buttons can be hidden in Settings)
├── Pane area: one pane, or two side by side (Ctrl+\)
│   └── Pane
│       ├── Tab strip (each tab is one of: Home, Folder, Search, Storage, Duplicates, Settings)
│       ├── Navigation bar (Back, Forward, Up, Refresh, breadcrumb/address, filter)
│       └── Tab content
├── Preview pane (Alt+P) — follows the active pane's selection
├── Operations drawer (Ctrl+Shift+O) — Queue and History
├── Status bar — item counts, selection size, free space, running jobs
└── Overlays — context menu, dialogs, conflict prompt, command palette (Ctrl+Shift+P), toasts
```

Every sidebar entry and tool opens in the active pane's current tab (Ctrl+click or middle-click opens a new tab). Every tab has a purpose, a title, and an icon in the strip.

## 3. Screens

### 3.1 Main window
* **Purpose:** browse and act on files in one or two locations.
* **Layout:** sidebar (232 px, resizable) · command bar · panes · optional preview pane (320 px, resizable) · status bar.
* **Active pane** is indicated by an accent line under its navigation bar; the command bar, shortcuts and preview follow it.

### 3.2 Home
* **Purpose:** the starting point — get to where you work in one click.
* **Sections:** Quick access cards (pinned folders), Drives (capacity bars, free space, file system), Recent files and folders (with "clear"), Workspaces (open/delete), and shortcut tips.
* **Actions:** click to open, right-click a pinned card to unpin, "Analyse" on a drive opens Storage for it.

### 3.3 Folder view (file browsing)
* **Details:** sortable, resizable columns — Name, Date modified, Type, Size (folders show "—" until calculated), with Date created optional. Hidden and cut items are dimmed.
* **List:** compact single-column list for very large folders.
* **Grid:** tiles with thumbnails for images, videos and documents (system thumbnails), category icons otherwise.
* **Selection:** click, Ctrl+click, Shift+click, Ctrl+A, keyboard arrows with Shift; a rubber-band is not provided in this release (see limitations).
* **Inline rename:** F2 or slow double-click; the name is selected without its extension; Enter commits, Esc cancels.
* **Empty, loading and error states** each have a dedicated message (e.g. "Access denied — this folder requires administrator rights", with "Retry").
* **Filter box:** narrows the listing as you type (substring, case-insensitive) without searching subfolders.

### 3.4 Tabs and split panes
* Tab strip per pane: click to activate, middle-click or × to close, **+** for a new tab (opens Home), Ctrl+T / Ctrl+W / Ctrl+Tab / Ctrl+Shift+Tab, Ctrl+1…9.
* Dragging files onto a tab drops them into that tab's folder.
* Split view: Ctrl+\ toggles; F6 switches panes; "Copy to other pane" (F5) and "Move to other pane" (Shift+F5).

### 3.5 Search
* **Query bar** with scope (current folder and subfolders, or indexed locations) and live result count.
* **Filter chips:** Type · Size · Modified · Contains text (with case and regex toggles) · Include hidden.
* **Results:** details layout with Name, Folder, Size, Modified and a match snippet for content hits; results stream in; double-click opens, "Open containing folder" in the context menu.
* **States:** idle hint (with syntax examples), searching (spinner + Stop), finished (count + time), no results.

### 3.6 Storage
* **Header:** root path, total size, item counts, drive capacity bar, Rescan.
* **Treemap:** squarified, colour by category; hover shows name and size; click a folder tile to drill in; breadcrumb to go back up.
* **Side panel tabs:** Largest folders · Largest files · By type (bars with share).
* **Actions:** open, reveal in a folder tab, delete (via the normal safe delete).

### 3.7 Duplicates
* **Header:** folder to scan, Scan/Stop, progress (files hashed, bytes read).
* **Groups:** each group shows file size, count and wasted space; files listed with folder and date; checkboxes to mark copies. "Mark all but newest/oldest" helpers. "Move marked to Recycle Bin" uses the normal job queue (undoable).

### 3.8 Preview pane
* **Image:** fitted, with dimensions and format.
* **Text/code:** line numbers, syntax colouring for common languages, encoding and line count; files over the preview limit show the first part with a notice.
* **PDF:** page rendering with previous/next page.
* **Media/documents:** system thumbnail plus metadata (duration, resolution, artist, album, pages, author).
* **Folder:** item count and a "Calculate size" button. **Multiple selection:** count and total size.

### 3.9 Settings
Sections in a left rail: **Appearance** (theme, accent, density, file icons, toolbar labels), **Behaviour** (show hidden files, show extensions, confirm before Recycle Bin delete, default conflict policy, restore last session, default view), **Keyboard** (every command with its shortcut; click to record a new chord, conflict warning, reset), **Search** (indexed folders, rebuild index, worker threads, content-search size limit), **Terminal** (Windows Terminal, PowerShell, Command Prompt, custom command), **Previews** (enable, text preview limit), **About** (version, data folder, licences).

### 3.10 Operations drawer
* **Queue:** each job with title ("Copying 1,204 items to D:\Backup"), current file, progress bar, speed, time left, Pause/Resume and Cancel; failed items expandable with Retry.
* **History:** time, summary and **Undo** (only for reversible entries; others show "Cannot be undone" with the reason).

### 3.11 Dialogs and overlays
* **Confirm:** title, plain-language consequence, danger styling for permanent deletion.
* **Conflict prompt:** source vs existing file (size, modified), Skip / Keep both / Replace (old file → Recycle Bin), "Do this for all remaining conflicts".
* **New folder / New file:** name field with validation (invalid characters, reserved names, existing names).
* **Batch rename:** find/replace, regex, case, template with tokens, live preview table with conflicts highlighted.
* **Properties:** general (location, size, contents, dates, attributes with Read-only/Hidden toggles), Security (owner and permission entries, read-only view), and "Open Windows Properties" for advanced editing.
* **Command palette:** fuzzy list of commands and places with shortcuts.
* **Toasts:** short confirmations with an Undo action where applicable.

## 4. Interaction rules
1. Every visible control works; disabled controls explain why in a tooltip-style status line.
2. Destructive actions are never one accidental key press away from permanent loss: Delete → Recycle Bin (confirm optional), Shift+Delete → confirmation stating that it cannot be undone.
3. Keyboard first: every command has an ID, appears in the command palette, and can have a shortcut.
4. Feedback within 100 ms: loading states for anything slower.
5. Accessibility: every interactive element has an accessible role and label; focus is visible; colour is never the only signal (status also uses icons and text); text contrast ≥ 4.5:1 in both themes.

## 5. Default keyboard shortcuts

| Command | Shortcut | Command | Shortcut |
| --- | --- | --- | --- |
| Back / Forward | Alt+Left / Alt+Right | Up one level | Alt+Up, Backspace |
| Refresh | F5* / Ctrl+R | Address bar | Ctrl+L, Alt+D |
| New tab / Close tab | Ctrl+T / Ctrl+W | Next / previous tab | Ctrl+Tab / Ctrl+Shift+Tab |
| Toggle split | Ctrl+\ | Switch pane | F6 |
| Copy / Cut / Paste | Ctrl+C / Ctrl+X / Ctrl+V | Copy / Move to other pane | F5 (split) / Shift+F5 |
| Rename | F2 | Batch rename | Ctrl+Shift+R |
| Delete (Recycle Bin) | Delete | Delete permanently | Shift+Delete |
| New folder | Ctrl+Shift+N | New file | Ctrl+Alt+N |
| Select all / invert | Ctrl+A / Ctrl+Shift+I | Properties | Alt+Enter |
| Search | Ctrl+F | Filter current folder | Ctrl+Shift+F |
| Preview pane | Alt+P | Sidebar | Ctrl+B |
| Command palette | Ctrl+Shift+P | Open terminal here | Ctrl+` |
| Undo | Ctrl+Z | Operations drawer | Ctrl+Shift+O |
| Copy path | Ctrl+Shift+C | Settings | Ctrl+, |

\* F5 refreshes when not in split view; in split view it copies to the other pane (Total Commander convention). Ctrl+R always refreshes.
