use super::{Command, Modifier, State, combo, editor, field, modifier_caption, modifier_label, section, slider, theme, tr};
use crate::model::{Action, Config, GestureMapping, Profile, Trigger, TriggerMode};
use egui::{Color32, RichText};

pub(super) fn trigger(ui: &mut egui::Ui, config: &mut Config, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    section(ui, lang, "Activation shortcut", |ui| {
        ui.label(RichText::new(trigger_caption(&config.trigger, lang, ui.ctx().os())).strong().size(18.0));
        if state.recording {
            ui.colored_label(Color32::from_rgb(180, 50, 50), tr(lang, "Press a key or mouse button; Escape cancels"));
            let modifiers = ui.input(|input| input.modifiers);
            let system = if ui.ctx().os() == egui::os::OperatingSystem::Mac { modifiers.mac_cmd }
                else { crate::native::recording_system_modifier() };
            ui.label(modifier_caption(ui.ctx().os(), modifiers.ctrl, modifiers.shift, modifiers.alt, system, "…"));
        } else if ui.button(tr(lang, "Record shortcut")).clicked() { state.recording = true; }
        binding_editor(ui, &mut config.trigger, lang);
        if config.trigger.trigger_type == "Mouse" { config.trigger_button.clone_from(&config.trigger.mouse_button); }
        slider(ui, lang, "Drag threshold", &mut config.drag_threshold, 1.0..=100.0);
        slider(ui, lang, "Deadzone radius", &mut config.core_deadzone_radius, 0.0..=150.0);
        if config.trigger.mode.is_none() { ui.checkbox(&mut config.long_press_trigger, tr(lang, "Activate on long press")); }
        if config.long_press_trigger || matches!(config.trigger.mode, Some(TriggerMode::Hold | TriggerMode::HoldThenDrag))
            || config.profiles.iter().any(|profile| profile.trigger.as_ref().is_some_and(|trigger| matches!(trigger.mode, Some(TriggerMode::Hold | TriggerMode::HoldThenDrag)))) {
            slider(ui, lang, "Long press delay (ms)", &mut config.long_press_delay_ms, 100.0..=2000.0);
        }
        ui.checkbox(&mut config.enable_mouse_release_debounce, tr(lang, "Debounce mouse release"));
        if config.enable_mouse_release_debounce { ui.add(egui::Slider::new(&mut config.mouse_release_debounce_ms, 1..=100).text(tr(lang, "Debounce (ms)"))); }
    });
    section(ui, lang, "Application profiles", |ui| {
        ui.label(tr(lang, "Named wheels can share an application when their shortcuts differ"));
        ui.label(tr(lang, "Use Global as the process name for a wheel available in every application"));
        for (index, profile) in config.profiles.iter_mut().enumerate() {
            ui.push_id(("profile_trigger", index), |ui| {
                egui::CollapsingHeader::new(if profile.display_name.is_empty() { &profile.process_name } else { &profile.display_name })
                    .show(ui, |ui| {
                        field(ui, lang, "Profile name", &mut profile.display_name);
                        if index != 0 {
                            field(ui, lang, "Process name", &mut profile.process_name);
                            field(ui, lang, "Additional processes (semicolon separated)", &mut profile.bound_processes);
                        }
                        profile_trigger(ui, profile, lang);
                    });
            });
        }
        trigger_conflicts(ui, config, lang);
    });
    section(ui, lang, "Submenus & animation", |ui| {
        ui.checkbox(&mut config.enable_multi_tier, tr(lang, "Enable cascading subactions"));
        combo(ui, lang, "Submenu style", &mut config.submenu_style, &["Wheel", "Fan"]);
        ui.checkbox(&mut config.auto_expand_sub_rings_on_popup, tr(lang, "Expand all subrings on activation"));
        ui.checkbox(&mut config.lock_parent_sector_on_submenu, tr(lang, "Lock parent sector while submenu is open"));
        ui.checkbox(&mut config.link_sub_actions_when_dragging, tr(lang, "Move subactions with their parent"));
        slider(ui, lang, "Submenu trigger distance", &mut config.sub_wheel_trigger_distance, config.wheel_radius..=1000.0);
        combo(ui, lang, "Animation speed", &mut config.animation_speed, &["Elegant", "Balanced", "Fast", "Custom"]);
        if config.animation_speed == "Custom" { slider(ui, lang, "Animation duration (ms)", &mut config.custom_animation_duration_ms, 0.0..=1000.0); }
        ui.checkbox(&mut config.enable_outer_escape_cancel, tr(lang, "Cancel outside wheel"));
        slider(ui, lang, "Outer escape distance", &mut config.outer_escape_distance, config.wheel_radius..=1200.0);
        ui.checkbox(&mut config.enable_cancel_action, tr(lang, "Run action on outer escape"));
        if config.enable_cancel_action {
            ui.push_id("cancel_action", |ui| editor::action_form(ui, &mut config.cancel_action, &state.plugins, &mut state.parameter_input, lang, commands));
        }
    });
    section(ui, lang, "Mouse gestures", |ui| {
        ui.checkbox(&mut config.gesture_enabled, tr(lang, "Enable mouse gestures"));
        combo(ui, lang, "Gesture button", &mut config.gesture_trigger_button, &["RightButton", "MiddleButton", "XButton1", "XButton2"]);
        combo(ui, lang, "Gesture hint placement", &mut config.gesture_hint_placement, &["Auto", "U", "D", "L", "R", "UL", "UR", "DL", "DR"]);
        ui.label(tr(lang, "Trackpad clicks use the system mouse events; system multi-finger gestures are not intercepted"));
        slider(ui, lang, "Segment sensitivity", &mut config.gesture_segment_sensitivity, 5.0..=150.0);
        ui.label(tr(lang, "Use U, D, L, R directions, for example U-R or L-D"));
        let mut remove = None;
        for (index, mapping) in config.gesture_mappings.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                egui::CollapsingHeader::new(format!("{} · {}", mapping.pattern, mapping.action.name)).show(ui, |ui| {
                    field(ui, lang, "Direction pattern", &mut mapping.pattern);
                    if let Err(error) = crate::model::normalize_gesture_pattern(&mapping.pattern) {
                        ui.colored_label(Color32::from_rgb(180, 50, 50), error.to_string());
                    }
                    editor::action_form(ui, &mut mapping.action, &state.plugins, &mut state.parameter_input, lang, commands);
                    if ui.button(tr(lang, "Delete gesture")).clicked() { remove = Some(index); }
                });
            });
        }
        if let Some(index) = remove { config.gesture_mappings.remove(index); }
        if ui.button(tr(lang, "Add gesture")).clicked() {
            config.gesture_mappings.push(GestureMapping { pattern: "U".to_owned(), action: Action::default(), ..GestureMapping::default() });
        }
    });
    section(ui, lang, "Application isolation", |ui| {
        combo(ui, lang, "Isolation mode", &mut config.isolation_mode, &["Blacklist", "Whitelist"]);
        ui.checkbox(&mut config.disable_on_full_screen, tr(lang, "Bypass in fullscreen applications"));
        ui.horizontal_wrapped(|ui| {
            for (value, modifier) in [(&mut config.disable_on_ctrl, Modifier::Control),
                (&mut config.disable_on_shift, Modifier::Shift), (&mut config.disable_on_alt, Modifier::Alt)] {
                ui.checkbox(value, tr(lang, "Bypass while holding {modifier}")
                    .replace("{modifier}", modifier_label(modifier, ui.ctx().os())));
            }
        });
        let processes = if config.isolation_mode.eq_ignore_ascii_case("Whitelist") { &mut config.whitelisted_processes } else { &mut config.blacklisted_processes };
        let mut remove = None;
        for (index, process) in processes.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(process).desired_width(ui.available_width().min(260.0)));
                    if ui.small_button(tr(lang, "Remove")).clicked() { remove = Some(index); }
                });
            });
        }
        if let Some(index) = remove { processes.remove(index); }
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut state.list_input).hint_text(tr(lang, "Process name")).desired_width(ui.available_width().min(260.0)));
            if ui.button(tr(lang, "Add process")).clicked() && !state.list_input.trim().is_empty() {
                let name = state.list_input.trim().to_owned();
                if !processes.iter().any(|process| process.eq_ignore_ascii_case(&name)) { processes.push(name); }
                state.list_input.clear();
            }
        });
        if ui.button(tr(lang, "Choose application")).clicked() && let Some(path) = rfd::FileDialog::new().pick_file() {
            if let Some(name) = path.file_name().map(|name| name.to_string_lossy().into_owned()) && !processes.contains(&name) { processes.push(name); }
        }
    });
}

