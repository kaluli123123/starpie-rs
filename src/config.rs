use std::collections::HashMap;
use std::fs::{self, File, Permissions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use tempfile::NamedTempFile;

use crate::model::{Action, Config, GestureMapping, Layer, OcrSettings, PluginActionRef, Profile, Trigger};

// Sidecars survive atomic config replacement and must never be removed while in use.
static CONFIG_LOCKS: LazyLock<Mutex<HashMap<PathBuf, File>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn with_config_lock<T>(path: &Path, operation: impl FnOnce() -> Result<T>) -> Result<T> {
    let name = path.file_name().context("Configuration path must name a file")?;
    let parent = parent_dir(path);
    fs::create_dir_all(parent)
        .with_context(|| format!("Cannot create configuration directory {}", parent.display()))?;
    let normalized = parent.canonicalize().context("Cannot resolve configuration directory")?.join(name);
    let mut locks = CONFIG_LOCKS.lock().map_err(|_| anyhow::anyhow!("Configuration lock registry is poisoned"))?;
    if locks.contains_key(&normalized) {
        return operation();
    }
    let lock_path = normalized.with_added_extension("lock");
    ensure_regular_destination(&lock_path)?;
    let file = File::options().read(true).write(true).create(true).truncate(false).open(&lock_path)
        .with_context(|| format!("Cannot open configuration lock {}", lock_path.display()))?;
    file.try_lock().with_context(|| format!(
        "Cannot exclusively lock configuration {}; another instance may be using it", path.display()
    ))?;
    let result = operation();
    if result.is_ok() {
        locks.insert(normalized, file);
    }
    result
}

pub fn config_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        if let Some(root) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
            return PathBuf::from(root).join("StarPie");
        }
    }
    if let Some(base) = directories::BaseDirs::new() {
        return base.config_local_dir().join("StarPie");
    }
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
        .join(".config").join("StarPie")
}

/// Retain exclusive ownership of this configuration path until the process exits.
pub fn load(path: &Path) -> Result<Config> {
    with_config_lock(path, || {
        match fs::read(path) {
            Ok(bytes) => decode(&bytes).with_context(|| format!("Cannot load configuration {}", path.display())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Legacy Windows data is read without changing either location.
                if path.file_name().is_some_and(|name| name == "config.json")
                    && path.parent().is_some_and(|parent| parent == config_dir())
                {
                    if let Some(parent) = path.parent().and_then(Path::parent) {
                        let legacy = parent.join("WinPieGestures").join("config.json");
                        match fs::read(&legacy) {
                            Ok(bytes) => return decode(&bytes).context("Cannot load legacy configuration"),
                            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
                            Err(error) => return Err(error).context("Cannot read legacy configuration"),
                        }
                    }
                }
                Ok(Config::default())
            }
            Err(error) => Err(error).with_context(|| format!("Cannot read configuration {}", path.display())),
        }
    })
}

/// Read an import without acquiring ownership of its configuration path.
pub fn import(path: &Path) -> Result<Config> {
    Ok(import_bundle(path)?.config)
}

pub fn import_bundle(path: &Path) -> Result<crate::resources::ImportReport> {
    let bytes = crate::resources::read_bounded(path, crate::resources::MAX_BUNDLE_BYTES)
        .with_context(|| format!("Cannot read import {}", path.display()))?;
    let (bytes, resources) = crate::resources::unpack(&bytes)?.unwrap_or((bytes, 0));
    let mut config = decode(&bytes).with_context(|| format!("Cannot import configuration {}", path.display()))?;
    let needs_rebinding = crate::resources::validate_config(&mut config)?;
    Ok(crate::resources::ImportReport { config, resources, needs_rebinding })
}

/// Export a self-contained bundle without credentials unless explicitly requested.
pub fn export(path: &Path, config: &Config) -> Result<()> {
    export_with_options(path, config, false)
}

