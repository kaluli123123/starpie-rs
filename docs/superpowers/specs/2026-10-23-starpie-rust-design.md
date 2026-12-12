# StarPie Rust design

## Intent and authority
Reimplement StarPie v2.0.0 (upstream commit 248b72362427e9d7492d0bcef55db0af31b3895b) for macOS and Windows, with application and UI source entirely in Rust. The user delegated implementation decisions and prefers one codebase, not independent platform ports. Upstream MIT attribution is retained. Upstream source, documented behavior and screenshot assets are the acceptance reference; resemblance alone is not feature parity.

## Approach
Use one egui/eframe application and one configuration model. Both platforms share rendering, settings/editor, profile resolution, wheel and trajectory recognition, search scoring, plugin lifecycle and action dispatch. Only OS facilities (global input suppression, active applications, accessibility permissions, native OCR and window manipulation) use cfg-gated Rust bindings. These bindings do not constitute separate applications. A promise of zero platform-dependent code would be false: macOS and Windows expose different APIs.

Alternatives considered: iced offers declarative application state and Canvas rendering; egui/eframe was selected for documented native multi-viewport, transparency, click-through and custom painting controls. Tauri/WebView is excluded by the explicit all-Rust requirement. A GUI toolkit is not proof that a nonactivating desktop overlay or mixed-DPI behavior works; native runtime checks remain mandatory.

## Required behavior
- Configurable mouse and keyboard triggers; drag and long-press; ordinary-click replay; modifier bypass, per-process isolation and fullscreen bypass; key recording without executing the recorded shortcut.
- Four, eight and twelve sectors; center actions; independent layers; one-to-four cascading child actions; hover stability, external cancellation, four geometry styles, edge-safe placement and mixed-DPI coordinates.
- One-to-three-segment eight-direction trajectory gestures with trail and release hint.
- Per-application profiles, legacy migration, global same-layer inheritance and layer-zero fallback; lossless preservation of unknown config/action fields; atomic persistence, import/export, undo/redo, clipboard and drag-swap editing.
- Theme presets and studio editing/import/export, independent secondary appearance and per-action text/icon layout. Preserve the source six-page sidebar, dual editor/preview layout and bottom save/hide controls. Simplified Chinese, traditional Chinese, English and Japanese.
- Hotkeys, app/file/folder/URL launching, shell commands, media/system/window operations, application search and running-window picker; selected-region OCR through native offline engines, OpenAI-compatible vision and custom HTTP.
- Tray lifecycle, pause/resume, permission diagnostics, explicit opt-in autostart; configuration and permissions must not be silently modified on startup.
- Explicit local plugin inspection, capability consent, installed-but-disabled state, durable registry and crash isolation. All-Rust plugins use a versioned ABI hosted in an isolated worker of the same executable. Original managed .NET plugin binaries are not ABI-compatible; corresponding functionality must be ported rather than falsely marked supported. No automatic startup network requests.

## Safety and constraints
Native hooks must pass input through after disconnection and never recursively capture injected replay events. Trigger release suppression survives focus changes. No work that may block is performed in native input callbacks. Commands execute only after a configured user action, not on hover. Plugin install/inspection cannot execute code. Secrets never enter logs or outbound advisory requests. Import corruption never overwrites the original file. Unsupported OS operations return visible actionable errors, not successful no-ops.

Windows-only concepts (CMD/PowerShell/WSL, arbitrary window opacity/topmost privileges, virtual desktop internals) are not universally available on macOS. Equivalent operations are used where supported and restrictions are exposed. No promise of binary/plugin or OS-restricted equivalence is made without evidence.

## Acceptance and evidence
Deterministic tests exercise hit boundaries, cancel/long-press transitions, trajectory filtering, inheritance, migration, atomic persistence and plugin trust boundaries. Launch the native app and inspect actual settings, preview, trigger activation and persistence. Build/check both target architectures where toolchains are available. Windows compilation is not Windows runtime validation; unsigned local bundles are not notarized/signed distributions. Maintain an explicit parity/evidence document after observed checks; do not call the entire application 1:1 complete without both platforms and reference comparison.