fn binding_editor(ui: &mut egui::Ui, trigger: &mut Trigger, lang: &str) {
    let mut changed = combo(ui, lang, "Trigger type", &mut trigger.trigger_type, &["Mouse", "Keyboard"]);
    if trigger.trigger_type == "Mouse" {
        changed |= combo(ui, lang, "Mouse button", &mut trigger.mouse_button,
            &["RightButton", "MiddleButton", "XButton1", "XButton2", "LeftButton"]);
    } else {
        changed |= field(ui, lang, "Key", &mut trigger.key).changed();
        if super::key_virtual_code(&trigger.key) == 0 {
            ui.colored_label(Color32::from_rgb(180, 50, 50), tr(lang, "This key cannot be used as a trigger; choose another key"));
        }
    }
    ui.horizontal_wrapped(|ui| {
        changed |= ui.checkbox(&mut trigger.require_ctrl, modifier_label(Modifier::Control, ui.ctx().os())).changed();
        changed |= ui.checkbox(&mut trigger.require_shift, modifier_label(Modifier::Shift, ui.ctx().os())).changed();
        changed |= ui.checkbox(&mut trigger.require_alt, modifier_label(Modifier::Alt, ui.ctx().os())).changed();
        changed |= ui.checkbox(&mut trigger.require_win, modifier_label(Modifier::System, ui.ctx().os())).changed();
    });
    ui.label(tr(lang, "Activation mode"));
    egui::ComboBox::from_id_salt("activation_mode")
        .selected_text(tr(lang, mode_label(trigger.mode))).show_ui(ui, |ui| {
            ui.selectable_value(&mut trigger.mode, None, tr(lang, "Legacy (preserve existing behavior)"));
            for mode in [TriggerMode::Drag, TriggerMode::Hold, TriggerMode::HoldThenDrag, TriggerMode::Immediate] {
                ui.selectable_value(&mut trigger.mode, Some(mode), tr(lang, mode_label(Some(mode))));
            }
        }).response.on_hover_text(tr(lang, "Activation mode"));
    if changed {
        trigger.vk_code = if trigger.trigger_type == "Mouse" { 0 } else { super::key_virtual_code(&trigger.key) };
    }
}