pub fn export_with_options(path: &Path, config: &Config, include_secrets: bool) -> Result<()> {
    let mut normalized = config.clone();
    normalized.normalize().context("Cannot export invalid configuration")?;
    ensure!(decode(&serde_json::to_vec(&normalized)?)? == normalized, "Configuration contains conflicting reserved fields");
    let bytes = crate::resources::pack(&normalized, include_secrets)?;
    // Export is a snapshot, not a live configuration: never lock it or create sidecars.
    ensure_regular_destination(path)?;
    let parent = parent_dir(path);
    fs::create_dir_all(parent).context("Cannot create export directory")?;
    let temporary = prepare_file(parent, &bytes, None)?;
    ensure_regular_destination(path)?;
    temporary.persist(path).map_err(|error| error.error).context("Cannot atomically write configuration bundle")?;
    sync_directory(parent)
}

/// Acquire lifetime ownership when saving a path not already loaded by this process.
pub fn save(path: &Path, config: &Config) -> Result<()> {
    let mut normalized = config.clone();
    normalized.normalize().context("Cannot save invalid configuration")?;
    let mut bytes = serde_json::to_vec_pretty(&normalized).context("Cannot encode configuration")?;
    bytes.push(b'\n');
    // Validate bytes before any file is touched, including flattened-key collisions.
    let decoded = decode(&bytes).context("Cannot save configuration that would not load")?;
    ensure!(decoded == normalized, "Configuration contains conflicting reserved fields");
    with_config_lock(path, || {
        let original = read_destination(path)?;
        if let Some((old_bytes, _)) = &original {
            decode(old_bytes).context("Existing configuration is invalid; refusing to overwrite it")?;
        }
        let parent = parent_dir(path);
        let permissions = original.as_ref().map(|(_, permissions)| permissions);
        let temporary = prepare_file(parent, &bytes, permissions)?;
        if let Some((old_bytes, permissions)) = &original {
            let backup = backup_path(path);
            ensure_regular_destination(&backup)?;
            let backup_file = prepare_file(parent, old_bytes, Some(permissions))?;
            backup_file.persist(&backup).map_err(|error| error.error).context("Cannot atomically write configuration backup")?;
            sync_directory(parent)?;
        }
        // Also reject edits made by tools that do not participate in the lifetime lock.
        match (&original, read_destination(path)?) {
            (Some((before, _)), Some((current, _))) if *before == current => {},
            (None, None) => {},
            _ => bail!("Configuration changed while saving; reload it before saving again"),
        }
        temporary.persist(path).map_err(|error| error.error)
            .with_context(|| format!("Cannot atomically replace configuration {}", path.display()))?;
        sync_directory(parent)?;
        Ok(())
    })
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    PathBuf::from(name)
}

fn parent_dir(path: &Path) -> &Path {
    path.parent().filter(|parent| !parent.as_os_str().is_empty()).unwrap_or_else(|| Path::new("."))
}

fn ensure_regular_destination(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(metadata.is_file() && !metadata.file_type().is_symlink(),
            "Configuration destination must be a regular file"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {},
        Err(error) => return Err(error).context("Cannot inspect configuration destination"),
    }
    Ok(())
}

fn read_destination(path: &Path) -> Result<Option<(Vec<u8>, Permissions)>> {
    ensure_regular_destination(path)?;
    match File::open(path) {
        Ok(mut file) => {
            use std::io::Read;
            let metadata = file.metadata().context("Cannot inspect configuration file")?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).context("Cannot read configuration before saving")?;
            Ok(Some((bytes, metadata.permissions())))
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).context("Cannot open configuration before saving"),
    }
}

fn prepare_file(parent: &Path, bytes: &[u8], permissions: Option<&Permissions>) -> Result<NamedTempFile> {
    let mut temporary = NamedTempFile::new_in(parent).context("Cannot create temporary configuration")?;
    temporary.write_all(bytes).context("Cannot write temporary configuration")?;
    temporary.flush().context("Cannot flush temporary configuration")?;
    if let Some(permissions) = permissions {
        temporary.as_file().set_permissions(permissions.clone()).context("Cannot preserve configuration permissions")?;
    }
    temporary.as_file().sync_all().context("Cannot synchronize temporary configuration")?;
    Ok(temporary)
}

