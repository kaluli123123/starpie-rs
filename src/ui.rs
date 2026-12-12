mod editor;
mod i18n;
mod pages;
mod theme;

pub(crate) use theme::readable_text;

use crate::model::{Action, Config};
use crate::plugins::PluginInfo;
use crate::search::Entry;
use egui::{Color32, RichText};
use std::path::PathBuf;

use i18n::tr;

#[derive(Clone, Copy)]
enum Modifier {
    Control,
    Shift,
    Alt,
    System,
}

fn modifier_label(modifier: Modifier, os: egui::os::OperatingSystem) -> &'static str {
    match (modifier, os == egui::os::OperatingSystem::Mac) {
        (Modifier::Control, true) => "⌃ Control", (Modifier::Control, false) => "Ctrl",
        (Modifier::Shift, true) => "⇧ Shift", (Modifier::Shift, false) => "Shift",
        (Modifier::Alt, true) => "⌥ Option", (Modifier::Alt, false) => "Alt",
        (Modifier::System, true) => "⌘ Command", (Modifier::System, false) => "Win",
    }
}

fn modifier_caption(os: egui::os::OperatingSystem, ctrl: bool, shift: bool, alt: bool, system: bool, key: &str) -> String {
    let mut caption = String::with_capacity(key.len() + 64);
    for (enabled, modifier) in [(ctrl, Modifier::Control), (shift, Modifier::Shift), (alt, Modifier::Alt), (system, Modifier::System)] {
        if enabled {
            caption.push_str(modifier_label(modifier, os));
            caption.push('+');
        }
    }
    caption.push_str(key);
    caption
}

#[derive(Clone, Debug)]
pub enum Command {
    Save,
    Import,
    Export,
    Preview,
    Hide,
    Quit,
    Pause(bool),
    Execute(Action),
    Search(String),
    Ocr,
    RequestPermissions,
    RetryHooks,
    FinderExtensionSettings,
    Autostart(bool),
    InspectPlugin(PathBuf),
    InstallPlugin(PathBuf),
    EnablePlugin(String, bool),
    RemovePlugin(String),
    RefreshPlugins,
    LaunchEntry(Entry),
}

pub struct State {
    pub profile: usize,
    pub layer: usize,
    pub selected: Option<usize>,
    pub selected_sub: Option<usize>,
    pub zoom: f32,
    pub status: String,
    pub paused: bool,
    pub permissions: String,
    pub search_query: String,
    pub search_entries: Vec<Entry>,
    pub search_category: String,
    pub search_open: bool,
    pub ocr_result: Option<String>,
    pub recording: bool,
    pub plugin_candidate: Option<PluginInfo>,
    pub autostart: bool,
    page: usize,
    plugins: Vec<PluginInfo>,
    clipboard: Option<Action>,
    history: Vec<Config>,
    future: Vec<Config>,
    center_selected: bool,
    dragging: Option<(usize, Option<usize>)>,
    plugin_enable: Option<String>,
    plugin_remove: Option<String>,
    plugin_consent: bool,
    list_input: String,
    process_entries: Vec<Entry>,
    process_picker: bool,
    parameter_input: String,
    quit_confirmation: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            profile: 0, layer: 0, selected: Some(0), selected_sub: None,
            zoom: 0.8, status: String::new(), paused: false,
            permissions: String::new(), search_query: String::new(),
            search_entries: Vec::new(), search_category: String::new(),
            search_open: false, ocr_result: None, recording: false,
            plugin_candidate: None, autostart: false, page: 0,
            plugins: Vec::new(), clipboard: None, history: Vec::new(), future: Vec::new(),
            center_selected: false, dragging: None, plugin_enable: None,
            plugin_remove: None, plugin_consent: false, list_input: String::new(),
            process_entries: Vec::new(), process_picker: false,
            parameter_input: String::new(), quit_confirmation: false,
        }
    }
}

impl State {
    pub fn set_plugin_list(&mut self, plugins: Vec<PluginInfo>) {
        self.plugins = plugins;
    }

    fn remember(&mut self, previous: Config) {
        if self.history.last() != Some(&previous) {
            if self.history.len() == 64 { self.history.remove(0); }
            self.history.push(previous);
        }
        self.future.clear();
    }

    fn undo(&mut self, config: &mut Config) {
        if let Some(previous) = self.history.pop() {
            self.future.push(std::mem::replace(config, previous));
        }
    }

    fn redo(&mut self, config: &mut Config) {
        if let Some(next) = self.future.pop() {
            self.history.push(std::mem::replace(config, next));
        }
    }
}