pub(super) fn trigger_caption(trigger: &Trigger, lang: &str, os: egui::os::OperatingSystem) -> String {
    let key = if trigger.trigger_type.is_empty() || trigger.trigger_type.eq_ignore_ascii_case("Mouse") {
        tr(lang, &trigger.mouse_button).to_owned()
    } else if trigger.vk_code != 0 {
        crate::native::virtual_key_name(trigger.vk_code)
    } else { trigger.key.clone() };
    modifier_caption(os, trigger.require_ctrl, trigger.require_shift, trigger.require_alt, trigger.require_win, &key)
}

fn mode_label(mode: Option<TriggerMode>) -> &'static str {
    match mode {
        None => "Legacy (preserve existing behavior)", Some(TriggerMode::Drag) => "Drag",
        Some(TriggerMode::Hold) => "Hold", Some(TriggerMode::HoldThenDrag) => "HoldThenDrag",
        Some(TriggerMode::Immediate) => "Immediate",
    }
}

pub(super) fn profile_trigger(ui: &mut egui::Ui, profile: &mut Profile, lang: &str) {
    ui.label(RichText::new(tr(lang, "Profile shortcut")).strong());
    let mut dedicated = profile.trigger.is_some();
    if ui.checkbox(&mut dedicated, tr(lang, "Use a dedicated shortcut")).changed() {
        profile.trigger = dedicated.then(|| Trigger { mode: Some(TriggerMode::Immediate), ..Trigger::default() });
    }
    if let Some(trigger) = &mut profile.trigger {
        ui.label(trigger_caption(trigger, lang, ui.ctx().os()));
        binding_editor(ui, trigger, lang);
    }
    else { ui.label(tr(lang, "Inherits the global shortcut")); }
}

pub(super) fn trigger_conflicts(ui: &mut egui::Ui, config: &Config, lang: &str) {
    let conflicts = crate::native::trigger_conflicts(config);
    if !conflicts.is_empty() {
        ui.colored_label(Color32::from_rgb(180, 50, 50), tr(lang, "Trigger conflicts"));
        ui.label(tr(lang, "Conflicting shortcuts are bypassed until they are changed"));
        for (left, right) in conflicts {
            ui.label(format!("{} ↔ {}", config.profiles[left].display_name, config.profiles[right].display_name));
        }
    }
    if config.gesture_enabled && config.profiles.iter().any(|profile| {
        let trigger = profile.trigger.as_ref().unwrap_or(&config.trigger);
        trigger.trigger_type.eq_ignore_ascii_case("Mouse") && trigger.mouse_button.eq_ignore_ascii_case(&config.gesture_trigger_button)
    }) {
        ui.colored_label(Color32::from_rgb(180, 50, 50), tr(lang, "Gesture and wheel shortcuts must use different buttons"));
    }
}

