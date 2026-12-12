# Finder New File

StarPie adds a native Finder **New File** submenu. Its first entries are TXT and New Folder, followed by a separator and eighteen other file formats. Selecting an entry immediately creates a real file or empty directory in the resolved destination. There is no independent picker window, confirmation page or Default annotation. Native macOS menu metrics control row height, keyboard navigation, placement and edge handling. Canceling the menu creates nothing; rename the resulting entry through Finder.

Menu labels and untitled filenames follow NSLocale's preferred system language, independently of StarPie's saved UI-language setting. Supported localizations match the application: English, simplified/traditional Chinese and Japanese, with English fallback for other languages. Format/product names remain neutral. For example, an English system shows New File > TXT · Text Document and creates Untitled.txt.

## Formats and file safety

- Text: TXT, Markdown, RTF.
- Data: CSV, JSON, XML, YAML, TOML.
- Web/code: HTML, CSS, JavaScript, TypeScript, Python, Rust, Shell.
- Documents: DOCX, XLSX, PPTX, PDF.

Office documents contain real minimal OOXML ZIP packages; PDF contains a real one-page document with a cross-reference table. These are not empty files with misleading extensions. Known extensions typed into the name are replaced by the selected format; collisions become `Name (2).ext`, `Name (3).ext`, etc. Existing entries are never overwritten. Invalid/reserved names, symlink destination entries and symlink directory components are rejected. On macOS directory descriptors and exclusive `openat` pin the write destination; other platforms have exclusive file creation but do not provide the same directory-replacement race guarantee. A disk/write failure may leave an incomplete newly created file; the error explicitly reports this rather than risking deletion of a subsequently replaced path.

New Folder creates an actual directory, not an extensionless document. Its name follows the system language (for example New Folder on English macOS). Existing files or folders cause numbering such as New Folder (2); symlink/reparse-point conflicts are refused. macOS uses mkdirat against the same pinned destination directory descriptor as file creation; other platforms use exclusive create_dir and retain the documented directory-replacement race limitation.

## Native Finder integration

The macOS package contains `Contents/PlugIns/StarPieFinder.appex`, a Rust-defined Finder Sync extension. It contributes a New File menu for a single selected item or a folder background. A folder target creates inside that folder; an ordinary file target creates in its parent. Multiple selected items show a disabled entry rather than creating multiple files or choosing an ambiguous destination. Virtual/unavailable targets and destinations outside the user's real home are unsupported. The extension registers the home directory without scanning its contents.

Finder Sync runs sandboxed. The extension uses a home-relative read-only sandbox exception for target metadata checks, never reads file contents and never writes destination entries. It asks Launch Services to deliver a percent-encoded starpie-new-file://create URL with exactly directory and format fields to its explicit containing app. The format identifier folder selects a typed folder action; document extensions select file actions. The host authenticates the sender, validates the request and invokes the shared exclusive writer or directory creator. No shell, picker subprocess, pointer capture or second UI is involved.

Direct creation requires the system's read-only Apple Event sender audit token. The host resolves that exact process instance with proc_pidpath_audittoken and requires its canonical executable path to match the Finder extension inside this app bundle. Missing or mismatched sender identity is rejected before URL parsing or writing. A browser invoking the public URL scheme is not authorized to create files.

Use StarPie Settings > System > Manage Finder extension to open the native extension management UI. Enabling the Finder extension is a user-controlled macOS setting; the app does not silently change it. Keep the final app at a fixed path before enabling. The default local package uses ad-hoc signatures only; successful signing or compilation does not prove Finder activation, distribution signing, notarization or App Store eligibility of the temporary entitlement.

Before replacing or rebuilding the bundle, normally quit all running StarPie instances, then launch the new bundle. Launch Services may otherwise deliver new-extension requests to an older running host with the same bundle identity. During folder acceptance this produced the user-reported Unknown new-file format: folder alert. Normally quitting the old host and restarting the updated host resolved the same native menu action; no parser bypass or overwrite fallback was added.

## Verification

`cargo test --all-targets` passed 180 tests with one existing opt-in screen-capture test ignored; the standalone Finder extension passed seven tests. Checks cover real document contents and empty-directory creation, filename/path boundaries, concurrent collision numbering, preservation of existing files and directories, symlink refusal, exact URL identifiers including folder, sender identity, locale routing and native menu tag bounds. Earlier template smoke created all nineteen formats; macOS textutil read DOCX and qlmanage generated thumbnails for DOCX, XLSX, PPTX and PDF. This is native consumer evidence, not Microsoft Office application acceptance.


After explicit user authorization, the extension is enabled. Actual native execution exposed and repaired the principal class runtime name, sandbox-remapped home lookup, and Finder's worker-queue callbacks. Immutable target data is resolved on Finder's callback queue; AppKit menu construction and launch work run synchronously on the real main queue. Finder does not preserve menu representedObject across its bridge, so separate action selectors distinguish item selection from folder background. Item actions use selectedItemURLs; background actions use targetedURL. Temporary diagnostics were removed and native debuggers detached.

On the observed macOS 27 system, extension settings group this bundle under **StarPie**, with the Finder Sync capability labeled **File Provider**. It is not a standalone row named StarPie New File. The entry is at the bottom of General > Login Items > Extensions; its information button opens the app-specific sheet. StarPie's management button opens Login Items on macOS 15+, while retaining Apple's Finder Sync management API on older systems.

The final packaged native submenu was visually inspected on an English macOS desktop: New File > TXT · Text Document, standard cascading menus, no Default annotation. In the owned target/finder-submenu-acceptance fixture, the file context action created Untitled.txt in its parent, the background action created Untitled (2).txt without overwriting it, and the Child folder action selected JSON and created Child/Untitled.json containing {}. Escape cancellation did not create Untitled (3).txt. These actions prove that Finder preserves submenu children and nonzero format tags. The host remained invisible; no format-picker process was launched. Native keyboard navigation selected the submenu items because the desktop snapshot driver omits submenu children from its accessibility tree.

Folder acceptance used target/finder-folder-acceptance after the old host was normally exited. The file context action created New Folder in its parent, the background action created New Folder (2), and Child's context action created Child/New Folder. JSON still created Untitled.json containing {} after menu indices shifted. Escape cancellation did not create New Folder (3). The native submenu was visually inspected with New Folder immediately after TXT, using the English system language.

Position limit: FinderSync.h exposes menuForMenuKind returning extension menu content, but no insertion index relative to Finder's built-in Open and other commands. Native screenshots place New File in Finder's extension area, not at the top of the entire context menu. Moving it ahead of all system commands is not implemented; no private API, Finder injection, or Accessibility menu rewriting is used.

The final accepted workflow used a Launch Services-registered host with isolated configuration. Cold URL launch with ordinary configuration was not accepted as proof of hidden startup; NSWorkspace requests hidden, non-activating launch. Windows runtime, macOS 14/Intel hardware, physical mouse acceptance and distribution signing/notarization remain unverified. The user-authorized Finder extension remains enabled.
