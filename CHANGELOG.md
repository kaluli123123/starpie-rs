# Changelog

## Unreleased — Issue-driven platform and layout improvements

- Add a bundled all-Rust Finder Sync extension with a native New File > Format submenu. System-language labels, TXT first without a Default annotation, and nineteen real templates replace the separate picker window.
- Add New Folder immediately after TXT in the native submenu, localized to the system language. Use exclusive directory creation with conflict numbering and pinned macOS directory descriptors; preserve existing file, folder and symlink boundaries.
- Create files exclusively with conflict numbering, traversal/reserved-name validation and macOS directory-descriptor protection; keep creation separate from normal hooks/config/plugins.
- Stage macOS licenses inside Resources and verify nested local ad-hoc signatures. Finder extension activation remains user-controlled; see [Finder New File](docs/finder-new-file.md) for evidence and limits.
- Fix Finder callback main-queue ownership, sandbox-independent account-home discovery and principal class registration. Preserve file/folder/background semantics with distinct selectors; authenticate direct creation using the system sender audit token. Finder retains control of extension menu placement relative to built-in commands.
- Add independent drag/hold/hold-then-drag/immediate trigger modes, per-application triggers and multiple named main wheels. Preserve legacy configurations and press-time input ownership.
- Export bounded self-contained icon/resource bundles with credentials excluded by default; persist application icon snapshots and flag program paths requiring rebinding.
- Add guarded fixed-text clipboard paste and native accessible-selection search. Selection search never infers selected text from clipboard changes.
- Constrain settings content width, compact the sidebar/footer and keep previews accessible in 900px windows; preserve a live split preview in wider windows.
- Adapt modifier names, shortcut recording, examples and semantic defaults to macOS and Windows without silently rewriting explicit user Control bindings.
- Fix first-preview texture-cache deadlock, rounded-corner gesture over-segmentation, pending-click loss on pause, application isolation matching, keyboard physical-key ownership and modifier replay.
- Preserve search-template placeholders during credential removal and prevent whole-cache eviction loops with large icon working sets.
- Keep unsupported platform capabilities explicit: no silent CMD-to-zsh translation, fake native window operations or claim that Windows runtime was tested on macOS.
- Package macOS as a menu-bar agent using `LSUIElement`, without a Dock or Command-Tab entry; retain settings restoration and explicit quit through the status menu.
- Add isolated F6/F7 native-trigger acceptance fixtures and a separate synthetic HID emitter; verify real action markers, saved-setting restart and menu-bar hide/restore/quit on macOS.
- Verification and remaining hardware/platform boundaries: [issue optimizations](docs/issue-optimizations.md).

## 0.1.0 — 2026-10-23

### 共享 Rust 工程

- 新增 egui/eframe 原生设置界面、轮盘/轨迹状态与绘制、配置兼容/持久化、应用场景、动作编辑、主题和四语言入口；macOS/Windows 共用核心实现，仅 OS 服务使用 Rust 原生适配。
- 新增全局输入、动作/窗口/系统操作、搜索与 OCR 的平台实现；具体平台限制和未完成的端到端验收见 [docs/parity.md](docs/parity.md)，不据此宣称原版完整 1:1 兼容。
- 新增本地原生插件 ABI v1、整包哈希与能力确认、默认禁用安装、持久注册表及同一可执行文件的 worker 加载路径。原版 .NET DLL 不兼容；原生插件不受 OS 安全沙箱限制。

### 审查修复

- 配置读写使用应用生命周期内持有的独占 sidecar 文件锁，拒绝其他实例覆盖同一配置；只读导入不占用源配置锁，锁文件不随原子保存被替换或删除。
- 原生输入恢复发送有序 `Reset`，同步清退 GUI 会话的捕获所有权；OCR 启动、配置导入等取消会话路径结算已捕获输入，防止丢失或重复补发点击。

### 构建与交付

- 新增无依赖 Rust 打包器 `tools/package/`：macOS 14+ 当前架构 `.app`；Windows 主机生成便携 exe 目录；支持 release（默认）/debug，拒绝覆盖已有产物。不附带发行签名、公证或安装器。
- 新增 `examples/plugin-lifecycle.rs`，复用真实 Manager 与 worker，在临时存储完成检查、安装/拒绝禁用执行、启用调用、禁用重载、卸载和数据保留检查。
- README 记录安全 CLI、图形启动、权限、自启动/隐私边界、样例构建、macOS 打包与 Windows 原生构建流程；parity 文档区分实现和实测并列出未证实范围。

### 实际证据与保留限制

- 最终审查修复及整合测试后，重新构建 arm64 debug `.app` 至 `dist/StarPie.app`，再次通过 plist 校验、包内 exe 的 `--help` 和 `--check-config`；样例原生动态库构建与生命周期冒烟此前已通过。
- 整合者最终实际执行 `cargo test --all-targets`：**81 passed（3 suites，0.26s）**。`cargo run` 已实际启动原生 GUI，并通过 `screencapture` 保存触发页截图 `/tmp/starpie-native-smoke.png`；未自动点击，也未验证全局输入或双平台。交付阶段未额外重复主工程测试；`open -W` 等待快速退出 CLI 的尝试不算 GUI 成功证据。
- Windows、macOS 14/Intel、release/universal 分发、完整桌面副作用交互、所有原版配置与逐屏视觉一致性均未完成实际验收。详情及原始应用输出见 parity 文档。
