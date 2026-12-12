use super::{Command, State, combo, field, section, slider, tr};
use crate::model::{Action, Config, Layer, PluginActionRef, Profile};

fn hotkey_example(os: egui::os::OperatingSystem) -> &'static str {
    if os == egui::os::OperatingSystem::Mac { "Cmd+Shift+S" } else { "Ctrl+Shift+S" }
}
fn profile_label<'a>(profile: &'a Profile, lang: &str) -> &'a str {
    if !profile.display_name.trim().is_empty() { &profile.display_name }
    else if !profile.process_name.trim().is_empty() { &profile.process_name }
    else { tr(lang, "New profile") }
}

pub(super) fn store_layer(config: &mut Config, profile: usize, layer: usize, value: Layer) {
    if let Some(profile) = config.profiles.get_mut(profile) {
        if profile.layers.is_empty() { profile.layers.push(value.clone()); }
        else if let Some(target) = profile.layers.get_mut(layer) { *target = value; }
        profile.active_layer_index = layer.min(profile.layers.len().saturating_sub(1));
        if let Some(active) = profile.layers.get(profile.active_layer_index) {
            profile.actions = active.actions.clone();
            profile.sector_count = active.sector_count;
            profile.center_action = active.center_action.clone();
            profile.enable_center_action = active.enable_center_action;
        }
    }
}

