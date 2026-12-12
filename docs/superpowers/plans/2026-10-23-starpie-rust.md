# StarPie Rust Implementation Plan

> **For agentic workers:** Implement with the native OMP task harness, shared contract /tmp/starpie-rust-contract.md, parent-owned integration, and an independent final review. The user delegated design and execution decisions.

**Goal:** One all-Rust native StarPie application for macOS and Windows with full reference-driven parity, not separate ports.

**Architecture:** Shared egui/eframe application, serializable configuration and gesture state machine. Minimal native Rust bindings for OS input, windows and OCR. Plugin workers reuse the same executable.

**Tech Stack:** Rust 2024, egui/eframe 0.37, serde, native platform bindings, enigo, xcap, reqwest, libloading.

**Spec:** ../specs/2026-10-23-starpie-rust-design.md

## Global Constraints
- All application and GUI code is Rust; no web runtime or separately maintained OS application.
- Preserve reference v2.0.0 behaviors and MIT attribution; no fake/no-op feature implementations.
- Keep permissions, autostart, plugin enablement and network calls explicit.
- All source comments, repository documentation and GitHub text are English.
- Never call Windows support runtime-verified from a macOS check.

## Review Focus
- A normal trigger click is replayed once, never recursively suppressed.
- Cancel/blacklist/focus changes never execute a stale action.
- Mixed-DPI and negative monitor coordinates preserve hit testing.
- Corrupt imports, unknown fields and atomic-save failures cannot destroy user config.
- Plugin installation never executes unconsented code; invalid paths cannot escape packages.

## Task 1: Lossless configuration and application profiles
Files: src/model.rs, src/config.rs.
- [ ] Define models with exact public contract and upstream defaults.
- [ ] Import legacy layers and preserve unknown nested fields.
- [ ] Resolve profiles/inheritance; validate geometry and recursive actions.
- [ ] Implement atomic save/import/export with corruption protection.
- [ ] Add behavior tests for inheritance, roundtrip, migration and persistence errors.

## Task 2: Safe global input and gesture interaction
Files: src/native.rs, src/native/*, src/engine.rs.
- [ ] Bind native hooks, tagging injected events and respecting process/modifier policies.
- [ ] Implement shared wheel/trajectory/long-press/layer/release-debounce state transitions.
- [ ] Add tests for native-click replay decisions, cancellation and gesture filtering.

## Task 3: Real action execution, search and OCR
Files: src/actions.rs, src/actions/*, src/search.rs, src/ocr.rs, src/ocr/*.
- [ ] Implement validated hotkeys and explicit app/URL/folder/command execution.
- [ ] Implement system/window actions through native Rust bindings.
- [ ] Index applications and select foreground processes/windows.
- [ ] Capture OCR regions and execute offline/HTTP/vision backends.
- [ ] Add tests for key syntax, search matching, OCR response parsing and bounds.

## Task 4: Native all-Rust plugin lifecycle
Files: src/plugins.rs, src/plugins/*, examples/sample-plugin/*.
- [ ] Define versioned JSON ABI and same-executable isolated worker.
- [ ] Inspect/validate manifest, hash and target without loading code.
- [ ] Install disabled, persist consent, enable/execute/quarantine/uninstall.
- [ ] Provide genuine buildable example plugin and path/consent regression tests.

## Task 5: Faithful settings and wheel rendering
Files: src/ui.rs, src/ui/*, src/wheel.rs.
- [ ] Implement reference six-page settings layout and live preview.
- [ ] Implement profile/layer/action/subaction editors and history/clipboard/drag swapping.
- [ ] Implement trigger, theme studio, gesture, isolation, OCR and plugin consent controls.
- [ ] Render four shapes, per-action layout, independent secondary appearance and center.
- [ ] Cover visible labels with four languages; errors, focus, narrow widths and keyboard flows.

## Task 6: Integrate and prove native application behavior
Files: src/main.rs, src/lib.rs, src/app.rs, Cargo.toml, platform packaging, README.
- [ ] Wire hooks, event loop, action worker, tray, OCR selection and search surfaces.
- [ ] Run the full test suite after workers settle, then actual CLI and native GUI smoke scenarios.
- [ ] Inspect screenshots and drive real controls; verify persistence in a disposable config directory.
- [ ] Check Windows target if available; report exact missing prerequisites otherwise.
- [ ] Review security/quality and fix findings; document observed parity and remaining verification limits.
