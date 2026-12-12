# Functional testing

## Safe executable checks

Run from the repository root:

```sh
cargo run --example functional-smoke
cargo test --all-targets
cargo run --manifest-path examples/sample-plugin/Cargo.toml --bin package
cargo run --example plugin-lifecycle -- examples/sample-plugin/target/starpie-sample-package
```

`functional-smoke` uses temporary storage and actual production APIs. It launches a real command action that invokes its own executable and verifies exact output-file contents. It exports a synthetic icon and credential, removes the original SVG, imports/saves/reopens the resource bundle, checks credential exclusion, rasterizes the recovered SVG and checks its expected opaque green center pixel. It renders the recovered wheel at 900/1280px and verifies a real local indexed application can be queried by its name. It does not call a remote OCR service or open a browser.

`plugin-lifecycle` builds and runs the trusted repository sample native plugin in the actual isolated worker, using a temporary plugin registry. It checks installation disabled by default, real invocation, disable/reopen denial and uninstall with data preservation. Do not point it at untrusted native libraries.

## Native global-trigger scenario

Prepare a **new, nonexistent** directory:

```sh
cargo run --example functional-smoke -- --prepare /tmp/starpie-functional-new-run
./dist/StarPie.app/Contents/MacOS/starpie-rs --config /tmp/starpie-functional-new-run/config.json
```

The fixture configures two independent global wheels: F6 and F7, immediate activation, four sectors and a center action. Every action writes only its own exact marker through the already built example executable. There are no shutdown, sleep, lock, network, OCR-service or autostart actions. The example refuses to overwrite an existing preparation directory.

1. In an unlocked graphical session, confirm the application shows no input-hook permission error. Do not bypass the OS permission prompt or suppress the error.
2. Press/release F6 without moving away from the center, then F7. On keyboards configured for media controls, use the key combination that emits real F6/F7, not the media function.
3. Check the actual effects:

```sh
cargo run --example functional-smoke -- --verify-triggers /tmp/starpie-functional-new-run
```

This command succeeds only when both independently named marker files contain the expected bytes. The application's own tagged replay deliberately bypasses its hooks. For repeatable synthetic acceptance, a separate process can emit untagged native input with `cargo run --example functional-smoke -- --emit-key F6` (then `F7`); on macOS it posts at the HID event-tap location. This exercises the real hook/runtime/action path, but does not prove physical keyboard or trackpad behavior. `--emit-key Escape` cancels a session without selecting an action.

4. Use the test instance to switch Appearance/Actions, preview/cancel, change and save a harmless setting, then reopen its test configuration. Do not overwrite the normal user configuration.

`--config` isolates the configuration and its configured actions, **not the entire application-data root**. The GUI still uses the normal native permission identity, icon-cache root and plugin-registry location. This fixture does not install, enable or execute a user plugin and does not modify autostart or permissions.

## Observed run and limits

The latest executable run passed real command output, portable-resource migration/reopen, the recovered SVG center-pixel assertion, wheel rendering and real local application search. The complete suite passed **160 tests with one opt-in capture test ignored**, and the trusted plugin lifecycle passed with real worker output.

In the subsequent unlocked macOS session, the isolated fixture at `/tmp/starpie-acceptance-01a1683d/config.json` passed both F6/F7 checks: a separate synthetic HID emitter reached the actual global hook and each wheel's real command wrote its distinct exact marker. The same check passed after packaging as a menu-bar agent. Appearance was opened without the previous texture deadlock; `Acceptance Check` and the forest theme were saved, and both were read back from the reopened GUI after restarting the app.

The packaged app's `background only` property changed from `false` to `true` with `LSUIElement`; the running app was absent from the Dock's accessible item list. Closing settings left zero accessible app windows, the status menu restored the visible settings window, and its Quit item cleanly ended the owned app process. The complete suite again passed **160 tests with one ignored**, and the generated plist passed `plutil -lint`.

The preview button and synthetic Escape were exercised without changing either action marker's modification time or contents. The captured image proved the inline preview only; a persistent full-screen wheel overlay was not captured, so its visual acceptance remains unproven. Windows hardware, physical keyboard/trackpad input, permission revocation/regrant and multi-monitor mixed-DPI scenarios remain separate checks. Automated test counts do not substitute for these observations.
