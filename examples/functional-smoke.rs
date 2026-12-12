use anyhow::{Context, Result, ensure};
use starpie_rs::{actions, config, model::{Action, Config, Layer, Profile, Trigger, TriggerMode}, search};
use std::{fs, path::{Path, PathBuf}, time::{Duration, Instant}};

fn marker_action(marker: &Path) -> Result<Action> {
    let executable = std::env::current_exe()?;
    let quoted = |value: &Path| -> Result<String> {
        let value = value.to_str().context("Test paths must be UTF-8")?;
        ensure!(!value.contains(['\"', '\n', '\r']), "Unsupported test path");
        Ok(format!("\"{value}\""))
    };
    Ok(Action { kind: "Command".into(), name: "Write isolated test marker".into(),
        parameter: format!("{} --write-marker {}", quoted(&executable)?, quoted(marker)?),
        command_terminal: "direct".into(), icon_key: "Copy".into(), ..Default::default() })
}

fn wait_marker(path: &Path) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !path.exists() && Instant::now() < deadline { std::thread::sleep(Duration::from_millis(20)); }
    ensure!(fs::read_to_string(path).with_context(|| format!("Missing action result {}", path.display()))? == "starpie-functional-action\n", "Incorrect action output");
    Ok(())
}

fn prepare(root: &Path) -> Result<()> {
    ensure!(!root.exists(), "Refusing existing test directory {}", root.display());
    fs::create_dir_all(root)?;
    let first = marker_action(&root.join("f6-action.txt"))?;
    let second = marker_action(&root.join("f7-action.txt"))?;
    let trigger = |key: &str, code| Trigger { trigger_type: "Keyboard".into(), key: key.into(), vk_code: code,
        mode: Some(TriggerMode::Immediate), ..Default::default() };
    let profile = |name: &str, action: Action, binding| Profile {
        process_name: "Global".into(), display_name: name.into(), trigger: binding,
        sector_count: 4, actions: vec![action.clone(); 4], center_action: Some(action.clone()), enable_center_action: true,
        layers: vec![Layer { name: "Functional test".into(), sector_count: 4, actions: vec![action.clone(); 4],
            center_action: Some(action), enable_center_action: true, ..Default::default() }], ..Default::default()
    };
    let mut value = Config { trigger: trigger("F6",117), disable_on_full_screen: false,
        profiles: vec![profile("F6 test wheel", first, None), profile("F7 independent wheel", second, Some(trigger("F7",118)))],
        ..Default::default() };
    value.normalize()?;
    config::save(&root.join("config.json"), &value)?;
    println!("Prepared isolated configuration: {}", root.join("config.json").display());
    println!("F6: first wheel; F7: independent wheel; release at center writes distinct marker files.");
    println!("No shutdown, lock, network, OCR service, autostart or permission changes are configured.");
    Ok(())
}