pub fn show(ctx: &egui::Context, config: &mut Config, state: &mut State) -> Vec<Command> {
    let mut commands = Vec::new();
    let lang = config.language.clone();
    apply_shell_style(ctx, config);
    let recording_at_start = state.recording;
    let mut history_navigation = false;
    let input_changed = ctx.input(|input| input.events.iter().any(|event| match event {
        egui::Event::PointerMoved(_) => input.pointer.any_down(),
        egui::Event::PointerGone => false,
        _ => true,
    }));
    let previous = input_changed.then(|| config.clone());
    let windows_system_modifier = state.recording && crate::native::recording_system_modifier();
    record_trigger(ctx, config, state, windows_system_modifier);
    if !ctx.egui_wants_keyboard_input() && !recording_at_start {
        let mac = ctx.os() == egui::os::OperatingSystem::Mac;
        let redo = ctx.input_mut(|input|
            input.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z)
            || (!mac && input.consume_key(egui::Modifiers::COMMAND, egui::Key::Y)));
        let undo = ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Z));
        if undo { state.undo(config); history_navigation = true; }
        if redo { state.redo(config); history_navigation = true; }
    }
    let mut root = egui::Ui::new(ctx.clone(), egui::Id::unique("settings_root"),
        egui::UiBuilder::new().max_rect(ctx.content_rect()).layer_id(egui::LayerId::background()));
    if recording_at_start { root.disable(); }
    egui::Panel::bottom("settings_footer").show(&mut root, |ui| {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(&lang, "Import configuration")).clicked() { commands.push(Command::Import); }
            if ui.button(tr(&lang, "Export configuration")).clicked() { commands.push(Command::Export); }
            if ui.add(egui::Button::new(RichText::new(tr(&lang, "Save changes")).strong().color(Color32::WHITE))
                .fill(Color32::from_rgb(99, 87, 211))).clicked() { commands.push(Command::Save); }
            if ui.button(tr(&lang, "Close to tray")).clicked() { commands.push(Command::Hide); }
        });
        if !state.status.is_empty() {
            ui.add(egui::Label::new(&state.status).wrap());
        }
        ui.add_space(4.0);
    });
    let sidebar_width = 168.0;
    egui::Panel::left("settings_sidebar").exact_size(sidebar_width).resizable(false)
        .frame(egui::Frame::new().fill(if ctx.global_style().visuals.dark_mode {
            Color32::from_rgb(31, 33, 41)
        } else { Color32::from_rgb(241, 240, 247) }).inner_margin(10.0))
        .show(&mut root, |ui| {
          egui::ScrollArea::vertical().id_salt("settings_navigation").show(ui, |ui| {
            ui.add_space(8.0);
            ui.heading(RichText::new("StarPie").size(24.0).strong());
            ui.add_space(14.0);
            for (index, name) in ["Trigger & isolation", "Appearance", "Actions", "System", "About", "Plugins"].iter().enumerate() {
                let response = ui.add_sized([ui.available_width(), 34.0], egui::Button::new(tr(&lang, name)).selected(state.page == index));
                if response.clicked() { state.page = index; }
                ui.add_space(2.0);
            }
            ui.add_space(12.0);
            ui.separator();
            combo(ui, &lang, "Interface theme", &mut config.app_theme,
                &["System", "Light", "Dark", "TitaniumGray"]);
            slider(ui, &lang, "Interface scale", &mut config.settings_ui_scale, 0.8..=2.0);
            let mut font_size = interface_font_size(config) as f64;
            let previous_font_size = font_size;
            slider(ui, &lang, "Interface font size", &mut font_size, 12.0..=20.0);
            if font_size != previous_font_size {
                config.extras.insert("SettingsFontSize".to_owned(), serde_json::json!(font_size));
            }
            ui.add_space(12.0);
            let mut paused = state.paused;
            if ui.checkbox(&mut paused, tr(&lang, "Pause global shortcuts")).changed() { commands.push(Command::Pause(paused)); }
            ui.label(RichText::new(concat!("Rust · ", env!("CARGO_PKG_VERSION"))).small().weak());
          });
        });
    let wide = root.available_width() >= 850.0;
    if wide && matches!(state.page, 1 | 2) {
        let preview_width = (root.available_width() * 0.34).clamp(260.0, 380.0);
        egui::Panel::right("live_preview").exact_size(preview_width).resizable(false)
            .show(&mut root, |ui| {
                egui::ScrollArea::vertical().id_salt("settings_preview").show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    preview(ui, config, state, &lang, &mut commands, false);
                });
            });
    }
    egui::CentralPanel::default().show(&mut root, |ui| {
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.heading(tr(&lang, ["Trigger & isolation", "Appearance", "Actions", "System", "About", "Plugins"][state.page.min(5)]));
            let os = ui.ctx().os();
            let primary = os != egui::os::OperatingSystem::Mac;
            if ui.add_enabled(!state.history.is_empty(), egui::Button::new(tr(&lang, "Undo")))
                .on_hover_ui(|ui| { ui.label(modifier_caption(os, primary, false, false, !primary, "Z")); })
                .clicked() { state.undo(config); history_navigation = true; }
            if ui.add_enabled(!state.future.is_empty(), egui::Button::new(tr(&lang, "Redo")))
                .on_hover_ui(|ui| { ui.label(modifier_caption(os, primary, !primary, false, !primary, if primary { "Y" } else { "Z" })); })
                .clicked() { state.redo(config); history_navigation = true; }
        });
        ui.add_space(8.0);
        egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt(("settings_page", state.page)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !wide && matches!(state.page, 1 | 2) {
                egui::CollapsingHeader::new(tr(&lang, "Live preview")).id_salt("compact_live_preview").default_open(true).show(ui, |ui| {
                    preview(ui, config, state, &lang, &mut commands, true);
                });
                ui.separator();
            }
            match state.page {
                0 => pages::trigger(ui, config, state, &lang, &mut commands),
                1 => pages::appearance(ui, config, state, &lang),
                2 => editor::actions(ui, config, state, &lang, &mut commands),
                3 => pages::system(ui, config, state, &lang, &mut commands),
                4 => pages::about(ui, state, &lang, &mut commands),
                _ => pages::plugins(ui, state, &lang, &mut commands),
            }
            ui.add_space(20.0);
        });
    });
    pages::dialogs(ctx, config, state, &lang, &mut commands);
    if !history_navigation && let Some(previous) = previous && previous != *config {
        state.remember(previous);
    }
    commands
}

