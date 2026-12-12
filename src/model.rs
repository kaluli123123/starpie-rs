use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub type Extras = BTreeMap<String, Value>;

fn null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct Action {
    #[serde(rename = "Type")]
    pub kind: String,
    #[serde(deserialize_with = "null_default")]
    pub name: String,
    pub parameter: String,
    pub arguments: String,
    pub icon_key: String,
    pub custom_icon_svg: String,
    pub command_terminal: String,
    pub browser_choice: String,
    pub browser_path: String,
    #[serde(deserialize_with = "null_default")]
    pub inherit_app_icon_path: String,
    pub run_as_standard_user: bool,
    #[serde(deserialize_with = "null_default")]
    pub layout_mode: String,
    #[serde(deserialize_with = "null_default")]
    pub custom_text_color: String,
    #[serde(deserialize_with = "null_default")]
    pub custom_font_family: String,
    #[serde(deserialize_with = "null_default")]
    pub custom_text_placement: String,
    pub custom_icon_size: Option<f64>,
    pub custom_font_size: Option<f64>,
    pub custom_text_offset_x: Option<f64>,
    pub custom_text_offset_y: Option<f64>,
    #[serde(deserialize_with = "null_default")]
    pub sub_actions: Vec<Action>,
    pub plugin_action_ref: Option<PluginActionRef>,
    #[serde(deserialize_with = "null_default")]
    pub extension_data: BTreeMap<String, String>,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for Action {
    fn default() -> Self {
        Self {
            kind: "Hotkey".into(), name: String::new(), parameter: String::new(),
            arguments: String::new(), icon_key: String::new(), custom_icon_svg: String::new(),
            command_terminal: if cfg!(target_os = "windows") { "cmd" } else { "direct" }.into(),
            browser_choice: "Default".into(), browser_path: String::new(),
            inherit_app_icon_path: String::new(), run_as_standard_user: false,
            layout_mode: "Inherit".into(), custom_text_color: String::new(),
            custom_font_family: String::new(), custom_text_placement: "Inherit".into(),
            custom_icon_size: None, custom_font_size: None, custom_text_offset_x: None,
            custom_text_offset_y: None, sub_actions: Vec::new(), plugin_action_ref: None,
            extension_data: BTreeMap::new(), extras: Extras::new(),
        }
    }
}

impl Action {
    pub fn is_configured(&self) -> bool {
        if self.kind.trim().is_empty() || self.kind.eq_ignore_ascii_case("None")
            || self.kind.eq_ignore_ascii_case("Inherit")
        {
            return false;
        }
        if !self.kind.eq_ignore_ascii_case("Hotkey") {
            return true;
        }
        !self.parameter.trim().is_empty() || !self.inherit_app_icon_path.trim().is_empty()
            || !self.custom_icon_svg.trim().is_empty() || !self.icon_key.trim().is_empty()
            || self.sub_actions.iter().any(Action::is_configured) || !placeholder_name(&self.name)
    }

    fn normalize(&mut self, depth: usize) -> Result<()> {
        ensure!(depth <= 32, "Action nesting exceeds 32 levels");
        if self.kind.trim().is_empty() { self.kind = "Hotkey".into(); }
        for value in [self.custom_icon_size, self.custom_font_size,
            self.custom_text_offset_x, self.custom_text_offset_y].into_iter().flatten()
        {
            ensure!(value.is_finite(), "Action appearance contains a non-finite number");
        }
        for action in &mut self.sub_actions { action.normalize(depth + 1)?; }
        Ok(())
    }
}

fn placeholder_name(name: &str) -> bool {
    let name = name.trim();
    name.is_empty()
        || ["快捷动作", "未命名动作", "手势动作", "文件夹", "截屏识字", "快捷键", "启动程序",
            "取消动作", "复制文件/文件夹路径", "打开文件夹", "開啟資料夾", "Open Folder", "フォルダー",
            "打开网址", "開啟網址", "Open URL", "URLを開く", "切换窗口", "切換視窗",
            "Switch Window", "ウィンドウ切替", "平铺窗口", "平鋪視窗", "Tile Windows", "ウィンドウを並べる",
            "插件动作", "外掛動作", "Plugin Action", "プラグイン動作", "窗口置顶/取消置顶",
            "視窗置頂/取消置頂", "Toggle Always-on-Top", "最前面表示の切替", "窗口移到下一屏",
            "視窗移到下一螢幕", "Move to Next Monitor", "次のモニターへ移動",
            "还原所有窗口（回到平铺前）", "還原所有視窗（回到平鋪前）",
            "Restore all windows (pre-tile state)", "すべてのウィンドウを元に戻す（並べる前の状態）"].contains(&name)
        || ["扇区 ", "动作 ", "子动作 "].iter().any(|prefix| name.starts_with(prefix))
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct PluginActionRef {
    pub plugin_id: String,
    pub action_id: String,
    #[serde(flatten)]
    pub extras: Extras,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum TriggerMode { Drag, Hold, HoldThenDrag, Immediate }

impl TriggerMode {
    pub fn activates(self, distance: f64, elapsed_ms: f64, threshold: f64, delay_ms: f64) -> bool {
        match self {
            Self::Drag => distance >= threshold,
            Self::Hold => elapsed_ms >= delay_ms,
            Self::HoldThenDrag => elapsed_ms >= delay_ms && distance >= threshold,
            Self::Immediate => true,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct Trigger {
    pub trigger_type: String,
    pub mouse_button: String,
    pub key: String,
    pub vk_code: u32,
    pub require_ctrl: bool,
    pub require_shift: bool,
    pub require_alt: bool,
    pub require_win: bool,
    pub mode: Option<TriggerMode>,
    pub display_text: String,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for Trigger {
    fn default() -> Self {
        Self {
            trigger_type: "Mouse".into(), mouse_button: "RightButton".into(), key: "None".into(),
            vk_code: 0, require_ctrl: false, require_shift: false, require_alt: false,
            require_win: false, mode: None, display_text: "RightButton".into(), extras: Extras::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct Layer {
    pub name: String,
    pub sector_count: usize,
    #[serde(deserialize_with = "null_default")]
    pub actions: Vec<Action>,
    pub center_action: Option<Action>,
    pub enable_center_action: bool,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for Layer {
    fn default() -> Self {
        Self { name: "第 1 层".into(), sector_count: 8, actions: vec![Action::default(); 8],
            center_action: None, enable_center_action: false, extras: Extras::new() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct Profile {
    pub process_name: String,
    #[serde(deserialize_with = "null_default")]
    pub display_name: String,
    #[serde(deserialize_with = "null_default")]
    pub bound_processes: String,
    pub trigger: Option<Trigger>,
    pub sector_count: usize,
    #[serde(deserialize_with = "null_default")]
    pub actions: Vec<Action>,
    pub center_action: Option<Action>,
    pub enable_center_action: bool,
    #[serde(deserialize_with = "null_default")]
    pub layers: Vec<Layer>,
    pub active_layer_index: usize,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for Profile {
    fn default() -> Self {
        Self { process_name: "Global".into(), display_name: String::new(), bound_processes: String::new(), trigger: None,
            sector_count: 8, actions: vec![Action::default(); 8], center_action: None,
            enable_center_action: false, layers: Vec::new(), active_layer_index: 0, extras: Extras::new() }
    }
}

impl Profile {
    pub fn matches_process(&self, process: &str) -> bool {
        process_matches(if self.bound_processes.trim().is_empty() { &self.process_name } else { &self.bound_processes }, process)
    }

    fn root_layer(&self) -> Layer {
        Layer { name: "第 1 层".into(), sector_count: self.sector_count,
            actions: self.actions.clone(), center_action: self.center_action.clone(),
            enable_center_action: self.enable_center_action, extras: Extras::new() }
    }

    fn layer(&self, index: usize) -> Layer {
        self.layers.get(index).or_else(|| self.layers.get(self.active_layer_index))
            .or_else(|| self.layers.first()).cloned().unwrap_or_else(|| self.root_layer())
    }

    fn normalize(&mut self) -> Result<()> {
        if !matches!(self.sector_count, 4 | 8 | 12) { self.sector_count = 8; }
        if self.layers.is_empty() {
            self.layers.push(self.root_layer());
        } else if self.layers.len() == 1 && self.layers[0].actions.iter().all(|a|
            a.kind.is_empty() || (a.kind.eq_ignore_ascii_case("Hotkey") && a.parameter.is_empty()
                && a.inherit_app_icon_path.is_empty() && a.sub_actions.is_empty()))
            && self.actions.iter().any(Action::is_configured)
        {
            self.layers[0].actions = self.actions.clone();
        }
        for (index, layer) in self.layers.iter_mut().enumerate() {
            if layer.name.trim().is_empty() { layer.name = format!("第 {} 层", index + 1); }
            if !matches!(layer.sector_count, 4 | 8 | 12) { layer.sector_count = self.sector_count; }
            // Keep overflow slots on disk instead of silently discarding user actions.
            if layer.actions.len() < layer.sector_count { layer.actions.resize_with(layer.sector_count, Action::default); }
            for action in &mut layer.actions { action.normalize(0)?; }
            if let Some(action) = &mut layer.center_action { action.normalize(0)?; }
        }
        if self.active_layer_index >= self.layers.len() { self.active_layer_index = 0; }
        let active = &self.layers[self.active_layer_index];
        self.sector_count = active.sector_count;
        self.actions = active.actions.clone();
        self.center_action = active.center_action.clone();
        self.enable_center_action = active.enable_center_action;
        Ok(())
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct GestureMapping {
    pub pattern: String,
    pub action: Action,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for GestureMapping {
    fn default() -> Self { Self { pattern: "D".into(), action: Action::default(), extras: Extras::new() } }
}

pub fn normalize_gesture_pattern(pattern: &str) -> Result<String> {
    let upper = pattern.trim().to_uppercase();
    let valid = |s: &str| matches!(s, "U" | "D" | "L" | "R" | "UL" | "UR" | "DL" | "DR");
    let mut parts: Vec<String> = Vec::new();
    if upper.contains('-') {
        parts.extend(upper.split('-').map(|s| s.trim().to_owned()));
    } else if valid(&upper) {
        // DR is a single diagonal, never the two-segment D-R gesture.
        parts.push(upper);
    } else if !upper.is_empty() && upper.chars().all(|c| "UDLR".contains(c)) {
        // Legacy compact cardinal patterns have no unambiguous diagonal boundaries.
        parts.extend(upper.chars().map(|c| c.to_string()));
    } else {
        for c in upper.chars().filter(|c| !c.is_whitespace()) {
            parts.push(match c { '↑' => "U", '↓' => "D", '←' => "L", '→' => "R",
                '↖' => "UL", '↗' => "UR", '↙' => "DL", '↘' => "DR",
                _ => bail!("Gesture pattern contains an invalid direction"), }.into());
        }
    }
    ensure!((1..=3).contains(&parts.len()) && parts.iter().all(|s| valid(s)),
        "Gesture pattern must contain one to three hyphen-separated directions");
    Ok(parts.join("-"))
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct OcrSettings {
    #[serde(alias = "Provider")]
    pub engine: String,
    #[serde(alias = "LocalLanguage")]
    pub language: String,
    #[serde(alias = "AiEndpoint")]
    pub api_url: String,
    #[serde(alias = "AiApiKey")]
    pub api_key: String,
    #[serde(alias = "AiModel")]
    pub model: String,
    #[serde(alias = "AiPromptMode")]
    pub prompt: String,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for OcrSettings {
    fn default() -> Self {
        Self { engine: "Local".into(), language: "zh-Hans".into(),
            api_url: "https://api.openai.com/v1".into(), api_key: String::new(),
            model: "gpt-4o-mini".into(), prompt: "text".into(), extras: Extras::new() }
    }
}

impl fmt::Debug for OcrSettings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("OcrSettings").field("engine", &self.engine)
            .field("language", &self.language).field("api_key", &"[REDACTED]")
            .field("extras", &"[REDACTED]").finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "PascalCase")]
pub struct Config {
    pub language: String,
    pub trigger_button: String,
    pub trigger: Trigger,
    pub drag_threshold: f64,
    pub enable_mouse_release_debounce: bool,
    pub mouse_release_debounce_ms: u64,
    pub core_deadzone_radius: f64,
    pub long_press_trigger: bool,
    pub long_press_delay_ms: f64,
    pub layer_switch_trigger: String,
    pub layer_switch_vk_code: u32,
    pub gesture_enabled: bool,
    pub gesture_trigger_button: String,
    pub gesture_mappings: Vec<GestureMapping>,
    pub gesture_segment_sensitivity: f64,
    pub gesture_hint_placement: String,
    pub enable_cancel_action: bool,
    pub cancel_action: Action,
    pub enable_outer_escape_cancel: bool,
    pub outer_escape_distance: f64,
    pub animation_speed: String,
    pub custom_animation_duration_ms: f64,
    pub app_theme: String,
    pub theme: String,
    pub ui_style: String,
    pub shape: String,
    pub submenu_style: String,
    pub selected_art_style_id: String,
    pub settings_ui_scale: f64,
    pub enable_multi_tier: bool,
    pub auto_expand_sub_rings_on_popup: bool,
    pub lock_parent_sector_on_submenu: bool,
    pub link_sub_actions_when_dragging: bool,
    pub mappings_canvas_show_text: bool,
    pub enable_global_inheritance: bool,
    pub sub_wheel_trigger_distance: f64,
    pub sub_wheel_outer_radius: f64,
    pub sub_wheel_inner_gap: f64,
    pub sub_wheel_corner_radius: f64,
    pub sub_wheel_icon_size: f64,
    pub sub_wheel_font_size: f64,
    pub use_independent_sub_wheel_theme: bool,
    pub sub_wheel_ui_style: String,
    pub sub_wheel_theme: String,
    pub sub_wheel_custom_sector_bg: String,
    pub sub_wheel_custom_highlight_bg: String,
    pub sub_wheel_custom_text: String,
    pub wheel_radius: f64,
    pub inner_radius: f64,
    pub core_radius: f64,
    pub sector_gap: f64,
    pub sector_corner_radius: f64,
    pub sector_icon_size: f64,
    pub sector_font_size: f64,
    pub core_font_size: f64,
    pub show_text: bool,
    pub show_selected_action_text: bool,
    pub show_core_circle: bool,
    pub core_title: String,
    pub core_subtitle: String,
    pub icon_layout_mode: String,
    pub sector_text_placement: String,
    pub sector_text_offset_x: f64,
    pub sector_text_offset_y: f64,
    pub custom_sector_bg: String,
    pub custom_sector_border: String,
    pub custom_highlight_bg: String,
    pub custom_highlight_border: String,
    pub custom_text: String,
    pub profiles: Vec<Profile>,
    pub isolation_mode: String,
    pub blacklisted_processes: Vec<String>,
    pub whitelisted_processes: Vec<String>,
    pub disable_on_ctrl: bool,
    pub disable_on_shift: bool,
    pub disable_on_alt: bool,
    pub disable_on_full_screen: bool,
    pub enable_edge_collision_avoidance: bool,
    pub edge_overflow_policy: String,
    pub edge_safe_margin_x: f64,
    pub edge_safe_margin_y: f64,
    pub quick_search_width: f64,
    pub quick_search_height: f64,
    pub quick_search_pinned: bool,
    pub ocr_config: OcrSettings,
    #[serde(flatten)]
    pub extras: Extras,
}

impl Default for Config {
    fn default() -> Self {
        let modifier = if cfg!(target_os = "macos") { "Meta" } else { "Ctrl" };
        let hotkey = |name: &str, key: &str, icon: &str| Action {
            name: name.into(), parameter: format!("{modifier}+{key}"), icon_key: icon.into(), ..Action::default()
        };
        let system = |name: &str, command: &str, icon: &str| Action {
            kind: "System".into(), name: name.into(), parameter: command.into(), icon_key: icon.into(), ..Action::default()
        };
        let actions = vec![
            Action { sub_actions: vec![hotkey("粘贴", "V", "Paste"), hotkey("剪切", "X", "Cut"),
                hotkey("全选", "A", "Folder")], ..hotkey("复制", "C", "Copy") },
            system("屏幕截图", "Screenshot", "Screenshot"),
            Action { sub_actions: vec![system("锁定电脑", "Lock", "Lock")],
                ..system("显示桌面", "ShowDesktop", "ShowDesktop") },
            system(if cfg!(target_os = "macos") { "调度中心" } else { "多任务视图" }, "TaskView", "Camera"),
            Action { sub_actions: vec![system(if cfg!(target_os = "macos") { "活动监视器" } else { "任务管理器" }, "TaskManager", "Terminal"),
                system("计算器", "Calculator", "Code"), hotkey("保存", "S", "Save"),
                system("切换应用", "SwitchWindow", "Camera")], ..hotkey("常用工具", "V", "Paste") },
            system("音量减", "VolumeDown", "VolumeDown"),
            Action { kind: "WebUrl".into(), name: "浏览器".into(), parameter: "https://www.google.com".into(),
                icon_key: "Browser".into(), sub_actions: vec![hotkey("新建标签页", "T", "NewTab")], ..Action::default() },
            system("音量增", "VolumeUp", "VolumeUp"),
        ];
        let layer = Layer { actions: actions.clone(), ..Layer::default() };
        Self {
            language: "Auto".into(), trigger_button: "RightButton".into(), trigger: Trigger::default(),
            drag_threshold: 25.0, enable_mouse_release_debounce: true, mouse_release_debounce_ms: 12,
            core_deadzone_radius: 35.0, long_press_trigger: false, long_press_delay_ms: 450.0,
            layer_switch_trigger: "Wheel".into(), layer_switch_vk_code: 9, gesture_enabled: false,
            gesture_trigger_button: "MiddleButton".into(), gesture_mappings: Vec::new(),
            gesture_segment_sensitivity: 16.0, gesture_hint_placement: "Auto".into(),
            enable_cancel_action: false, cancel_action: Action { name: "取消动作".into(), ..Action::default() },
            enable_outer_escape_cancel: false, outer_escape_distance: 186.0,
            animation_speed: "Balanced".into(), custom_animation_duration_ms: 80.0,
            app_theme: "Light".into(), theme: "Light".into(), ui_style: "Glassmorphism".into(),
            shape: "Original".into(), submenu_style: "Wheel".into(), selected_art_style_id: String::new(),
            settings_ui_scale: 1.0, enable_multi_tier: true, auto_expand_sub_rings_on_popup: false,
            lock_parent_sector_on_submenu: false, link_sub_actions_when_dragging: true,
            mappings_canvas_show_text: false, enable_global_inheritance: false,
            sub_wheel_trigger_distance: 141.0, sub_wheel_outer_radius: 196.0, sub_wheel_inner_gap: 7.0,
            sub_wheel_corner_radius: 14.0, sub_wheel_icon_size: 16.0, sub_wheel_font_size: 9.5,
            use_independent_sub_wheel_theme: false, sub_wheel_ui_style: "FollowPrimary".into(),
            sub_wheel_theme: "FollowPrimary".into(), sub_wheel_custom_sector_bg: "#9016161A".into(),
            sub_wheel_custom_highlight_bg: "#FF2563EB".into(), sub_wheel_custom_text: "#FF0F172A".into(),
            wheel_radius: 133.0, inner_radius: 70.0, core_radius: 36.0, sector_gap: 4.0,
            sector_corner_radius: 13.0, sector_icon_size: 20.0, sector_font_size: 13.0,
            core_font_size: 13.0, show_text: false, show_selected_action_text: true, show_core_circle: true,
            core_title: "StarPie".into(), core_subtitle: "RMB Drag".into(), icon_layout_mode: "IconOnly".into(),
            sector_text_placement: "Below".into(), sector_text_offset_x: 0.0, sector_text_offset_y: 0.0,
            custom_sector_bg: "#F0F8FAFC".into(), custom_sector_border: "#3064748B".into(),
            custom_highlight_bg: "#FF2563EB".into(), custom_highlight_border: "#FF60A5FA".into(),
            custom_text: "#FF0F172A".into(), profiles: vec![Profile { actions, layers: vec![layer], ..Profile::default() }],
            isolation_mode: "Blacklist".into(),
            blacklisted_processes: if cfg!(target_os = "windows") { vec!["mstsc.exe".into(), "paint.exe".into()] } else { Vec::new() },
            whitelisted_processes: Vec::new(), disable_on_ctrl: false, disable_on_shift: false,
            disable_on_alt: false, disable_on_full_screen: true, enable_edge_collision_avoidance: false,
            edge_overflow_policy: "ClampShift".into(), edge_safe_margin_x: 16.0, edge_safe_margin_y: 16.0,
            quick_search_width: 740.0, quick_search_height: 530.0, quick_search_pinned: false,
            ocr_config: OcrSettings::default(), extras: Extras::new(),
        }
    }
}

impl Config {
    pub fn normalize(&mut self) -> Result<()> {
        macro_rules! finite { ($($field:ident),+ $(,)?) => { $(
            ensure!(self.$field.is_finite(), concat!(stringify!($field), " must be finite"));
        )+ }; }
        finite!(drag_threshold, core_deadzone_radius, long_press_delay_ms, gesture_segment_sensitivity,
            outer_escape_distance, custom_animation_duration_ms, settings_ui_scale,
            sub_wheel_trigger_distance, sub_wheel_outer_radius, sub_wheel_inner_gap, sub_wheel_corner_radius,
            sub_wheel_icon_size, sub_wheel_font_size, wheel_radius, inner_radius, core_radius, sector_gap,
            sector_corner_radius, sector_icon_size, sector_font_size, core_font_size, sector_text_offset_x,
            sector_text_offset_y, edge_safe_margin_x, edge_safe_margin_y, quick_search_width, quick_search_height);
        self.drag_threshold = self.drag_threshold.max(1.0);
        self.mouse_release_debounce_ms = if self.mouse_release_debounce_ms == 0 { 12 } else { self.mouse_release_debounce_ms.min(100) };
        self.settings_ui_scale = ((self.settings_ui_scale.clamp(0.8, 2.0) * 20.0).round()) / 20.0;
        self.wheel_radius = self.wheel_radius.max(20.0);
        self.inner_radius = self.inner_radius.clamp(0.0, self.wheel_radius - 1.0);
        self.core_radius = self.core_radius.clamp(0.0, self.inner_radius);
        if self.core_deadzone_radius <= 0.0 { self.core_deadzone_radius = self.core_radius.min(self.drag_threshold * 0.6); }
        self.core_deadzone_radius = self.core_deadzone_radius.min(self.wheel_radius);
        self.long_press_delay_ms = self.long_press_delay_ms.max(1.0);
        self.gesture_segment_sensitivity = self.gesture_segment_sensitivity.max(1.0);
        self.custom_animation_duration_ms = self.custom_animation_duration_ms.max(0.0);
        self.outer_escape_distance = self.outer_escape_distance.max(self.wheel_radius);
        self.sub_wheel_trigger_distance = self.sub_wheel_trigger_distance.max(self.wheel_radius);
        self.sub_wheel_outer_radius = self.sub_wheel_outer_radius.max(self.sub_wheel_trigger_distance + 1.0);
        self.sub_wheel_inner_gap = self.sub_wheel_inner_gap.max(0.0);
        self.sub_wheel_corner_radius = self.sub_wheel_corner_radius.max(0.0);
        self.sub_wheel_icon_size = self.sub_wheel_icon_size.max(1.0);
        self.sub_wheel_font_size = self.sub_wheel_font_size.max(1.0);
        self.sector_gap = self.sector_gap.max(0.0);
        self.sector_corner_radius = self.sector_corner_radius.max(0.0);
        self.sector_icon_size = self.sector_icon_size.max(1.0);
        self.sector_font_size = self.sector_font_size.max(1.0);
        self.core_font_size = self.core_font_size.max(1.0);
        self.edge_safe_margin_x = self.edge_safe_margin_x.max(0.0);
        self.edge_safe_margin_y = self.edge_safe_margin_y.max(0.0);
        if self.quick_search_width < 480.0 { self.quick_search_width = 740.0; }
        if self.quick_search_height < 320.0 { self.quick_search_height = 530.0; }
        if self.trigger.trigger_type.eq_ignore_ascii_case("Mouse") {
            self.trigger_button = self.trigger.mouse_button.clone();
            // Conflicting gesture bindings remain visible and bypassed rather than silently rewritten.
        }
        if self.isolation_mode.trim().is_empty() { self.isolation_mode = "Blacklist".into(); }
        if self.profiles.is_empty() { self.profiles.push(Profile::default()); }
        match self.profiles.iter().position(|p| p.process_name.eq_ignore_ascii_case("Global")) {
            Some(index) if index != 0 => { let global = self.profiles.remove(index); self.profiles.insert(0, global); }
            None => self.profiles.insert(0, Profile::default()),
            _ => {}
        }
        for profile in &mut self.profiles { profile.normalize()?; }
        for mapping in &mut self.gesture_mappings {
            mapping.pattern = normalize_gesture_pattern(&mapping.pattern)?;
            mapping.action.normalize(0)?;
        }
        self.cancel_action.normalize(0)?;
        if self.ocr_config.engine.eq_ignore_ascii_case("Custom") {
            if let Some(url) = self.ocr_config.extras.get("CustomHttpUrl").and_then(Value::as_str) {
                if self.ocr_config.api_url == OcrSettings::default().api_url { self.ocr_config.api_url = url.to_owned(); }
            }
        }
        Ok(())
    }

    pub fn profile_index(&self, process: &str) -> usize {
        self.profiles.iter().position(|p| !p.process_name.eq_ignore_ascii_case("Global")
            && p.trigger.is_none() && p.matches_process(process))
            .unwrap_or_else(|| self.profiles.iter().position(|p| p.process_name.eq_ignore_ascii_case("Global")).unwrap_or(0))
    }

    pub fn resolved_layer(&self, profile: usize, layer: usize) -> Layer {
        let Some(local) = self.profiles.get(profile).or_else(|| self.profiles.first()) else { return Layer::default(); };
        let actual_layer = if layer < local.layers.len() { layer } else { local.active_layer_index.min(local.layers.len().saturating_sub(1)) };
        let mut result = local.layer(actual_layer);
        if !self.enable_global_inheritance || local.process_name.eq_ignore_ascii_case("Global") { return result; }
        let Some(global) = self.profiles.iter().find(|p| p.process_name.eq_ignore_ascii_case("Global")) else { return result; };
        let global_root;
        let global_layer = if let Some(layer) = global.layers.get(actual_layer).or_else(|| global.layers.first()) {
            layer
        } else {
            global_root = global.root_layer();
            &global_root
        };
        if result.sector_count == 0 || global_layer.sector_count == 0 { return result; }
        if result.actions.len() < result.sector_count { result.actions.resize_with(result.sector_count, Action::default); }
        for (index, action) in result.actions.iter_mut().take(result.sector_count).enumerate() {
            if action.is_configured() || action.kind.eq_ignore_ascii_case("None") { continue; }
            let global_index = ((index as f64 * global_layer.sector_count as f64 / result.sector_count as f64)
                .round_ties_even() as usize) % global_layer.sector_count;
            if let Some(inherited) = global_layer.actions.get(global_index).filter(|a| a.is_configured()) { *action = inherited.clone(); }
        }
        let local_center = result.enable_center_action && result.center_action.as_ref()
            .is_some_and(|a| !a.kind.eq_ignore_ascii_case("None"));
        if !local_center && global_layer.enable_center_action && global_layer.center_action.as_ref()
            .is_some_and(|a| !a.kind.eq_ignore_ascii_case("None"))
        {
            result.center_action = global_layer.center_action.clone();
            result.enable_center_action = true;
        }
        result
    }

    pub fn blocked(&self, process: &str, fullscreen: bool, modifiers: [bool; 4]) -> bool {
        let whitelisted = self.whitelisted_processes.iter().any(|p| process_matches(p, process));
        (self.disable_on_ctrl && modifiers[0] && !self.trigger.require_ctrl)
            || (self.disable_on_shift && modifiers[1] && !self.trigger.require_shift)
            || (self.disable_on_alt && modifiers[2] && !self.trigger.require_alt)
            || (self.disable_on_full_screen && fullscreen && !whitelisted)
            || if self.isolation_mode.eq_ignore_ascii_case("Whitelist") {
                !whitelisted
            } else {
                self.blacklisted_processes.iter().any(|p| process_matches(p, process))
            }
    }
}

fn process_stem(process: &str) -> &str {
    let process = process.trim().trim_matches('"').rsplit(['/', '\\']).next().unwrap_or("");
    let end = process.len().saturating_sub(4);
    if process.get(end..).is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe") || suffix.eq_ignore_ascii_case(".app")) {
        &process[..end]
    } else { process }
}

pub(crate) fn process_matches(bindings: &str, process: &str) -> bool {
    let process = process_stem(process);
    !process.is_empty() && bindings.split([',', ';', '\n', '，', '；']).any(|binding| process_stem(binding).eq_ignore_ascii_case(process))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn action(parameter: &str) -> Action { Action { parameter: parameter.into(), ..Action::default() } }

    #[test]
    fn default_wheel_has_platform_shortcuts() {
        let config = Config::default();
        assert_eq!(config.profiles[0].layers[0].actions.len(), 8);
        assert_eq!(config.profiles[0].actions[0].parameter, if cfg!(target_os = "macos") { "Meta+C" } else { "Ctrl+C" });
        assert!(!Action::default().is_configured());
        assert!(!Action { name: "动作 2".into(), ..Action::default() }.is_configured());
        assert!(Action { name: "动作剪辑".into(), ..Action::default() }.is_configured());
    }

    #[test]
    fn defaults_round_trip_without_rewriting_platform_shortcuts_or_imported_tokens() {
        let mut config = Config::default();
        config.normalize().unwrap();
        let actions = &config.profiles[0].layers[0].actions;
        let primary = if cfg!(target_os = "macos") { "Meta" } else { "Ctrl" };
        assert_eq!(actions[0].parameter, format!("{primary}+C"));
        for (action, key) in actions[0].sub_actions.iter().zip(["V", "X", "A"]) {
            assert_eq!(action.parameter, format!("{primary}+{key}"));
        }
        assert_eq!(actions[4].sub_actions[2].parameter, format!("{primary}+S"));
        assert_eq!(actions[4].sub_actions[3].parameter, "SwitchWindow");
        assert_eq!(actions[6].sub_actions[0].parameter, format!("{primary}+T"));
        let json = serde_json::to_string(&config).unwrap();
        let mut restored: Config = serde_json::from_str(&json).unwrap();
        restored.normalize().unwrap();
        assert_eq!(restored, config);

        for token in ["Ctrl+C", "Control+Shift+S", "Cmd+V", "Win+D", "Option+Tab", "⌃⌘S"] {
            let mut imported: Config = serde_json::from_value(json!({
                "FutureConfig": {"preserved": true}, "Trigger": {"RequireCtrl": true, "RequireWin": true},
                "Profiles": [{"ProcessName": "Global", "Actions": [{"Type": "Hotkey", "Parameter": token, "FutureAction": 7}]}]
            })).unwrap();
            imported.normalize().unwrap();
            assert!(imported.trigger.require_ctrl && imported.trigger.require_win);
            assert_eq!(imported.profiles[0].layers[0].actions[0].parameter, token);
            let saved = serde_json::to_value(&imported).unwrap();
            assert_eq!(saved["FutureConfig"]["preserved"], true);
            assert_eq!(saved["Profiles"][0]["Layers"][0]["Actions"][0]["Parameter"], token);
            assert_eq!(saved["Profiles"][0]["Layers"][0]["Actions"][0]["FutureAction"], 7);
        }
    }

    #[test]
    fn gesture_tokens_preserve_diagonals_and_reject_overlong_patterns() {
        assert_eq!(normalize_gesture_pattern("DR").unwrap(), "DR");
        assert_eq!(normalize_gesture_pattern(" u - dr - l ").unwrap(), "U-DR-L");
        assert_eq!(normalize_gesture_pattern("UDL").unwrap(), "U-D-L");
        assert_eq!(normalize_gesture_pattern("↑↘←").unwrap(), "U-DR-L");
        for bad in ["", "U-D-L-R", "UP", "U--D", "D-R-"] { assert!(normalize_gesture_pattern(bad).is_err(), "{bad}"); }
    }

    #[test]
    fn old_profile_migrates_layers_and_preserves_unknown_data() {
        let mut config: Config = serde_json::from_value(json!({
            "FutureConfig": {"nested": [1, 2]}, "Profiles": [{"ProcessName":"Global", "SectorCount":4,
                "FutureProfile":7, "Actions":[{"Type":"Hotkey","Parameter":"Ctrl+X","FutureAction":{"a":true}}]}]
        })).unwrap();
        config.normalize().unwrap();
        let profile = &config.profiles[0];
        assert_eq!(profile.layers[0].actions[0].parameter, "Ctrl+X");
        assert_eq!(profile.layers[0].actions.len(), 4);
        let saved = serde_json::to_value(&config).unwrap();
        assert_eq!(saved["FutureConfig"], json!({"nested":[1,2]}));
        assert_eq!(saved["Profiles"][0]["FutureProfile"], 7);
        assert_eq!(saved["Profiles"][0]["Layers"][0]["Actions"][0]["FutureAction"], json!({"a":true}));
        let before = config.clone(); config.normalize().unwrap(); assert_eq!(config, before);
    }

    #[test]
    fn inheritance_maps_angles_respects_none_and_keeps_local_submenus() {
        let mut config = Config::default();
        config.enable_global_inheritance = true;
        config.profiles[0].layers[0].actions = (0..8).map(|i| action(&format!("global-{i}"))).collect();
        config.profiles[0].layers[0].actions[0].sub_actions = vec![action("global-sub")];
        let mut local = Profile { process_name: "editor".into(), sector_count: 4, actions: vec![Action::default();4], ..Profile::default() };
        local.actions[1].kind = "None".into(); local.actions[2] = action("local");
        config.profiles.push(local); config.normalize().unwrap();
        let resolved = config.resolved_layer(1, 0);
        assert_eq!(resolved.actions[0].parameter, "global-0");
        assert_eq!(resolved.actions[0].sub_actions[0].parameter, "global-sub");
        assert_eq!(resolved.actions[1].kind, "None");
        assert_eq!(resolved.actions[2].parameter, "local");
        assert!(resolved.actions[2].sub_actions.is_empty());
        assert_eq!(resolved.actions[3].parameter, "global-6");
        assert!(config.profiles[1].layers[0].actions[0].parameter.is_empty());
    }

    #[test]
    fn layer_fallback_and_center_inheritance_match_upstream() {
        let mut config = Config::default(); config.enable_global_inheritance = true;
        config.profiles[0].layers[0].center_action = Some(action("center"));
        config.profiles[0].layers[0].enable_center_action = true;
        config.profiles.push(Profile { process_name: "editor".into(), layers: vec![Layer::default(), Layer::default()], ..Profile::default() });
        config.normalize().unwrap();
        let resolved = config.resolved_layer(1, 1);
        assert_eq!(resolved.center_action.unwrap().parameter, "center");
        assert_eq!(resolved.actions[0].parameter, config.profiles[0].layers[0].actions[0].parameter);
    }

    #[test]
    fn process_matching_and_isolation_are_exact_not_substring_matches() {
        let mut config = Config::default();
        config.blacklisted_processes = vec!["mstsc.exe".into()];
        config.profiles.push(Profile { process_name:"custom".into(), bound_processes:"chrome.exe; Code.app".into(), ..Profile::default() });
        assert_eq!(config.profile_index("C:\\Program Files\\CHROME.EXE"), 1);
        assert_eq!(config.profile_index("/Applications/Code.app"), 1);
        assert_eq!(config.profile_index("chromedriver.exe"), 0);
        assert!(!process_matches("editor", "中文"));
        assert!(process_matches("中文.exe", "中文"));
        assert!(config.blocked("MSTSC", false, [false;4]));
        assert!(config.blocked("editor", true, [false;4]));
        config.isolation_mode = "Whitelist".into(); config.whitelisted_processes = vec!["editor.exe".into()];
        assert!(!config.blocked("editor", false, [false;4]));
        assert!(!config.blocked("editor", true, [false;4]));
        assert!(config.blocked("other", false, [false;4]));
        config.disable_on_ctrl = true;
        assert!(config.blocked("editor", false, [true,false,false,false]));
        config.trigger.require_ctrl = true;
        assert!(!config.blocked("editor", false, [true,false,false,false]));
    }

    #[test]
    fn non_finite_data_is_rejected_and_ocr_debug_redacts_secrets() {
        let mut config = Config::default(); config.wheel_radius = f64::NAN;
        assert!(config.normalize().is_err());
        let ocr = OcrSettings { api_key:"secret-value".into(), api_url:"https://secret-value@example.com".into(),
            extras: BTreeMap::from([("CloudSecretKey".into(), json!("secret-value"))]), ..OcrSettings::default() };
        assert!(!format!("{ocr:?}").contains("secret-value"));
    }
    #[test]
    fn dedicated_profile_triggers_roundtrip_without_losing_extensions_or_legacy_mapping() {
        let mut config: Config = serde_json::from_value(json!({
            "LongPressTrigger": true,
            "Trigger": {"TriggerType": "Keyboard", "Key": "F8", "FutureBinding": 7},
            "Profiles": [
                {"ProcessName": "Global"},
                {"ProcessName": "editor", "DisplayName": "Tools", "FutureProfile": "kept",
                 "Trigger": {"TriggerType": "Keyboard", "Key": "F9", "Mode": "Hold", "FutureBinding": 8}}
            ]
        })).unwrap();
        config.normalize().unwrap();
        assert_eq!(config.trigger.mode, None);
        assert!(config.long_press_trigger);
        assert_eq!(config.profiles[1].trigger.as_ref().unwrap().mode, Some(TriggerMode::Hold));
        let value = serde_json::to_value(&config).unwrap();
        assert_eq!(value["Trigger"]["FutureBinding"], 7);
        assert_eq!(value["Profiles"][1]["FutureProfile"], "kept");
        assert_eq!(value["Profiles"][1]["Trigger"]["FutureBinding"], 8);
        assert_eq!(serde_json::from_value::<Config>(value).unwrap(), config);
        assert!(Action { kind: "PasteText".into(), parameter: " \n\t".into(), ..Default::default() }.is_configured());
        assert!(Action { kind: "SelectedTextSearch".into(), ..Default::default() }.is_configured());
    }

}
