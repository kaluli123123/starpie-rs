use crate::{actions, config, engine::Trail, model::{Action, Config, Layer}, native, ocr, plugins, search, ui, wheel};
use anyhow::{Context as _, Result, anyhow, ensure};
use std::{borrow::Cow, path::PathBuf, sync::{Arc, Mutex, RwLock, mpsc}, thread, time::{Duration, Instant}};
use tray_icon::{TrayIcon, TrayIconBuilder, menu::{CheckMenuItem, Menu, MenuEvent, MenuItem}};

struct Tray {
    _icon: TrayIcon,
    show: MenuItem,
    pause: CheckMenuItem,
    quit: MenuItem,
}

impl Tray {
    fn new() -> Result<Self> {
        let menu = Menu::new();
        let show = MenuItem::new("StarPie · Settings / 设置", true, None);
        let pause = CheckMenuItem::new("Pause / 暂停", true, false, None);
        let quit = MenuItem::new("Quit / 退出", true, None);
        menu.append_items(&[&show, &pause, &quit])?;
        let mut rgba = vec![0; 24 * 24 * 4];
        for y in 0..24_i32 {
            for x in 0..24_i32 {
                let distance = (x - 12).pow(2) + (y - 12).pow(2);
                if (16..=110).contains(&distance) {
                    let offset = ((y * 24 + x) * 4) as usize;
                    rgba[offset..offset + 4].copy_from_slice(&[99, 87, 211, 255]);
                }
            }
        }
        let icon = tray_icon::Icon::from_rgba(rgba, 24, 24)?;
        let icon = TrayIconBuilder::new().with_tooltip("StarPie").with_icon(icon)
            .with_menu(Box::new(menu)).build()?;
        Ok(Self { _icon: icon, show, pause, quit })
    }
}

#[derive(Clone, Copy)]
struct Screen {
    region: ocr::Region,
    units: f32,
}

fn screens() -> Result<Vec<Screen>> {
    xcap::Monitor::all()?.into_iter().map(|monitor| {
        #[cfg(target_os = "windows")]
        let units = monitor.scale_factor()?.max(0.1);
        #[cfg(not(target_os = "windows"))]
        let units = 1.0;
        Ok(Screen { region: ocr::Region { x: monitor.x()?, y: monitor.y()?, width: monitor.width()?, height: monitor.height()? }, units })
    }).collect()
}

impl Screen {
    fn contains(self, point: native::Point) -> bool {
        point.x >= self.region.x as f64 && point.y >= self.region.y as f64
            && point.x < self.region.x as f64 + self.region.width as f64
            && point.y < self.region.y as f64 + self.region.height as f64
    }

    fn local(self, point: native::Point, zoom: f32) -> egui::Pos2 {
        egui::pos2((point.x - self.region.x as f64) as f32, (point.y - self.region.y as f64) as f32) / (self.units * zoom)
    }

    fn builder(self, ctx: &egui::Context, title: &str, interactive: bool) -> egui::ViewportBuilder {
        let factor = self.units * ctx.zoom_factor();
        egui::ViewportBuilder::default().with_title(title).with_decorations(false)
            .with_transparent(true).with_has_shadow(false).with_resizable(false)
            .with_taskbar(false).with_active(interactive).with_mouse_passthrough(!interactive)
            .with_window_level(egui::WindowLevel::AlwaysOnTop)
            .with_position(egui::pos2(self.region.x as f32 / factor, self.region.y as f32 / factor))
            .with_inner_size(egui::vec2(self.region.width as f32 / factor, self.region.height as f32 / factor))
    }