fn sync_directory(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path).and_then(|directory| directory.sync_all()).context("Cannot synchronize configuration directory")?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

struct Templates {
    config: Value,
    profile: Value,
    layer: Value,
    action: Value,
    gesture: Value,
    trigger: Value,
    ocr: Value,
    plugin_ref: Value,
}

impl Templates {
    fn new() -> Result<Self> {
        Ok(Self {
            config: serde_json::to_value(Config::default())?,
            profile: serde_json::to_value(Profile::default())?,
            layer: serde_json::to_value(Layer::default())?,
            action: serde_json::to_value(Action::default())?,
            gesture: serde_json::to_value(GestureMapping::default())?,
            trigger: serde_json::to_value(Trigger::default())?,
            ocr: serde_json::to_value(OcrSettings::default())?,
            plugin_ref: serde_json::to_value(PluginActionRef::default())?,
        })
    }
}

fn decode(bytes: &[u8]) -> Result<Config> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let json = compatible_json(bytes)?;
    let mut value: Value = serde_json::from_slice(&json).map_err(|error| {
        // Serde error messages can include the offending credential value.
        anyhow::anyhow!("Invalid configuration JSON at line {}, column {}", error.line(), error.column())
    })?;
    ensure!(value.is_object(), "Configuration must be a JSON object");
    let templates = Templates::new()?;
    canonicalize(&mut value, &templates.config, &templates, false)?;
    migrate(&mut value)?;
    let mut config: Config = serde_json::from_value(value)
        .map_err(|_| anyhow::anyhow!("Configuration contains an invalid field type"))?;
    config.normalize()?;
    crate::resources::validate_config(&mut config)?;
    Ok(config)
}

fn canonicalize(value: &mut Value, template: &Value, templates: &Templates, ocr: bool) -> Result<()> {
    let Some(object) = value.as_object_mut() else { return Ok(()); };
    let Some(defaults) = template.as_object() else { return Ok(()); };
    let previous = std::mem::take(object);
    for (name, mut field) in previous {
        let alias = if ocr {
            match name.to_ascii_lowercase().as_str() {
                "provider" => Some("Engine"), "locallanguage" => Some("Language"),
                "aiendpoint" => Some("ApiUrl"), "aiapikey" => Some("ApiKey"),
                "aimodel" => Some("Model"), "aipromptmode" => Some("Prompt"), _ => None,
            }
        } else { None };
        let known = alias.or_else(|| defaults.keys().find(|key| key.eq_ignore_ascii_case(&name)).map(String::as_str));
        let Some(canonical) = known else { object.insert(name, field); continue; };
        ensure!(!object.contains_key(canonical), "Configuration contains duplicate field names");
        let default = &defaults[canonical];
        if field.is_null() && !default.is_null() {
            // Upstream permits nullable strings, lists and dictionary properties.
            field = if default.is_array() { Value::Array(Vec::new()) } else { default.clone() };
        }
        let object_template = match canonical {
            "Trigger" => Some(&templates.trigger), "OcrConfig" => Some(&templates.ocr),
            "CancelAction" | "CenterAction" | "Action" => Some(&templates.action),
            "PluginActionRef" => Some(&templates.plugin_ref), _ => None,
        };
        if let Some(object_template) = object_template {
            canonicalize(&mut field, object_template, templates, canonical == "OcrConfig")?;
        } else if let Some(array) = field.as_array_mut() {
            let item_template = match canonical {
                "Profiles" => Some(&templates.profile), "Layers" => Some(&templates.layer),
                "Actions" | "SubActions" => Some(&templates.action),
                "GestureMappings" => Some(&templates.gesture), _ => None,
            };
            if let Some(item_template) = item_template {
                for item in array {
                    if item.is_null() { *item = item_template.clone(); }
                    canonicalize(item, item_template, templates, false)?;
                }
            }
        }
        object.insert(canonical.to_owned(), field);
    }
    Ok(())
}

