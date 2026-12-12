# 实现、运行证据与未证实项

**状态：Rust 共用工程已经可构建并启动；完整 1:1 复刻尚未验收。**

**Latest evidence:** the original observations below are historical. Current issue-driven changes, platform-specific keyboard/capability semantics, actual 900/1280px GUI checks, the 160-test local run and the blocked Windows cross-target attempt are recorded in [issue-optimizations.md](issue-optimizations.md). Neither record asserts complete cross-platform 1:1 acceptance.

参考对象为 StarPie v2.0.0 / commit `248b72362427e9d7492d0bcef55db0af31b3895b`。有代码、单元测试通过、窗口可见与原版行为一致是四种不同证据，不互相替代。本文只对明确记录的观察作成功声明；没有记录的行为一律未证实。

## 1. 本轮实际观察（2026-10-23）

本地系统命令输出：`sw_vers -productVersion` 为 `26.6.2`，`uname -m` 为 `arm64`；`rustc 1.97.1 (8bab26f4f 2026-07-14)`、`cargo 1.97.1 (c980f4866 2026-06-30)`。不是 macOS 14 真机，也不是 Windows。

| 范围 | 实际观察 | 不可据此声称 |
| --- | --- | --- |
| 主工程测试 | 整合者最终实际执行 `cargo test --all-targets`，记录 **81 passed（3 suites，0.26s）**；文档/打包阶段未另行重复执行 | OS 交互、完整原版兼容或后续源码变化均已验证 |
| 主程序 CLI | 此前记录 `cargo run -- --check-config` 输出 `Configuration valid: 1 profiles` | 所有导入配置均兼容 |
| 原生 GUI | 整合者实际通过 `cargo run` 启动 GUI、用 `screencapture` 保存 `/tmp/starpie-native-smoke.png`；交付阶段读图可见「触发与场景隔离」页、六项侧栏和底部控件，未自动点击 | 六页交互、全局输入、双平台或原版视觉 1:1 已验证；截图不是本轮新 bundle 的 GUI 验收 |
| 样例插件 | 下面的真实构建和生命周期命令成功，执行了动态库与独立 worker | 恶意插件安全、Windows 插件 ABI 已验收、原 .NET DLL 兼容 |
| macOS bundle | `--debug` 生成 arm64 `.app`，`plutil` 校验通过，bundle 内 exe 的帮助和配置校验成功 | release/universal、macOS 14/Intel、发行签名/公证、跨机器安装已验收 |

单独执行 `cargo test --manifest-path tools/package/Cargo.toml`：`1 passed`，检查 bundle 可执行文件名、APPL 类型及 macOS 14 最低版本元数据契约；没有重复主工程测试。

审查后的实际修复还包括：配置读写通过独占 sidecar 文件锁持有配置路径所有权，阻止多实例覆盖，只读导入不锁源配置；原生输入恢复发送有序 `Reset` 退还 GUI 捕获所有权，OCR/配置导入等取消会话路径结算捕获输入，避免丢失或重复补发。相关回归已纳入整合者上述最终测试；这不是实际全局输入或多实例 GUI 人工验收的替代。收到最终测试结果后，已重新构建并打包 `/Users/vam/work/github/starpie-rs/dist/StarPie.app`，再次运行包内 `--help`、以 `/tmp/starpie-delivery-final-nonexistent.json` 指定缺失配置执行 `--check-config`（输出 `Configuration valid: 1 profiles`），以及 `plutil -lint`（输出 `OK`）；没有额外执行主工程测试。

### 样例插件的可重复命令与原始应用输出

```sh
cargo run --manifest-path examples/sample-plugin/Cargo.toml --bin package
cargo run --locked --example plugin-lifecycle -- examples/sample-plugin/target/starpie-sample-package
```

第一条实际构建 release 动态库并输出：

```text
Install this package directory in StarPie: /Users/vam/work/github/starpie-rs/examples/sample-plugin/target/starpie-sample-package
Review its package SHA-256 and native-code permissions before enabling action hello.
```

第二条编译并运行 `target/debug/examples/plugin-lifecycle`，应用输出：

```text
inspect: starpie-sample 1.0.0 sha256=9e38dfde0e09be05b809c193767a708772b51f8ff668aab16ebc6f5aadc42e70
install: disabled; execution rejected
execute: Hello, Rust! This action ran in a native Rust plugin worker.
disable/reopen: persisted; execution rejected
uninstall: registration removed; plugin data and source preserved
PASS: lifecycle completed in temporary storage; no GUI, hooks, permission requests or user registry changes
```

