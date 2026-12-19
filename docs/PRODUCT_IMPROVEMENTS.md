# Cairn — Product Improvement Plan

*Phase 1 deliverable. Each improvement is traced to a weakness documented in [RESEARCH.md](RESEARCH.md). Improvements are ranked: **P0** is required for a credible first release, **P1** is a significant differentiator, **P2** is valuable but can follow later.*

Features are included only when they solve a real, recurring problem. Status markers are kept up to date in [DEVELOPMENT_PROGRESS.md](../DEVELOPMENT_PROGRESS.md).

---

## I-1 Never-blocking browsing (P0)
* **Problem.** Explorer freezes on slow drives, large folders and slow shell extensions.
* **Solution.** Every filesystem read runs on a background worker. The UI shows the folder immediately with a loading state, streams entries in batches, and stays interactive (you can navigate away mid-load). No third-party shell extensions are loaded in-process for listing.
* **Benefit.** The window never shows "Not responding"; slow network shares cannot freeze the app.
* **Technical implementation.** A `DirLoader` thread receives `(request_id, path)` messages, enumerates with `std::fs::read_dir` (which uses `FindFirstFileExW` with large fetch), and posts batches of entries back to the UI thread through `slint::invoke_from_event_loop`. Stale results whose `request_id` no longer matches the pane's current request are discarded.
* **Performance.** Entries are stored once in a Rust `Vec`; the Slint list model formats a row only when it is on screen (virtualised `ListView`). Size and date strings are produced lazily.
* **Testing.** Unit tests for the loader against a temporary folder of 10 000 empty files; manual test on a disconnected network path (must show an error state, not hang).

## I-2 Tabs per pane, dual-pane mode and workspaces (P0)
* **Problem.** Explorer tabs are basic, there is no split view and no way to save a set of tabs.
* **Solution.** Each of the two panes has its own tab strip. Split view toggles with **Ctrl+\\**. **F6** (or a click) switches the active pane. **Copy/Move to other pane** commands make dual-pane work keyboard-fast. Named *workspaces* save both panes' tabs, and the last session is restored on start.
* **Benefit.** Moving files between two places takes one keystroke; project-specific layouts open in one click.
* **Technical implementation.** `PaneState { tabs: Vec<TabState>, active }`; `TabState` holds kind (Folder, Home, Search, Storage, Duplicates, Settings), a navigation history and view settings. Workspaces serialise to a simple line-based format stored in SQLite.
* **Performance.** Inactive tabs keep only their path and history; their listings are dropped and reloaded on activation, so memory does not grow with open tabs.
* **Testing.** Unit tests for history (back/forward/branching) and workspace serialisation round-trip.

## I-3 Developer-friendly address bar and path tools (P0)
* **Problem.** Explorer's address bar rejects common developer path formats, and "Copy as path" offers a single quoted format.
* **Solution.** The address bar accepts `C:\x`, `C:/x`, `"C:\x"`, `%USERPROFILE%\x`, `~\x`, `file:///C:/x`, `/c/x` (Git Bash/MSYS) and `/mnt/c/x` (WSL), and offers folder completion as you type. **Copy path as…** offers Windows, quoted, POSIX, WSL, `file://` URI and escaped string forms. Breadcrumbs remain clickable.
* **Benefit.** Paste any path from a terminal, log or editor and go there.
* **Technical implementation.** `paths::normalize_input()` is a pure function with exhaustive unit tests; `paths::format_as()` produces each copy format.
* **Performance.** Pure string work; completion reads only the parent folder, on a background thread, debounced.
* **Testing.** Table-driven unit tests for every accepted format and for malformed input.

