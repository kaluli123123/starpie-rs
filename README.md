# StarPie Rust

单一 Rust 工程的原生轮盘菜单与鼠标轨迹手势应用，目标平台为 **macOS 14+ / Windows**。参考 StarPie v2.0.0（`248b72362427e9d7492d0bcef55db0af31b3895b`），保留原项目 MIT 署名。

**不是已经验收完成的 1:1 复刻。** macOS 已有本地构建、设置窗口截图与安全 CLI/样例插件运行证据；Windows 尚未在真实 Windows 系统构建或运行。功能实现、实测与未证实项分开列于 [验收与差异记录](docs/parity.md)。

Issue-driven improvements, platform-specific shortcut semantics, responsive 900/1280px layout, portable icon resources, and current verification evidence: [optimization notes](docs/issue-optimizations.md). Explicit Control bindings are never silently converted to Command; unsupported OS capabilities produce visible errors.

Repeatable real-action/resource/search/plugin checks and the isolated F6/F7 native-trigger fixture: [functional testing](docs/functional-testing.md). Run `cargo run --example functional-smoke` for safe executable checks without global input or remote services.

Native Finder New File submenu: [Finder New File](docs/finder-new-file.md). TXT is first, New Folder second, without a Default annotation; nineteen document formats include valid DOCX/XLSX/PPTX/PDF. Labels follow the system language. Selection creates a real file or empty folder directly, with conflict numbering and no separate picker. Finder controls placement relative to built-in commands. Quit running StarPie instances before replacing the bundle, so a new extension cannot hand requests to an old host.

## 1. 构建与启动

需要 Rust **1.95+**；本地记录使用 Rust/Cargo 1.97.1。macOS 需要 Xcode Command Line Tools；Windows 建议使用 MSVC Rust 工具链及 Visual Studio C++ Build Tools、Windows SDK。首次 Cargo 构建需要下载依赖。

```sh
cargo build --locked
cargo run --locked -- --help
cargo run --locked -- --check-config
cargo run --locked
```

前两个 CLI 参数在创建 GUI、输入钩子及插件管理器之前返回，不请求权限、安装自启动或运行配置动作。`--check-config` 在配置不存在时校验默认配置，**不代表已有用户配置通过校验**；要检查指定文件：

```sh
cargo run --locked -- --config /absolute/path/config.json --check-config
```

`cargo run --locked -- --hidden` 启动后隐藏设置窗口，通过托盘打开；它仍会进入正常 GUI/钩子生命周期，不是安全检查命令。日常使用不要以 root/管理员身份运行。

默认配置位置为 macOS `~/Library/Application Support/StarPie/config.json`、Windows `%LOCALAPPDATA%\StarPie\config.json`；插件注册表、安装包和插件数据使用应用配置目录内的 `plugins/`。`--config` 只指定配置文件，不应视为所有应用数据的重定向。旧 `WinPieGestures/config.json` 迁移路径与具体限制见源码 `src/config.rs`。保存会校验配置、原子替换并保留 `.bak`；不应以此替代用户备份。

## 2. 原生打包

打包器本身为无依赖 Rust 小工具，不使用 WebView、JavaScript、C# 或额外的非 Rust 应用实现。它调用根工程 Cargo 构建，并打包**当前主机架构**，不跨平台编译、不安装自启动、不申请权限、不写 GitHub。

### macOS 14+

```sh
cargo run --manifest-path tools/package/Cargo.toml
open dist/StarPie.app
```

The packaged macOS app is a menu-bar agent (`LSUIElement`): it does not appear in the Dock or Command-Tab. Use the menu-bar icon's **Settings / 设置** entry to reopen settings and **Quit / 退出** to exit. Closing settings keeps global triggers running. This manifest applies to `StarPie.app`; a standalone `cargo run` binary does not carry the bundle's activation policy. Windows tray/taskbar behavior is unchanged.

输出 `dist/StarPie.app/Contents/MacOS/starpie-rs`、`Contents/Info.plist` 和许可证。默认 release；只需本地调试包时：

```sh
cargo run --manifest-path tools/package/Cargo.toml -- --debug
./dist/StarPie.app/Contents/MacOS/starpie-rs --help
./dist/StarPie.app/Contents/MacOS/starpie-rs --check-config
```

打包时设置 `MACOSX_DEPLOYMENT_TARGET=14.0`，bundle 声明最低 macOS 14；**这不是 macOS 14 真机兼容性验收**。本地实际生成的是 arm64 debug 包；未生成 universal/Intel 包，未完成 Developer ID 签名、公证、DMG 或发布安装器。编译器可能为 Mach-O 自动加本地 ad-hoc 签名，这不等于发行签名。下载后的 Gatekeeper、权限身份稳定性及跨机器安装尚未验收，不提供绕过系统安全检查的脚本。

打包器拒绝覆盖已有 `dist/StarPie.app`；再次打包前将旧包移到别处。应将最终 app 放到固定位置后再手动授权；频繁换位置或重新构建后可能需要重新授权。

### Windows（在 Windows 开发终端运行；本轮未实测）

