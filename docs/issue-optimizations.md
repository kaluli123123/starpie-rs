# Issue-driven optimizations

These changes address selected StarPie issues without creating independent platform applications. Runtime and UI remain shared Rust. This document does not claim complete upstream parity or Windows hardware validation.

## Trigger modes and multiple entry points

`Trigger.Mode` supports `Drag`, `Hold`, `HoldThenDrag` and `Immediate`. A missing/null mode preserves legacy behavior. `Profile.Trigger` is optional; profiles without it inherit the global trigger. Create differently named profiles with the same application binding and distinct explicit triggers to enter independent main wheels directly. Ambiguous equal-priority bindings pass input through and show a configuration warning instead of unpredictably executing an action. Native capture records the selected configuration and profile at press time.

Trackpads use OS-provided ordinary pointer/button events. StarPie does not take over system three-/four-finger gestures. Actual trackpad behavior and permission restoration require hardware validation.

## Portable configuration and icons

Configuration export uses a self-contained JSON resource bundle, with bounded base64 SVG/images and SHA-256 resource references. Existing plain JSON remains importable. Bundles do not extract arbitrary filesystem paths. Limits: 64 MiB bundle, 32 MiB resources, 4 MiB per resource and 128 resources. Application icon snapshots persist separately in a bounded PNG cache so updating/removing an application's original icon path does not necessarily erase the wheel icon.

Exports exclude recognized API credentials, authorization fields and secret URL components by default. The API supports an explicit credential-preserving export option; ordinary GUI export does not opt into it. Text/command payloads can still contain user-authored sensitive data: review exported configuration before sharing. Programs and shell commands are not automatically translated across operating systems; unavailable paths require rebinding.

## Text insertion and selected-text search

`Text` types the configured text through native input. `PasteText` uses an actual clipboard paste, preserving spaces/newlines and restoring the original clipboard only while its payload and clipboard version still match. Clipboard restoration is not an OS-wide atomic transaction; deliberately concurrent clipboard changes remain a platform boundary.

`SelectedTextSearch` reads the current native accessible selection through macOS Accessibility or Windows UIAutomation. It **does not copy or infer selection from clipboard changes**. Unsupported controls, missing permission and empty selections produce visible errors instead of searching stale or unrelated clipboard data. The URL template contains exactly one literal `{query}`; selected text is percent-encoded before browser launch. Selection is sent only when the user explicitly invokes that search action. No content is logged.

## Readability and responsive layout

The interface retains six navigation pages, four languages and live editing. Sidebar labels and descriptions are shorter. Interface font size persists in `SettingsFontSize` and is bounded to 12–20 points; interface zoom applies absolute bounded values rather than multiplying every frame. Theme contrast is corrected for normal, selected, weak and disabled text, including custom wheel colors and transparent fills.

Layout follows the available content width, not an unbounded horizontal scroll region. The sidebar is compact, ordinary footer actions remain grouped, wide windows use editor/preview columns and narrow windows expose a compact collapsible preview before the form. Large-font/zoom layouts may scroll vertically; controls must not silently escape the window's right edge.

## Confirmed defects and regression evidence

- Rounded down-right trajectories were observed to produce `D-DR-R` instead of `D-R`. Short diagonal corner transitions are deferred while sustained intentional diagonals remain valid. A fourth genuine segment cancels the gesture rather than executing a three-segment prefix. Replay trajectories are synthetic, not claimed as recorded hardware motion.
- The previous macOS bundle deadlocked when Appearance first created an icon texture: `Context::data_mut` held the context write lock while calling `Context::load_texture`. The actual native application produced the 10-second lock panic and backtrace; texture creation now happens outside the cache lock. Regression tests exercise actual UI page rendering, not source text.
- Pausing a pending, unactivated trigger could swallow an ordinary click. Session cancellation now settles its captured input ownership.
- Native isolation and profile selection disagreed on `.app` names. They now share the same process matching rules.
- Screen capture composition has deterministic coverage for negative monitor coordinates, mixed sampling scales, staggered displays and half-open boundaries. These tests do not prove a physical mixed-DPI desktop.

## Verification boundaries

Final local verification: `cargo test --all-targets` passed **160 tests**, with **one opt-in local screen-capture test ignored** in the normal suite. That capture test was also explicitly executed locally using `STARPIE_LOCAL_CAPTURE_TEST=1` and passed; it captured small monitor regions only in RAM, with no OCR, saved screenshot or network request. A rebuilt arm64 debug bundle is at `dist/StarPie.app`.

The actual macOS GUI was launched and Appearance/Actions were clicked successfully after the deadlock fix. Native screenshots were inspected at 1280px and, after resizing and a subsequent repaint, 900px: the wide layout has a live preview column; the narrow layout exposes a collapsible preview before the form and keeps ordinary footer actions on one line. These observations do not establish complete visual parity or all desktop side effects.

Windows cross-target validation was attempted after installing `x86_64-pc-windows-gnu` Rust standard libraries. It stopped in the existing `ring` native dependency because `x86_64-w64-mingw32-gcc` is unavailable; no existing MinGW or Zig installation was found. This is not a successful Windows compile, build or runtime check.

Platform semantics: macOS uses Command/Option/Control/Shift labels and native semantic defaults; Windows uses Win/Alt/Ctrl/Shift. Explicit imported Control bindings retain their meaning. Native recording distinguishes Control, Command and the physical Windows key. Unavailable shells and foreign-window capabilities remain visible as unsupported rather than being silently translated. Keyboard release ownership retains physical left/right identities and press-time modifiers.

Do not change Accessibility, Input Monitoring, Screen Recording, autostart or system gestures just to make a test pass. A denied permission is an explicit verification limitation. Offline OCR and native input still require their own real-machine acceptance. Windows, physical trackpad behavior and a real multi-monitor mixed-DPI setup remain separate validation targets.