fn apply_shell_style(ctx: &egui::Context, config: &Config) {
    let dark = match config.app_theme.as_str() {
        "Dark" | "TitaniumGray" => true,
        "Light" => false,
        _ => ctx.system_theme().is_some_and(|theme| theme == egui::Theme::Dark),
    };
    ctx.set_visuals(if dark { egui::Visuals::dark() } else { egui::Visuals::light() });
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.slider_width = 140.0;
        style.wrap_mode = Some(egui::TextWrapMode::Wrap);
        let font_size = interface_font_size(config);
        for (kind, size) in [
            (egui::TextStyle::Body, font_size), (egui::TextStyle::Button, font_size),
            (egui::TextStyle::Small, (font_size - 2.0).max(12.0)),
            (egui::TextStyle::Monospace, font_size), (egui::TextStyle::Heading, font_size + 10.0),
        ] {
            if let Some(font) = style.text_styles.get_mut(&kind) { font.size = size; }
        }
        let foreground = if dark { Color32::from_rgb(230, 232, 240) } else { Color32::from_rgb(32, 35, 46) };
        style.visuals.weak_text_color = Some(if dark { Color32::from_rgb(182, 188, 204) } else { Color32::from_rgb(81, 87, 107) });
        for widget in [&mut style.visuals.widgets.noninteractive, &mut style.visuals.widgets.inactive,
            &mut style.visuals.widgets.hovered, &mut style.visuals.widgets.active, &mut style.visuals.widgets.open] {
            widget.fg_stroke.color = foreground;
        }
        style.visuals.disabled_alpha = 0.9;
        style.visuals.selection.bg_fill = Color32::from_rgb(99, 87, 211);
        style.visuals.selection.stroke.color = Color32::WHITE;
        if !dark { style.visuals.panel_fill = Color32::from_rgb(250, 250, 253); }
    });
    let scale = if config.settings_ui_scale.is_finite() { config.settings_ui_scale.clamp(0.8, 2.0) as f32 } else { 1.0 };
    if (ctx.zoom_factor() - scale).abs() > 0.01 { ctx.set_zoom_factor(scale); }
}

fn record_trigger(ctx: &egui::Context, config: &mut Config, state: &mut State, windows_system_modifier: bool) {
    if !state.recording { return; }
    let event = ctx.input(|input| input.events.iter().find_map(|event| match event {
        egui::Event::Key { key: egui::Key::Escape, pressed: true, .. } => Some(None),
        egui::Event::Key { key, pressed: true, modifiers, repeat: false, .. } => Some(Some((
            "Keyboard", format!("{key:?}").strip_prefix("Num").filter(|key| key.len() == 1)
                .map(str::to_owned).unwrap_or_else(|| format!("{key:?}")), *modifiers))),
        egui::Event::PointerButton { button, pressed: true, modifiers, .. } => Some(Some((
            "Mouse", match button {
                egui::PointerButton::Primary => "LeftButton", egui::PointerButton::Secondary => "RightButton",
                egui::PointerButton::Middle => "MiddleButton", egui::PointerButton::Extra1 => "XButton1",
                egui::PointerButton::Extra2 => "XButton2",
            }.to_owned(), *modifiers))),
        _ => None,
    }));
    if let Some(binding) = event {
        state.recording = false;
        if let Some((kind, key, modifiers)) = binding {
            if kind == "Keyboard" && key_virtual_code(&key) == 0 {
                state.status = tr(&config.language, "This key cannot be used as a trigger; choose another key").to_owned();
                return;
            }
            config.trigger.trigger_type = kind.to_owned();
            if kind == "Mouse" { config.trigger.mouse_button = key.clone(); config.trigger_button = key.clone(); }
            else { config.trigger.key = key.clone(); }
            config.trigger.vk_code = key_virtual_code(&key);
            config.trigger.require_ctrl = modifiers.ctrl;
            config.trigger.require_shift = modifiers.shift;
            config.trigger.require_alt = modifiers.alt;
            config.trigger.require_win = if ctx.os() == egui::os::OperatingSystem::Mac { modifiers.mac_cmd }
                else { windows_system_modifier };
            state.status = tr(&config.language, "Recorded shortcut: {shortcut}")
                .replace("{shortcut}", &pages::trigger_caption(&config.trigger, &config.language, ctx.os()));
        }
    }
}