```text
rustup default stable-msvc
cargo build --locked --release --bin starpie-rs
cargo run --manifest-path tools/package/Cargo.toml
.\dist\StarPie-windows\starpie-rs.exe
```

输出便携目录 `dist\StarPie-windows\`，包含 `starpie-rs.exe` 和许可证；需匹配所用 MSVC 运行库。打包器拒绝覆盖已有目录。可用 `-- --debug` 生成调试包。此流程未宣称 Windows 编译、运行、安装器、Authenticode 签名、SmartScreen 或所有 Windows 版本兼容性已通过。macOS 的 Cargo 构建成功不能证明 Windows 目标正确。

## 3. 权限与行为边界

- **辅助功能 / 输入监控**：macOS 全局触发、输入抑制/补发及窗口操作需要相应授权。缺失时应显示错误；在「系统设置 → 隐私与安全性」手动授权并重启应用。安全 CLI 不请求这些权限。
- **屏幕录制**：区域截图/OCR 需要屏幕录制授权；离线 OCR 使用 macOS Vision / Windows OCR。远程 AI/自定义 HTTP OCR 会在执行该动作时将选区图片发送至所配置服务，使用前确认隐私与费用。
- **自动化 / 登录启动**：可见 Terminal 命令可能需要自动化权限；自启动仅在用户勾选时配置。普通 GUI 启动会初始化托盘、插件存储并尝试启动钩子，不保证无文件写入。
- **系统动作**：命令、键盘输入、窗口移动、音量、电源/关机等会影响真实桌面；本轮未执行这些副作用冒烟。Windows 的权限等级、macOS 安全输入及目标应用 Accessibility 支持可能限制行为。
- **平台差异**：macOS 不具有完全对应的 CMD/PowerShell/WSL、任意窗口透明度/置顶及虚拟桌面权限；不支持的操作应明确报错，不冒充成功。

## 4. 本地 Rust 插件与可执行样例

**原版 .NET DLL 不兼容本工程 ABI。** 扩展需移植到 `src/plugins.rs` 说明的版本化 C ABI v1；库仍可完全用 Rust 实现。Windows 本工程的原生 `.dll` 与原版托管 `.NET DLL` 不是同一种插件。

插件包由 `plugin.json` 和匹配 OS/架构的动态库组成。GUI 先检查目录并展示整包 SHA-256、声明能力；安装后保持禁用，启用需另外确认。执行前复核包与授权；库在独立 worker 进程加载，使用 10 秒执行期限和有限长度消息。卸载删除安装注册和包，保留独立插件数据，不删除用户提供的源目录。

**独立 worker 不是 OS 安全沙箱。** 插件拥有当前用户权限，可访问文件、网络和其他进程；能力清单仅用于授权说明/审计，不是权限限制。仅加载可信插件；以下冒烟会运行你传入的包，因此只使用本仓库自行构建的样例，不要替换成来源不明的同名包。

```sh
cargo run --manifest-path examples/sample-plugin/Cargo.toml --bin package
cargo run --locked --example plugin-lifecycle -- examples/sample-plugin/target/starpie-sample-package
```

第一条构建真实 `cdylib` 并生成可安装目录；第二条使用临时注册表，执行检查 → 安装禁用 → 拒绝禁用执行 → 授权启用 → worker 调用 `hello` → 禁用并重新加载 → 卸载并确认数据/源包保留，最后删除临时存储。它不会创建 GUI、申请系统权限、注册钩子或改动用户插件注册表。样例会将自身可执行文件作为 worker 启动并复用宿主的 `worker_main`，而不是跳过 worker 直接加载动态库。

实际输出与尚未证实的插件失败/恶意行为边界见 [docs/parity.md](docs/parity.md)。

## 5. 工程结构与验证

`src/model.rs` / `config.rs`、`engine.rs` / `wheel.rs`、`ui/` / `app.rs`、搜索与插件生命周期共用同一实现；`native/{macos,windows}.rs`、`actions/{macos,windows}.rs`、`ocr/` 只承担操作系统适配。界面与应用逻辑都使用 Rust；Rust 通过绑定调用系统框架，不等于没有原生依赖，也不等于所有 OS 操作能统一。

```sh
cargo test --all-targets
```

Current local verification: `cargo test --all-targets` reports **180 passed, 1 ignored**; the standalone Finder extension reports **7 passed**. The opt-in RAM-only local screen-capture check was separately executed and passed. Native Appearance/Actions pages were exercised and screenshots inspected at 900px and 1280px after the texture-lock fix. The native New File submenu passed actual Finder file/folder/background creation of files and directories, conflict numbering, JSON selection and Escape cancellation, with system-language labels and no independent picker. The old-host folder error was resolved by normally exiting the obsolete instance and restarting the updated host, then exercising the same native action. Windows cross-target checking stopped at the missing `x86_64-w64-mingw32-gcc` native toolchain; it is not a successful Windows compile or runtime check. See [optimization notes](docs/issue-optimizations.md) and [Finder New File](docs/finder-new-file.md) for remaining boundaries.