## I-4 Transparent operation queue with skip-and-report (P0)
* **Problem.** Explorer runs operations as competing dialogs and stops entirely on the first error.
* **Solution.** All copies, moves and deletions go through a visible **Operations** queue: one job runs at a time (others wait their turn, so large transfers don't compete for the same disk), each shows bytes, items, speed and time remaining, and each can be **paused, resumed or cancelled**. Unreadable or locked files are skipped, recorded, and listed when the job ends, with a **Retry failed** action.
* **Benefit.** Large transfers are predictable and never die silently halfway through.
* **Technical implementation.** A `JobEngine` worker thread owns a queue of `Job`s. Copying uses `CopyFileExW` with a progress routine (preserves attributes, timestamps and alternate data streams; long-path aware via `\\?\` prefixes). Pause blocks inside the progress routine on a condition variable; cancel returns `PROGRESS_CANCEL`, and the partial target is removed. Same-volume moves use `MoveFileExW` (instant rename); cross-volume moves copy, then delete the source only after the copy succeeded.
* **Performance.** Pre-scan counts bytes and items in the background so progress is accurate; progress messages to the UI are throttled to ~10 per second.
* **Testing.** Integration tests copy and move small sample trees in a temporary folder, cancel mid-way, and inject failures (read-only targets, locked files).

## I-5 Safe conflict handling: nothing is silently overwritten (P0)
* **Problem.** Explorer's "Replace" permanently destroys the existing file.
* **Solution.** Conflicts produce a clear prompt showing both files' size and modification time, with **Skip**, **Keep both** (auto-numbered "name (2).ext"), **Replace** and **Apply to all**. When Replace is chosen, the old file is sent to the **Recycle Bin** first — so a replace is always recoverable. The default policy can be set to "Always ask", "Keep both" or "Skip".
* **Benefit.** Accidental overwrites become recoverable.
* **Technical implementation.** Before each item the engine checks the target; on conflict it pauses the job and posts a `ConflictPrompt` to the UI, waiting on a reply channel. Replace = recycle old target (`SHFileOperationW` with `FOF_ALLOWUNDO`), then copy.
* **Performance.** One extra metadata call per item.
* **Testing.** Integration tests for each policy; test that a replaced file is found in the Recycle Bin.

## I-6 Honest, visible undo history (P0)
* **Problem.** Explorer's undo is invisible, shallow and easy to trigger accidentally.
* **Solution.** An **Operation history** lists every completed change with an **Undo** button *only* where the change is genuinely reversible: rename, batch rename, move, copy (removes the copies to the Recycle Bin), new folder/file, and Recycle Bin deletion (restored from the Recycle Bin). Permanent deletion is labelled **cannot be undone**. Ctrl+Z undoes the latest reversible entry and says exactly what it undid.
* **Benefit.** Mistakes are cheap to reverse and users know what can and cannot be reversed.
* **Technical implementation.** Each finished job stores a list of `(from, to)` effects. Undo validates that the current state still matches (the moved file is still where we put it, no new file occupies the original path) before acting, and refuses with a clear reason otherwise. Recycle Bin restore reads the `$I` metadata files in the volume's `$Recycle.Bin\<SID>` folder to find the matching `$R` data file and moves it back.
* **Performance.** History is kept in memory and persisted (last 200 entries) in SQLite.
* **Testing.** Unit tests for each undo type, including refusal when the state changed.

## I-7 Explicit drag-and-drop (P1)
* **Problem.** Explorer silently chooses between move and copy depending on drives.
* **Solution.** While dragging, Cairn shows a label at the drop target: "Move to *Projects*" or "Copy to *D:\\Backup*". **Ctrl** forces copy, **Shift** forces move. Dropping files from Explorer or the desktop into Cairn copies them in.
* **Benefit.** No accidental moves into the wrong folder.
* **Technical implementation.** In-app drag is tracked in Slint (pointer position in window coordinates; drop targets hit-test themselves against their absolute geometry). External drops come from the winit `DroppedFile` events.
* **Testing.** Manual test matrix: same drive, different drive, modifier keys, drop on folder row, drop on pane background, drop on sidebar item.

## I-8 Instant filename search with visible filters (P0)
* **Problem.** Explorer's unindexed search is slow; its filters are hidden behind query syntax.
* **Solution.** Search results stream in as they are found and can be acted on immediately. Filters are visible chips: **type** (folders, images, video, audio, documents, code, archives), **size** (>1 MB, >100 MB, >1 GB, custom), **date modified** (today, 7 days, 30 days, this year, custom), **content contains** and **regex**. Typed shortcuts such as `ext:rs`, `size:>10mb`, `modified:<7d` are also understood and shown as chips. Results show name, folder, size, modified date and why they matched.
* **Benefit.** Find files faster than Explorer without learning a syntax.
* **Technical implementation.** A parallel walker (bounded worker threads) streams matches in batches. An optional **index** (user-chosen folders) stores path, name, size and modification time in SQLite so name queries over indexed folders return immediately; the index is rebuilt only when the user asks (never continuously in the background).
* **Performance.** Walk threads are capped (2 by default), results are throttled to the UI in batches, the search can be cancelled instantly, and system folders such as `$Recycle.Bin` and `System Volume Information` are skipped.
* **Testing.** Unit tests for the query parser and filters; integration tests on a generated sample tree.

## I-9 Content search for text and source files (P1)
* **Problem.** Content search in Explorer depends on indexing configuration and often skips source code.
* **Solution.** "Content contains" searches text-like files (source code, Markdown, JSON, logs, CSV, XML, config files), plus the text of `.docx` documents, with optional case-sensitivity and regex, and shows the first matching line as a snippet.
* **Technical implementation.** Files are read in 64 KB chunks with overlap; binary files are detected (NUL bytes in the first block) and skipped; a size limit (default 20 MB) is configurable.
* **Performance.** Content search only runs on files that already pass name/type/size/date filters.
* **Testing.** Unit tests for chunk-boundary matches, binary detection and snippet extraction.

## I-10 Storage intelligence (P0)
* **Problem.** Explorer never shows folder sizes and has no space analysis.
* **Solution.** A **Storage** view for any folder or drive: an interactive **treemap** (click to drill in), a sorted list of the largest folders and files, a breakdown by file type, and drive capacity. A **Calculate size** action fills the size column for folders in the current listing. A **Duplicates** view finds identical files.
* **Benefit.** Users can see what is using their disk and reclaim space without extra tools.
* **Technical implementation.** A scanner builds an in-memory size tree on a background thread with progress and cancellation; a squarified treemap layout is computed in Rust and drawn by Slint as rectangles. Duplicates: group by size → hash the first and last 16 KB → full XXH3-128 hash for remaining candidates.
* **Performance.** Hashing reads only files that share a size with another file; the scan can be limited to a chosen folder; results are cached per session.
* **Testing.** Unit tests for the treemap layout (areas proportional, no overlaps) and duplicate grouping on a generated tree.

## I-11 Useful previews without extra installs (P0)
* **Problem.** Explorer's preview pane shows nothing for many developer formats and lacks metadata.
* **Solution.** A preview pane (**Alt+P**) for: images (decoded and downscaled), text and source code with line numbers and lightweight syntax highlighting, Markdown as text, PDF pages (rendered by Windows' built-in PDF engine, page by page), video/Office/other files via the system thumbnail, audio/video metadata (duration, dimensions, bit rate, artist, album), folder summaries, and file details.
* **Technical implementation.** Text previews read at most the first 256 KB; images are decoded on a worker and resized to the pane size; PDFs use `Windows.Data.Pdf`; thumbnails use `IShellItemImageFactory`; metadata uses the Windows Property System (`IPropertyStore`).
* **Performance.** Preview work is cancelled when the selection changes; only one preview is in flight.
* **Testing.** Sample files of each format in `samples/`; unit tests for encoding detection and the highlighter.

## I-12 Batch rename with live preview (P1)
* **Problem.** Explorer can only add "(1)", "(2)" to a multi-selection.
* **Solution.** A rename dialog with find/replace (plain or regex), case transforms, a template with tokens (`{name}`, `{ext}`, `{n}`, `{n:3}`, `{date}`, `{parent}`), a live before/after preview, and conflict highlighting. The rename is applied as a single undoable operation.
* **Technical implementation.** Pure function `plan_batch_rename()` returns a plan or conflicts; execution renames in two phases (to temporary names, then to final names) so swaps such as `a↔b` work.
* **Testing.** Unit tests for templates, regex, conflicts and swap cases.

## I-13 Customisable shortcuts, toolbar and themes (P1)
* **Problem.** Explorer's shortcuts are fixed, its toolbar is fixed and its theme follows the system only.
* **Solution.** Every command has an ID; shortcuts are remappable in Settings, with conflict detection. Toolbar buttons can be shown or hidden. Light, Dark and System themes, three accent colours and compact/comfortable density.
* **Technical implementation.** A `Command` enum and a shortcut map persisted in SQLite; the root key handler converts key events to a chord string and looks it up.
* **Testing.** Unit tests for chord parsing/formatting and conflict detection.

## I-14 Command palette (P1)
* **Problem.** Power features are hard to discover.
* **Solution.** **Ctrl+Shift+P** opens a palette listing every command with its shortcut, plus recent and bookmarked folders, filtered as you type.
* **Technical implementation.** Fuzzy subsequence matching over the command registry and bookmarks.
* **Testing.** Unit tests for the matcher's ranking.

## I-15 Terminal and command runner (P1)
* **Problem.** Developers constantly need a shell in the current folder.
* **Solution.** **Open terminal here** (Ctrl+`) launches the user's choice of Windows Terminal, PowerShell, Command Prompt or a custom command in the current folder. A **Run command** panel runs a one-off command in the current folder and streams its output, with cancel.
* **Limitation.** The runner is not an interactive terminal emulator (no TTY input); it is for commands such as `git status` or `cargo build`.
* **Testing.** Manual test with each terminal; unit test for argument building.

## I-16 Windows clipboard and shell interoperability (P0)
* **Problem.** A file manager that cannot exchange files with Explorer and other apps is a dead end.
* **Solution.** Copy/cut put files on the Windows clipboard in the standard format (so pasting into Explorer, Outlook or Teams works) and paste accepts files copied from Explorer. **Open with…**, **Windows Properties**, and the native **More options** context menu are available.
* **Technical implementation.** `CF_HDROP` + `Preferred DropEffect` via the Win32 clipboard APIs; `ShellExecuteExW` for open, "openas" and "properties"; `IContextMenu` for the native menu.
* **Testing.** Manual round-trip with Explorer (copy in Cairn, paste in Explorer and back).

## Deferred (documented, not in the first release)
* **NTFS MFT / USN journal indexing** for whole-disk instant search — requires elevation or a service.
* **Embedded interactive terminal** — needs a ConPTY host, VT parser and renderer.
* **Cloud provider status overlays** (OneDrive sync state) — requires hosting third-party overlay handlers.
* **Archive browsing** (ZIP as a folder) — useful, but lower priority than core safety and speed.