    #[cfg(target_os = "windows")]
    fn place(self, ctx: &egui::Context) {
        // Correct the initial monitor's scale when moving between mixed-DPI Windows displays.
        let factor = ctx.pixels_per_point();
        let position = egui::pos2(self.region.x as f32 / factor, self.region.y as f32 / factor);
        let size = egui::vec2(self.region.width as f32 / factor, self.region.height as f32 / factor);
        if ctx.input(|input| input.viewport().outer_rect.is_none_or(|rect| rect.min.distance(position) > 1.0)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(position));
        }
        if ctx.input(|input| input.viewport().inner_rect.is_none_or(|rect| (rect.size() - size).length() > 1.0)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Held {
    Mouse(String),
    Key(native::KeyPress),
    Preview,
}

impl Held {
    fn matches_release(&self, event: &native::InputEvent) -> bool {
        match (self, &event.kind) {
            (Held::Mouse(held), native::InputKind::Up(button)) => held == button,
            (Held::Key(held), native::InputKind::KeyUp(_)) => held.physical_key == event.physical_key,
            (Held::Preview, native::InputKind::Up(button)) => button == "LeftButton",
            _ => false,
        }
    }

    fn replay(self, point: native::Point) -> Result<()> {
        match self {
            Held::Mouse(button) => native::replay_click(&button, point),
            Held::Key(key) => native::replay_key(&key),
            Held::Preview => Ok(()),
        }
    }
}

fn trigger_activates(trigger: &crate::model::Trigger, config: &Config, held: &Held, distance: f64, elapsed_ms: f64) -> bool {
    if let Some(mode) = trigger.mode {
        return mode.activates(distance, elapsed_ms, config.drag_threshold, config.long_press_delay_ms);
    }
    // Missing Mode deliberately preserves legacy drag-or-hold and immediate keyboard activation.
    distance >= config.drag_threshold
        || (matches!(held, Held::Key(_)) && !config.long_press_trigger)
        || ((config.long_press_trigger || matches!(held, Held::Mouse(button) if button == "LeftButton"))
            && elapsed_ms >= config.long_press_delay_ms)
}

fn viewport_root(ctx: &egui::Context, id: &str) -> egui::Ui {
    egui::Ui::new(ctx.clone(), egui::Id::unique(id),
        egui::UiBuilder::new().max_rect(ctx.content_rect()).layer_id(egui::LayerId::background()))
}

struct Session {
    held: Held,
    config: Arc<Config>,
    trigger: crate::model::Trigger,
    origin: native::Point,
    center: native::Point,
    cursor: native::Point,
    screen: Screen,
    profile: usize,
    layer_index: usize,
    layer: Layer,
    selected: Option<(usize, Option<usize>)>,
    started: Instant,
    shown: Option<Instant>,
    released: Option<Instant>,
    activated: bool,
    gesture: bool,
    cancelled: bool,
    passive: bool,
    preview_pressed: bool,
    trail: Trail,
    last_switch: Option<Instant>,
}

impl Session {
    fn delta(&self) -> egui::Vec2 {
        egui::vec2((self.cursor.x - self.center.x) as f32, (self.cursor.y - self.center.y) as f32) / self.screen.units
    }

    fn matches_release(&self, event: &native::InputEvent) -> bool {
        (self.held != Held::Preview || self.preview_pressed) && self.held.matches_release(event)
    }
}

struct Selection {
    screens: Vec<Screen>,
    start: Option<native::Point>,
    cursor: native::Point,
    restore_settings: bool,
}

fn region_between(start: native::Point, end: native::Point) -> Option<ocr::Region> {
    let x = start.x.min(end.x).floor();
    let y = start.y.min(end.y).floor();
    let width = start.x.max(end.x).ceil() - x;
    let height = start.y.max(end.y).ceil() - y;
    (x.is_finite() && y.is_finite() && width >= 2.0 && height >= 2.0
        && x >= i32::MIN as f64 && y >= i32::MIN as f64
        && x + width <= i32::MAX as f64 && y + height <= i32::MAX as f64
        && width * height <= 64_000_000.0)
        .then_some(ocr::Region { x: x as i32, y: y as i32, width: width as u32, height: height as u32 })
}

enum Work {
    Execute(Action, Box<Config>),
    Launch(search::Entry),
    Ocr(ocr::Region, crate::model::OcrSettings),
}

enum Reply {
    Action(Result<String>),
    Launched(Result<()>),
    Ocr(Result<String>),
    Indexed(Result<usize>),
    Search(u64, Vec<search::Entry>),
    Plugins(Vec<plugins::PluginInfo>),
}

struct SearchRequest {
    revision: u64,
    query: String,
}

pub struct App {
    config: Config,
    path: PathBuf,
    state: ui::State,
    plugins: Option<Arc<Mutex<plugins::Manager>>>,
    reviewed_plugin: Option<plugins::PluginInfo>,
    policy: Arc<RwLock<native::HookPolicy>>,
    events: mpsc::Receiver<native::InputEvent>,
    _hooks: Option<native::Hooks>,
    tray: Option<Tray>,
    hidden: bool,
    quitting: bool,
    cursor: native::Point,
    session: Option<Session>,
    restore: Vec<Held>,
    children_painted: bool,
    reveal_error: bool,
    selection: Option<Selection>,
    capture_pending: Option<(ocr::Region, Instant)>,
    ocr_restore_settings: bool,
    ocr_busy: bool,
    worker: Option<mpsc::SyncSender<Work>>,
    search: Option<mpsc::Sender<SearchRequest>>,
    search_revision: u64,
    replies: mpsc::Receiver<Reply>,
    aux_focus: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, config: Config, path: PathBuf, hidden: bool) -> Self {
        let mut state = ui::State::default();
        state.permissions = native::permission_status();
        match native::autostart_enabled() {
            Ok(enabled) => state.autostart = enabled,
            Err(error) => state.status = format!("Autostart status: {error:#}\n"),
        }
        let policy = Arc::new(RwLock::new(native::HookPolicy {
            trigger: config.trigger.clone(), config: Arc::new(config.clone()), gesture_enabled: config.gesture_enabled,
            gesture_button: config.gesture_trigger_button.clone(), paused: false,
            disable_on_ctrl: config.disable_on_ctrl, disable_on_shift: config.disable_on_shift,
            disable_on_alt: config.disable_on_alt, disable_on_full_screen: config.disable_on_full_screen,
            isolation_mode: config.isolation_mode.clone(), blacklist: config.blacklisted_processes.clone(),
            whitelist: config.whitelisted_processes.clone(), wheel_active: false, layer_switch_key: String::new(),
        }));
        let (sender, events) = mpsc::channel();
        let hooks = match native::Hooks::start(policy.clone(), sender) {
            Ok(hooks) => Some(hooks),
            Err(error) => { state.status.push_str(&format!("Input hooks: {error:#}\n")); None }
        };
        let plugins = match plugins::Manager::new(config::config_dir().join("plugins")) {
            Ok(manager) => { state.set_plugin_list(manager.list()); Some(Arc::new(Mutex::new(manager))) }
            Err(error) => { state.status.push_str(&format!("Plugins: {error:#}\n")); None }
        };
        let tray = match Tray::new() {
            Ok(tray) => Some(tray),
            Err(error) => { state.status.push_str(&format!("Tray unavailable; settings will remain accessible: {error:#}\n")); None }
        };
        let hidden = hidden && tray.is_some();
        if !hidden { cc.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true)); }
        let (reply_sender, replies) = mpsc::channel();
        let (work_sender, work_receiver) = mpsc::sync_channel(16);
        let manager = plugins.clone();
        let ctx = cc.egui_ctx.clone();
        let output = reply_sender.clone();
        let worker = match thread::Builder::new().name("starpie-actions".into()).spawn(move || {
            while let Ok(work) = work_receiver.recv() {
                let reply = match work {
                    Work::Execute(action, config) => {
                        let is_plugin = action.kind.eq_ignore_ascii_case("Plugin");
                        let result = if is_plugin {
                            (|| {
                                let reference = action.plugin_action_ref.as_ref().context("Plugin action has no plugin reference")?;
                                let manager = manager.as_ref().context("Plugin manager is unavailable")?;
                                manager.lock().map_err(|_| anyhow!("Plugin registry lock was poisoned"))?
                                    .execute(&reference.plugin_id, &reference.action_id, &action.extension_data)
                            })()
                        } else { actions::execute(&action, &config) };
                        if is_plugin && let Some(manager) = &manager {
                            match manager.lock() {
                                Ok(manager) => { if output.send(Reply::Plugins(manager.list())).is_err() { break; } }
                                Err(_) => { if output.send(Reply::Action(Err(anyhow!("Plugin registry lock was poisoned")))).is_err() { break; } }
                            }
                        }
                        Reply::Action(result)
                    }
                    Work::Launch(entry) => Reply::Launched(search::launch(&entry)),
                    Work::Ocr(region, settings) => Reply::Ocr(ocr::recognize(region, &settings)),
                };
                if output.send(reply).is_err() { break; }
                ctx.request_repaint();
            }
        }) {
            Ok(_) => Some(work_sender),
            Err(error) => { state.status.push_str(&format!("Cannot start action worker: {error}\n")); None }
        };
        let (search_sender, search_receiver) = mpsc::channel::<SearchRequest>();
        let ctx = cc.egui_ctx.clone();
        let search = match thread::Builder::new().name("starpie-search".into()).spawn(move || {
            let entries = match search::scan() {
                Ok(entries) => {
                    if reply_sender.send(Reply::Indexed(Ok(entries.len()))).is_err() { return; }
                    entries
                }
                Err(error) => {
                    let _ = reply_sender.send(Reply::Indexed(Err(error)));
                    ctx.request_repaint();
                    return;
                }
            };
            ctx.request_repaint();
            while let Ok(mut request) = search_receiver.recv() {
                while let Ok(newer) = search_receiver.try_recv() { request = newer; }
                let results = search::query(&entries, &request.query, None);
                if reply_sender.send(Reply::Search(request.revision, results)).is_err() { break; }
                ctx.request_repaint();
            }
        }) {
            Ok(_) => Some(search_sender),
            Err(error) => { state.status.push_str(&format!("Cannot start search indexer: {error}\n")); None }
        };
        cc.egui_ctx.request_repaint_after(Duration::from_millis(16));
        let reveal_error = hidden && !state.status.is_empty();
        Self { config, path, state, plugins, policy, events, _hooks: hooks, tray, hidden, quitting: false,
            cursor: native::Point::default(), session: None, restore: Vec::new(), children_painted: false, reveal_error, selection: None, capture_pending: None,
            ocr_restore_settings: false, ocr_busy: false, worker, search, search_revision: 0, replies, aux_focus: false, reviewed_plugin: None }
    }

    fn error(&mut self, error: impl std::fmt::Display, ctx: &egui::Context) {
        self.state.status = error.to_string();
        // Reveal failures only after input ownership is settled; never steal an action's target.
        self.reveal_error |= self.hidden;
        ctx.request_repaint();
    }

    fn show_settings(&mut self, ctx: &egui::Context) {
        self.hidden = false;
        self.reveal_error = false;
        if let Some(session) = &mut self.session {
            if session.activated { session.cancelled = true; } else { session.passive = true; }
        }
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Focus);
    }

    fn hide_settings(&mut self, ctx: &egui::Context) -> Result<()> {
        ensure!(self.tray.is_some(), "Cannot hide settings because the tray is unavailable");
        self.cancel_session(false, Held::replay)?;
        self.hidden = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
        Ok(())
    }

    fn retry_hooks(&mut self, ctx: &egui::Context) -> Result<()> {
        drop(self._hooks.take());
        let mut settlement_error = None;
        while let Ok(event) = self.events.try_recv() {
            if let Err(error) = self.input(event, ctx, Held::replay) { settlement_error = Some(error); }
        }
        self.cancel_session(true, Held::replay)?;
        self.state.permissions = native::permission_status();
        self.sync_policy(true)?;
        let (sender, events) = mpsc::channel();
        self.events = events;
        self._hooks = Some(native::Hooks::start(Arc::clone(&self.policy), sender)?);
        if let Some(error) = settlement_error { return Err(error); }
        self.state.status = self.text("权限状态已刷新；输入监听已重新启动", "權限狀態已重新整理；輸入監聽已重新啟動",
            "Permissions refreshed; input hooks restarted", "権限状態を更新し、入力監視を再起動しました").into();
        Ok(())
    }

    fn submit(&self, work: Work) -> Result<()> {
        self.worker.as_ref().context("Action worker is unavailable")?.try_send(work)
            .map_err(|error| anyhow!("Cannot queue action: {error}"))
    }

    fn request_search(&mut self, query: String) -> Result<()> {
        let was_open = self.state.search_open;
        self.state.search_open = true;
        self.state.search_query.clone_from(&query);
        self.search_revision = self.search_revision.wrapping_add(1);
        self.search.as_ref().context("Search indexer is unavailable")?
            .send(SearchRequest { revision: self.search_revision, query }).context("Search indexer has stopped")?;
        self.aux_focus |= !was_open;
        Ok(())
    }

    fn begin_ocr(&mut self, ctx: &egui::Context) -> Result<()> {
        ensure!(!self.ocr_busy && self.selection.is_none(), "OCR is already running");
        let screens = screens()?;
        ensure!(!screens.is_empty(), "No displays are available for OCR selection");
        self.cancel_session(false, Held::replay)?;
        let restore_settings = !self.hidden;
        self.hidden = true;
        ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Visible(false));
        self.selection = Some(Selection { screens, start: None, cursor: self.cursor, restore_settings });
        self.state.status = self.text("拖动选择识别区域，Esc 取消", "拖動選擇識別區域，Esc 取消", "Drag to select an OCR region; Esc cancels", "ドラッグで認識領域を選択、Escでキャンセル").into();
        Ok(())
    }

    fn finish_selection(&mut self, ctx: &egui::Context, cancelled: bool) {
        let Some(selection) = self.selection.take() else { return; };
        if !cancelled && let Some(region) = selection.start.and_then(|start| region_between(start, selection.cursor)) {
            self.capture_pending = Some((region, Instant::now() + Duration::from_millis(120)));
            self.ocr_busy = true;
            self.ocr_restore_settings = selection.restore_settings;
            self.state.status = self.text("正在识别…", "正在識別…", "Recognizing…", "認識中…").into();
        } else {
            if selection.restore_settings || self.tray.is_none() { self.show_settings(ctx); }
            self.state.status = if cancelled { self.text("已取消识别", "已取消識別", "OCR cancelled", "認識をキャンセル").into() }
                else { self.text("请选择有效区域（最多 6400 万像素）", "請選擇有效區域（最多 6400 萬像素）", "Select a valid region (at most 64 million pixels)", "有効な領域を選択してください（最大6400万画素）").into() };
        }
    }

    fn text<'a>(&self, simplified: &'a str, traditional: &'a str, english: &'a str, japanese: &'a str) -> &'a str {
        match self.config.language.to_ascii_lowercase().as_str() {
            "en" | "en-us" | "english" => english,
            "ja" | "ja-jp" | "japanese" => japanese,
            "zh-tw" | "zh-hant" | "traditionalchinese" => traditional,
            _ => simplified,
        }
    }

    fn plugin_manager(&self) -> Result<std::sync::MutexGuard<'_, plugins::Manager>> {
        self.plugins.as_ref().context("Plugin manager is unavailable")?.try_lock()
            .map_err(|error| anyhow!("Plugin manager is busy or unavailable: {error}"))
    }

    fn consent(&self, title: &str, info: &plugins::PluginInfo) -> bool {
        rfd::MessageDialog::new().set_title(title).set_level(rfd::MessageLevel::Warning)
            .set_description(format!("{} ({})\nVersion: {}\nAuthor: {}\nSHA-256: {}\nCapabilities: {}\n\n{}",
                info.name, info.id, info.version, info.author, info.sha256, info.capabilities.join(", "),
                self.text("原生插件拥有当前用户全部权限；能力列表不是沙箱。仅授权可信源码。是否继续？", "原生外掛擁有目前使用者全部權限；能力清單不是沙箱。僅授權可信原始碼。是否繼續？", "Native plugins have all current-user permissions; capabilities are not a sandbox. Authorize trusted code only. Continue?", "ネイティブプラグインは現在のユーザーの全権限を持ちます。機能一覧はサンドボックスではありません。信頼できるコードのみ許可してください。続行しますか？")))
            .set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes
    }

    fn command(&mut self, command: ui::Command, ctx: &egui::Context) -> Result<()> {
        match command {
            ui::Command::Save => {
                let mut normalized = self.config.clone();
                normalized.normalize()?;
                config::save(&self.path, &normalized)?;
                self.config = normalized;
                self.state.status = self.text("配置已保存", "設定已儲存", "Configuration saved", "設定を保存しました").into();
            }
            ui::Command::Import => {
                if let Some(path) = rfd::FileDialog::new().add_filter("StarPie JSON", &["json"]).pick_file() {
                    let imported = config::import(&path)?;
                    config::save(&self.path, &imported)?;
                    self.config = imported;
                    self.cancel_session(false, Held::replay)?;
                    self.state.profile = 0; self.state.layer = 0; self.state.selected = None; self.state.selected_sub = None;
                    self.state.status = self.text("配置已导入并保存", "設定已匯入並儲存", "Configuration imported and saved", "設定を読み込んで保存しました").into();
                }
            }
            ui::Command::Export => {
                if let Some(path) = rfd::FileDialog::new().add_filter("StarPie JSON", &["json"]).set_file_name("starpie-config.json").save_file() {
                    config::export(&path, &self.config)?;
                    self.state.status = format!("Exported: {}", path.display());
                }
            }
            ui::Command::Preview => self.begin_session(Held::Preview, None, self.cursor, ctx)?,
            ui::Command::Hide => self.hide_settings(ctx)?,
            ui::Command::Quit => { self.quitting = true; ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Close); }
            ui::Command::Pause(value) => {
                self.state.paused = value;
                if value { self.cancel_session(false, Held::replay)?; }
                if let Some(tray) = &self.tray { tray.pause.set_checked(value); }
            }
            ui::Command::Execute(action) => self.submit(Work::Execute(action, Box::new(self.config.clone())))?,
            ui::Command::Search(query) => self.request_search(query)?,
            ui::Command::Ocr => self.begin_ocr(ctx)?,
            ui::Command::RequestPermissions => {
                native::request_permissions()?;
                self.state.permissions = native::permission_status();
                if self._hooks.is_none() { self.retry_hooks(ctx)?; }
            }
            ui::Command::RetryHooks => self.retry_hooks(ctx)?,
            ui::Command::FinderExtensionSettings => crate::finder_integration::open_settings()?,
            ui::Command::Autostart(value) => {
                native::set_autostart(value)?;
                self.state.autostart = value;
            }
            ui::Command::InspectPlugin(path) => {
                let authorized = rfd::MessageDialog::new().set_title("StarPie · Inspect plugin")
                    .set_description(self.text("是否授权读取此本地插件包并检查清单、架构与完整哈希？检查不会加载代码。", "是否授權讀取此本機外掛套件並檢查清單、架構與完整雜湊？檢查不會載入程式碼。", "Authorize reading this local package to inspect its manifest, architecture and full hash? Inspection does not load code.", "ローカルパッケージを読み取り、マニフェスト・アーキテクチャ・完全ハッシュを検査しますか？コードは読み込みません。"))
                    .set_buttons(rfd::MessageButtons::YesNo).show() == rfd::MessageDialogResult::Yes;
                if authorized {
                    let info = self.plugin_manager()?.inspect(&path)?;
                    self.reviewed_plugin = Some(info.clone());
                    self.state.plugin_candidate = Some(info);
                }
            }
            ui::Command::InstallPlugin(path) => {
                let reviewed = self.reviewed_plugin.as_ref().context("Inspect and review the package before installing")?;
                let current = self.plugin_manager()?.inspect(&path)?;
                ensure!(current.path == reviewed.path && current.sha256 == reviewed.sha256 && current.capabilities == reviewed.capabilities, "Plugin changed since inspection; inspect and review it again");
                if self.consent("StarPie · Install disabled plugin", &current) {
                    let mut manager = self.plugin_manager()?;
                    let installed = manager.install_reviewed(&path, &current.sha256)?;
                    let list = manager.list();
                    drop(manager);
                    self.state.set_plugin_list(list);
                    self.state.plugin_candidate = None;
                    self.reviewed_plugin = None;
                    self.state.status = format!("Installed disabled: {}", installed.name);
                }
            }
            ui::Command::EnablePlugin(id, enabled) => {
                let listed = self.plugin_manager()?.list().into_iter().find(|info| info.id == id).context("Plugin is not installed")?;
                let authorized = if enabled {
                    let current = self.plugin_manager()?.inspect(&listed.path)?;
                    ensure!(listed.sha256 == current.sha256 && listed.capabilities == current.capabilities, "Plugin changed; reinstall and review it before enabling");
                    self.consent("StarPie · Authorize native plugin", &current)
                } else { true };
                if authorized {
                    let mut manager = self.plugin_manager()?;
                    manager.set_enabled(&id, enabled)?;
                    let list = manager.list(); drop(manager);
                    self.state.set_plugin_list(list);
                }
            }
            ui::Command::RemovePlugin(id) => {
                let mut manager = self.plugin_manager()?;
                manager.uninstall(&id)?;
                let list = manager.list(); drop(manager);
                self.state.set_plugin_list(list);
            }
            ui::Command::RefreshPlugins => { let list = self.plugin_manager()?.refresh()?; self.state.set_plugin_list(list); }
            ui::Command::LaunchEntry(entry) => {
                self.submit(Work::Launch(entry))?;
                if !self.config.quick_search_pinned { self.state.search_open = false; }
            }
        }
        self.sync_policy(true)?;
        ctx.request_repaint();
        Ok(())
    }

    fn begin_session(&mut self, held: Held, activation: Option<native::Activation>, point: native::Point, ctx: &egui::Context) -> Result<()> {
        let displays = screens()?;
        let screen = displays.into_iter().find(|screen| screen.contains(point)).context("Cursor is outside all available displays")?;
        let preview = held == Held::Preview;
        let passive = !preview && (self.state.paused || self.state.recording || activation.is_none());
        let (config, profile, trigger, gesture, started) = if let Some(activation) = activation {
            (activation.config, activation.profile, activation.trigger, activation.gesture, activation.started)
        } else {
            (Arc::new(self.config.clone()), self.state.profile.min(self.config.profiles.len().saturating_sub(1)), self.config.trigger.clone(), false, Instant::now())
        };
        let layer_index = if preview { self.state.layer }
            else { config.profiles.get(profile).map(|profile| profile.active_layer_index).unwrap_or(0) };
        let layer = config.resolved_layer(profile, layer_index);
        let mut center = point;
        if config.enable_edge_collision_avoidance && !gesture && !config.edge_overflow_policy.eq_ignore_ascii_case("None") {
            let radius = wheel::outer_radius(&config, &layer) as f64 * screen.units as f64;
            let margin_x = config.edge_safe_margin_x.max(0.0) * screen.units as f64;
            let margin_y = config.edge_safe_margin_y.max(0.0) * screen.units as f64;
            let left = screen.region.x as f64 + radius + margin_x;
            let right = screen.region.x as f64 + screen.region.width as f64 - radius - margin_x;
            let top = screen.region.y as f64 + radius + margin_y;
            let bottom = screen.region.y as f64 + screen.region.height as f64 - radius - margin_y;
            if config.edge_overflow_policy.eq_ignore_ascii_case("ScreenCenter")
                && (point.x < left || point.x > right || point.y < top || point.y > bottom) {
                center.x = screen.region.x as f64 + screen.region.width as f64 / 2.0;
                center.y = screen.region.y as f64 + screen.region.height as f64 / 2.0;
            } else {
                center.x = if left <= right { center.x.clamp(left, right) } else { screen.region.x as f64 + screen.region.width as f64 / 2.0 };
                center.y = if top <= bottom { center.y.clamp(top, bottom) } else { screen.region.y as f64 + screen.region.height as f64 / 2.0 };
            }
        }
        let activated = preview || (!gesture && !passive && trigger_activates(&trigger, &config, &held, 0.0, 0.0));
        let mut trail = Trail::default(); trail.push(egui::Vec2::ZERO, config.gesture_segment_sensitivity as f32);
        self.session = Some(Session { held, config, trigger, origin: point, center, cursor: point, screen, profile, layer_index, layer,
            selected: None, started, shown: activated.then(Instant::now), released: None, activated, gesture, cancelled: false, passive, preview_pressed: false, trail, last_switch: None });
        self.update_session();
        ctx.request_repaint();
        Ok(())
    }

    fn update_session(&mut self) {
        let Some(session) = &mut self.session else { return; };
        if session.cancelled || session.passive || session.released.is_some() { return; }
        let config = &session.config;
        let moved = egui::vec2((session.cursor.x - session.origin.x) as f32, (session.cursor.y - session.origin.y) as f32) / session.screen.units;
        if session.gesture {
            session.trail.push(moved, config.gesture_segment_sensitivity as f32);
            session.activated |= moved.length() >= config.gesture_segment_sensitivity as f32 || session.trail.is_cancelled();
        } else {
            session.activated |= trigger_activates(&session.trigger, config, &session.held, moved.length() as f64,
                session.started.elapsed().as_secs_f64() * 1000.0);
            if session.activated {
                let parent = config.lock_parent_sector_on_submenu.then_some(session.selected.map(|selected| selected.0)).flatten();
                session.selected = wheel::hit_for_parent(config, &session.layer, session.delta(), parent);
            }
        }
        if session.activated { session.shown.get_or_insert_with(Instant::now); }
    }

    fn switch_layer(&mut self, direction: i32) {
        let Some(session) = &mut self.session else { return; };
        if !session.activated || session.gesture || session.cancelled || session.released.is_some() { return; }
        if session.last_switch.is_some_and(|time| time.elapsed() < Duration::from_millis(100)) { return; }
        let count = session.config.profiles.get(session.profile).map(|profile| profile.layers.len().max(1)).unwrap_or(1);
        session.layer_index = (session.layer_index as i64 + i64::from(direction)).rem_euclid(count as i64) as usize;
        session.layer = session.config.resolved_layer(session.profile, session.layer_index);
        if let (Some(current), Some(pressed)) = (self.config.profiles.get_mut(session.profile), session.config.profiles.get(session.profile))
            && current.process_name == pressed.process_name && current.display_name == pressed.display_name
            && current.bound_processes == pressed.bound_processes && current.trigger == pressed.trigger && current.layers == pressed.layers {
            current.active_layer_index = session.layer_index;
        }
        session.selected = None;
        session.last_switch = Some(Instant::now());
        self.update_session();
    }

    fn cancel_session(&mut self, native_restored: bool, replay: impl FnOnce(Held, native::Point) -> Result<()>) -> Result<()> {
        if native_restored { self.restore.clear(); }
        let Some(session) = self.session.take() else { return Ok(()); };
        if session.activated || session.cancelled || session.held == Held::Preview { return Ok(()); }
        // Debounced releases are no longer owned by native hooks and therefore were not restored on Reset.
        if session.released.is_some() { return replay(session.held, session.cursor); }
        if !native_restored && !self.restore.contains(&session.held) { self.restore.push(session.held); }
        Ok(())
    }

    fn finish_session(&mut self, replay: impl FnOnce(Held, native::Point) -> Result<()>) -> Result<()> {
        let Some(session) = self.session.take() else { return Ok(()); };
        if session.cancelled { return Ok(()); }
        if !session.activated {
            return replay(session.held, session.cursor);
        }
        let config = &session.config;
        let action = if session.gesture {
            let pattern = session.trail.pattern();
            (!session.trail.is_cancelled() && !pattern.is_empty()).then(|| config.gesture_mappings.iter().find(|mapping| mapping.pattern == pattern).map(|mapping| mapping.action.clone())).flatten()
        } else if config.enable_outer_escape_cancel && session.delta().length() >
            (if config.outer_escape_distance > 0.0 { config.outer_escape_distance } else { config.wheel_radius * 1.5 }) as f32 {
            config.enable_cancel_action.then(|| config.cancel_action.clone())
        } else if session.delta().length() <= config.core_radius.max(config.core_deadzone_radius) as f32 {
            session.layer.enable_center_action.then(|| session.layer.center_action.clone()).flatten()
        } else {
            session.selected.and_then(|(sector, sub)| session.layer.actions.get(sector).and_then(|action| match sub {
                Some(sub) => action.sub_actions.get(sub).cloned(),
                None => Some(action.clone()),
            }))
        };
        if let Some(action) = action.filter(Action::is_configured) { self.submit(Work::Execute(action, Box::new(config.as_ref().clone())))?; }
        Ok(())
    }

    fn input(
        &mut self, event: native::InputEvent, ctx: &egui::Context,
        mut replay: impl FnMut(Held, native::Point) -> Result<()>,
    ) -> Result<()> {
        if event.injected { return Ok(()); }
        if event.kind == native::InputKind::Reset { return self.cancel_session(true, replay); }
        self.cursor = event.position;
        if event.captured {
            if let Some(index) = self.restore.iter().position(|held| held.matches_release(&event)) {
                return replay(self.restore.swap_remove(index), event.position);
            }
        }
        if let Some(selection) = &mut self.selection {
            selection.cursor = event.position;
            match &event.kind {
                native::InputKind::Down(button) if button == "LeftButton" => selection.start = Some(event.position),
                native::InputKind::Up(button) if button == "LeftButton" => self.finish_selection(ctx, false),
                native::InputKind::KeyDown(key) if key == "Escape" => self.finish_selection(ctx, true),
                native::InputKind::Move | native::InputKind::Down(_) | native::InputKind::Up(_)
                    | native::InputKind::KeyDown(_) | native::InputKind::KeyUp(_) | native::InputKind::Wheel(_)
                    | native::InputKind::Reset => {}
            }
            return Ok(());
        }
        if let native::InputKind::KeyDown(key) = &event.kind {
            if key == "Escape" && self.session.is_some() {
                if let Some(session) = &mut self.session { session.cancelled = true; }
                if self.session.as_ref().is_some_and(|session| session.held == Held::Preview) { self.session = None; }
                return Ok(());
            }
            if event.captured && key.as_str() == self.session.as_ref().map(|session| layer_switch_key(&session.config)).unwrap_or_else(|| layer_switch_key(&self.config)).as_ref() && self.session.as_ref().is_some_and(|session| session.activated && !session.gesture && !matches!(&session.held, Held::Key(held) if held.physical_key == event.physical_key)) {
                self.switch_layer(if event.modifiers[1] { -1 } else { 1 });
                return Ok(());
            }
        }
        if let native::InputKind::Down(button) = &event.kind
            && self.session.as_ref().is_some_and(|session| session.held == Held::Preview) {
            if button == "LeftButton" {
                if let Some(session) = &mut self.session { session.preview_pressed = true; session.cursor = event.position; }
            } else { self.session = None; }
            return Ok(());
        }
        if self.session.as_ref().is_some_and(|session| session.matches_release(&event) && (event.captured || session.held == Held::Preview)) {
            if let Some(session) = &mut self.session {
                session.cursor = event.position;
            }
            self.update_session();
            if self.session.as_ref().is_some_and(|session| session.config.enable_mouse_release_debounce) && matches!(&event.kind, native::InputKind::Up(button) if button == "RightButton") {
                if let Some(session) = &mut self.session { session.released = Some(Instant::now() + Duration::from_millis(session.config.mouse_release_debounce_ms.clamp(1, 100))); }
            } else { self.finish_session(&mut replay)?; }
            return Ok(());
        }
        match event.kind {
            native::InputKind::Move => {
                if let Some(session) = &mut self.session && session.released.is_none() { session.cursor = event.position; }
                self.update_session();
            }
            native::InputKind::Down(button) if event.captured => {
                if let Some(session) = &mut self.session
                    && matches!(&session.held, Held::Mouse(held) if held == &button)
                    && session.released.take().is_some() { return Ok(()); }
                if self.session.is_none() {
                    self.begin_session(Held::Mouse(button.clone()), event.activation, event.position, ctx).or_else(|error| {
                        replay(Held::Mouse(button), event.position).context(format!("{error:#}; restoring captured click"))?;
                        Err(error)
                    })?;
                } else {
                    let held = Held::Mouse(button);
                    if !self.restore.contains(&held) { self.restore.push(held); }
                }
            }
            native::InputKind::KeyDown(key) if event.captured => {
                let held = Held::Key(native::KeyPress { name: key, physical_key: event.physical_key, modifiers: event.modifiers });
                if self.session.is_none() { self.begin_session(held.clone(), event.activation, event.position, ctx).or_else(|error| {
                    replay(held.clone(), event.position).context(format!("{error:#}; restoring captured key"))?;
                    Err(error)
                })?; } else {
                    if !self.restore.contains(&held) { self.restore.push(held); }
                }
            }
            native::InputKind::Wheel(delta) if event.captured => {
                if self.session.as_ref().is_some_and(|session| session.config.layer_switch_trigger.eq_ignore_ascii_case("Wheel")) && delta != 0 { self.switch_layer(if delta > 0 { -1 } else { 1 }); }
            }
            native::InputKind::Down(_) => {}
            native::InputKind::Up(_) | native::InputKind::KeyDown(_) | native::InputKind::KeyUp(_) | native::InputKind::Wheel(_) | native::InputKind::Reset => {}
        }
        Ok(())
    }

    fn sync_policy(&self, refresh_config: bool) -> Result<()> {
        let mut policy = self.policy.write().map_err(|_| anyhow!("Input policy lock was poisoned"))?;
        if refresh_config && policy.config.as_ref() != &self.config { policy.config = Arc::new(self.config.clone()); }
        if policy.trigger != self.config.trigger { policy.trigger.clone_from(&self.config.trigger); }
        if policy.gesture_button != self.config.gesture_trigger_button { policy.gesture_button.clone_from(&self.config.gesture_trigger_button); }
        if policy.isolation_mode != self.config.isolation_mode { policy.isolation_mode.clone_from(&self.config.isolation_mode); }
        if policy.blacklist != self.config.blacklisted_processes { policy.blacklist.clone_from(&self.config.blacklisted_processes); }
        if policy.whitelist != self.config.whitelisted_processes { policy.whitelist.clone_from(&self.config.whitelisted_processes); }
        policy.gesture_enabled = self.config.gesture_enabled;
        policy.paused = self.state.paused || self.state.recording || self.selection.is_some() || self.ocr_busy;
        policy.disable_on_ctrl = self.config.disable_on_ctrl;
        policy.disable_on_shift = self.config.disable_on_shift;
        policy.disable_on_alt = self.config.disable_on_alt;
        policy.disable_on_full_screen = self.config.disable_on_full_screen;
        policy.wheel_active = self.session.as_ref().is_some_and(|session| session.activated && !session.gesture && !session.cancelled);
        let key = self.session.as_ref().map(|session| layer_switch_key(&session.config)).unwrap_or_else(|| layer_switch_key(&self.config));
        if policy.layer_switch_key.as_str() != key.as_ref() { policy.layer_switch_key = key.into_owned(); }
        Ok(())
    }

    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            let command = self.tray.as_ref().and_then(|tray| {
                if &event.id == tray.show.id() { Some(None) }
                else if &event.id == tray.pause.id() { Some(Some(ui::Command::Pause(tray.pause.is_checked()))) }
                else if &event.id == tray.quit.id() { Some(Some(ui::Command::Quit)) } else { None }
            });
            match command {
                Some(Some(command)) => { if let Err(error) = self.command(command, ctx) { self.error(format!("{error:#}"), ctx); } }
                Some(None) => self.show_settings(ctx),
                None => {}
            }
        }
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Action(Ok(message)) => {
                    let result = match message.as_str() {
                        "REQUEST:SEARCH" => self.request_search(String::new()),
                        "REQUEST:OCR" => self.begin_ocr(ctx),
                        "REQUEST:SETTINGS" => { self.show_settings(ctx); Ok(()) }
                        _ => { self.state.status = message; Ok(()) }
                    };
                    if let Err(error) = result { self.error(format!("{error:#}"), ctx); }
                }
                Reply::Action(Err(error)) | Reply::Launched(Err(error)) => self.error(format!("{error:#}"), ctx),
                Reply::Launched(Ok(())) => { self.state.status = self.text("已启动", "已啟動", "Launched", "起動しました").into(); }
                Reply::Ocr(result) => {
                    self.ocr_busy = false;
                    match result {
                        Ok(text) => { self.state.ocr_result = Some(text); self.aux_focus = true; if self.ocr_restore_settings { self.show_settings(ctx); } }
                        Err(error) => self.error(format!("OCR: {error:#}"), ctx),
                    }
                    self.ocr_restore_settings = false;
                }
                Reply::Indexed(Ok(count)) => { if self.state.status.is_empty() { self.state.status = format!("Search index: {count}"); } }
                Reply::Indexed(Err(error)) => { self.search = None; self.error(format!("Search index: {error:#}"), ctx); }
                Reply::Search(revision, entries) => { if revision == self.search_revision { self.state.search_entries = entries; } }
                Reply::Plugins(list) => self.state.set_plugin_list(list),
            }
        }
        while let Ok(event) = self.events.try_recv() {
            if let Err(error) = self.input(event, ctx, Held::replay) { self.error(format!("{error:#}"), ctx); }
            if let Err(error) = self.sync_policy(false) { self.error(format!("{error:#}"), ctx); }
        }
        self.update_session();
        if self.session.as_ref().is_some_and(|session| session.released.is_some_and(|deadline| Instant::now() >= deadline))
            && let Err(error) = self.finish_session(Held::replay) { self.error(format!("{error:#}"), ctx); }
        if self.capture_pending.as_ref().is_some_and(|(_, deadline)| Instant::now() >= *deadline)
            && let Some((region, _)) = self.capture_pending.take()
            && let Err(error) = self.submit(Work::Ocr(region, self.config.ocr_config.clone())) {
                self.ocr_busy = false;
                self.error(format!("{error:#}"), ctx);
            }
        if let Err(error) = self.sync_policy(false) { self.error(format!("{error:#}"), ctx); }
        if self.reveal_error && self.session.is_none() && self.selection.is_none() && !self.ocr_busy { self.show_settings(ctx); }
        if self.hidden && (self.children_painted || self.session.as_ref().is_some_and(|session| session.activated && !session.cancelled)
            || self.selection.is_some() || self.state.search_open || self.state.ocr_result.is_some()) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::RequestPaintWhileHidden);
        }
        ctx.request_repaint_after(Duration::from_millis(if self.session.is_some() || self.selection.is_some() || self.capture_pending.is_some() { 8 } else { 50 }));
    }

    fn overlay(&self, ctx: &egui::Context) {
        if let Some(session) = &self.session && session.activated && !session.cancelled {
            let interactive = session.held == Held::Preview;
            let builder = session.screen.builder(ctx, "StarPie Wheel", interactive).with_active(false);
            ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("starpie-wheel"), builder, |ctx, _| {
                #[cfg(target_os = "windows")]
                session.screen.place(ctx);
                let mut root = viewport_root(ctx, "wheel_root");
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::TRANSPARENT)).show(&mut root, |ui| {
                    let zoom = ctx.zoom_factor();
                    if session.gesture {
                        let origin = session.screen.local(session.origin, zoom);
                        for points in session.trail.points.windows(2) {
                            ui.painter().line_segment([origin + points[0] / zoom, origin + points[1] / zoom], egui::Stroke::new(3.0 / zoom, egui::Color32::from_rgb(99, 87, 211)));
                        }
                        let offset = match session.config.gesture_hint_placement.as_str() {
                            "U" => egui::vec2(0.0, -40.0), "D" => egui::vec2(0.0, 40.0),
                            "L" => egui::vec2(-60.0, 0.0), "R" => egui::vec2(60.0, 0.0),
                            "UL" => egui::vec2(-60.0, -40.0), "UR" => egui::vec2(60.0, -40.0),
                            "DL" => egui::vec2(-60.0, 40.0), "DR" => egui::vec2(60.0, 40.0),
                            _ => egui::vec2(36.0, 28.0),
                        };
                        ui.painter().text(session.screen.local(session.cursor, zoom) + offset / zoom, egui::Align2::CENTER_CENTER,
                            session.trail.pattern(), egui::FontId::proportional(18.0 / zoom), egui::Color32::from_rgb(99, 87, 211));
                    } else {
                        let duration = match session.config.animation_speed.as_str() {
                            "Elegant" => 240.0, "Fast" => 90.0, "Custom" => session.config.custom_animation_duration_ms.max(0.0), _ => 160.0,
                        };
                        let progress = if duration <= 0.0 { 1.0 } else {
                            (session.shown.map(|shown| shown.elapsed().as_secs_f64() * 1000.0 / duration).unwrap_or(1.0)).clamp(0.0, 1.0) as f32
                        };
                        let scale = 0.86 + 0.14 * (1.0 - (1.0 - progress).powi(3));
                        wheel::paint_at(ui.painter(), session.screen.local(session.center, zoom), &session.config, &session.layer, session.selected, scale / zoom);
                    }
                });
            });
        }
    }

    fn selection_ui(&mut self, ctx: &egui::Context) {
        let Some(selection) = &self.selection else { return; };
        let mut cancel = false;
        for (index, screen) in selection.screens.iter().enumerate() {
            ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(("starpie-ocr-selection", index)), screen.builder(ctx, "StarPie OCR", index == 0).with_mouse_passthrough(false), |ctx, _| {
                #[cfg(target_os = "windows")]
                screen.place(ctx);
                if ctx.input(|input| input.viewport().close_requested() || input.key_pressed(egui::Key::Escape)) { cancel = true; }
                let mut root = viewport_root(ctx, "ocr_selection_root");
                egui::CentralPanel::default().frame(egui::Frame::NONE.fill(egui::Color32::from_black_alpha(48))).show(&mut root, |ui| {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
                    let zoom = ctx.zoom_factor();
                    if let Some(start) = selection.start {
                        let rect = egui::Rect::from_two_pos(screen.local(start, zoom), screen.local(selection.cursor, zoom));
                        ui.painter().rect_stroke(rect, 0.0, egui::Stroke::new(2.0, egui::Color32::LIGHT_BLUE), egui::StrokeKind::Inside);
                        if let Some(region) = region_between(start, selection.cursor) {
                            ui.painter().text(rect.left_top(), egui::Align2::LEFT_BOTTOM, format!("{} × {}", region.width, region.height), egui::FontId::proportional(16.0), egui::Color32::WHITE);
                        }
                    }
                    ui.painter().text(ui.max_rect().center_top() + egui::vec2(0.0, 32.0), egui::Align2::CENTER_TOP, &self.state.status, egui::FontId::proportional(18.0), egui::Color32::WHITE);
                });
            });
        }
        if cancel { self.finish_selection(ctx, true); }
    }

    fn auxiliary_ui(&mut self, ctx: &egui::Context) {
        if !self.hidden || self.selection.is_some() || self.ocr_busy || (!self.state.search_open && self.state.ocr_result.is_none()) { return; }
        let focus = std::mem::take(&mut self.aux_focus);
        let mut commands = Vec::new();
        let title = if self.state.search_open { self.text("快速搜索", "快速搜尋", "Quick search", "クイック検索") }
            else { self.text("识别结果", "識別結果", "OCR result", "認識結果") };
        ctx.show_viewport_immediate(egui::ViewportId::from_hash_of("starpie-auxiliary"), egui::ViewportBuilder::default()
            .with_title(format!("StarPie · {title}")).with_inner_size([self.config.quick_search_width.max(400.0) as f32, self.config.quick_search_height.max(300.0) as f32])
            .with_min_inner_size([360.0, 240.0]).with_active(true).with_window_level(egui::WindowLevel::AlwaysOnTop), |ctx, _| {
            if focus { ctx.send_viewport_cmd(egui::ViewportCommand::Focus); }
            if ctx.input(|input| input.viewport().close_requested() || input.key_pressed(egui::Key::Escape)) {
                self.state.search_open = false; self.state.ocr_result = None;
            }
            let mut root = viewport_root(ctx, "auxiliary_root");
            egui::CentralPanel::default().show(&mut root, |ui| {
                if self.state.search_open {
                    let response = ui.add(egui::TextEdit::singleline(&mut self.state.search_query).desired_width(f32::INFINITY));
                    if focus { response.request_focus(); }
                    if response.changed() { commands.push(ui::Command::Search(self.state.search_query.clone())); }
                    let mut categories: Vec<_> = self.state.search_entries.iter().map(|entry| entry.category.clone()).collect();
                    categories.sort(); categories.dedup();
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.state.search_category, String::new(), "All / 全部");
                        for category in categories { ui.selectable_value(&mut self.state.search_category, category.clone(), category); }
                    });
                    let enter = ctx.input(|input| input.key_pressed(egui::Key::Enter));
                    let mut launched = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for (index, entry) in self.state.search_entries.iter().filter(|entry| self.state.search_category.is_empty() || self.state.search_category == entry.category).enumerate() {
                            if ui.selectable_label(false, format!("{}\n{}", entry.name, entry.path.display())).clicked() || (enter && index == 0) { launched = Some(entry.clone()); }
                        }
                    });
                    if let Some(entry) = launched { commands.push(ui::Command::LaunchEntry(entry)); }
                }
                if let Some(text) = &mut self.state.ocr_result {
                    if ui.button("Copy / 复制").clicked() { ctx.copy_text(text.clone()); }
                    ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(14));
                }
                if !self.state.status.is_empty() { ui.separator(); ui.label(&self.state.status); }
            });
        });
        for command in commands { if let Err(error) = self.command(command, ctx) { self.error(format!("{error:#}"), ctx); } }
    }
}