fn run() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let root = temporary.path();
    let marker = root.join("real-action.txt");
    let value = Config::default();
    actions::execute(&marker_action(&marker)?, &value)?;
    wait_marker(&marker)?;
    println!("PASS real action: direct command launched this executable and produced exact file contents");

    let icon = root.join("icon.svg");
    fs::write(&icon, "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"16\" height=\"16\"><rect width=\"16\" height=\"16\" fill=\"#338855\"/></svg>")?;
    let mut configured = Config::default();
    configured.profiles[0].layers[0].actions[0].icon_key = format!("custom:{}", icon.display());
    configured.ocr_config.api_key = "synthetic-key-must-not-export".into();
    let exported = root.join("portable.json");
    config::export(&exported, &configured)?;
    fs::remove_file(icon)?;
    let imported = config::import_bundle(&exported)?;
    ensure!(imported.resources > 0, "No icon resource was exported");
    ensure!(imported.config.ocr_config.api_key.is_empty(), "Export leaked synthetic credential");
    let saved = root.join("reopened.json");
    config::save(&saved, &imported.config)?;
    let reopened = config::load(&saved)?;
    ensure!(reopened == imported.config, "Persisted resource configuration changed");
    let icon = &reopened.profiles[0].layers[0].actions[0].icon_key;
    let bytes = starpie_rs::resources::icon_bytes(&reopened, icon)?;
    let tree = resvg::usvg::Tree::from_data(&bytes, &starpie_rs::resources::svg_options())?;
    let mut pixels = resvg::tiny_skia::Pixmap::new(16, 16).context("Cannot allocate test icon")?;
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
    let center = pixels.pixel(8, 8).context("Missing rendered icon center")?;
    ensure!((center.red(), center.green(), center.blue(), center.alpha()) == (0x33, 0x88, 0x55, 255),
        "Migrated icon did not render its expected pixels");
    let ctx = egui::Context::default();
    let layer = reopened.resolved_layer(0, 0);
    for width in [900.0, 1280.0] {
        let mut output = ctx.run_ui(egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width,820.0))), ..Default::default()
        }, |ui| { let _ = starpie_rs::wheel::paint(ui, &reopened, &layer, None, 1.0); });
        output.textures_delta.clear();
    }
    println!("PASS portable resources: exported, removed original icon, imported, saved, reopened and rendered wheel at 900/1280");
    let entries = search::scan()?;
    let entry = entries.iter().find(|entry| !entry.name.is_empty()).context("No local applications were indexed")?;
    let results = search::query(&entries, &entry.name, None);
    ensure!(results.iter().any(|result| result.path == entry.path), "Indexed application was not searchable");
    println!("PASS real application search: indexed local applications and found an actual indexed path");
    println!("PASS isolated functional smoke; no user configuration, network service or global input was changed");
    Ok(())
}

fn emit_key(name: &str) -> Result<()> {
    ensure!(matches!(name, "F6" | "F7" | "Escape"), "Only the isolated fixture's F6/F7 and cancel keys are allowed");
    #[cfg(target_os = "macos")]
    {
        use core_graphics::{event::{CGEvent, CGEventTapLocation}, event_source::{CGEventSource, CGEventSourceStateID}};
        let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .map_err(|_| anyhow::anyhow!("Cannot create HID test event source"))?;
        let code = match name { "F6" => 97, "F7" => 98, _ => 53 };
        let down = CGEvent::new_keyboard_event(source.clone(), code, true)
            .map_err(|_| anyhow::anyhow!("Cannot create test key press"))?;
        let up = CGEvent::new_keyboard_event(source, code, false)
            .map_err(|_| anyhow::anyhow!("Cannot create test key release"))?;
        down.post(CGEventTapLocation::HID);
        std::thread::sleep(Duration::from_millis(120));
        up.post(CGEventTapLocation::HID);
    }
    #[cfg(target_os = "windows")]
    {
        use enigo::{Enigo, Key, Keyboard, Settings, Direction};
        let mut input = Enigo::new(&Settings::default())?;
        input.key(match name { "F6" => Key::F6, "F7" => Key::F7, _ => Key::Escape }, Direction::Click)?;
    }
    println!("Sent synthetic native {name}; only the marker-file check proves execution");
    Ok(())
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--write-marker") => { let path = PathBuf::from(args.get(2).context("Missing marker path")?); fs::write(path, "starpie-functional-action\n")?; Ok(()) }
        Some("--prepare") => prepare(Path::new(args.get(2).context("Missing new test directory")?)),
        Some("--emit-key") => emit_key(args.get(2).context("Missing F6/F7/Escape key name")?),
        Some("--verify-triggers") => {
            let root = Path::new(args.get(2).context("Missing test directory")?);
            wait_marker(&root.join("f6-action.txt"))?; wait_marker(&root.join("f7-action.txt"))?;
            println!("PASS native trigger actions: F6 and F7 wrote distinct exact markers"); Ok(())
        }
        None => run(),
        _ => anyhow::bail!("Usage: functional-smoke [--prepare NEW_DIRECTORY | --verify-triggers DIRECTORY | --emit-key F6/F7/Escape]"),
    }
}