fn key_virtual_code(key: &str) -> u32 {
    if key.len() == 1 && key.as_bytes()[0].is_ascii_alphanumeric() {
        return key.as_bytes()[0].to_ascii_uppercase() as u32;
    }
    if let Some(number) = key.strip_prefix('F').and_then(|s| s.parse::<u32>().ok()) && (1..=24).contains(&number) { return 0x6f + number; }
    match key { "Space" => 0x20, "Tab" => 9, "Enter" => 13, "Escape" => 27,
        "Backspace" => 8, "Delete" => 46, "Insert" => 45, "Home" => 36, "End" => 35,
        "PageUp" => 33, "PageDown" => 34, "ArrowLeft" | "Left" => 37, "ArrowUp" | "Up" => 38,
        "ArrowRight" | "Right" => 39, "ArrowDown" | "Down" => 40, _ => 0 }
}

fn preview(ui: &mut egui::Ui, config: &mut Config, state: &mut State, lang: &str, commands: &mut Vec<Command>, compact: bool) {
    if !compact { ui.heading(tr(lang, "Live preview")); }
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(lang, "Zoom"));
        ui.spacing_mut().slider_width = (ui.available_width() - 64.0).clamp(30.0, 110.0);
        ui.add(egui::Slider::new(&mut state.zoom, 0.3..=1.8));
        if ui.button(tr(lang, "Try wheel at cursor")).clicked() { commands.push(Command::Preview); }
    });
    if config.profiles.is_empty() { return; }
    state.profile = state.profile.min(config.profiles.len() - 1);
    let layer = config.resolved_layer(state.profile, state.layer);
    let canvas_height = if compact { 180.0 } else { ui.available_width().clamp(220.0, 330.0) };
    let response = ui.allocate_ui(egui::vec2(ui.available_width(), canvas_height), |ui| {
        crate::wheel::paint_selected(ui, config, &layer,
            state.selected.map(|sector| (sector, state.selected_sub)), state.zoom)
    }).inner.on_hover_text(tr(lang, "Select a sector to edit; drag to swap actions"));
    let hit = response.interact_pointer_pos().and_then(|pointer| {
        crate::wheel::hit(config, &layer, (pointer - response.rect.center())
            / crate::wheel::preview_scale(config, response.rect, state.zoom))
    });
    if response.clicked() {
        state.center_selected = hit.is_none();
        state.selected = hit.map(|(sector, _)| sector);
        state.selected_sub = hit.and_then(|(_, sub)| sub);
        state.page = 2;
    }
    if response.drag_started() {
        state.dragging = response.ctx.input(|input| input.pointer.press_origin()).and_then(|pointer| {
            crate::wheel::hit(config, &layer, (pointer - response.rect.center())
                / crate::wheel::preview_scale(config, response.rect, state.zoom))
        });
    }
    if response.drag_stopped() && let (Some(source), Some(destination)) = (state.dragging.take(), hit) {
        let mut edited = layer;
        editor::swap_actions(&mut edited, source, destination, config.link_sub_actions_when_dragging);
        editor::store_layer(config, state.profile, state.layer, edited);
    }
}

fn section(ui: &mut egui::Ui, lang: &str, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    ui.add_space(6.0);
    ui.label(RichText::new(tr(lang, title)).size(ui.text_style_height(&egui::TextStyle::Body) + 2.0).strong());
    ui.add_space(2.0);
    let width = ui.available_width();
    egui::Frame::group(ui.style()).inner_margin(10.0).show(ui, |ui| {
        ui.set_width((width - 20.0).max(0.0));
        body(ui);
    });
    ui.add_space(6.0);
}

fn field(ui: &mut egui::Ui, lang: &str, label: &str, value: &mut String) -> egui::Response {
    ui.label(tr(lang, label));
    ui.add(egui::TextEdit::singleline(value).desired_width(f32::INFINITY))
}