pub(super) fn actions(ui: &mut egui::Ui, config: &mut Config, state: &mut State, lang: &str, commands: &mut Vec<Command>) {
    if config.profiles.is_empty() { config.profiles.push(Profile::default()); }
    state.profile = state.profile.min(config.profiles.len() - 1);
    section(ui, lang, "Application profiles", |ui| {
        ui.horizontal_wrapped(|ui| {
            let old_profile = state.profile;
            egui::ComboBox::from_id_salt("profile_picker")
                .width(ui.spacing().combo_width.min(ui.available_width())).truncate()
                .selected_text(profile_label(&config.profiles[state.profile], lang)).show_ui(ui, |ui| {
                    for (index, profile) in config.profiles.iter().enumerate() {
                        ui.selectable_value(&mut state.profile, index, profile_label(profile, lang));
                    }
                });
            if state.profile != old_profile {
                state.layer = config.profiles[state.profile].active_layer_index;
                state.selected_sub = None;
            }
            if ui.button(tr(lang, "Add profile")).clicked() {
                let mut profile = Profile::default();
                profile.display_name = tr(lang, "New profile").to_owned();
                profile.process_name.clear();
                profile.bound_processes.clear();
                config.profiles.push(profile);
                state.profile = config.profiles.len() - 1;
                state.layer = 0;
            }
            if ui.button(tr(lang, "Duplicate")).clicked() {
                let mut profile = config.profiles[state.profile].clone();
                profile.display_name.push_str(" (2)");
                config.profiles.push(profile);
                state.profile = config.profiles.len() - 1;
            }
            if ui.add_enabled(state.profile > 0, egui::Button::new(tr(lang, "Delete profile"))).clicked() {
                config.profiles.remove(state.profile);
                state.profile = 0;
                state.layer = 0;
            }
        });
        let profile = &mut config.profiles[state.profile];
        field(ui, lang, "Profile name", &mut profile.display_name);
        if state.profile != 0 {
            field(ui, lang, "Process name", &mut profile.process_name);
            field(ui, lang, "Additional processes (semicolon separated)", &mut profile.bound_processes);
            if ui.button(tr(lang, "Choose running application")).clicked() {
                match crate::search::windows() {
                    Ok(entries) => { state.process_entries = entries; state.process_picker = true; }
                    Err(error) => state.status = error.to_string(),
                }
            }
        }
        super::pages::profile_trigger(ui, profile, lang);
        ui.checkbox(&mut config.enable_global_inheritance, tr(lang, "Inherit unconfigured actions from global profile"));
        super::pages::trigger_conflicts(ui, config, lang);
    });
    section(ui, lang, "Action layers", |ui| {
        let profile = &mut config.profiles[state.profile];
        if profile.layers.is_empty() {
            profile.layers.push(Layer { name: tr(lang, "Main layer").to_owned(), sector_count: profile.sector_count,
                actions: profile.actions.clone(), center_action: profile.center_action.clone(),
                enable_center_action: profile.enable_center_action, ..Layer::default() });
        }
        state.layer = state.layer.min(profile.layers.len() - 1);
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("layer_picker")
                .width(ui.spacing().combo_width.min(ui.available_width())).truncate()
                .selected_text(&profile.layers[state.layer].name).show_ui(ui, |ui| {
                for (index, layer) in profile.layers.iter().enumerate() {
                    ui.selectable_value(&mut state.layer, index, &layer.name);
                }
            });
            if ui.button(tr(lang, "Add layer")).clicked() {
                let mut layer = Layer::default();
                layer.name = format!("{} {}", tr(lang, "Layer"), profile.layers.len() + 1);
                profile.layers.push(layer);
                state.layer = profile.layers.len() - 1;
            }
            if ui.button(tr(lang, "Duplicate layer")).clicked() {
                let mut layer = profile.layers[state.layer].clone();
                layer.name.push_str(" (2)");
                profile.layers.push(layer);
                state.layer = profile.layers.len() - 1;
            }
            if ui.add_enabled(profile.layers.len() > 1, egui::Button::new(tr(lang, "Delete layer"))).clicked() {
                profile.layers.remove(state.layer);
                state.layer = state.layer.min(profile.layers.len() - 1);
            }
        });
        profile.active_layer_index = state.layer;
        field(ui, lang, "Layer name", &mut profile.layers[state.layer].name);
        combo(ui, lang, "Switch layer with", &mut config.layer_switch_trigger, &["Wheel", "Tab", "Keyboard"]);
        if config.layer_switch_trigger == "Keyboard" {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr(lang, "Virtual key code"));
                ui.add(egui::DragValue::new(&mut config.layer_switch_vk_code).range(1..=255));
            });
        }
    });
    let mut layer = config.profiles[state.profile].layers[state.layer].clone();
    section(ui, lang, "Wheel sectors", |ui| {
        let mut count = layer.sector_count;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(lang, "Sector count"));
            for value in [4, 8, 12] { ui.selectable_value(&mut count, value, value.to_string()); }
        });
        if layer.sector_count != count {
            layer.sector_count = count;
            state.selected = Some(state.selected.unwrap_or(0).min(count - 1));
            state.selected_sub = None;
        }
        if layer.actions.len() < layer.sector_count {
            layer.actions.resize_with(layer.sector_count, Action::default);
        }
        ui.horizontal_wrapped(|ui| {
            for (index, action) in layer.actions.iter().take(layer.sector_count).enumerate() {
                let label = if action.name.is_empty() { format!("{} {}", tr(lang, "Sector"), index + 1) }
                    else { format!("{} · {}", index + 1, action.name) };
                if ui.add(egui::Button::selectable(!state.center_selected && state.selected == Some(index), label).wrap()).clicked() {
                    state.selected = Some(index); state.selected_sub = None; state.center_selected = false;
                }
            }
        });
        ui.separator();
        ui.checkbox(&mut layer.enable_center_action, tr(lang, "Enable center action"));
        if layer.enable_center_action && ui.selectable_label(state.center_selected, tr(lang, "Edit center action")).clicked() {
            state.center_selected = true; state.selected_sub = None;
        }
    });
    let target = if state.center_selected {
        Some(layer.center_action.get_or_insert_with(Action::default))
    } else { state.selected.and_then(|index| layer.actions.get_mut(index)) };
    if let Some(parent) = target {
        section(ui, lang, if state.center_selected { "Center action" } else { "Selected action" }, |ui| {
            let mut remove_child = None;
            ui.horizontal_wrapped(|ui| {
                if ui.selectable_label(state.selected_sub.is_none(), tr(lang, "Parent action")).clicked() { state.selected_sub = None; }
                for (index, child) in parent.sub_actions.iter().enumerate() {
                    let label = if child.name.is_empty() { format!("{} {}", tr(lang, "Subaction"), index + 1) } else { child.name.clone() };
                    if ui.add(egui::Button::selectable(state.selected_sub == Some(index), label).wrap()).clicked() { state.selected_sub = Some(index); }
                }
                if ui.button(tr(lang, "Add subaction")).clicked() {
                    parent.sub_actions.push(Action::default()); state.selected_sub = Some(parent.sub_actions.len() - 1);
                }
                if state.selected_sub.is_some() && ui.button(tr(lang, "Remove subaction")).clicked() { remove_child = state.selected_sub.take(); }
            });
            if let Some(index) = remove_child && index < parent.sub_actions.len() { parent.sub_actions.remove(index); }
            if state.selected_sub.is_some_and(|index| index >= parent.sub_actions.len()) { state.selected_sub = None; }
            let action = if let Some(index) = state.selected_sub { &mut parent.sub_actions[index] } else { parent };
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(lang, "Copy action")).clicked() { state.clipboard = Some(action.clone()); }
                if ui.add_enabled(state.clipboard.is_some(), egui::Button::new(tr(lang, "Paste action"))).clicked() {
                    if let Some(clipboard) = &state.clipboard { *action = clipboard.clone(); }
                }
                if ui.button(tr(lang, "Clear action")).clicked() { *action = Action::default(); }
            });
            action_form(ui, action, &state.plugins, &mut state.parameter_input, lang, commands);
        });
    }
    if layer != config.profiles[state.profile].layers[state.layer] {
        store_layer(config, state.profile, state.layer, layer);
    }
}

