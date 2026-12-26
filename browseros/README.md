# GridCraft on BrowserOS

This branch builds GridCraft for [BrowserOS](https://github.com/Progate/packages/tree/main/packages/browser-os)
(`wasm32-wasip1-threads`). The window, input, CPU painting and the file dialogs live in `@progate/browser-sheet`
(on top of `packages/browser-egui`); this fork only holds what the GridCraft crates need to build and run there.

## Changes

- **`cfg(target_arch = "wasm32")` means the web build.** Every such `cfg` in `crates/` and `apps/` became
  `cfg(all(target_arch = "wasm32", target_os = "unknown"))`. The web build (wasm-bindgen, `js-sys`, `web-sys`) stays
  as it was; on WASI the crates take the native path (`std::fs`, `std::time`, threads), as they do on Linux.
- **`parking_lot_core` waits with std's park / unpark on WASI** (`browseros/crates/parking_lot_core`, patched in
  through `[patch.crates-io]`). Upstream's wasm thread parker panics as soon as a lock is contended unless the
  nightly feature is on; the std of `wasm32-wasip1-threads` implements park / unpark with
  `memory.atomic.wait32` / `notify`, so `thread_parker/wasi.rs` waits on that. The rest is crates.io's 0.9.12.
- **The interface language comes from the locale variables** (`LC_ALL`, `LC_MESSAGES`, `LANG`) when `sys-locale`
  has no answer. On any wasm32 target `sys-locale` is not called at all: its wasm32 code is wasm-bindgen's, which panics
  on WASI ("cannot call wasm-bindgen imported functions on non-wasm targets").
- **Noto Sans JP (as Google Fonts ships it) is a Japanese font candidate** (`NotoSansJP-Regular.otf` in the Linux
  CJK folders), which `@progate/browser-sheet` installs under `/usr/share/fonts/opentype/noto`.
- **No self-updater on any wasm target.** `craft-update` (ureq + rustls + ring, which needs a C compiler) is a
  dependency only off wasm (`cfg(not(target_arch = "wasm32"))`), and the update check (`updates_ui`) is compiled
  out on WASI as on the web. BrowserOS gets new builds through `@progate/browser-sheet`.
- **The community link can be turned off** (`Chrome::community_links`): the Discord link in the About dialog.
- **Column widths are characters, drawn with the font's digit width** (`Sheet::col_width`, `Sheet::set_digit_width`,
  `SheetApp::apply_digit_width`). Upstream keeps widths in pixels of Calibri's 7 px digits and draws them as they are,
  so a date that fits in Excel shows #### when the cells are drawn with a wider font (Noto Sans JP in the Japanese
  interface). The width a file stores is kept as characters and written back unchanged, and the screen converts
  it with the digit width of the font the grid draws with, as Excel does (ECMA-376 §18.3.1.13); see
  `docs/decisions.md`.
- **Number formats and entered dates widen columns nobody sized by hand** (`widen_columns_for`), as Excel does: upstream's
  #1077 (ribbon and Format Cells number formats), plus typed entries that are dates or times or that typing gave a
  format (`cell.set`, `range.fill`, strings in `range.setValues`). Paste and AutoFill don't widen; see `docs/decisions.md`.
- **The app's display name is set by the host** (`gridcraft_core::set_app_name`, re-exported as
  `gridcraft_engine::core::set_app_name` and `gridcraft_ui_egui::set_app_name`). Every name shown to the user (message
  box titles, About and Account, ribbon tips, error messages, the solver report heading, `INFO("osversion")`, the PDF
  creator, the PivotTable's `refreshedBy`) comes from `app_name()`, and the translations write it as `{app}`.
  `@progate/browser-sheet` sets it, so learners never see the upstream name. The default stays GridCraft.
  The application name a saved workbook records (`docProps/app.xml`) comes from it too.
  `tests/app_display_name.rs` scans the sources so no new literal name slips in.
- **AutoSave works as in Microsoft 365 with a OneDrive workbook** (`crates/ui-egui/src/app/autosave.rs`). It saves a
  few seconds after editing stops (and leaves a gap between saves), to the workbook's current path in its own
  package kind (.xlsx, .xlsm, .xltx, .xltm). It writes only the workbooks the app was started with and the ones
  saved with Save As since; a workbook opened later, a new one without a name, or a CSV is never written. It waits
  while a dialog is open or a cell or text box is being edited, skips a workbook that is still marked as final (the
  mark itself is written first), and counts what goes into the file without making the workbook dirty (the active
  sheet, Page Break Preview) as a change. Save As first writes pending changes to the original file. Two calls are
  for `@progate/browser-sheet`: `SheetApp::set_autosave_default(true)` turns it on by default (a choice the user
  made with the switch wins), and `SheetApp::flush_autosave()` writes what is waiting at once, before an exercise
  is judged, or says why it can't (`Err` with the reason to show). Saving a workbook that is not the active one
  goes through `Session::save_document`. Before writing, AutoSave compares the file's modification time and size with what
  this process last read or wrote (taken from the opened file before it is read, and from the written file itself;
  the comparison is made right before the finished file replaces the old one, `Session::save_document_unless_changed`): when another window (another process) changed the file, it doesn't overwrite it,
  stops AutoSave for that workbook and says so in the status bar (`flush_autosave` returns the same reason); Save
  (Ctrl+S) overwrites it and AutoSave carries on.
- **Right-click menus scroll in a short window** (`menu_frame` in `crates/ui-egui/src/grid/menus.rs`). An exercise shows
  the sheet in part of a laptop's screen, often lower than the cell menu, whose last items (Remove Hyperlink among
  them) were drawn below the edge. The cell, row and column menus now scroll with the wheel, each opening at its first
  item, and the sheet behind an open menu stays where it is.

## Shortcuts the browser keeps

Keys reach GridCraft through the page's `keydown` events, so a shortcut the browser reserves never arrives. Chrome
and Edge on Windows and Linux keep Ctrl+T (new tab), Ctrl+N and Ctrl+W, whatever the page does; Ctrl+L does arrive
(the page stops its default, focusing the address bar). So Create Table is **Ctrl+L** there, which Excel also
accepts; Ctrl+T works on macOS, where the browser's own shortcut is ⌘T, and in the native app. GridCraft binds
both, as Excel does (`crates/ui-egui/src/keymap.rs`, `ribbon/shortcuts.rs`).

## Keeping up with upstream

The branch is upstream `main` plus these changes as one commit, then Progate's own feature commits. To move to a
newer upstream, start a branch from it and re-apply the browseros commit: the `cfg` change is mechanical
(`sed 's/target_arch = "wasm32"/all(target_arch = "wasm32", target_os = "unknown")/g'` over `crates/`, `apps/`
and `clippy.toml`), the rest is the handful of edits listed above. Then cherry-pick the feature commits.

## License

As the rest of GridCraft (MIT OR Apache-2.0). `browseros/crates/parking_lot_core` keeps its own license
(MIT OR Apache-2.0, see its `LICENSE-*`).
