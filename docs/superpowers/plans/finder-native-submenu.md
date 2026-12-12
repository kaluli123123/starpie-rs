# Finder Native Submenu Implementation Plan

**Goal:** Replace the independent Rust picker with Finder's native New File > Format submenu.

**Architecture:** Share the lightweight Format definition between the host and Finder extension. Native NSMenu children invoke distinct selectors for item/background context and carry the format via the native menu item tag. The validated URL contains exactly directory and format. The host calls the existing exclusive, template-aware create_file directly, without opening a picker process.

**Constraints:** All Rust; no new dependencies; nineteen formats; TXT first with a native separator and no Default annotation; labels follow the system language; standard macOS row height; preserve folder/file/background semantics, authenticated direct writes, visible errors and conflict numbering. No custom menu views or second UI implementation. Finder controls placement relative to built-in commands; its public Finder Sync API has no insertion-index control.

## Tasks

- [x] Extract shared Format metadata; remove obsolete picker UI and its tests/CLI entry; validate directory/format URL and create directly using existing security boundaries.
- [x] Build native NSMenu submenu, one child per format, TXT first and separator. Use native tag for format identity; distinct item/background selectors preserve targeting. Remove pointer capture and popup URL metadata.
- [x] Run root and extension tests after integration; package and verify signatures. Exercise the real Finder submenu, TXT, another format, item/folder/background targeting and cancellation without a popup. Record exact observations and platform boundaries in existing docs.

## Folder addition

Typed CreationKind distinguishes a directory action from the nineteen document formats. Native menu order starts with TXT, then the system-localized New Folder entry and a separator. The authenticated URL keeps its two-field contract and uses format=folder for directory creation. macOS mkdirat pins the destination; other platforms use exclusive create_dir. Existing entries are preserved and numbered, symlinks rejected.

- [x] Share kind/menu identity and localized folder labels; keep existing format actions.
- [x] Add real directory creation and regression coverage for validation, collisions, concurrent creators and symlink boundaries.
- [x] Verify the real Finder action after normally restarting the obsolete host, then file/folder/background targets, conflict numbering, JSON regression and cancellation.