pub(super) fn appearance(ui: &mut egui::Ui, config: &mut Config, state: &mut State, lang: &str) {
    section(ui, lang, "Theme studio", |ui| {
        ui.horizontal_wrapped(|ui| {
            for id in ["paper", "obsidian", "forest", "glacier", "pixel"] {
                if ui.selectable_label(config.selected_art_style_id == id, tr(lang, id)).clicked() { crate::wheel::apply_theme(config, id); }
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr(lang, "Import theme")).clicked() && let Some(path) = rfd::FileDialog::new().add_filter("StarPie theme", &["json"]).pick_file() {
                match theme::import(&path, config) { Ok(()) => state.status = tr(lang, "Theme imported; save to keep changes").to_owned(), Err(error) => state.status = error.to_string() }
            }
            if ui.button(tr(lang, "Export theme")).clicked() && let Some(path) = rfd::FileDialog::new().add_filter("StarPie theme", &["json"]).set_file_name("custom.starpie-theme.json").save_file() {
                match theme::export(&path, config) { Ok(()) => state.status = format!("{}: {}", tr(lang, "Theme exported"), path.display()), Err(error) => state.status = error.to_string() }
            }
        });
        combo(ui, lang, "Wheel style", &mut config.ui_style, &["ClassicRing", "CleanSectors", "Glassmorphism"]);
        if combo(ui, lang, "Wheel theme", &mut config.theme,
            &["System", "Light", "Dark", "MatchaForest", "GlacialIce", "MorandiMuted", "Custom"]) {
            let id = match config.theme.as_str() {
                "Dark" => Some("obsidian"), "Light" | "MorandiMuted" => Some("paper"),
                "MatchaForest" => Some("forest"), "GlacialIce" => Some("glacier"),
                "System" => Some(if ui.visuals().dark_mode { "obsidian" } else { "paper" }),
                _ => None,
            };
            if let Some(id) = id {
                let selection = config.theme.clone();
                let interface_theme = config.app_theme.clone();
                crate::wheel::apply_theme(config, id);
                config.theme = selection;
                config.app_theme = interface_theme;
            }
        }
        combo(ui, lang, "Sector shape", &mut config.shape, &["Original", "Circle", "RoundedCapsule", "HexagonHive"]);
        for (label, value) in [("Sector background", &mut config.custom_sector_bg), ("Sector border", &mut config.custom_sector_border),
            ("Highlight background", &mut config.custom_highlight_bg), ("Highlight border", &mut config.custom_highlight_border), ("Text color", &mut config.custom_text)] {
            if color(ui, lang, label, value) {
                config.theme = "Custom".to_owned();
                config.selected_art_style_id = "custom".to_owned();
            }
        }
    });
    section(ui, lang, "Wheel dimensions", |ui| {
        slider(ui, lang, "Outer radius", &mut config.wheel_radius, 60.0..=600.0);
        slider(ui, lang, "Inner radius", &mut config.inner_radius, 0.0..=config.wheel_radius.max(1.0));
        slider(ui, lang, "Center radius", &mut config.core_radius, 0.0..=config.inner_radius.max(1.0));
        slider(ui, lang, "Sector gap", &mut config.sector_gap, 0.0..=30.0);
        slider(ui, lang, "Corner radius", &mut config.sector_corner_radius, 0.0..=80.0);
        slider(ui, lang, "Icon size", &mut config.sector_icon_size, 8.0..=128.0);
        slider(ui, lang, "Font size", &mut config.sector_font_size, 6.0..=64.0);
        slider(ui, lang, "Center font size", &mut config.core_font_size, 6.0..=64.0);
    });
    section(ui, lang, "Labels & layout", |ui| {
        ui.checkbox(&mut config.show_text, tr(lang, "Show sector labels"));
        ui.checkbox(&mut config.show_selected_action_text, tr(lang, "Show selected action label"));
        ui.checkbox(&mut config.show_core_circle, tr(lang, "Show center circle"));
        ui.checkbox(&mut config.mappings_canvas_show_text, tr(lang, "Show labels in action canvas"));
        field(ui, lang, "Center title", &mut config.core_title);
        field(ui, lang, "Center subtitle", &mut config.core_subtitle);
        combo(ui, lang, "Layout", &mut config.icon_layout_mode, &["IconAndText", "IconOnly", "TextOnly"]);
        combo(ui, lang, "Text placement", &mut config.sector_text_placement, &["Bottom", "Top", "Left", "Right", "Center"]);
        slider(ui, lang, "Text offset X", &mut config.sector_text_offset_x, -100.0..=100.0);
        slider(ui, lang, "Text offset Y", &mut config.sector_text_offset_y, -100.0..=100.0);
    });
    section(ui, lang, "Subwheel appearance", |ui| {
        slider(ui, lang, "Subwheel radius", &mut config.sub_wheel_outer_radius, 30.0..=800.0);
        slider(ui, lang, "Subwheel inner gap", &mut config.sub_wheel_inner_gap, 0.0..=100.0);
        slider(ui, lang, "Corner radius", &mut config.sub_wheel_corner_radius, 0.0..=80.0);
        slider(ui, lang, "Icon size", &mut config.sub_wheel_icon_size, 8.0..=128.0);
        slider(ui, lang, "Font size", &mut config.sub_wheel_font_size, 6.0..=64.0);
        ui.checkbox(&mut config.use_independent_sub_wheel_theme, tr(lang, "Use independent subwheel theme"));
        if config.use_independent_sub_wheel_theme {
            combo(ui, lang, "Subwheel style", &mut config.sub_wheel_ui_style, &["FollowPrimary", "ClassicRing", "CleanSectors", "Glassmorphism"]);
            combo(ui, lang, "Subwheel theme", &mut config.sub_wheel_theme, &["FollowPrimary", "Light", "Dark", "Custom"]);
            let changed = color(ui, lang, "Sector background", &mut config.sub_wheel_custom_sector_bg)
                | color(ui, lang, "Highlight background", &mut config.sub_wheel_custom_highlight_bg)
                | color(ui, lang, "Text color", &mut config.sub_wheel_custom_text);
            if changed { config.sub_wheel_theme = "Custom".to_owned(); }
        }
    });
}

