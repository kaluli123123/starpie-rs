# Finder New File Implementation Plan

**Superseded:** The user subsequently required a native cascading submenu without a separate window. Current implementation and acceptance: [native submenu plan](finder-native-submenu.md) and [Finder New File](../../finder-new-file.md).

**Goal:** Finder item/background context menus open an all-Rust format picker; TXT is first, default and visually larger. Create valid files without overwriting existing content.

**Approved interaction:** User selected the format-picker approach. Background creates in current folder; ordinary file creates in parent; folder creates inside it. Scope defaults to the user's home directory. Formats: TXT, Markdown, RTF, CSV, JSON, XML, YAML, TOML, HTML, CSS, JavaScript, TypeScript, Python, Rust, Shell, DOCX, XLSX, PPTX and PDF. Office/PDF must be valid documents, not renamed empty files.

**Architecture:** A Rust Finder Sync appex embeds in StarPie.app. Its context action launches the containing app executable in a dedicated `--new-file DIRECTORY` mode, before config/hook/plugin initialization. The same shared Rust picker creates files with exclusive create and conflict numbering. OS-required bundle metadata and entitlements are data, not additional-language code. Existing Windows application behavior remains unchanged.

## Work
1. Implement file format templates, boundary tests and picker in `src/new_file.rs`. TXT spans full width; other formats form a compact grid. Name input, Enter create, Escape cancel, visible errors; reject path components and never overwrite. Test valid package/document structure and collisions.
2. Implement native extension in `tools/finder-extension/` using Rust Objective-C bindings. Resolve native targets safely and call the parent executable directly, never shell-interpolate paths. Item and background menus supported; unsupported virtual targets do not create files. Include real appex metadata and sandbox entitlements.
3. Integrate CLI dispatch before global initialization, extension settings entry and host packaging. Build/stage nested appex and sign local artifacts explicitly without impersonating a developer identity. Document distribution/signing limits.
4. Run one integrated test/build pass, actual picker creation/cancel, plugin registration and Finder context invocation. Observe a real created file. If macOS activation/signing requires user action, report exact prerequisite and finish all reachable verification. Never claim fixture or unit tests prove Finder activation.

## Safety and verification
Use disposable directories; no normal configuration, permissions, autostart or plugin changes. Never overwrite files, follow a destination symlink during creation or create one file per multi-selected item. No Swift/Objective-C source. Existing unrelated tests of source text are not retained. Windows hardware and distribution notarization remain distinct boundaries.