哈希仅为这次构建的完整包哈希；不同工具链/构建会变化，不是硬编码的可信发行哈希。生命周期例子检查真实 Manager 行为，并在自身 `--plugin-worker` 分支调用实际宿主 `worker_main`；没有在测试中替换为 mock，没有直接在 GUI/宿主进程加载库。存储由 `tempfile` 创建，卸载后数据保留断言在临时目录内完成，随后临时目录已关闭清理。**它会运行指定目录内的原生代码；只对本仓库自行构建的可信样例使用。**

### macOS bundle 的可重复命令与输出

```sh
cargo run --manifest-path tools/package/Cargo.toml -- --debug
./dist/StarPie.app/Contents/MacOS/starpie-rs --help
./dist/StarPie.app/Contents/MacOS/starpie-rs --config /tmp/starpie-delivery-nonexistent-config.json --check-config
plutil -lint dist/StarPie.app/Contents/Info.plist
```

实际打包输出：

```text
Packaged /Users/vam/work/github/starpie-rs/dist/StarPie.app (aarch64, debug)
Local unsigned artifact only; Windows runtime and distribution signing require separate validation.
```

bundle 内 exe 输出：

```text
StarPie Rust
  --config PATH   Use a configuration file
  --hidden        Start in the tray
  --check-config  Validate configuration without enabling hooks
  --help          Show this help
Configuration valid: 1 profiles
```

元数据校验输出：`dist/StarPie.app/Contents/Info.plist: OK`。上述 CLI 不进入 GUI/钩子路径；未执行权限请求、自启动或电源/窗口/输入动作。

另实际尝试了：

```sh
/usr/bin/open -W -n dist/StarPie.app --args --config /tmp/starpie-delivery-nonexistent-config.json --check-config
```

返回消息为 `Unable to block on application (GetProcessPID() returned 18446744073709551016)`。快速退出 CLI 的 LaunchServices 等待没有得到可用进程结果；**不计为成功 GUI 冒烟，也不以命令退出码冒充 GUI 验证**。正常图形入口是 `open dist/StarPie.app`，其最终交互需另行人工验收。

## 2. 共用工程与最小原生适配

| 层 | 代码位置 | 边界 |
| --- | --- | --- |
| 数据/兼容/持久化 | `src/model.rs`、`src/config.rs` | 同一配置模型、未知字段保留、迁移与文件保存 |
| 轮盘/轨迹/编辑器 | `src/engine.rs`、`src/wheel.rs`、`src/ui/`、`src/app.rs` | 同一 Rust 界面、绘制、命中与状态逻辑 |
| 搜索、动作入口、插件 | `src/search.rs`、`src/actions.rs`、`src/plugins/` | 共用调度/信任流程；系统操作交给适配器 |
| OS 服务 | `src/native/{macos,windows}.rs`、`src/actions/{macos,windows}.rs`、`src/ocr/` | Rust 调用 macOS CoreGraphics/AppKit/Accessibility/Vision/ScreenCaptureKit，或 Windows API/Windows OCR |
| 工具与样例 | `tools/package/`、`examples/sample-plugin/`、`examples/plugin-lifecycle.rs` | Rust 构建/打包和真实原生插件；没有第二套 JS/C#/Swift 应用 |

“全 Rust”指本工程应用实现和工具代码，不意味着依赖或操作系统底层全由 Rust 编写，不意味着消除所有平台分支。macOS 截图适配使用 `SCScreenshotManager`，因此目标明确为 **macOS 14+**；仅设置 deployment target 或 plist 最低版本不证明旧系统实际可运行。

## 3. 未证实的完整交互范围

下列均存在相应实现或配置入口，但**本轮没有完整的原版对照和跨平台端到端证据**；后续验收必须逐项操作，不得整组标记 1:1 完成。

### 输入、桌面与生命周期

1. 鼠标/键盘触发、修饰键组合、拖动阈值、长按时序、短按补发、按住/释放防抖、录制期间不触发动作；失焦/断连/暂停/退出时输入不丢失、不递归捕获补发事件。
2. 黑白名单/按进程隔离、前台进程与标题匹配、全屏绕过、安全输入场景、Windows 不同完整性级别；权限拒绝/撤销/再次授权后的恢复与可见错误。
3. 托盘显示、关闭到托盘、隐藏启动、退出、暂停/恢复、已有实例与文件锁；登录自启动的启用、取消及跨升级路径。未改动用户自启动配置进行实测。

### 轮盘、轨迹与多屏