fn color(ui: &mut egui::Ui, lang: &str, label: &str, value: &mut String) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr(lang, label));
        let mut color = theme::parse_color(value).unwrap_or(Color32::WHITE);
        if ui.color_edit_button_srgba(&mut color).changed() {
            *value = theme::color_string(color);
            changed = true;
        }
        changed |= ui.add(egui::TextEdit::singleline(&mut *value).desired_width(ui.available_width().min(100.0))).changed();
        if theme::parse_color(value).is_none() { ui.colored_label(Color32::from_rgb(180, 50, 50), tr(lang, "Invalid color")); }
    });
    changed
}

pub(super) fn system(ui: &mut egui::Ui, config: &mut Config, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    section(ui, lang, "General", |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(lang, "Language"));
            egui::ComboBox::from_id_salt("language").selected_text(match config.language.as_str() {
                "en" | "en-US" => "English", "ja" | "ja-JP" => "日本語", "zh-TW" => "繁體中文", _ => "简体中文",
            }).show_ui(ui, |ui| {
                for (id, name) in [("zh-CN", "简体中文"), ("zh-TW", "繁體中文"), ("en", "English"), ("ja", "日本語")] {
                    ui.selectable_value(&mut config.language, id.to_owned(), name);
                }
            });
        });
        let mut autostart = state.autostart;
        if ui.checkbox(&mut autostart, tr(lang, "Start at login")).changed() { commands.push(Command::Autostart(autostart)); }
        ui.label(tr(lang, "Input and screen capture permissions"));
        ui.label(&state.permissions);
        if ui.button(tr(lang, "Open permission settings")).clicked() { commands.push(Command::RequestPermissions); }
        if ui.button(tr(lang, "Retry input hooks")).clicked() { commands.push(Command::RetryHooks); }
        ui.label(tr(lang, "Permission changes may require restarting StarPie"));
        #[cfg(target_os = "macos")]
        {
            ui.separator();
            ui.label(tr(lang, "Finder New File"));
            ui.label(tr(lang, "Enable the bundled Finder extension in macOS settings"));
            if ui.button(tr(lang, "Manage Finder extension")).clicked() {
                commands.push(Command::FinderExtensionSettings);
            }
        }
    });
    section(ui, lang, "Screen edges", |ui| {
        ui.checkbox(&mut config.enable_edge_collision_avoidance, tr(lang, "Keep wheel within screen bounds"));
        combo(ui, lang, "Overflow policy", &mut config.edge_overflow_policy, &["ClampShift", "ScreenCenter", "None"]);
        slider(ui, lang, "Horizontal safe margin", &mut config.edge_safe_margin_x, 0.0..=300.0);
        slider(ui, lang, "Vertical safe margin", &mut config.edge_safe_margin_y, 0.0..=300.0);
    });
    section(ui, lang, "Quick search", |ui| {
        slider(ui, lang, "Search width", &mut config.quick_search_width, 480.0..=1600.0);
        slider(ui, lang, "Search height", &mut config.quick_search_height, 320.0..=1200.0);
        ui.checkbox(&mut config.quick_search_pinned, tr(lang, "Keep search window open"));
        if ui.button(tr(lang, "Open search")).clicked() { state.search_open = true; commands.push(Command::Search(state.search_query.clone())); }
    });
    section(ui, lang, "Screen OCR", |ui| {
        let settings = &mut config.ocr_config;
        combo(ui, lang, "OCR engine", &mut settings.engine, &["Local", "Ai", "Custom"]);
        field(ui, lang, "Recognition language", &mut settings.language);
        if matches!(settings.engine.to_ascii_lowercase().as_str(), "ai" | "openai" | "openai-compatible" | "custom" | "http") {
            field(ui, lang, "API URL", &mut settings.api_url);
            ui.label(tr(lang, "API key"));
            ui.add(egui::TextEdit::singleline(&mut settings.api_key).password(true).desired_width(ui.available_width()));
            field(ui, lang, "Model", &mut settings.model);
            ui.label(tr(lang, "Prompt"));
            ui.add(egui::TextEdit::multiline(&mut settings.prompt).desired_rows(3).desired_width(ui.available_width()));
            ui.label(tr(lang, "Remote engines send captured pixels to the configured server"));
        } else { ui.label(tr(lang, "Native OCR uses Apple Vision or Windows OCR on this device")); }
        ui.label(tr(lang, "Configuration exports exclude credentials by default; include them only when needed"));
        if ui.button(tr(lang, "Capture region & recognize")).clicked() { commands.push(Command::Ocr); }
    });
}