pub(super) fn action_form(ui: &mut egui::Ui, action: &mut Action, plugins: &[crate::plugins::PluginInfo], parameter_input: &mut String, lang: &str, commands: &mut Vec<Command>) {
    let mac = ui.ctx().os() == egui::os::OperatingSystem::Mac;
    field(ui, lang, "Action name", &mut action.name);
    combo(ui, lang, "Action type", &mut action.kind,
        &["Hotkey", "LaunchApp", "WebUrl", "Folder", "Command", "System", "Window", "OCR", "Text", "PasteText", "SelectedTextSearch", "Search", "Plugin"]);
    match action.kind.as_str() {
        "Plugin" => {
            let reference = action.plugin_action_ref.get_or_insert_with(PluginActionRef::default);
            ui.label(tr(lang, "Only explicitly enabled native plugins can execute"));
            egui::ComboBox::from_id_salt("action_plugin")
                .width(ui.spacing().combo_width.min(ui.available_width())).truncate()
                .selected_text(&reference.plugin_id).show_ui(ui, |ui| {
                for plugin in plugins.iter().filter(|plugin| plugin.enabled) {
                    if ui.selectable_value(&mut reference.plugin_id, plugin.id.clone(), &plugin.name).changed() { reference.action_id.clear(); }
                }
            });
            egui::ComboBox::from_id_salt("plugin_action")
                .width(ui.spacing().combo_width.min(ui.available_width())).truncate()
                .selected_text(&reference.action_id).show_ui(ui, |ui| {
                if let Some(plugin) = plugins.iter().find(|plugin| plugin.id == reference.plugin_id) {
                    for action_id in &plugin.actions { ui.selectable_value(&mut reference.action_id, action_id.clone(), action_id); }
                }
            });
            let mut remove = None;
            for (key, value) in &mut action.extension_data {
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(key).wrap());
                    ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width()));
                    if ui.small_button(tr(lang, "Remove")).clicked() { remove = Some(key.clone()); }
                });
            }
            if let Some(key) = remove { action.extension_data.remove(&key); }
            ui.horizontal_wrapped(|ui| {
                ui.add(egui::TextEdit::singleline(parameter_input).hint_text(tr(lang, "Parameter name")).desired_width(ui.available_width()));
                if ui.button(tr(lang, "Add parameter")).clicked() && !parameter_input.trim().is_empty() {
                    action.extension_data.entry(parameter_input.trim().to_owned()).or_default(); parameter_input.clear();
                }
            });
        }
        "OCR" | "Search" => { ui.label(tr(lang, "Opens the native capture or search interface")); }
        "Hotkey" => {
            ui.label(tr(lang, "Parameter"));
            ui.add(egui::TextEdit::singleline(&mut action.parameter).desired_width(ui.available_width())
                .hint_text(hotkey_example(ui.ctx().os())));
        }
        "Text" | "PasteText" | "Command" => {
            ui.label(tr(lang, match action.kind.as_str() { "Command" => "Shell command", "PasteText" => "Text to paste", _ => "Text to type" }));
            ui.add(egui::TextEdit::multiline(&mut action.parameter).desired_rows(4).desired_width(ui.available_width()));
            if action.kind != "Command" {
                ui.label(tr(lang, if action.kind == "PasteText" { "PasteText uses the clipboard and restores it unless you copy something new" } else { "Text types directly" }));
            }
        }
        "SelectedTextSearch" => {
            field(ui, lang, "Search URL template", &mut action.parameter);
            ui.label(tr(lang, "Include {query} in an http/https URL"));
            ui.label(crate::search::DEFAULT_SELECTED_TEXT_URL);
            ui.label(tr(lang, "Select text in another application before running this action"));
            ui.label(tr(lang, "Search uses native text selection only; unsupported controls do not read the clipboard"));
            ui.label(tr(lang, "Selected text is sent only when you explicitly run this action"));
        }
        _ => { field(ui, lang, "Parameter", &mut action.parameter); }
    }
    if matches!(action.kind.as_str(), "LaunchApp" | "Folder") {
        if ui.button(tr(lang, "Browse")).clicked() {
            let path = if action.kind == "Folder" { rfd::FileDialog::new().pick_folder() } else { rfd::FileDialog::new().pick_file() };
            if let Some(path) = path { action.parameter = path.to_string_lossy().into_owned(); }
        }
    }
    if matches!(action.kind.as_str(), "LaunchApp" | "Window") { field(ui, lang, "Arguments", &mut action.arguments); }
    if action.kind == "LaunchApp" { ui.checkbox(&mut action.run_as_standard_user, tr(lang, "Run as standard user")); }
    if action.kind == "Hotkey" {
        ui.label(tr(lang, "Example: {shortcut}").replace("{shortcut}", hotkey_example(ui.ctx().os())));
        ui.label(tr(lang, if ui.ctx().os() == egui::os::OperatingSystem::Mac {
            "Use + between keys; Cmd / ⌘, Option / ⌥, Control / ⌃ and Shift / ⇧ are accepted; Ctrl stays Control"
        } else {
            "Use + between keys; Ctrl, Alt, Shift and Win are accepted"
        }));
    }
    if action.kind == "Command" {
        combo(ui, lang, "Shell", &mut action.command_terminal,
            if mac { &["Direct", "zsh", "bash", "sh"] } else { &["Direct", "cmd", "powershell", "pwsh", "wsl"] });
        ui.label(tr(lang, "Commands run with your current user permissions"));
    }
    if action.kind == "System" {
        combo(ui, lang, "System preset", &mut action.parameter,
            &["ShowDesktop", "TaskView", "Lock", "VolumeUp", "VolumeDown", "VolumeMute", "PlayPause", "NextTrack", "PrevTrack", "ScreenSnipping", "QuickSearch", "OCR", "OpenSettings"]);
    }
    if action.kind == "Window" {
        combo(ui, lang, "Window operation", &mut action.parameter,
            if mac {
                &["Minimize", "Maximize", "Restore", "Close", "Left", "Right", "NextMonitor", "Tile", "Switch"]
            } else {
                &["Minimize", "Maximize", "Restore", "Close", "Topmost", "Left", "Right", "NextMonitor", "Opacity", "Tile", "Switch"]
            });
    }
    if matches!(action.kind.as_str(), "WebUrl" | "SelectedTextSearch") {
        combo(ui, lang, "Browser", &mut action.browser_choice,
            if cfg!(target_os = "macos") { &["Default", "Chrome", "Edge", "Firefox", "Safari", "Custom"] } else { &["Default", "Chrome", "Edge", "Firefox", "Custom"] });
        if action.browser_choice.eq_ignore_ascii_case("Custom") {
            field(ui, lang, "Browser executable", &mut action.browser_path);
            if ui.button(tr(lang, "Browse")).clicked() {
                if let Some(path) = rfd::FileDialog::new().pick_file() { action.browser_path = path.to_string_lossy().into_owned(); }
            }
        }
    }
    egui::CollapsingHeader::new(tr(lang, "Icon & typography overrides")).show(ui, |ui| {
        field(ui, lang, "Icon key", &mut action.icon_key);
        ui.label(tr(lang, "Custom SVG"));
        ui.add(egui::TextEdit::multiline(&mut action.custom_icon_svg).desired_rows(3).desired_width(ui.available_width()));
        field(ui, lang, "Inherited app icon path", &mut action.inherit_app_icon_path);
        combo(ui, lang, "Layout", &mut action.layout_mode, &["", "IconAndText", "IconOnly", "TextOnly"]);
        field(ui, lang, "Font family", &mut action.custom_font_family);
        field(ui, lang, "Text color", &mut action.custom_text_color);
        combo(ui, lang, "Text placement", &mut action.custom_text_placement, &["", "Bottom", "Top", "Left", "Right", "Center"]);
        for (label, value, default, range) in [
            ("Icon size", &mut action.custom_icon_size, 24.0, 8.0..=128.0),
            ("Font size", &mut action.custom_font_size, 12.0, 6.0..=64.0),
            ("Text offset X", &mut action.custom_text_offset_x, 0.0, -100.0..=100.0),
            ("Text offset Y", &mut action.custom_text_offset_y, 0.0, -100.0..=100.0),
        ] {
            ui.horizontal_wrapped(|ui| {
                let mut enabled = value.is_some();
                if ui.checkbox(&mut enabled, tr(lang, label)).changed() { *value = enabled.then_some(default); }
                if let Some(value) = value { slider(ui, lang, "Value", value, range); }
            });
        }
    });
    let validation = crate::actions::validate_action(action);
    if let Some(warning) = crate::actions::action_platform_warning(action) {
        ui.colored_label(ui.visuals().warn_fg_color, tr(lang, warning));
    }
    if let Err(error) = &validation {
        ui.colored_label(ui.visuals().warn_fg_color, tr(lang, "Invalid action parameters"));
        ui.label(tr(lang, &error.to_string()));
    } else if matches!(action.kind.as_str(), "Text" | "PasteText" | "SelectedTextSearch") {
        ui.label(tr(lang, "Action parameters are valid"));
    }
    let path_issue = crate::resources::action_path_issue(action);
    if let Some(issue) = &path_issue { ui.colored_label(ui.visuals().warn_fg_color, issue); }
    if ui.add_enabled(action.is_configured() && validation.is_ok() && path_issue.is_none(), egui::Button::new(tr(lang, "Test action"))).clicked() {
        commands.push(Command::Execute(action.clone()));
    }
}