1. 4/8/12 扇区、中心动作、独立层切换、1–4 子动作、级联/滚轮/外圈样式、悬停稳定与锁定、外部取消/取消动作、四种几何样式及动画。
2. 1–3 段八方向轨迹、阈值/抖动过滤、轨迹线、释放提示、手势与轮盘争用；测试覆盖的数学边界不能证明真实鼠标手感一致。
3. 多屏负坐标、Retina/非 Retina 混合、Windows 混合 DPI、缩放切换、边缘防溢出/变形、显示器热插拔、悬浮窗不抢焦点及点击穿透。

### 配置、编辑与视觉

1. 所有原版配置/扩展字段、大小写/注释/空值迁移、损坏文件拒绝覆盖、备份/原子写入、并发实例、全局同层继承及第零层回退；当前测试不等于完整真实用户配置语料回归。
2. 每应用 profile、进程选择、图标提取、自定义 SVG/图片、每动作布局、子动作编辑、撤销/重做、复制粘贴、拖动交换、导入/导出、保存/重启后的持久化。
3. 主题预设/工作室、主题导入导出、独立二级外观、简中/繁中/英语/日语全量文案与字体、六页面布局、窄窗口/缩放、键盘可达性、对比度/辅助技术。尚无原版逐屏截图对比，不能声称像素一致。

### 动作、搜索与 OCR

1. 热键/文本、程序/文件/文件夹/URL/指定浏览器、参数解析、标准用户启动、可见/隐藏 shell；CMD/PowerShell/WSL 在 Windows 上的真实行为。命令依赖用户机器所装程序与 shell。
2. 媒体、音量、亮度、电源/锁定/睡眠/关机及所有系统预设；窗口激活、移动/缩放、平铺/恢复、切屏、置顶/透明度及目标应用权限限制。没有为了验收执行破坏性电源动作。
3. 应用/文件/运行窗口检索、排序/类别、搜索动作配置、结果启动、窗口枚举与唯一性、索引更新及大目录性能。
4. 区域选取/取消、跨屏截图、权限提示、离线 Vision/Windows OCR、多语言、AI/自定义 HTTP 请求与返回解析、超时/失败处理、结果复制/插入。没有发送真实截图或调用收费 OCR 服务作端到端验证。

### 插件、分发与平台

1. 样例成功生命周期之外的 GUI 授权对话框、参数编辑与绑定、升级/重装、哈希变更隔离、源包竞态、崩溃/挂起/恶意指针、子进程清理、所有大小/时间限制的真实动态库故障注入；静态检查或单测不等于恶意代码隔离证明。
2. **Windows 全部构建、GUI、输入钩子、OCR、Job Object worker 行为及便携打包尚未在真实 Windows 主机实测**。文档提供的是原生构建流程，不是已验证产物。Linux 不在目标范围。
3. macOS 14/Intel、通用二进制、release bundle、签名/公证、Gatekeeper、Windows 发行依赖/签名/SmartScreen、安装/卸载程序、升级后权限身份均未验收。当前 `dist/StarPie.app` 只代表本机 arm64 debug 快照，后续源代码变化需重新打包。

## 4. 明确不兼容与信任边界

- **原版托管 .NET DLL 不能直接加载**：本工程实现 C ABI v1（版本化导出 + JSON buffer），必须重新移植/编译；同为 `.dll` 不代表兼容。
- **本地原生插件不是安全沙箱**：声明能力与 SHA-256 用于说明、确认和变更检测，不限制 OS 权限；worker 仅提供崩溃/执行期限与进程清理层面的隔离，不阻止可信度不足的插件读文件或联网。
- **OS 限制不能用静默 no-op 冒充功能**：macOS 没有等价的全部 Windows shell、任意窗口置顶/透明度及虚拟桌面能力；不同目标应用可能拒绝 Accessibility 操作，应向用户呈现错误。
- **授权和隐私需用户决定**：辅助功能、输入监控、屏幕录制、Terminal 自动化与登录启动均未在本轮强制改变；远程 OCR 仅应在用户确认服务后执行。未进行 GitHub 远端写操作。

## 5. 最低可重复验收顺序

1. 在当前主机执行 README 的安全 CLI、样例包构建和临时生命周期例子；比对真实输出，不比对固定二进制哈希。
2. 构建最终 bundle，在固定位置启动并手动检查六页、保存/重启、托盘及必要权限；再单独验证输入、轮盘、轨迹和多屏交互。
3. 在真实 Windows 主机用 README 的原生 Cargo 流程构建与运行，同样逐项验收；签名/公证和完整原版视觉/行为对照完成前保持“未完成 1:1 验收”状态。