pub(super) fn about(ui: &mut egui::Ui, state: &mut State, lang: &str, _commands: &mut Vec<Command>) {
    ui.heading("StarPie · Rust");
    ui.label(format!("{} {}", tr(lang, "Version"), env!("CARGO_PKG_VERSION")));
    ui.add_space(12.0);
    ui.label(tr(lang, "A native, all-Rust radial workspace for macOS and Windows"));
    ui.label(tr(lang, "Inspired by StarPie v2.0.0; no WebView or JavaScript runtime"));
    ui.hyperlink_to(tr(lang, "Original project"), "https://github.com/Star-Pie/StarPie");
    ui.hyperlink_to(tr(lang, "Original documentation"), "https://star-pie.github.io/");
    ui.add_space(16.0);
    ui.label("MIT License · Copyright (c) 2026 Star Pie");
    egui::CollapsingHeader::new(tr(lang, "Open-source license")).show(ui, |ui| {
        ui.label("Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the \"Software\"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:");
        ui.label("The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.");
        ui.label("THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.");
    });
    ui.add_space(20.0);
    if ui.button(tr(lang, "Quit StarPie")).clicked() { state.quit_confirmation = true; }
}

pub(super) fn plugins(ui: &mut egui::Ui, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    ui.label(tr(lang, "Plugins are local native code. Install only packages you trust."));
    ui.horizontal_wrapped(|ui| {
        if ui.button(tr(lang, "Inspect plugin folder")).clicked() && let Some(path) = rfd::FileDialog::new().pick_folder() {
            state.plugin_candidate = None; state.plugin_consent = false; commands.push(Command::InspectPlugin(path));
        }
        if ui.button(tr(lang, "Inspect plugin manifest")).clicked() && let Some(path) = rfd::FileDialog::new().add_filter("plugin.json", &["json"]).pick_file() {
            state.plugin_candidate = None; state.plugin_consent = false;
            if let Some(parent) = path.parent() { commands.push(Command::InspectPlugin(parent.to_path_buf())); }
        }
        if ui.button(tr(lang, "Refresh plugins")).clicked() { commands.push(Command::RefreshPlugins); }
    });
    if state.plugins.is_empty() {
        ui.add_space(24.0);
        ui.label(tr(lang, "No plugins installed. Inspect a local package to begin."));
    }
    for plugin in &state.plugins {
        ui.push_id(&plugin.id, |ui| {
            section(ui, lang, &plugin.name, |ui| {
                ui.label(format!("{} · {} · {}", plugin.id, plugin.version, plugin.author));
                ui.label(&plugin.description);
                ui.label(format!("{}: {}", tr(lang, "Capabilities"), plugin.capabilities.join(", ")));
                ui.label(format!("SHA-256: {}", plugin.sha256));
                ui.label(plugin.path.display().to_string());
                ui.label(format!("{}: {}", tr(lang, "Actions"), plugin.actions.join(", ")));
                let mut enabled = plugin.enabled;
                if ui.checkbox(&mut enabled, tr(lang, "Enabled")).changed() {
                    if enabled { state.plugin_enable = Some(plugin.id.clone()); state.plugin_consent = false; }
                    else { commands.push(Command::EnablePlugin(plugin.id.clone(), false)); }
                }
                if ui.button(tr(lang, "Uninstall plugin")).clicked() { state.plugin_remove = Some(plugin.id.clone()); }
            });
        });
    }
}