pub(super) fn swap_actions(layer: &mut Layer, source: (usize, Option<usize>), destination: (usize, Option<usize>), link_children: bool) {
    if source == destination { return; }
    if source.0 == destination.0 && source.1.is_none() != destination.1.is_none() { return; }
    fn get(layer: &Layer, position: (usize, Option<usize>)) -> Option<&Action> {
        let parent = layer.actions.get(position.0)?;
        if let Some(child) = position.1 { parent.sub_actions.get(child) } else { Some(parent) }
    }
    fn set(layer: &mut Layer, position: (usize, Option<usize>), value: Action) {
        let parent = &mut layer.actions[position.0];
        if let Some(child) = position.1 { parent.sub_actions[child] = value; } else { *parent = value; }
    }
    let (Some(mut first), Some(mut second)) = (get(layer, source).cloned(), get(layer, destination).cloned()) else { return; };
    if !link_children {
        std::mem::swap(&mut first.sub_actions, &mut second.sub_actions);
    }
    set(layer, source, second);
    set(layer, destination, first);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_labels_fall_back_without_modifying_empty_names() {
        let mut profile = Profile::default();
        profile.display_name.clear();
        profile.process_name = "Global".into();
        assert_eq!(profile_label(&profile, "en"), "Global");
        assert!(profile.display_name.is_empty());
        profile.process_name.clear();
        assert!(!profile_label(&profile, "zh-CN").is_empty());
        assert!(profile.display_name.is_empty());
    }
    #[test]
    fn swap_can_keep_subactions_attached_to_sectors() {
        let mut layer = Layer::default();
        let mut first = Action::default(); first.name = "first".into(); first.sub_actions.push(Action::default());
        let mut second = Action::default(); second.name = "second".into();
        layer.actions = vec![first, second];
        swap_actions(&mut layer, (0, None), (1, None), false);
        assert_eq!(layer.actions[0].name, "second");
        assert_eq!(layer.actions[0].sub_actions.len(), 1);
        assert!(layer.actions[1].sub_actions.is_empty());
    }
}