fn combo(ui: &mut egui::Ui, lang: &str, label: &str, value: &mut String, choices: &[&str]) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(lang, label));
        egui::ComboBox::from_id_salt(label).width(ui.available_width().clamp(40.0, 180.0))
            .selected_text(tr(lang, if label == "Switch layer with" && value == "Wheel" { "Scroll wheel" } else { value })).show_ui(ui, |ui| {
                for choice in choices {
                    changed |= ui.selectable_value(value, (*choice).to_owned(),
                        tr(lang, if label == "Switch layer with" && *choice == "Wheel" { "Scroll wheel" } else { choice })).changed();
                }
            });
    });
    changed
}

fn slider(ui: &mut egui::Ui, lang: &str, label: &str, value: &mut f64, range: std::ops::RangeInclusive<f64>) {
    if ui.available_width() < 380.0 {
        ui.label(tr(lang, label));
        ui.spacing_mut().slider_width = (ui.available_width() - 64.0).clamp(30.0, 140.0);
        ui.add(egui::Slider::new(value, range));
    } else {
        ui.add(egui::Slider::new(value, range).text(tr(lang, label)));
    }
}

fn interface_font_size(config: &Config) -> f32 {
    config.extras.get("SettingsFontSize").and_then(serde_json::Value::as_f64)
        .filter(|value| value.is_finite()).unwrap_or(14.0).clamp(12.0, 20.0) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_action_pickers_preserve_imports_but_offer_only_supported_choices() {
        for os in [egui::os::OperatingSystem::Mac, egui::os::OperatingSystem::Windows] {
            for kind in ["Window", "Command"] {
                let mac = os == egui::os::OperatingSystem::Mac;
                let (imported, replacement, platform_option) = if kind == "Window" {
                    ("Topmost", "Left", "Opacity")
                } else if mac { ("cmd", "zsh", "wsl") } else { ("zsh", "cmd", "wsl") };
                let ctx = egui::Context::default();
                ctx.set_os(os);
                let mut action = Action { kind: kind.into(), parameter: if kind == "Window" { imported.into() } else { "echo native".into() },
                    command_terminal: if kind == "Command" { imported.into() } else { String::new() }, ..Action::default() };
                let mut click = None;
                for frame in 0..8 {
                    let events = match (frame, click) {
                        (2 | 5, Some(pos)) => vec![egui::Event::PointerMoved(pos),
                            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                                pressed: true, modifiers: egui::Modifiers::NONE }],
                        (3 | 6, Some(pos)) => vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                            pressed: false, modifiers: egui::Modifiers::NONE }],
                        _ => Vec::new(),
                    };
                    let mut output = ctx.run_ui(egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 1600.0))),
                        events, ..Default::default()
                    }, |ui| { editor::action_form(ui, &mut action, &[], &mut String::new(), "en", &mut Vec::new()); });
                    output.textures_delta.clear();
                    if matches!(frame, 1 | 4) {
                        let mut text = Vec::new();
                        for clipped in &output.shapes { collect_text(&clipped.shape, clipped.clip_rect, &mut text); }
                        let label = tr("en", if frame == 1 { imported } else { replacement });
                        click = text.iter().rev().find(|(text, _, _)| text == label).map(|(_, bounds, _)| bounds.center());
                        assert!(click.is_some(), "{os:?}/{kind}: missing real picker choice {label}");
                        if frame == 4 {
                            let current = if kind == "Window" { &action.parameter } else { &action.command_terminal };
                            assert_eq!(current, imported, "opening the picker must not replace an imported unsupported value");
                            assert_eq!(text.iter().any(|(label, _, _)| label == tr("en", platform_option)), !mac,
                                "macOS must not advertise unsupported Windows choices");
                        }
                    }
                }
                let current = if kind == "Window" { &action.parameter } else { &action.command_terminal };
                assert_eq!(current, replacement, "choosing a supported alternative must update the real action");
            }
        }
    }

    #[test]
    fn windows_recording_uses_the_physical_logo_snapshot_instead_of_egui_command() {
        for logo in [false, true] {
            for control in [false, true] {
                let ctx = egui::Context::default();
                ctx.set_os(egui::os::OperatingSystem::Windows);
                let modifiers = egui::Modifiers { ctrl: control, command: control, ..egui::Modifiers::NONE };
                let mut config = Config::default();
                let mut state = State { recording: true, ..State::default() };
                let mut output = ctx.run_ui(egui::RawInput {
                    events: vec![egui::Event::Key { key: egui::Key::K, physical_key: None,
                        pressed: true, repeat: false, modifiers }], ..Default::default()
                }, |ui| record_trigger(ui.ctx(), &mut config, &mut state, logo));
                output.textures_delta.clear();
                assert_eq!((config.trigger.require_ctrl, config.trigger.require_win), (control, logo));
                assert!(!state.recording);
            }
        }
    }

    #[test]
    fn hotkey_editor_accepts_platform_example_without_rewriting_existing_control_tokens() {
        for (os, example) in [(egui::os::OperatingSystem::Mac, "Cmd+Shift+S"), (egui::os::OperatingSystem::Windows, "Ctrl+Shift+S")] {
            let ctx = egui::Context::default();
            ctx.set_os(os);
            let mut action = Action { kind: "Hotkey".into(), parameter: String::new(), ..Action::default() };
            let mut click = None;
            for frame in 0..6 {
                let events = match (frame, click) {
                    (2, Some(pos)) => vec![egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                            pressed: true, modifiers: egui::Modifiers::NONE }],
                    (3, Some(pos)) => vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                        pressed: false, modifiers: egui::Modifiers::NONE }],
                    (4, _) => vec![egui::Event::Text(example.to_owned())],
                    _ => Vec::new(),
                };
                let mut output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0, 1200.0))),
                    events, ..Default::default()
                }, |ui| { editor::action_form(ui, &mut action, &[], &mut String::new(), "en", &mut Vec::new()); });
                output.textures_delta.clear();
                if frame == 1 {
                    let mut text = Vec::new();
                    for clipped in &output.shapes { collect_text(&clipped.shape, clipped.clip_rect, &mut text); }
                    click = text.iter().find(|(label, _, _)| label == example).map(|(_, bounds, _)| bounds.center());
                    assert!(click.is_some(), "{os:?}: platform example must be the real editor hint");
                }
            }
            assert_eq!(action.parameter, example, "typing into the actual parameter field must preserve semantic tokens");
            assert!(crate::actions::validate_action(&action).is_ok());
            action.parameter = "Ctrl+S".into();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                editor::action_form(ui, &mut action, &[], &mut String::new(), "ja", &mut Vec::new());
            });
            output.textures_delta.clear();
            assert_eq!(action.parameter, "Ctrl+S", "platform and language changes must not reinterpret explicit Control");
        }
    }

    #[test]
    fn history_keyboard_shortcuts_follow_the_platform_primary_modifier() {
        for os in [egui::os::OperatingSystem::Mac, egui::os::OperatingSystem::Windows] {
            let ctx = egui::Context::default();
            ctx.set_os(os);
            let mut config = Config::default();
            let original = config.clone();
            let mut state = State::default();
            state.remember(original.clone());
            config.drag_threshold += 10.0;
            let edited = config.clone();
            let primary = if os == egui::os::OperatingSystem::Mac {
                egui::Modifiers { mac_cmd: true, command: true, ..egui::Modifiers::NONE }
            } else { egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE } };
            for (key, modifiers, expected) in [
                (egui::Key::Z, primary, &original),
                (if os == egui::os::OperatingSystem::Mac { egui::Key::Z } else { egui::Key::Y },
                    egui::Modifiers { shift: os == egui::os::OperatingSystem::Mac, ..primary }, &edited),
            ] {
                let mut output = ctx.run_ui(egui::RawInput {
                    events: vec![egui::Event::ModifiersChanged(modifiers),
                        egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }],
                    ..Default::default()
                }, |ui| { let _ = show(ui.ctx(), &mut config, &mut state); });
                output.textures_delta.clear();
                assert_eq!(&config, expected, "{os:?}: history shortcut did not match its tooltip");
            }
        }
    }

    #[test]
    fn recording_keeps_physical_control_and_command_distinct_on_each_platform() {
        for (os, modifiers, control, command) in [
            (egui::os::OperatingSystem::Mac, egui::Modifiers { ctrl: true, ..egui::Modifiers::NONE }, true, false),
            (egui::os::OperatingSystem::Mac, egui::Modifiers { mac_cmd: true, command: true, ..egui::Modifiers::NONE }, false, true),
            (egui::os::OperatingSystem::Mac, egui::Modifiers { ctrl: true, mac_cmd: true, command: true, ..egui::Modifiers::NONE }, true, true),
            (egui::os::OperatingSystem::Windows, egui::Modifiers { ctrl: true, command: true, ..egui::Modifiers::NONE }, true, false),
            (egui::os::OperatingSystem::Windows, egui::Modifiers { command: true, ..egui::Modifiers::NONE }, false, false),
        ] {
            let ctx = egui::Context::default();
            ctx.set_os(os);
            let mut config = Config { language: "en".into(), ..Config::default() };
            config.trigger.display_text = "Imported Windows caption".into();
            let mut state = State { recording: true, ..State::default() };
            let mut output = ctx.run_ui(egui::RawInput {
                events: vec![egui::Event::ModifiersChanged(modifiers),
                    egui::Event::Key { key: egui::Key::S, physical_key: None,
                    pressed: true, repeat: false, modifiers }],
                ..Default::default()
            }, |ui| { let _ = show(ui.ctx(), &mut config, &mut state); });
            output.textures_delta.clear();
            assert!(!state.recording);
            assert_eq!((config.trigger.require_ctrl, config.trigger.require_win), (control, command), "{os:?}/{modifiers:?}");
            assert_eq!(config.trigger.key, "S");
            assert_eq!(config.trigger.vk_code, u32::from(b'S'));
            assert_eq!(config.trigger.display_text, "Imported Windows caption");
            let caption = pages::trigger_caption(&config.trigger, "en", os);
            assert!(state.status.contains(&caption), "recording feedback must show the binding that will execute");
        }
    }

    #[test]
    fn shell_text_stays_readable_in_both_themes_including_disabled_controls() {
        let ctx = egui::Context::default();
        for name in ["Light", "Dark", "TitaniumGray"] {
            let config = Config { app_theme: name.to_owned(), ..Config::default() };
            apply_shell_style(&ctx, &config);
            let style = ctx.global_style();
            let visuals = &style.visuals;
            let panel = visuals.panel_fill;
            assert!(theme::contrast_ratio(visuals.weak_text_color(), panel, panel) >= 4.5, "{name}: weak text");
            assert!(theme::contrast_ratio(visuals.selection.stroke.color, visuals.selection.bg_fill, panel) >= 4.5, "{name}: selected text");
            let disabled = visuals.widgets.inactive.fg_stroke.color.gamma_multiply(visuals.disabled_alpha);
            assert!(theme::contrast_ratio(disabled, panel, panel) >= 4.5, "{name}: disabled text");
        }
    }

    #[test]
    fn font_size_and_zoom_are_absolute_bounded_and_persisted() {
        let mut config = Config::default();
        config.extras.insert("UnrelatedFutureOption".into(), serde_json::json!({"keep": true}));
        for (stored, expected) in [(serde_json::json!(1), 12.0), (serde_json::json!(18), 18.0),
            (serde_json::json!(200), 20.0), (serde_json::json!("large"), 14.0)] {
            config.extras.insert("SettingsFontSize".into(), stored);
            assert_eq!(interface_font_size(&config), expected);
            let ctx = egui::Context::default();
            for (requested, expected_scale) in [(0.1, 0.8), (1.25, 1.25), (4.0, 2.0), (f64::NAN, 1.0)] {
                config.settings_ui_scale = requested;
                for _ in 0..4 {
                    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| apply_shell_style(ui.ctx(), &config));
                    output.textures_delta.clear();
                }
                assert_eq!(ctx.global_style().text_styles[&egui::TextStyle::Body].size, expected);
                assert!((ctx.zoom_factor() - expected_scale).abs() < 0.001);
            }
        }
        config.settings_ui_scale = 1.0;
        let round_trip: Config = serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
        assert_eq!(round_trip.extras["SettingsFontSize"], config.extras["SettingsFontSize"]);
        assert_eq!(round_trip.extras["UnrelatedFutureOption"], config.extras["UnrelatedFutureOption"]);
    }

    fn collect_text(shape: &egui::epaint::Shape, clip: egui::Rect, output: &mut Vec<(String, egui::Rect, egui::Rect)>) {
        match shape {
            egui::epaint::Shape::Text(text) => output.push((text.galley.job.text.clone(), text.visual_bounding_rect(), clip)),
            egui::epaint::Shape::Vec(shapes) => for shape in shapes { collect_text(shape, clip, output); },
            _ => {}
        }
    }

    #[test]
    fn footer_actions_remain_visible_at_900_pixels_and_maximum_zoom() {
        for language in ["en", "zh-CN", "zh-TW", "ja"] {
            for zoom in [0.8, 1.0, 2.0] {
                for font_size in [14, 20] {
                    let ctx = egui::Context::default();
                    ctx.set_zoom_factor(zoom);
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900.0 / zoom, 700.0 / zoom));
                    let mut config = Config { language: language.to_owned(), settings_ui_scale: zoom as f64, ..Config::default() };
                    config.extras.insert("SettingsFontSize".into(), serde_json::json!(font_size));
                    let mut state = State::default();
                    let mut text = Vec::new();
                    for _ in 0..3 {
                        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                            let _ = show(ui.ctx(), &mut config, &mut state);
                        });
                        output.textures_delta.clear();
                        text.clear();
                        for clipped in output.shapes { collect_text(&clipped.shape, clipped.clip_rect, &mut text); }
                    }
                    let mut footer_row: Option<f32> = None;
                    for key in ["Import configuration", "Export configuration", "Save changes", "Close to tray"] {
                        let label = tr(language, key);
                        let (_, bounds, clip) = text.iter().find(|(text, _, _)| text == label)
                            .unwrap_or_else(|| panic!("{language}/{zoom}/{font_size}: missing {key}"));
                        assert!(screen.expand(1.0).contains_rect(*bounds), "{language}/{zoom}/{font_size}: {key} outside window");
                        assert!(clip.expand(1.0).contains_rect(*bounds), "{language}/{zoom}/{font_size}: {key} clipped");
                        if zoom == 1.0 && font_size == 14 {
                            if let Some(y) = footer_row { assert!((bounds.center().y - y).abs() < 1.0, "{language}: ordinary footer wrapped"); }
                            footer_row = Some(bounds.center().y);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn responsive_pages_keep_controls_in_bounds_and_preview_visible_before_scrolling() {
        for width in [900.0, 1280.0] {
            for zoom in [1.0, 2.0] {
                for page in [1, 2] {
                    let ctx = egui::Context::default();
                    ctx.set_zoom_factor(zoom);
                    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width / zoom, 800.0 / zoom));
                    let mut config = Config { language: "en".into(), settings_ui_scale: zoom as f64, ..Config::default() };
                    let mut state = State { page, ..State::default() };
                    let mut output = egui::FullOutput::default();
                    for _ in 0..3 {
                        output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), ..Default::default() }, |ui| {
                            let _ = show(ui.ctx(), &mut config, &mut state);
                        });
                        output.textures_delta.clear();
                    }
                    let mut text = Vec::new();
                    for clipped in &output.shapes {
                        collect_text(&clipped.shape, clipped.clip_rect, &mut text);
                        if let egui::epaint::Shape::Rect(rect) = &clipped.shape {
                            if rect.rect.left() > 168.0 && rect.rect.intersects(clipped.clip_rect) {
                                assert!(rect.rect.right() <= screen.right() + 1.0, "{width}/{zoom}/{page}: control exceeds window");
                            }
                        }
                    }
                    for key in ["Live preview", "Try wheel at cursor"] {
                        let (_, bounds, clip) = text.iter().find(|(text, _, _)| text == tr("en", key))
                            .unwrap_or_else(|| panic!("{width}/{zoom}/{page}: missing {key}"));
                        assert!(clip.expand(1.0).contains_rect(*bounds) && screen.contains_rect(*bounds),
                            "{width}/{zoom}/{page}: preview is not initially visible");
                    }
                    assert!(text.iter().any(|(label, bounds, clip)| label == "StarPie" && bounds.left() > 168.0
                        && clip.contains_rect(*bounds) && screen.contains_rect(*bounds)), "wheel canvas is below the first viewport");
                }
            }
        }
    }

    #[test]
    fn switching_to_appearance_and_actions_renders_preview_without_context_lock_reentry() {
        let ctx = egui::Context::default();
        let mut config = Config::default();
        config.profiles[0].actions[0].icon_key = "Command".to_owned();
        let mut state = State::default();
        for width in [900.0, 1280.0] {
            for page in [0, 1, 2, 1, 0] {
                state.page = page;
                let mut output = ctx.run_ui(egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 800.0))),
                    ..Default::default()
                }, |ui| { let _ = show(ui.ctx(), &mut config, &mut state); });
                output.textures_delta.clear();
                assert!(!output.shapes.is_empty(), "page {page} did not render");
            }
        }
    }

    #[test]
    fn sidebar_scroll_reaches_display_controls_at_maximum_zoom() {
        let ctx = egui::Context::default();
        ctx.set_zoom_factor(2.0);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(450.0, 350.0));
        let mut config = Config { language: "en".into(), settings_ui_scale: 2.0, ..Config::default() };
        config.extras.insert("SettingsFontSize".into(), serde_json::json!(20));
        let mut state = State::default();
        let mut initially_visible = false;
        let mut visible_after_scroll = false;
        for frame in 0..24 {
            let mut events = vec![egui::Event::PointerMoved(egui::pos2(70.0, 170.0))];
            if frame == 3 {
                events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -2400.0), modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel,
                });
            }
            let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(screen), events, ..Default::default() }, |ui| {
                let _ = show(ui.ctx(), &mut config, &mut state);
            });
            output.textures_delta.clear();
            let visible = output.shapes.iter().any(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text) if text.galley.job.text == "Pause global shortcuts" => {
                    clipped.clip_rect.expand(1.0).contains_rect(text.visual_bounding_rect())
                        && screen.contains_rect(text.visual_bounding_rect())
                }
                _ => false,
            });
            if frame == 2 { initially_visible = visible; }
            if frame > 3 { visible_after_scroll |= visible; }
        }
        assert!(!initially_visible, "fixture must require scrolling");
        assert!(visible_after_scroll, "sidebar display controls cannot be reached by scrolling");
    }

    #[test]
    fn undo_redo_preserve_complete_configuration() {
        let mut state = State::default();
        let mut config = Config::default();
        let original = config.clone();
        state.remember(original.clone());
        config.drag_threshold += 10.0;
        let edited = config.clone();
        state.undo(&mut config);
        assert_eq!(config, original);
        state.redo(&mut config);
        assert_eq!(config, edited);
    }

    #[test]
    fn virtual_keys_cover_recorded_function_keys() {
        assert_eq!(key_virtual_code("F1"), 0x70);
        assert_eq!(key_virtual_code("F24"), 0x87);
        assert_eq!(key_virtual_code("A"), 0x41);
        assert_eq!(key_virtual_code("ArrowLeft"), 0x25);
    }
}