fn migrate(value: &mut Value) -> Result<()> {
    let object = value.as_object_mut().context("Configuration must be an object")?;
    if let Some(button) = object.get("TriggerButton").and_then(Value::as_str).map(str::to_owned) {
        let trigger = object.entry("Trigger").or_insert_with(|| serde_json::json!({}));
        if let Some(trigger) = trigger.as_object_mut() {
            trigger.entry("MouseButton").or_insert(Value::String(button));
        }
    }
    if let Some(margin) = object.get("EdgeSafeMargin").cloned() {
        object.entry("EdgeSafeMarginX").or_insert_with(|| margin.clone());
        object.entry("EdgeSafeMarginY").or_insert(margin);
    }
    Ok(())
}

// Match upstream JSON comments and trailing commas without altering quoted strings.
fn compatible_json(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut result = bytes.to_vec();
    let mut index = 0;
    let mut quoted = false;
    while index < result.len() {
        if quoted {
            match result[index] {
                b'\\' => { index += 2; continue; },
                b'"' => quoted = false,
                _ => {},
            }
        } else {
            match result[index] {
                b'"' => quoted = true,
                b'/' if result.get(index + 1) == Some(&b'/') => {
                    while index < result.len() && !matches!(result[index], b'\r' | b'\n') {
                        result[index] = b' '; index += 1;
                    }
                    continue;
                },
                b'/' if result.get(index + 1) == Some(&b'*') => {
                    result[index] = b' '; result[index + 1] = b' '; index += 2;
                    let mut closed = false;
                    while index + 1 < result.len() {
                        if result[index] == b'*' && result[index + 1] == b'/' {
                            result[index] = b' '; result[index + 1] = b' '; index += 2; closed = true; break;
                        }
                        if !matches!(result[index], b'\r' | b'\n') { result[index] = b' '; }
                        index += 1;
                    }
                    ensure!(closed, "Configuration contains an unterminated comment");
                    continue;
                },
                _ => {},
            }
        }
        index += 1;
    }
    index = 0; quoted = false;
    while index < result.len() {
        if quoted {
            match result[index] {
                b'\\' => { index += 2; continue; },
                b'"' => quoted = false,
                _ => {},
            }
        } else if result[index] == b'"' {
            quoted = true;
        } else if result[index] == b',' {
            let next = result[index + 1..].iter().find(|byte| !byte.is_ascii_whitespace());
            if matches!(next, Some(b']' | b'}')) { result[index] = b' '; }
        }
        index += 1;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn independent_lock_blocks_load_and_save_but_not_import() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        let original = b"{\"Language\":\"en\"}\n";
        fs::write(&path, original).unwrap();
        fs::write(backup_path(&path), b"untouched backup").unwrap();
        let owner = File::create(path.with_added_extension("lock")).unwrap();
        owner.try_lock().unwrap();

        let load_error = load(&path).unwrap_err();
        let save_error = save(&path, &Config::default()).unwrap_err();
        assert!(format!("{load_error:#}").contains("Cannot exclusively lock configuration"));
        assert!(format!("{save_error:#}").contains("Cannot exclusively lock configuration"));
        assert_eq!(import(&path).unwrap().language, "en");
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(backup_path(&path)).unwrap(), b"untouched backup");

        drop(owner);
        assert!(load(&path).is_ok());
    }

    #[test]
    fn successful_load_keeps_lock_through_aliases_and_atomic_replacements() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        let alias = directory.path().join(".").join("config.json");
        let mut config = load(&path).unwrap();
        let contender = File::options().read(true).write(true).open(path.with_added_extension("lock")).unwrap();
        assert!(contender.try_lock().is_err());
        assert_eq!(load(&alias).unwrap(), config);

        config.core_title = "First replacement".into();
        save(&alias, &config).unwrap();
        assert!(contender.try_lock().is_err());
        let original = fs::read(&path).unwrap();
        config.core_title = "Second replacement".into();
        save(&path, &config).unwrap();
        assert!(contender.try_lock().is_err());
        assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
        assert_eq!(load(&path).unwrap(), config);
    }

    #[test]
    fn saving_a_new_path_retains_its_lifetime_lock() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("new/config.json");
        save(&path, &Config::default()).unwrap();
        let contender = File::options().read(true).write(true).open(path.with_added_extension("lock")).unwrap();
        assert!(contender.try_lock().is_err());
        assert_eq!(import(&path).unwrap(), Config::default());
    }

    #[test]
    fn failed_initial_operations_release_the_lock() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        fs::write(&path, b"{invalid").unwrap();
        assert!(load(&path).is_err());
        let contender = File::options().read(true).write(true).open(path.with_added_extension("lock")).unwrap();
        contender.try_lock().unwrap();
        drop(contender);
        assert!(save(&path, &Config::default()).is_err());
        let contender = File::options().read(true).write(true).open(path.with_added_extension("lock")).unwrap();
        contender.try_lock().unwrap();
    }

    #[test]
    fn importing_alone_does_not_create_or_hold_a_configuration_lock() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("import.json");
        fs::write(&path, b"{}").unwrap();
        assert_eq!(import(&path).unwrap(), Config::default());
        assert!(!path.with_added_extension("lock").exists());
        let contender = File::create(path.with_added_extension("lock")).unwrap();
        contender.try_lock().unwrap();
    }

    #[test]
    fn concurrent_saves_preserve_the_immediately_previous_configuration() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        save(&path, &Config::default()).unwrap();
        let barrier = std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for title in ["Writer A", "Writer B"] {
                let path = &path; let barrier = &barrier;
                scope.spawn(move || {
                    let mut config = Config::default(); config.core_title = title.into();
                    barrier.wait();
                    save(path, &config).unwrap();
                });
            }
        });
        let current = import(&path).unwrap().core_title;
        let backup = import(&backup_path(&path)).unwrap().core_title;
        assert!(matches!((current.as_str(), backup.as_str()),
            ("Writer A", "Writer B") | ("Writer B", "Writer A")));
    }

    #[test]
    fn missing_load_returns_defaults_but_import_requires_file() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("missing.json");
        assert_eq!(load(&path).unwrap(), Config::default());
        assert!(!path.exists()); assert!(import(&path).is_err());
    }

    #[test]
    fn save_keeps_exact_original_backup_and_roundtrips_unknown_fields() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        let original = b"{\"Future\":{\"answer\":42},\"Language\":\"en\"}\n";
        fs::write(&path, original).unwrap();
        let mut config = load(&path).unwrap(); config.language = "ja".into();
        save(&path, &config).unwrap();
        assert_eq!(fs::read(backup_path(&path)).unwrap(), original);
        let reloaded = load(&path).unwrap();
        assert_eq!(reloaded.language, "ja"); assert_eq!(reloaded.extras["Future"], json!({"answer":42}));
    }

    #[test]
    fn corrupt_files_are_never_overwritten_or_given_a_default_backup() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        fs::write(&path, b"{broken secret-value").unwrap();
        fs::write(backup_path(&path), b"original backup").unwrap();
        let before = fs::read(&path).unwrap();
        assert!(load(&path).is_err()); assert!(save(&path, &Config::default()).is_err());
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read(backup_path(&path)).unwrap(), b"original backup");
    }

    #[test]
    fn imports_upstream_comments_nullable_fields_and_case_insensitive_names() {
        let config = decode(br#"{
            // Old trigger format
            "triggerbutton": "XButton1", "EdgeSafeMargin": 21,
            "Profiles": [{"ProcessName":"Global", "DisplayName":null, "Actions":[
                {"Type":"Hotkey","Parameter":"Ctrl+X","SubActions":null,"ExtensionData":null},
            ],}],
            "FuturePluginState": {"MixedCase": true}, /* keep this */
            "OcrConfig": {"Provider":"Ai","AiApiKey":"secret-value","AiModel":"test-model"},
        }"#).unwrap();
        assert_eq!(config.trigger.mouse_button, "XButton1");
        assert_eq!(config.edge_safe_margin_x, 21.0); assert_eq!(config.edge_safe_margin_y, 21.0);
        assert_eq!(config.profiles[0].layers[0].actions[0].parameter, "Ctrl+X");
        assert_eq!(config.ocr_config.engine, "Ai"); assert_eq!(config.ocr_config.api_key, "secret-value");
        assert_eq!(config.ocr_config.model, "test-model");
        assert_eq!(config.extras["FuturePluginState"], json!({"MixedCase":true}));
    }

    #[test]
    fn comments_and_trailing_comma_parser_preserves_urls_quotes_and_unicode() {
        let bytes = br#"{"CoreTitle":"a\\\"/*not a comment*/", "Future":{"url":"https://example.com/a,}",},}"#;
        let config = decode(bytes).unwrap();
        assert_eq!(config.extras["Future"]["url"], "https://example.com/a,}");
        assert_eq!(config.core_title, "a\\\"/*not a comment*/");
        assert!(decode(b"{/* missing").is_err());
        assert!(decode(b"null").is_err()); assert!(decode(b"[]").is_err());
        assert!(decode(br#"{"Language":5}"#).is_err());
    }

    #[test]
    fn original_gestures_and_nested_unknown_fields_survive_export_import() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("export.json");
        let config = decode(br#"{"GestureMappings":[{"Pattern":"U-D-L","Action":{"Type":"Plugin",
            "PluginActionRef":{"PluginId":"sample","ActionId":"run","FutureRef":7},
            "ExtensionData":{"arg":"value"},"FutureAction":true},"FutureMapping":"retained"},
            {"Pattern":"DR","Action":{"Type":"Hotkey","Parameter":"Ctrl+C"}}]}"#).unwrap();
        export(&path, &config).unwrap(); let result = import(&path).unwrap();
        assert_eq!(result.gesture_mappings[0].pattern, "U-D-L");
        assert_eq!(result.gesture_mappings[1].pattern, "DR");
        assert_eq!(result.gesture_mappings[0].extras["FutureMapping"], "retained");
        assert_eq!(result.gesture_mappings[0].action.plugin_action_ref.as_ref().unwrap().extras["FutureRef"], 7);
    }

    #[test]
    fn bundle_resources_survive_move_source_deletion_and_config_reopen() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source"); fs::create_dir(&source).unwrap();
        let svg = source.join("custom.svg");
        fs::write(&svg, r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 8"><path d="M0 0H8V8H0Z"/></svg>"#).unwrap();
        let png = source.join("custom.png");
        image::RgbaImage::from_pixel(2, 3, image::Rgba([10, 20, 30, 255])).save(&png).unwrap();
        let mut config = Config::default();
        let layer = &mut config.profiles[0].layers[0];
        layer.actions[0].icon_key = format!("custom:{}", svg.display());
        layer.actions[0].sub_actions.push(Action { inherit_app_icon_path: png.to_string_lossy().into_owned(), ..Action::default() });
        layer.actions[0].extras.insert("FutureAppearance".into(), serde_json::json!({"Enabled":true}));
        let export_path = source.join("bundle.json");
        export(&export_path, &config).unwrap();
        assert!(!export_path.with_added_extension("lock").exists());
        assert!(!backup_path(&export_path).exists());
        assert_eq!(fs::read_dir(&source).unwrap().count(), 3);
        let moved = directory.path().join("moved.json");
        fs::rename(&export_path, &moved).unwrap();
        fs::remove_dir_all(&source).unwrap();
        let report = import_bundle(&moved).unwrap();
        assert_eq!(report.resources, 2);
        assert!(!moved.with_added_extension("lock").exists());
        let action = &report.config.profiles[0].layers[0].actions[0];
        let svg_reference = action.icon_key.clone();
        assert_eq!(action.sub_actions.len(), config.profiles[0].layers[0].actions[0].sub_actions.len());
        let png_reference = action.sub_actions.last().unwrap().icon_key.clone();
        assert!(crate::resources::icon_bytes(&report.config, &svg_reference).unwrap().starts_with(b"<svg"));
        assert_eq!(crate::resources::decode_image(&crate::resources::icon_bytes(&report.config, &png_reference).unwrap()).unwrap().dimensions(), (2, 3));
        let saved = directory.path().join("live/config.json");
        save(&saved, &report.config).unwrap();
        let reopened = load(&saved).unwrap();
        assert_eq!(reopened.profiles[0].layers[0].actions[0].extras["FutureAppearance"]["Enabled"], true);
        assert!(crate::resources::icon_bytes(&reopened, &svg_reference).is_ok());
        assert_eq!(crate::resources::decode_image(&crate::resources::icon_bytes(&reopened, &png_reference).unwrap()).unwrap().dimensions(), (2, 3));
        let second_bundle = directory.path().join("again.json");
        export(&second_bundle, &reopened).unwrap();
        assert_eq!(import_bundle(&second_bundle).unwrap().resources, 2);
    }

    #[test]
    fn bundles_exclude_credentials_by_default_and_allow_explicit_opt_in() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bundle.json");
        let mut config = Config::default();
        config.ocr_config.api_key = "private-api-credential".into();
        config.ocr_config.api_url = "https://user:private-password@example.com/ocr?api_key=private-query&model=vision".into();
        config.ocr_config.extras.insert("CustomHttpHeaders".into(), Value::String("Authorization: private-header".into()));
        config.ocr_config.extras.insert("FutureModelTokens".into(), Value::from(8000));
        config.extras.insert("FutureExtension".into(), serde_json::json!({"AccessToken":"private-access","UnknownOption":true}));
        export(&path, &config).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private-"));
        let imported = import(&path).unwrap();
        assert_eq!(imported.ocr_config.api_key, "");
        assert_eq!(imported.ocr_config.extras["FutureModelTokens"], 8000);
        assert_eq!(imported.extras["FutureExtension"]["UnknownOption"], true);
        assert!(imported.ocr_config.api_url.contains("model=vision"));
        assert_eq!(config.ocr_config.api_key, "private-api-credential");
        export_with_options(&path, &config, true).unwrap();
        assert_eq!(import(&path).unwrap().ocr_config.api_key, "private-api-credential");
    }

    #[test]
    fn unsafe_bundle_resources_and_missing_references_are_rejected_without_writes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("malicious.json");
        let value = serde_json::json!({"StarPieBundle":1,"Config":{},"Resources":{"../outside.png":{"media_type":"image/png","base64":"AA=="}}});
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(import_bundle(&path).is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        fs::write(&path, br#"{"CancelAction":{"IconKey":"resource:assets/../../outside.png"}}"#).unwrap();
        assert!(import(&path).is_err());
        fs::write(&path, br#"{"StarPieBundle":99,"Config":{},"Resources":{}}"#).unwrap();
        assert!(import(&path).is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn foreign_program_paths_survive_bundle_import_with_rebinding_report() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bundle.json");
        let foreign = if cfg!(target_os = "windows") { "/Applications/Example.app" } else { "C:\\Program Files\\Example\\Example.exe" };
        let mut config = Config::default();
        config.cancel_action = Action { kind:"LaunchApp".into(), parameter:foreign.into(), ..Action::default() };
        export(&path, &config).unwrap();
        let report = import_bundle(&path).unwrap();
        assert_eq!(report.needs_rebinding, 1);
        assert_eq!(report.config.cancel_action.parameter, foreign);
    }

    #[test]
    fn invalid_values_do_not_create_or_replace_files() {
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("new/config.json");
        let mut config = Config::default(); config.wheel_radius = f64::INFINITY;
        assert!(save(&path, &config).is_err()); assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
        let error = decode(br#"{"OcrConfig":{"ApiKey":{"sensitive":"secret-value"}}}"#).unwrap_err();
        assert!(!format!("{error:#}").contains("secret-value"));
    }

    #[cfg(unix)]
    #[test]
    fn save_rejects_symlinks_and_preserves_private_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let directory = tempfile::tempdir().unwrap(); let path = directory.path().join("config.json");
        let target = directory.path().join("target.json"); fs::write(&target, "{}").unwrap();
        symlink(&target, &path).unwrap(); assert!(save(&path, &Config::default()).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
        fs::remove_file(&path).unwrap(); fs::write(&path, "{}").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        save(&path, &Config::default()).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(backup_path(&path)).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