pub(super) fn dialogs(ctx: &egui::Context, config: &mut Config, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    search_dialog(ctx, config, state, lang, commands);
    if state.ocr_result.is_some() {
        let mut open = true;
        egui::Window::new(tr(lang, "OCR result")).open(&mut open).default_width(600.0).show(ctx, |ui| {
            if let Some(result) = &mut state.ocr_result {
                ui.add(egui::TextEdit::multiline(result).desired_rows(14).desired_width(ui.available_width()));
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr(lang, "Copy text")).clicked() { ctx.copy_text(result.clone()); }
                    if ui.button(tr(lang, "Capture again")).clicked() { commands.push(Command::Ocr); }
                });
            }
        });
        if !open { state.ocr_result = None; }
    }
    if state.process_picker {
        let mut open = true;
        egui::Window::new(tr(lang, "Choose running application")).open(&mut open).default_width(600.0).show(ctx, |ui| {
            if state.process_entries.is_empty() { ui.label(tr(lang, "No running applications found")); }
            egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                for entry in &state.process_entries {
                    if ui.button(format!("{} · {}", entry.name, entry.path.display())).clicked() {
                        if let Some(profile) = config.profiles.get_mut(state.profile) {
                            profile.process_name = entry.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| entry.name.clone());
                            profile.display_name.clone_from(&entry.name);
                        }
                        state.process_picker = false;
                    }
                }
            });
        });
        state.process_picker &= open;
    }
    let candidate = state.plugin_candidate.as_ref().or_else(|| {
        state.plugin_enable.as_ref().and_then(|id| state.plugins.iter().find(|plugin| &plugin.id == id))
    });
    if let Some(plugin) = candidate {
        let mut open = true;
        let mut accepted = false;
        let mut cancelled = false;
        egui::Window::new(tr(lang, "Review native plugin")).open(&mut open).collapsible(false).resizable(true)
            .default_width(600.0).show(ctx, |ui| {
                ui.heading(&plugin.name);
                ui.label(format!("{} · {} · {}", plugin.id, plugin.version, plugin.author));
                ui.label(&plugin.description);
                ui.label(plugin.path.display().to_string());
                ui.label(RichText::new(tr(lang, "Native plugins have your full user permissions. Worker isolation prevents host crashes; it is NOT an OS security sandbox.")).strong().color(Color32::from_rgb(183, 68, 35)));
                ui.label(tr(lang, "Declared capabilities are not a security boundary. Plugins can access files, network and processes as your user."));
                ui.label(RichText::new(tr(lang, "Capabilities")).strong());
                for capability in &plugin.capabilities { ui.label(capability); }
                ui.label(RichText::new("SHA-256").strong());
                ui.add(egui::Label::new(&plugin.sha256).wrap().selectable(true));
                ui.label(tr(lang, "Compare this full package hash with a trusted source before continuing"));
                if state.plugin_candidate.is_some() { ui.label(tr(lang, "Installation keeps the plugin disabled; enabling requires separate consent")); }
                ui.checkbox(&mut state.plugin_consent, tr(lang, "I trust this package and accept these permissions"));
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(state.plugin_consent, egui::Button::new(tr(lang, if state.plugin_candidate.is_some() { "Install disabled" } else { "Enable plugin" }))).clicked() { accepted = true; }
                    if ui.button(tr(lang, "Cancel")).clicked() { cancelled = true; }
                });
            });
        if accepted {
            if let Some(plugin) = state.plugin_candidate.take() { commands.push(Command::InstallPlugin(plugin.path)); }
            else if let Some(id) = state.plugin_enable.take() { commands.push(Command::EnablePlugin(id, true)); }
        }
        if accepted || cancelled || !open { state.plugin_candidate = None; state.plugin_enable = None; state.plugin_consent = false; }
    }
    if let Some(id) = state.plugin_remove.clone() {
        let mut open = true;
        egui::Window::new(tr(lang, "Uninstall plugin")).open(&mut open).collapsible(false).show(ctx, |ui| {
            ui.label(format!("{}: {}", tr(lang, "Remove this plugin? User data is preserved."), id));
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(lang, "Uninstall plugin")).clicked() { commands.push(Command::RemovePlugin(id.clone())); state.plugin_remove = None; }
                if ui.button(tr(lang, "Cancel")).clicked() { state.plugin_remove = None; }
            });
        });
        if !open { state.plugin_remove = None; }
    }
    if state.quit_confirmation {
        let mut open = true;
        egui::Window::new(tr(lang, "Quit StarPie")).open(&mut open).collapsible(false).show(ctx, |ui| {
            ui.label(tr(lang, "Unsaved changes will be lost. Global shortcuts will stop."));
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(lang, "Quit without saving")).clicked() { commands.push(Command::Quit); state.quit_confirmation = false; }
                if ui.button(tr(lang, "Cancel")).clicked() { state.quit_confirmation = false; }
            });
        });
        state.quit_confirmation &= open;
    }
}

