# Parity checklist: Muse 1.6.0 to the Rust app

Everything Muse 1.6.0 does, from its source. An item is ticked only when the Rust app does it on a
Mac and the check named at the end of the line has passed. `[~]` means the core does it and that check
passed, but the app's window doesn't use it yet. Section 17 has what's different on Windows.

**Checks**

- **T**: automated test.
- **C**: old and new code run on the same copy of a library, results compared (`parity/*.mjs`).
- **S**: screenshot beside 1.6.0 at the same window size and content.
- **H**: done by hand in the running app.

`node package/mac.mjs --preview` makes a Muse Preview to try things by hand in, and
`node package/preview-library.mjs` gives it a copy of the real library.

Wording, sizes and colours aren't repeated here where a component is named: copy them from that file.
Paths are relative to `src/`; `R/` is `renderer/components/`.

## 1. App, window and menus (`main/index.ts`)

- [x] **APP-01** Opens at 1400 × 900, minimum 900 × 600, standard title bar. S
- [x] **APP-02** Closing the window keeps Muse running; clicking the Dock icon opens it again. Quitting stops the AI engine. H (`about` closes the window and opens it again as the Dock does; `package/check.mjs` quits with the real engine running.)
- [x] **APP-03** `MUSE_USER_DATA_DIR` moves everything Muse stores, for development copies. T
- [x] **APP-04** Always dark. Only system-drawn controls (checkboxes, pop-up menus, number fields) follow the light/dark setting, live (`getTheme`, `onThemeChange`). S Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-05** Muse menu: About, Settings… ⌘, · Services · Hide, Hide Others, Show All · Quit. H (`about`: same items, order and shortcuts.) Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-06** File menu: Import Files or Folders… ⌘O · Export Library… · Import Library… · Install Browser Extension… · Update AI Model… · Check for Updates… Each opens its dialog in the window (`onMenuEvent`). H (`about`: same items, order and shortcuts.) Export and Import Library tried in Muse Preview. Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-07** Edit menu: Undo, Redo, Cut, Copy, Paste, Paste and Match Style, Delete, Select All, Substitutions, Speech; they work in every text field. H (`about`: same items, order and shortcuts.) Start Speaking tried in Muse Preview. Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-08** View menu: Actual Size ⌘0, Zoom In ⌘+, Zoom Out ⌘− scale the whole interface, half a step at a time and ten either way (`carried` does this); Toggle Full Screen. (Reload and Developer Tools are dropped on purpose.) H Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-09** Window menu: Minimize, Zoom, Bring All to Front. H (`about`: same items, order and shortcuts.) Tried by hand in Muse Preview, 31 December 2026.
- [x] **APP-10** Thin 6 px scrollbars in the same greys; hidden where 1.6.0 hides them. S
- [x] **APP-11** Interface choices saved by 1.6.0 carry over on first launch: thumbnail height, sidebar width, Boards and Tags collapsed, and the View menu's zoom, which it kept in `Preferences`. T
- [x] **APP-12** New in 2.0: `library.db` is backed up before 2.0 first opens it. T
- [x] **APP-13** Misspelled words get red dots once they're finished, until the field is left (`spelling`). S
- [x] **APP-14** Words set in System Settings › Keyboard › Text Replacements are offered under what's typed, and taken by going on. H (tried in Muse Preview, 31 December 2026)
- [x] **APP-15** What's behind a dialog is blurred, by our copy of GPUI's Mac renderer (`vendor/`). Not blurred: a playing video, what's under the length on a video's card, and the sync and help cards, which hide all but 5% of it. S 
- [x] **APP-16** Tab and ⇧Tab go through every button, field, slider and pop-up in the order they are on the page, with a 2 px ring, `rgb(153, 200, 255)`, once the keys are used; Space and Enter press them, Space, ↑ and ↓ open pop-ups, and what Tab comes to is scrolled into view. A browser gives 1.6.0 this for nothing. The scenes from `tabbing` to `pressing` go through both apps; ⇧Tab only in the main window, and pop-ups only up to the computer's own menu. Still to do on Windows: the half of the ring that's outside (`shadow_fragment` in our copy of GPUI's Mac renderer). S

## 2. Library and database (`main/database/`)

- [x] **DB-01** Opens a 1.6.0 library in place: WAL, foreign keys, 5 s busy timeout, sqlite-vec. A library 2.0 has written opens in 1.6.0. T C
- [x] **DB-02** A new library has the same tables, indexes, triggers and virtual tables as one made by 1.6.0, unused ones included (`smart_folders`, `ai_queue`, `images_fts`). C
- [x] **DB-03** Libraries from older versions get the same added columns, embedding-table size check and orphaned-embedding sweep. T
- [x] **DB-04** `getFolders`, `createFolder`, `updateFolder`, `deleteFolder`: order, defaults, and what happens to a deleted board's images and sub-boards. C
- [x] **DB-05** `queryImages`: All, Untagged, board, tag and Trash filters, order, limit and offset (limit ≤ 0 means all), totals. C
- [x] **DB-06** `getImage`, `updateImage`, `trashImage`, `restoreImage`, `restoreAllTrashed`, `deleteImage`, `emptyTrash`, `getImageCounts`. Deleting removes the embedding too and leaves the files. C
- [x] **DB-07** `getTags`, `createTag`, `deleteTag`, `addTagToImage`, `removeTagFromImage`, `getTagsForImage`: counts, order, case handling. C
- [x] **DB-08** `getColorsForImage` in stored order. C
- [x] **DB-09** `getSimilarityPrefs`, `setSimilarityPrefs`: tiers, limits 4–48, default 14, older saved formats, partial saves. T
- [x] **DB-10** `getPreferences`, `setPreferences`: `preferences.json` with the same defaults, repair of bad values, and write-then-rename. T

## 3. Import (`main/importer.ts`, `import-scan.ts`, `image-formats.ts`, `video.ts`)

- [x] **IMP-01** Stills: jpg, jpeg, png, gif, webp, svg, tiff, tif, bmp. Video: mp4, mov, m4v. Same MIME table. T
- [x] **IMP-02** Files are stored under their SHA-256, hashed and copied without loading them whole. Same names and rows as 1.6.0. C
- [x] **IMP-03** A duplicate is skipped; one in the Trash is restored, and moved to the board it was dropped on. T
- [x] **IMP-04** Thumbnails: 400 px WebP, same crop, quality and rotation. An image that can't be thumbnailed (SVG) still imports. C
- [x] **IMP-05** Folders and zips are walked and mirrored as boards, reusing boards with the same name whatever the case; empty new boards are removed. T C
- [x] **IMP-06** Zips: nested zips, a single wrapping folder skipped, dotfiles and `__MACOSX` skipped, links skipped, 24 levels at most, no entry can escape the temporary folder. T
- [x] **IMP-07** A dropped `.muse` goes to the library-import dialog, not the image importer (`onLibraryImportDropped`). T
- [x] **IMP-08** `importUrl`: http(s) and data: addresses; type from the response, then the name; same error texts. Known gap kept: an AVIF address gives "Unrecognized image type". T
- [x] **IMP-09** `importBuffer`: pasted image bytes and captures. T
- [x] **IMP-10** Video posters: middle frame, first frame if that fails; rotated size; duration read from ffmpeg; 60 s limit; readable ffmpeg errors. C
- [x] **IMP-11** A video that can't be decoded isn't imported and leaves no files behind. T
- [x] **IMP-12** ffmpeg's executable permission is repaired once per session. T (`package/check.mjs`)
- [x] **IMP-13** `onImportProgress`: scan, import and done stages with the counts and wording of `shared/import-status.ts`. T
- [x] **IMP-14** File dates are kept; width, height, size and type recorded as before. C

## 4. Colours and hashes (`main/color-extractor.ts`, `ai/phash.ts`)

- [x] **COL-01** Palettes: same colours, percentages and order. C
- [x] **COL-02** Colour index: chromatic flag, both hue bins, strengths, degrees. C
- [x] **COL-03** 64-bit perceptual hash, stored in the same byte order. C
- [x] **COL-04** 5 s after launch, missing palettes are filled in without slowing the window. T

## 5. AI (`main/ai/`, `main/ipc-handlers.ts`)

- [x] **AI-01** `ensureOllamaServer`: uses a running server, else starts the bundled one on 127.0.0.1:11434 with models in `ollama-models`. Overlapping calls share one start; 60 s limit; a stuck server is replaced; stopped on quit. T H (`package/check.mjs`, with the real engine and models)
- [x] **AI-02** Each start failure gives its reason and message (`shared/ollama-status.ts`); lost executable permissions are repaired. T
- [x] **AI-03** `isOllamaServerRunning`, `isModelReady`, `pullModel`, `onPullProgress`. T
- [x] **AI-04** Stills: thumbnail at 1024 px, same prompt and options, same reading of the reply including its fallbacks. C
- [x] **AI-05** Video: six frames in a 3 × 2 sheet, 1536 px, same prompt. C (`package/check.mjs` describes a video with the real model)
- [x] **AI-06** Tags and descriptions are written the same way; a refresh never touches tags added by hand or edited titles. T
- [x] **AI-07** Embeddings: same composed text, `search_document: ` and `search_query: ` prefixes, unit length, 768 values. `embeddingsHasForImage`. C
- [x] **AI-08** Queue: one worker, user and background lanes, user first; no duplicates; background work asked for by hand moves up; counts grow while running and reset when empty. T
- [x] **AI-09** `onAutotagProgress`, `onEmbeddingProgress`: same events, order and wording. T
- [x] **AI-10** `reanalyzeImages`, `reanalyzeAll`, `getAnalyzableCount`. T
- [x] **AI-11** 8 s after launch, old search indexes are upgraded; an interrupted upgrade resumes next launch. T
- [x] **AI-12** 10 s after the engine is ready, captions from older versions are redone, except items received by sync. T
- [x] **AI-13** "Describe and tag new imports" off: imports skip the AI. T
- [x] **AI-14** Everything except AI features works with the engine missing or stopped. T H

## 6. Search, similar images and moodboards (`main/ai/natural-search.ts`, `prompt-color.ts`)

- [x] **SEA-01** `searchByText`: same results, order and distances; trashed items never use up a place. C
- [x] **SEA-02** `getSimilarImages`: same order and percentages for all four lenses. C
- [x] **SEA-03** Colors refine: same set and order, including the palette fill-in for the open image. C
- [x] **SEA-04** Fallback ranking when the vector search returns nothing, and for images with no embedding. C (`unindexed`, `none-indexed`)
- [x] **SEA-05** `searchForMoodboard`: brief parsing, example captions, themes taking turns, exclusions, colour words, near-duplicate removal and board selection. Compared with the same recorded AI replies on both sides. C
- [x] **SEA-06** High accuracy: at most 20 visual checks, a failed check keeps the image, replacements checked too. C (`accurate`)
- [x] **SEA-07** `onMoodboardProgress`: analyzing, scanning, verifying n/total. T (`accurate`)

## 7. Export, import and drag-out (`main/library-export.ts`, `library-import.ts`, `drag-out.ts`)

- [x] **LIB-01** `chooseSaveLibraryBundle`, `exportLibrary`, `onLibraryExportProgress`: "Muse Library <date>.muse", same contents; 1.6.0 can import it. C
- [x] **LIB-02** `chooseOpenLibraryBundle`, `inspectImportLibrary`: counts, duplicates, both thumbnails; "not a Muse export" error. C
- [x] **LIB-03** `applyImportLibrary`, `onLibraryImportProgress`: keep or replace; boards, tags, colours, embeddings; older bundles; nothing changes if a file copy fails. C T
- [x] **LIB-04** `cancelImportLibrary`; leftover temporary folders removed after an hour. T
- [x] **LIB-05** `startDrag`: drags copies, never the library's own files, named as shown in Muse with the stored type's extension, "photo 2.jpg" for clashes, original dates; 128 pt picture. T H Tried by hand in Muse Preview, 31 December 2026.
- [x] **LIB-06** Copies are cleared at launch and after an hour; dropping them back on Muse imports nothing. T
- [x] **LIB-07** `copyImageToClipboard`: the original at full size, pasted into other apps. For a video nothing is copied and no message shows. T H Tried by hand in Muse Preview, 31 December 2026.

## 8. Trash, updates and browser extension

- [x] **SVC-01** Automatic emptying after 7, 30 or 90 days: 15 s after launch, then every 6 hours. T
- [x] **SVC-02** `checkForUpdate`: version comparison, `.pkg` choice, no release means up to date; the result is remembered. T
- [x] **SVC-03** 12 s after launch when switched on, packaged app only (`onUpdateAvailable`). T (`package/check.mjs`)
- [ ] **SVC-04** `downloadUpdate`, `onUpdateProgress`, `installUpdate`: password prompt, cancel, relaunch. H
- [x] **SVC-05** Capture server on 127.0.0.1:47821: only the extension's ID and loopback hosts, 512 MB limit, same answers and errors; never fetches an address. T
- [x] **SVC-06** Captures: type from the response, unsupported stills become PNG, chosen board, banner and grid refresh. T
- [x] **SVC-07** The extension folder is copied beside the library at every launch. T (`package/check.mjs`)
- [x] **SVC-08** `installBrowserExtension`: browser choice, dialog text, path on the clipboard, opens the Extensions page. H Tried by hand in Muse Preview, 31 December 2026.
- [x] **SVC-09** `getExtensionStatus`; the server starts and stops with its switch. T
- [x] **SVC-10** The extension in Chrome captures an image and a video into the Rust app. H The extension works with Muse Preview: a picture came through on 31 December 2026. Tried by hand in the real 2.0.0, 31 December 2026.

## 9. Sync (`main/sync/`)

- [x] **SYN-01** Change log, triggers, version clock, first-time backfill and device identity match. C
- [x] **SYN-02** Request signing, replay and clock checks, sealed replies and file streams match byte for byte in both directions. T
- [x] **SYN-03** Pairing: six-digit code, Allow, Codes Match, refusal, two-minute expiry, busy and failure messages. `pairWith`, `confirmPair`, `cancelPair`, `respondToPair`. T
- [x] **SYN-04** Found through Bonjour `_muse-sync._tcp` with the same details, so 1.6.0 and 2.0 see each other. `parity/sync.mjs bonjour` does this on one Mac, through 1.6.0's own Bonjour code. H Seen in the real 2.0.0 on 31 December 2026: it found and connected to the other Mac, and took its changes.
- [x] **SYN-05** Pull, files first, 50 rows a page, three downloads at once, damaged files refused. T
- [x] **SYN-06** Conflicts, ties, duplicates merged, deletions, boards that would contain themselves. T
- [~] **SYN-07** Nudges, the 60 s check, waking, network changes, quiet retries at 5, 15 and 30 s. T (`parity/sync.mjs peers` for the retries and the 60 s check; `parity/pairing.mjs` for waking, and for one that goes without a word and comes back. A network change does the same as waking, but is still to be seen.)
- [x] **SYN-08** `getSyncState`, `onSyncState`, `onSyncSummary`: countdown and toast totals. T
- [x] **SYN-09** `setSyncEnabled`, `setSyncName`, `syncNow`, `leaveSync`; `sync.json` in the same format. T
- [x] **SYN-10** A Mac paired under 1.6.0 stays paired: the key sealed by Electron's safeStorage is readable. A unit test opens one Electron sealed, with its stand-in for the keychain. H Seen in the real 2.0.0 on 31 December 2026: still paired after the upgrade, with the real keychain item, and macOS asked nothing.
- [x] **SYN-11** The grid refreshes at most every 3 s during a sync and once at the end. T
- [x] **SYN-12** `verify-sync` passes with Rust on both sides, and with 1.6.0 on one side. T
- [ ] **SYN-13** A pairing request bounces the Dock icon until Muse is opened. H

## 10. Main window (`renderer/App.tsx`, `R/layout/AppShell.tsx`)

- [x] **WIN-01** Sidebar, grid and details layout. S
- [x] **WIN-02** Drop overlay: appears for files and browser drags, never for Muse's own; goes 180 ms after the drag stops, and on Esc, drop or losing focus. S H Tried by hand in Muse Preview, 31 December 2026.
- [x] **WIN-03** Dropping files, folders, zips and browser images imports into the open board (`setCurrentFolder`, `importFiles`, `getPathForFile`). H Tried by hand in the real 2.0.0, 31 December 2026.
- [x] **WIN-04** ⌘V outside a text field imports an image or address, with no board. H Tried by hand in the real 2.0.0, 31 December 2026.
- [x] **WIN-05** + = − _ change thumbnail height by 24, not in a text field or the focus view. T
- [x] **WIN-06** Import banner, held 5 s after finishing. S
- [x] **WIN-07** The grid, counts, boards and tags refresh after any import (`onFilesImported`). T
- [x] **WIN-08** `openFileDialog`: files and folders, several at once, same filter. H Tried by hand in Muse Preview, 31 December 2026.

## 11. Sidebar (`R/sidebar/Sidebar.tsx`)

- [x] **SID-01** User name as the title (`getLocalUsername`), "Muse" if there isn't one; gear with tooltip; help card with shortcuts. S
- [x] **SID-02** All, Untagged and Trash with counts; selected and hover looks. S
- [x] **SID-03** Boards: nesting, arrows, indent, counts, + opens the board dialog. S
- [x] **SID-04** Tags: list, counts, selecting. S
- [x] **SID-05** Collapsing sections is remembered; rows cascade in when opened. S H (`folding`: remembered after the window closes.) Tried by hand in Muse Preview, 31 December 2026.
- [x] **SID-06** Right-click a board: Rename, Delete. Inline rename: Enter or clicking away saves, Esc cancels. H
- [x] **SID-07** Drag boards to reorder among siblings, with rows sliding over 200 ms. H Seen in the real 2.0.0 on 31 December 2026: the two boards changed places, and it was kept.
- [x] **SID-08** Drop a card on a board to move it, or the whole selection. H
- [x] **SID-09** Right-click Trash: Restore All, Empty Trash. H
- [x] **SID-10** Drag the edge to resize, 180–480, default 240, remembered. H
- [x] **SID-11** Sync icon: blue and turning, amber when failing, lingering 1.5 s, hover card with countdown, click opens Settings › Sync. S (`syncing`, `sync-icon`)

## 12. Grid (`R/grid/ContentGrid.tsx`, `ImageCard.tsx`)

- [x] **GRD-01** Rows laid out the same: height, gaps, widths, corners, hover details. S
- [x] **GRD-02** Height 96–360, default 192, slider step 4, remembered. S
- [x] **GRD-03** Video cards show the poster and length. S
- [x] **GRD-04** Click opens; ⌘-click selects; holding ⌘ shows empty circles; Esc clears. H
- [x] **GRD-05** Right-click menu for one or many: Add Tag with suggestions and create, Move to Folder, Re-analyze, Move to Trash; in the Trash, Restore and Delete permanently. S H
- [x] **GRD-06** Dragging a card out gives files; dragging a selected card takes the selection. H Tried by hand in Muse Preview, 31 December 2026.
- [x] **GRD-07** Search: Enter runs it, clearing reloads, with the same searching and no-result states. S H
- [x] **GRD-08** Headings, counts and empty states for every view. S
- [x] **GRD-09** Stays smooth at 10,000 items, better than 1.6.0's 52 fps. H (`package/scroll.mjs`, on screen at 60 Hz, 31 December 2026: 60 fps and never a late frame or a blank card, at 2,000 and 8,000 points a second. 1.6.0 gave 28–31 and 24–27 with the same library, a copy of a real one, and 54 with the plainer one it was first measured with.)
- [x] **GRD-10** Keys scroll what was last clicked in, as in a browser: ↑ ↓ 40 px, Space and Page Up/Down a page, Home, End (`scrolling`). S

## 13. Focus view and details (`R/grid/ImageFocus.tsx`, `R/detail/`)

- [x] **FOC-01** Opens from the card and closes back to it in 350 ms on the same curve. H (`playing-on` part of the way; tried in Muse Preview, 31 December 2026)
- [x] **FOC-02** Back, Esc, ← and → through the grid, stopping at the ends. H
- [x] **FOC-03** Zoom 1–5 by slider or wheel; drag pans when zoomed, drags the file out when not. H Tried by hand in Muse Preview, 31 December 2026.
- [x] **FOC-04** ⌘C copies, "Copied to clipboard" for 2 s. H Tried by hand in Muse Preview, 31 December 2026.
- [x] **FOC-05** Video: muted, playing, looping, with play, scrub, time, volume and full-screen controls. S H (full screen and sound tried in Muse Preview, 31 December 2026)
- [x] **FOC-06** Animated GIF and WebP play. H
- [x] **FOC-07** Details: colours, title, alt text, tags with 8 suggestions, facts, Trash, Restore, Delete. S H (`details`, `more-details`, `trashing`, `many-tags`)
- [x] **FOC-08** Similar strip: percentages, stacked back thumbnail, loading and empty messages, click to open. S
- [x] **FOC-09** Strip controls: lens, Colors, Max suggestions; remembered; opening them never resets the lens. S H (`strip`, `strip-kept`)
- [x] **FOC-10** A slider that has been clicked has the keyboard: = and − do nothing, and a field that was open closes (`more-details`). So has a video's button or line, whose controls stay for Tab but not for a click (`video-clicked` to `video-leaving`). S

## 14. Dialogs and toasts (`R/layout/`)

- [x] **DLG-01** AI Setup: every state in `ModelSetup.tsx`. S
- [x] **DLG-02** Update AI Model: every state in `ModelUpdateDialog.tsx`, with the time estimate (what it says for an empty library isn't compared). S
- [x] **DLG-03** Software Update: every state in `UpdateDialog.tsx`; highlights, warnings and full notes from `lib/release-notes.ts`. S T
- [x] **DLG-04** New board: AI and empty modes, limits 3–100, default 24, name taken from the prompt, every stage. S T
- [x] **DLG-05** Import Library: reading, duplicates side by side, apply to the rest, progress, done, error. S
- [x] **DLG-06** Export toast: stages, done and error for 3 s. S
- [x] **DLG-07** AI toast: messages, count, moving colour halo, pulse when work is added, gone 2.5 s after finishing. S H
- [x] **DLG-08** Sync toast: 5 s, combines syncs within 1.5 s, sits above the AI toast. S T
- [x] **DLG-09** Esc and clicking outside close each dialog exactly where they do now. H
- [x] **DLG-10** Pairing sheets on both Macs, over anything else that's open (`PairingPrompts.tsx`). S

## 15. Settings (`R/settings/`)

- [x] **SET-01** Window with six sections; opens on the last section used, or the one asked for. S
- [x] **SET-02** General: version, last check, Check for Updates, switch, release notes (`getAppInfo`, `openReleaseNotes`, `triggerMenu`). S
- [x] **SET-03** Sync: off, on, nearby, paired, sending, receiving, error, leaving. S
- [x] **SET-04** Library: place, items, size, Trash count, Show in Finder, copies, automatic emptying (`getLibraryInfo`, `showLibraryInFinder`). S
- [x] **SET-05** AI: engine and models, update, re-analyze, describe imports, similar-image defaults (`getAiStatus`). S
- [x] **SET-06** Browser extension: install, switch with status, board picker with paths. S
- [x] **SET-07** Shortcuts: three groups. S

## 16. Package

- [x] **PKG-01** `Muse-Installer-<version>-arm64.pkg`, bundle ID `com.electron.muse`, signed, notarized, stapled. H (2.0.0 accepted by Apple on 31 December 2026)
- [x] **PKG-02** Contains Ollama's whole folder, ffmpeg and the extension; the build fails if one is missing or the extension has no key. T (`package/mac.mjs`, `package/check.mjs`)
- [x] **PKG-03** Local-network permission text and Bonjour service are declared. T (`package/check.mjs`)
- [ ] **PKG-04** 1.6.0's own updater offers it, installs it and opens it with the library, settings and pairing intact. H Rehearsed on 31 December 2026 on a copy of the real library (162 pictures), without its pairing: opened twice, every row and file the same afterwards, but for 2.0's own `native_opened`, and the copy made first the same as the original. Then installed over the real 1.6.0 from the installer: every picture, tag, setting and the pairing kept. Still to be seen: 1.6.0's own updater doing it.
- [x] **PKG-05** Launch time, memory, scrolling and size measured against 1.6.0. H (`package/measure.mjs` and `package/scroll.mjs`, with the screen unlocked.) Middle of three on this Mac with a library of 162: window after 254 ms (1.6.0: 426), pictures after 403 ms (613), 188 MB of memory (403), 583 MB on disk (897), installer 194 MB (319). With 10,000, after scrolling: 566–580 MB (1.6.0: 1,021 to 1,901). Scrolling is under GRD-09.

## 17. Windows

The same code as on the Mac, but for what follows. 1.6.0 was never released for Windows, so there's
nothing to compare with.

- **G**: seen or checked on GitHub's Windows machine, in the installed app (`package/tour.ps1`) or by a
  test there. It has no graphics card, so it says nothing about speed.
- **P**: to be tried on a real PC.

- [x] **WIN-01** An installer for one person, without administrator, unsigned (Windows warns about an unknown publisher). Updating waits for Muse to quit and opens it again. Uninstalling keeps the library and settings, and removes the AI engine and models. G
- [x] **WIN-02** Dark title bar; a menu bar painted to match, with Alt, F10 and the arrows; items that can't be used are grey; it's hidden in full screen (F11). Windows' own colours with high contrast. G, but for high contrast
- [x] **WIN-03** The window fits the screen when that's smaller than 1400 × 900. G
- [x] **WIN-04** Closing the window quits, as Windows apps do. Opening Muse again brings the first one forward. G
- [x] **WIN-05** Blur beneath dialogs, and the focus ring, as on the Mac. G
- [x] **WIN-06** Pictures and videos arrive from the extension's address. G
- [ ] **WIN-07** Videos play on their cards, go on from there when opened, and loop. G; how smoothly, and with sound: P
- [x] **WIN-08** The AI engine (1.5 GB) is downloaded with the models, checked against its published checksum, and goes on from where it stopped. It stops with Muse, even if Muse is stopped by force. G, but for by force
- [ ] **WIN-09** Describing, tagging and searching with the models, on the graphics card. P
- [ ] **WIN-10** Dragging files in from Explorer, and out to other apps. P
- [ ] **WIN-11** Pairing and syncing with a Mac, both ways. The key is kept with Windows' own encryption for this person. P; the protocol is checked on the Mac (`parity/sync.mjs`)
- [ ] **WIN-12** Choosing files and folders, exporting and importing a library, Show in Explorer, copying a picture. P
- [ ] **WIN-13** Installing the extension from Muse opens the browser's extensions page. P
- [ ] **WIN-14** More than one screen, and screens at 125%, 150% and 200%. P
- [ ] **WIN-15** Check for Updates… says "Up to date". G Downloading and installing one, checked against GitHub's checksum: P, once there's a later version

## Better than 1.6.0 on purpose

- Names in zips macOS makes. They're UTF-8 without saying so, and 1.6.0 reads them as DOS text: a folder
  called "Café" becomes a board called "Caf├⌐". `parity/import.mjs` checks the Rust app gets them right.
- A library is copied to `library-before-2.0.db` before 2.0 first opens it.
- **Importing a `.muse` whose boards were rearranged.** 1.6.0 refuses the whole file if a board was
  made before the one it's now on ("FOREIGN KEY constraint failed").
- **Asking for a picture to be described again while it's being described.** 1.6.0 forgets the second
  time that it should replace the old description and tags.
- **Exporting somewhere that can't be written to.** 1.6.0's export fails without saying so. Here it says
  why, and an earlier export of the same name stays until the new one is finished.
- **Temporary files** left by an import or export that was cut short are cleared at the next launch, once
  an hour old. 1.6.0 has code for this but never runs it.

- **Esc while changing this Mac's name** in Settings puts the old one back, as was meant. 1.6.0 saves
  what had been typed.
- **Cancelling a request to pair before the other Mac has answered.** 1.6.0 leaves the other Mac asking
  about it, and too busy to pair with anyone else, for two minutes. Here it's told.
- **A Mac that goes to sleep or drops off the network without saying so** is shown as offline after about two
  minutes, when what Bonjour knew of it runs out. 1.6.0 goes on trying and shows "Couldn't reach".
- **A Mac that leaves the network between two pulls** isn't shown as syncing for ever after.

- **Settings for similar images.** 1.6.0 opens them inside the strip, which cuts them off above Apply, so a new
  "Max suggestions" can't be kept. Here they open above the strip.
- **← → and ⌘C while typing in the details** move the cursor and copy the text. 1.6.0 goes to another picture, and
  copies the picture.
- **Leaving a picture with its title half changed** forgets the change. 1.6.0 can save it on the next one opened.
- **Esc after dragging a video's time line** closes the picture. In 1.6.0 it does nothing until something else is clicked.
- **When an export, import, download or update fails** it says why, without "Error invoking remote method…" before it, and with a full stop before the next sentence.
- **Check for Updates… while an update is downloading** leaves it to finish. 1.6.0 starts over, then installs the first one anyway.
- **A model that stops downloading halfway** says so. 1.6.0 takes it for finished.
- **Boards named from a prompt** keep words with accents whole: "Naïve", not "NaïVe".
- **The empty board** stays centred while the import banner shows. 1.6.0 pushes it down and adds a scrollbar.

- **A video or animated picture plays while the mouse is over its card** (asked for on 31 December 2026): on a loop, without
  sound, from a tenth of a second after the mouse gets there. 1.6.0's cards are always still. Opening it goes on from
  there, and plays while it grows; 1.6.0 starts from the beginning. Checked by the `playing` and `playing-on` scenes. A video the computer can't play stays still.
- **The card menu while adding a tag** keeps its width. 1.6.0's gets wider the more tags match what's typed.
- **While the library is being read** at launch the grid is blank. 1.6.0 says "No images here yet" for a moment.
- **⌘C on a BMP** copies it. In 1.6.0 nothing happens.
- **The installer always goes in Applications.** 1.6.0's updates another Muse.app instead if macOS knows of one
  elsewhere, such as in a build folder.
- **A model download that fails part way.** 1.6.0 ignores what Ollama says about it and shows "done".
  Here it goes back to offering the download, as it does for other failures.
- **An update that was cut short** isn't offered for installing, and doesn't stay in the temporary folder.

## In 1.6.0 but not reachable by anyone using it

Kept in the database, not rebuilt: the `smart_folders`, `ai_queue` and `images_fts` tables, and the
`tags:getTotalCount` request. `log` is replaced by the Rust app's own logging. `getFileUrl` only turns
paths into web addresses, which a native window doesn't need.