fn layer_switch_key(config: &Config) -> Cow<'static, str> {
    if config.layer_switch_trigger.eq_ignore_ascii_case("Wheel") { return "Wheel".into(); }
    if !config.layer_switch_trigger.eq_ignore_ascii_case("CustomKey") { return "Tab".into(); }
    match config.layer_switch_vk_code {
        8 => "Backspace".into(), 9 => "Tab".into(), 13 => "Enter".into(), 16 | 160 | 161 => "Shift".into(),
        17 | 162 | 163 => "Ctrl".into(), 18 | 164 | 165 => "Alt".into(), 27 => "Escape".into(), 32 => "Space".into(),
        33 => "PageUp".into(), 34 => "PageDown".into(), 35 => "End".into(), 36 => "Home".into(),
        37 => "Left".into(), 38 => "Up".into(), 39 => "Right".into(), 40 => "Down".into(),
        45 => "Insert".into(), 46 => "Delete".into(), 91 | 92 => "Meta".into(),
        code @ 48..=57 => Cow::Borrowed(&"0123456789"[(code - 48) as usize..(code - 47) as usize]),
        code @ 65..=90 => Cow::Borrowed(&"ABCDEFGHIJKLMNOPQRSTUVWXYZ"[(code - 65) as usize..(code - 64) as usize]),
        code @ 112..=135 => Cow::Borrowed(["F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
            "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24"][(code - 112) as usize]),
        code => Cow::Owned(format!("VK{code}")),
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if !self.quitting && ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::CancelClose);
            if let Err(error) = self.hide_settings(ctx) { self.error(format!("{error:#}"), ctx); }
        }
        self.poll(ctx);
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        if !self.hidden {
            let commands = ui::show(&ctx, &mut self.config, &mut self.state);
            for command in commands { if let Err(error) = self.command(command, &ctx) { self.error(format!("{error:#}"), &ctx); } }
            if let Err(error) = self.sync_policy(true) { self.error(format!("{error:#}"), &ctx); }
        }
        // One final hidden paint retires child windows before OCR captures or an action runs.
        self.children_painted = self.session.as_ref().is_some_and(|session| session.activated && !session.cancelled)
            || self.selection.is_some() || (self.hidden && (self.state.search_open || self.state.ocr_result.is_some()));
        self.overlay(&ctx);
        self.selection_ui(&ctx);
        self.auxiliary_ui(&ctx);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] { [0.0, 0.0, 0.0, 0.0] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ocr_selection_is_direction_independent_and_bounded() {
        assert_eq!(region_between(native::Point { x: 20.0, y: 30.0 }, native::Point { x: -10.0, y: -20.0 }),
            Some(ocr::Region { x: -10, y: -20, width: 30, height: 50 }));
        assert!(region_between(native::Point::default(), native::Point { x: 1.0, y: 1.0 }).is_none());
        assert!(region_between(native::Point::default(), native::Point { x: 100_000.0, y: 100_000.0 }).is_none());
        assert!(region_between(native::Point::default(), native::Point { x: f64::INFINITY, y: 10.0 }).is_none());
    }

    #[test]
    fn only_matching_releases_finish_a_session() {
        let held = Held::Mouse("RightButton".into());
        let mut session = Session { held, config: Arc::new(Config::default()), trigger: Config::default().trigger, origin: native::Point::default(), center: native::Point::default(), cursor: native::Point::default(),
            screen: Screen { region: ocr::Region { x: 0, y: 0, width: 100, height: 100 }, units: 1.0 },
            profile: 0, layer_index: 0, layer: Config::default().resolved_layer(0, 0), selected: None,
            started: Instant::now(), shown: None, released: None, activated: false, gesture: false, cancelled: false, passive: false, preview_pressed: false,
            trail: Trail::default(), last_switch: None };
        assert!(session.matches_release(&input_event(native::InputKind::Up("RightButton".into()), true)));
        assert!(!session.matches_release(&input_event(native::InputKind::Up("LeftButton".into()), true)));
        assert!(!session.matches_release(&input_event(native::InputKind::KeyUp("RightButton".into()), true)));
        session.held = Held::Preview;
        assert!(!session.matches_release(&input_event(native::InputKind::Up("LeftButton".into()), true)));
        session.preview_pressed = true;
        assert!(session.matches_release(&input_event(native::InputKind::Up("LeftButton".into()), true)));
    }

    #[test]
    fn custom_layer_key_uses_the_native_hook_key_names() {
        let mut config = Config::default();
        config.layer_switch_trigger = "CustomKey".into();
        config.layer_switch_vk_code = 112;
        assert_eq!(layer_switch_key(&config), "F1");
        config.layer_switch_vk_code = 37;
        assert_eq!(layer_switch_key(&config), "Left");
    }

    fn held_key(name: &str) -> Held {
        Held::Key(native::KeyPress { name: name.into(), physical_key: 0, modifiers: [false; 4] })
    }

    fn input_app(held: Held) -> App {
        let config = Config::default();
        let policy = native::HookPolicy {
            trigger: config.trigger.clone(), config: Arc::new(config.clone()), gesture_enabled: false, gesture_button: String::new(), paused: false,
            disable_on_ctrl: false, disable_on_shift: false, disable_on_alt: false, disable_on_full_screen: false,
            isolation_mode: String::new(), blacklist: Vec::new(), whitelist: Vec::new(),
            wheel_active: false, layer_switch_key: String::new(),
        };
        let (_, events) = mpsc::channel();
        let (_, replies) = mpsc::channel();
        let point = native::Point { x: 20.0, y: 30.0 };
        let session = Session {
            held, config: Arc::new(config.clone()), trigger: config.trigger.clone(), origin: point, center: point, cursor: point,
            screen: Screen { region: ocr::Region { x: 0, y: 0, width: 100, height: 100 }, units: 1.0 },
            profile: 0, layer_index: 0, layer: config.resolved_layer(0, 0), selected: None,
            started: Instant::now(), shown: None, released: None, activated: false, gesture: false,
            cancelled: false, passive: false, preview_pressed: false, trail: Trail::default(), last_switch: None,
        };
        App {
            config, path: PathBuf::new(), state: ui::State::default(), plugins: None, reviewed_plugin: None,
            policy: Arc::new(RwLock::new(policy)), events, _hooks: None, tray: None, hidden: true, quitting: false,
            cursor: point, session: Some(session), restore: Vec::new(), children_painted: false, reveal_error: false,
            selection: None, capture_pending: None, ocr_restore_settings: false, ocr_busy: false,
            worker: None, search: None, search_revision: 0, replies, aux_focus: false,
        }
    }

    fn input_event(kind: native::InputKind, captured: bool) -> native::InputEvent {
        native::InputEvent { kind, position: native::Point { x: 21.0, y: 31.0 },
            modifiers: [false; 4], physical_key: 0, injected: false, captured, activation: None }
    }

    #[test]
    fn cancelled_pending_input_is_replayed_once_on_real_release_even_during_ocr() {
        for (held, release) in [
            (Held::Mouse("RightButton".into()), native::InputKind::Up("RightButton".into())),
            (held_key("F8"), native::InputKind::KeyUp("F8".into())),
        ] {
            let mut app = input_app(held.clone());
            let mut replayed = Vec::new();
            app.cancel_session(false, |held, point| { replayed.push((held, point)); Ok(()) }).unwrap();
            assert!(app.session.is_none());
            assert_eq!(app.restore, [held.clone()]);
            assert!(replayed.is_empty());
            app.selection = Some(Selection { screens: Vec::new(), start: None, cursor: app.cursor, restore_settings: false });
            let ctx = egui::Context::default();
            let release = input_event(release, true);
            app.input(release.clone(), &ctx, |held, point| { replayed.push((held, point)); Ok(()) }).unwrap();
            assert_eq!(replayed, [(held, release.position)]);
            assert!(app.restore.is_empty());
            app.input(release, &ctx, |_, _| panic!("input replayed twice")).unwrap();
            assert!(app.selection.is_some());
        }
    }

    #[test]
    fn cancelling_released_input_replays_immediately_but_never_executes_activated_sessions() {
        for held in [Held::Mouse("RightButton".into()), held_key("F8")] {
            for native_restored in [false, true] {
                let mut app = input_app(held.clone());
                let point = app.session.as_ref().unwrap().cursor;
                app.session.as_mut().unwrap().released = Some(Instant::now() + Duration::from_secs(1));
                let mut replayed = Vec::new();
                app.cancel_session(native_restored, |held, point| { replayed.push((held, point)); Ok(()) }).unwrap();
                assert_eq!(replayed, [(held.clone(), point)]);
                assert!(app.session.is_none());
                assert!(app.restore.is_empty());
                app.cancel_session(native_restored, |_, _| panic!("released input replayed twice")).unwrap();
            }
        }
        for released in [false, true] {
            let mut app = input_app(Held::Mouse("RightButton".into()));
            let session = app.session.as_mut().unwrap();
            session.activated = true;
            session.layer.enable_center_action = true;
            session.layer.center_action = Some(Action { kind: "Text".into(), parameter: "must not execute".into(), ..Action::default() });
            session.released = released.then(Instant::now);
            let (sender, receiver) = mpsc::sync_channel(1);
            app.worker = Some(sender);
            app.cancel_session(false, |_, _| panic!("activated input must not replay")).unwrap();
            assert!(app.session.is_none());
            assert!(app.restore.is_empty());
            assert!(receiver.try_recv().is_err());
        }
    }

    #[test]
    fn reset_cancels_session_and_forgets_native_restored_holds_without_replaying() {
        let ctx = egui::Context::default();
        for activated in [false, true] {
            let mut app = input_app(Held::Mouse("RightButton".into()));
            app.session.as_mut().unwrap().activated = activated;
            app.restore.push(held_key("F8"));
            let cursor = app.cursor;
            app.input(input_event(native::InputKind::Reset, false), &ctx,
                |_, _| panic!("native already restored this input")).unwrap();
            assert!(app.session.is_none());
            assert!(app.restore.is_empty());
            assert_eq!(app.cursor, cursor);
            for release in [native::InputKind::Up("RightButton".into()), native::InputKind::KeyUp("F8".into())] {
                app.input(input_event(release, false), &ctx, |_, _| panic!("uncaptured release replayed")).unwrap();
            }
            app.sync_policy(true).unwrap();
            assert!(!app.policy.read().unwrap().wheel_active);
        }
    }

    #[test]
    fn reset_settles_a_release_already_removed_from_native_ownership() {
        let mut app = input_app(Held::Mouse("RightButton".into()));
        app.config.enable_mouse_release_debounce = true;
        app.config.long_press_trigger = false;
        app.config.drag_threshold = 100.0;
        let ctx = egui::Context::default();
        let release = input_event(native::InputKind::Up("RightButton".into()), true);
        let point = release.position;
        app.input(release, &ctx, |_, _| panic!("debounced input replayed before settlement")).unwrap();
        assert!(app.session.as_ref().unwrap().released.is_some());
        app.restore.push(held_key("F8"));
        let mut replayed = Vec::new();
        app.input(input_event(native::InputKind::Reset, false), &ctx,
            |held, point| { replayed.push((held, point)); Ok(()) }).unwrap();
        assert_eq!(replayed, [(Held::Mouse("RightButton".into()), point)]);
        assert!(app.session.is_none());
        assert!(app.restore.is_empty());
    }
    #[test]
    fn pausing_pending_click_keeps_its_release_replayable() {
        let mut app = input_app(Held::Mouse("RightButton".into()));
        let ctx = egui::Context::default();
        app.command(ui::Command::Pause(true), &ctx).unwrap();
        let mut replayed = Vec::new();
        app.input(input_event(native::InputKind::Up("RightButton".into()), true), &ctx,
            |held, _| { replayed.push(held); Ok(()) }).unwrap();
        assert_eq!(replayed, [Held::Mouse("RightButton".into())]);
        assert!(app.session.is_none());
        assert!(app.restore.is_empty());
    }

    #[test]
    fn explicit_modes_and_legacy_mapping_do_not_compete() {
        use crate::model::TriggerMode;
        let mut config = Config::default();
        let mut trigger = config.trigger.clone();
        let mouse = Held::Mouse("RightButton".into());
        let keyboard = held_key("F8");
        for held in [&mouse, &keyboard] {
            trigger.mode = Some(TriggerMode::Hold);
            assert!(!trigger_activates(&trigger, &config, held, 1000.0, 1.0));
            assert!(trigger_activates(&trigger, &config, held, 0.0, 450.0));
            trigger.mode = Some(TriggerMode::HoldThenDrag);
            assert!(!trigger_activates(&trigger, &config, held, 1000.0, 1.0));
            assert!(!trigger_activates(&trigger, &config, held, 0.0, 450.0));
            assert!(trigger_activates(&trigger, &config, held, 25.0, 450.0));
            trigger.mode = Some(TriggerMode::Drag);
            assert!(!trigger_activates(&trigger, &config, held, 0.0, 450.0));
            assert!(trigger_activates(&trigger, &config, held, 25.0, 1.0));
            trigger.mode = Some(TriggerMode::Immediate);
            assert!(trigger_activates(&trigger, &config, held, 0.0, 0.0));
        }
        trigger.mode = None;
        assert!(!trigger_activates(&trigger, &config, &mouse, 0.0, 450.0));
        assert!(trigger_activates(&trigger, &config, &keyboard, 0.0, 0.0));
        config.long_press_trigger = true;
        assert!(trigger_activates(&trigger, &config, &mouse, 25.0, 1.0));
        assert!(trigger_activates(&trigger, &config, &mouse, 0.0, 450.0));
        assert!(!trigger_activates(&trigger, &config, &keyboard, 0.0, 1.0));
        config.long_press_trigger = false;
        assert!(trigger_activates(&trigger, &config, &Held::Mouse("LeftButton".into()), 0.0, 450.0));
    }

    #[test]
    fn pending_click_replays_once_and_inflight_mode_ignores_config_edits() {
        let mut app = input_app(Held::Mouse("RightButton".into()));
        let session = app.session.as_mut().unwrap();
        session.trigger.mode = Some(crate::model::TriggerMode::Hold);
        session.started = Instant::now();
        Arc::make_mut(&mut session.config).enable_mouse_release_debounce = false;
        app.config.trigger.mode = Some(crate::model::TriggerMode::Immediate);
        app.config.drag_threshold = 1.0;
        app.session.as_mut().unwrap().cursor.x += 100.0;
        app.update_session();
        assert!(!app.session.as_ref().unwrap().activated);
        let ctx = egui::Context::default();
        let mut replayed = Vec::new();
        let release = input_event(native::InputKind::Up("RightButton".into()), true);
        app.input(release.clone(), &ctx, |held, _| { replayed.push(held); Ok(()) }).unwrap();
        app.input(release, &ctx, |_, _| panic!("click restored twice")).unwrap();
        assert_eq!(replayed, [Held::Mouse("RightButton".into())]);
        assert!(app.session.is_none());
    }

    #[test]
    fn negative_screen_coordinates_and_fractional_regions_stay_in_logical_space() {
        let screen = Screen { region: ocr::Region { x: -1920, y: -180, width: 1920, height: 1080 }, units: 1.0 };
        let point = native::Point { x: -1919.5, y: -179.5 };
        assert!(screen.contains(point));
        assert!(!screen.contains(native::Point { x: 0.0, y: 0.0 }));
        assert_eq!(screen.local(point, 1.0), egui::pos2(0.5, 0.5));
        assert_eq!(screen.local(point, 2.0), egui::pos2(0.25, 0.25));
        assert_eq!(region_between(native::Point { x: -10.2, y: -20.1 }, native::Point { x: 10.1, y: 5.2 }),
            Some(ocr::Region { x: -11, y: -21, width: 22, height: 27 }));
    }

    #[test]
    fn named_wheel_release_executes_snapshotted_layer_after_profile_is_removed() {
        let mut app = input_app(held_key("F9"));
        let mut pressed_config = Config::default();
        pressed_config.profiles.push(crate::model::Profile { process_name: "editor".into(), display_name: "Tools".into(), ..Default::default() });
        let snapshot = Arc::new(pressed_config);
        let session = app.session.as_mut().unwrap();
        session.config = Arc::clone(&snapshot);
        session.profile = 1;
        session.layer = snapshot.resolved_layer(1, 0);
        session.layer.enable_center_action = true;
        session.layer.center_action = Some(Action { kind: "PasteText".into(), parameter: "snapshot".into(), ..Default::default() });
        session.activated = true;
        app.config.profiles.clear();
        let (sender, receiver) = mpsc::sync_channel(1);
        app.worker = Some(sender);
        app.input(input_event(native::InputKind::KeyUp("F9".into()), true), &egui::Context::default(),
            |_, _| panic!("activated shortcut must not replay")).unwrap();
        let Work::Execute(action, config) = receiver.recv().unwrap() else { panic!("wrong work kind"); };
        assert_eq!(action.parameter, "snapshot");
        assert_eq!(config.profiles[1].display_name, "Tools");
        assert!(app.session.is_none());
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn layer_switch_uses_the_press_snapshot_and_only_persists_to_the_same_profile() {
        let mut app = input_app(held_key("F8"));
        app.config.profiles[0].layers = vec![Layer::default(), Layer { name: "Tools".into(), ..Default::default() }];
        let session = app.session.as_mut().unwrap();
        session.config = Arc::new(app.config.clone());
        session.activated = true;
        app.switch_layer(1);
        assert_eq!(app.session.as_ref().unwrap().layer_index, 1);
        assert_eq!(app.config.profiles[0].active_layer_index, 1);
        app.config.profiles[0].display_name = "Replacement".into();
        app.config.profiles[0].layers.push(Layer::default());
        app.session.as_mut().unwrap().last_switch = None;
        app.switch_layer(1);
        assert_eq!(app.session.as_ref().unwrap().layer_index, 0);
        assert_eq!(app.config.profiles[0].active_layer_index, 1);
    }

    #[test]
    fn revealing_settings_disarms_pending_input_and_preserves_release_ownership() {
        for activated in [false, true] {
            let mut app = input_app(Held::Mouse("RightButton".into()));
            let session = app.session.as_mut().unwrap();
            session.activated = activated;
            Arc::make_mut(&mut session.config).enable_mouse_release_debounce = false;
            let ctx = egui::Context::default();
            app.show_settings(&ctx);
            assert!(!app.hidden);
            app.session.as_mut().unwrap().cursor.x += 1000.0;
            app.update_session();
            let mut replayed = Vec::new();
            app.input(input_event(native::InputKind::Up("RightButton".into()), true), &ctx,
                |held, _| { replayed.push(held); Ok(()) }).unwrap();
            assert_eq!(replayed.len(), usize::from(!activated));
            assert!(app.session.is_none());
            assert!(app.restore.is_empty());
        }
    }

    #[test]
    fn pending_chord_replay_preserves_pressed_modifiers_without_releasing_live_modifiers() {
        for cancelled in [false, true] {
            for ctrl_still_pressed in [false, true] {
                let pressed = native::KeyPress { name: "F8".into(), physical_key: 100,
                    modifiers: [true, false, false, false] };
                let mut app = input_app(Held::Key(pressed));
                let session = app.session.as_mut().unwrap();
                session.trigger.mode = Some(crate::model::TriggerMode::Hold);
                Arc::make_mut(&mut session.config).enable_mouse_release_debounce = false;
                if cancelled { app.cancel_session(false, |_, _| panic!("not yet released")).unwrap(); }
                let mut release = input_event(native::InputKind::KeyUp("F8".into()), true);
                release.physical_key = 100;
                release.modifiers = [ctrl_still_pressed, false, false, false];
                let mut emitted = Vec::new();
                app.input(release.clone(), &egui::Context::default(), |held, _| {
                    let Held::Key(key) = held else { panic!("wrong replay kind"); };
                    native::replay_key_with(&key, release.modifiers, [59, 56, 58, 55], true,
                        |code, down| { emitted.push((code, down)); Ok(()) })
                }).unwrap();
                let expected = if ctrl_still_pressed { vec![(100, true), (100, false)] }
                    else { vec![(59, true), (100, true), (100, false), (59, false)] };
                assert_eq!(emitted, expected, "cancelled={cancelled}, ctrl_still_pressed={ctrl_still_pressed}");
                assert!(app.session.is_none());
                assert!(app.restore.is_empty());
            }
        }
    }

    #[test]
    fn left_and_right_modifier_releases_keep_their_physical_owner() {
        for right_first in [false, true] {
            let left = native::KeyPress { name: "Shift".into(), physical_key: 56, modifiers: [false, true, false, false] };
            let mut app = input_app(Held::Key(left));
            let session = app.session.as_mut().unwrap();
            session.activated = true;
            session.layer.enable_center_action = true;
            session.layer.center_action = Some(Action { kind: "PasteText".into(), parameter: "left owner".into(), ..Default::default() });
            let (sender, receiver) = mpsc::sync_channel(1);
            app.worker = Some(sender);
            let ctx = egui::Context::default();
            let mut right_down = input_event(native::InputKind::KeyDown("Shift".into()), true);
            right_down.physical_key = 60;
            right_down.modifiers = [false, true, false, false];
            app.input(right_down, &ctx, |_, _| panic!("no release yet")).unwrap();
            let mut restored = Vec::new();
            for code in if right_first { [60, 56] } else { [56, 60] } {
                let mut release = input_event(native::InputKind::KeyUp("Shift".into()), true);
                release.physical_key = code;
                app.input(release, &ctx, |held, _| {
                    let Held::Key(key) = held else { panic!("wrong replay kind"); };
                    restored.push(key.physical_key); Ok(())
                }).unwrap();
                if code == 56 {
                    assert!(app.session.is_none(), "left release must finish the left-owned wheel");
                    let Work::Execute(action, _) = receiver.try_recv().unwrap() else { panic!("wrong work kind"); };
                    assert_eq!(action.parameter, "left owner");
                } else if right_first {
                    assert!(app.session.is_some(), "right release must not finish the left-owned wheel");
                    assert!(receiver.try_recv().is_err());
                }
            }
            assert_eq!(restored, [60]);
            assert!(app.restore.is_empty());
        }
    }

}