fn search_dialog(ctx: &egui::Context, config: &Config, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    if !state.search_open { return; }
    let mut open = true;
    egui::Window::new(tr(lang, "Quick search")).open(&mut open)
        .default_size(egui::vec2(config.quick_search_width as f32, config.quick_search_height as f32))
        .show(ctx, |ui| {
            let response = ui.add(egui::TextEdit::singleline(&mut state.search_query).hint_text(tr(lang, "Search applications and files")).desired_width(ui.available_width()));
            if response.changed() { commands.push(Command::Search(state.search_query.clone())); }
            let mut categories: Vec<&str> = state.search_entries.iter().map(|entry| entry.category.as_str()).collect();
            categories.sort_unstable(); categories.dedup();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut state.search_category, String::new(), tr(lang, "All"));
                for category in categories { ui.selectable_value(&mut state.search_category, category.to_owned(), tr(lang, category)); }
            });
            let mut launched = None;
            egui::ScrollArea::vertical().max_height(config.quick_search_height as f32 - 100.0).show(ui, |ui| {
                let mut found = false;
                for (index, entry) in state.search_entries.iter().enumerate() {
                    if !state.search_category.is_empty() && state.search_category != entry.category { continue; }
                    found = true;
                    ui.push_id(index, |ui| {
                        if ui.selectable_label(false, format!("{}\n{}", entry.name, entry.path.display())).clicked() { launched = Some(entry.clone()); }
                    });
                }
                if !found { ui.label(tr(lang, "No results. Try another query.")); }
            });
            if response.lost_focus() && ctx.input(|input| input.key_pressed(egui::Key::Enter)) {
                launched = state.search_entries.iter().find(|entry| state.search_category.is_empty() || state.search_category == entry.category).cloned();
            }
            if let Some(entry) = launched {
                commands.push(Command::LaunchEntry(entry));
                if !config.quick_search_pinned { state.search_open = false; }
            }
        });
    state.search_open &= open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn global_and_profile_modifier_inputs_edit_the_displayed_physical_binding() {
        for os in [egui::os::OperatingSystem::Mac, egui::os::OperatingSystem::Windows] {
            for profile in [false, true] {
                let ctx = egui::Context::default();
                ctx.set_os(os);
                let original = "Ctrl+RightButton (legacy Windows caption)";
                let mut config = Config { language: "en".into(), ..Config::default() };
                config.trigger = Trigger { display_text: original.into(), ..Trigger::default() };
                config.profiles[0].trigger = Some(config.trigger.clone());
                let mut state = State::default();
                for modifier in [Modifier::Control, Modifier::System] {
                    let mut click = None;
                    for frame in 0..4 {
                        let events = match (frame, click) {
                            (2, Some(pos)) => vec![egui::Event::PointerMoved(pos),
                                egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                                    pressed: true, modifiers: egui::Modifiers::NONE }],
                            (3, Some(pos)) => vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary,
                                pressed: false, modifiers: egui::Modifiers::NONE }],
                            _ => Vec::new(),
                        };
                        let mut output = ctx.run_ui(egui::RawInput {
                            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 2400.0))),
                            events, ..Default::default()
                        }, |ui| {
                            if profile { profile_trigger(ui, &mut config.profiles[0], "en"); }
                            else { trigger(ui, &mut config, &mut state, "en", &mut Vec::new()); }
                        });
                        output.textures_delta.clear();
                        if frame == 1 {
                            click = output.shapes.iter().find_map(|shape| match &shape.shape {
                                egui::epaint::Shape::Text(text) if text.galley.job.text == modifier_label(modifier, os) =>
                                    Some(text.visual_bounding_rect().center()),
                                _ => None,
                            });
                            assert!(click.is_some(), "{os:?}: physical modifier checkbox is missing");
                        }
                    }
                }
                let binding = if profile { config.profiles[0].trigger.as_ref().unwrap() } else { &config.trigger };
                assert!(binding.require_ctrl && binding.require_win, "checkboxes must retain separate Control and system modifiers");
                assert_eq!(binding.display_text, original, "display metadata must not be rewritten by platform or editing");
                let caption = trigger_caption(binding, "en", os);
                assert!(caption.contains(modifier_label(Modifier::Control, os)));
                assert!(caption.contains(modifier_label(Modifier::System, os)));
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    if profile { profile_trigger(ui, &mut config.profiles[0], "en"); }
                    else { trigger(ui, &mut config, &mut state, "en", &mut Vec::new()); }
                });
                output.textures_delta.clear();
                assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                    egui::epaint::Shape::Text(text) if text.galley.job.text == caption)),
                    "the actual page must render the binding, not the imported Windows caption");
                let round_trip: Config = serde_json::from_value(serde_json::to_value(&config).unwrap()).unwrap();
                assert_eq!(round_trip, config);
            }
        }
    }

    #[test]
    fn shortcut_caption_is_localized_without_overwriting_imported_display_text() {
        let mut trigger = Trigger { display_text: "鼠标右键 (Right Button)".into(), ..Default::default() };
        assert_eq!(trigger_caption(&trigger, "en", egui::os::OperatingSystem::Windows), "Right mouse button");
        assert!(!trigger_caption(&trigger, "zh-CN", egui::os::OperatingSystem::Mac).contains("Right"));
        assert_eq!(trigger.display_text, "鼠标右键 (Right Button)");
        trigger.trigger_type = "Keyboard".into();
        trigger.vk_code = 120;
        trigger.require_ctrl = true;
        assert_eq!(trigger_caption(&trigger, "en", egui::os::OperatingSystem::Windows), "Ctrl+F9");
        assert_eq!(trigger_caption(&trigger, "en", egui::os::OperatingSystem::Mac), "⌃ Control+F9");
    }
}
