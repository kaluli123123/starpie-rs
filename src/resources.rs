use std::{collections::{BTreeMap, HashMap}, fs::{self, File}, io::{Cursor, Read, Write}, path::{Path, PathBuf}, sync::{Arc, LazyLock, Mutex}};

use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::model::{Action, Config};

const REGISTRY: &str = "StarPieResources";
const PREFIX: &str = "resource:";
pub const MAX_BUNDLE_BYTES: usize = 64 * 1024 * 1024;
const MAX_ASSET_BYTES: usize = 4 * 1024 * 1024;
const MAX_RESOURCE_BYTES: usize = 32 * 1024 * 1024;
const MAX_RESOURCES: usize = 128;
const MAX_IMAGE_SIDE: u32 = 1024;
const MAX_CACHE_FILES: usize = 256;
const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Asset {
    media_type: String,
    base64: String,
}

type Assets = BTreeMap<String, Asset>;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct Bundle {
    star_pie_bundle: u32,
    config: Value,
    resources: Assets,
}

pub struct ImportReport {
    pub config: Config,
    pub resources: usize,
    pub needs_rebinding: usize,
}

pub fn read_bounded(path: &Path, maximum: usize) -> Result<Vec<u8>> {
    let file = File::open(path).with_context(|| format!("Cannot open {}", path.display()))?;
    ensure!(file.metadata()?.is_file(), "Resource must be a regular file");
    let mut bytes = Vec::new();
    file.take(maximum as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= maximum, "Resource exceeds the size limit");
    Ok(bytes)
}

fn digest(bytes: &[u8]) -> String { format!("{:x}", Sha256::digest(bytes)) }

fn valid_id(id: &str) -> bool {
    let Some(name) = id.strip_prefix("assets/") else { return false; };
    let Some((hash, extension)) = name.rsplit_once('.') else { return false; };
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        && matches!(extension, "png" | "svg")
}

pub fn decode_image(bytes: &[u8]) -> Result<image::RgbaImage> {
    ensure!(bytes.len() <= MAX_ASSET_BYTES, "Icon exceeds the size limit");
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().context("Invalid icon image")?.into_rgba8();
    ensure!(image.width() > 0 && image.height() > 0, "Icon has empty dimensions");
    Ok(image)
}

pub fn svg_options() -> resvg::usvg::Options<'static> {
    let mut options = resvg::usvg::Options::default();
    options.image_href_resolver.resolve_string = Box::new(|_, _| None);
    let resolve_data = resvg::usvg::ImageHrefResolver::default_data_resolver();
    options.image_href_resolver.resolve_data = Box::new(move |mime, data, options| {
        if data.len() > MAX_ASSET_BYTES { return None; }
        let svg = std::str::from_utf8(&data).is_ok_and(|source| source.trim_start().starts_with('<'));
        if !svg && decode_image(&data).is_err() { return None; }
        resolve_data(mime, data, options)
    });
    options
}

fn validate_svg(bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= MAX_ASSET_BYTES, "SVG exceeds the size limit");
    let source = std::str::from_utf8(bytes).context("SVG must be UTF-8")?;
    let options = svg_options();
    let tree = resvg::usvg::Tree::from_str(source, &options).context("Invalid SVG icon")?;
    ensure!(!tree.root().children().is_empty(), "SVG contains no renderable paths");
    Ok(())
}

fn decode_asset(id: &str, asset: &Asset) -> Result<Vec<u8>> {
    ensure!(valid_id(id), "Unsafe bundle resource path");
    ensure!(asset.base64.len() <= MAX_ASSET_BYTES.div_ceil(3) * 4, "Encoded icon exceeds the size limit");
    let bytes = STANDARD.decode(&asset.base64).context("Invalid resource base64")?;
    ensure!(bytes.len() <= MAX_ASSET_BYTES, "Icon exceeds the size limit");
    let extension = if asset.media_type == "image/svg+xml" {
        validate_svg(&bytes)?;
        "svg"
    } else {
        ensure!(asset.media_type == "image/png", "Unsupported resource media type");
        ensure!(image::guess_format(&bytes)? == image::ImageFormat::Png, "Resource is not a PNG");
        decode_image(&bytes)?;
        "png"
    };
    ensure!(id == format!("assets/{}.{}", digest(&bytes), extension), "Resource content hash does not match its path");
    Ok(bytes)
}

fn registry(config: &Config) -> Result<Assets> {
    config.extras.get(REGISTRY).map(|value| serde_json::from_value(value.clone()).context("Invalid embedded resource registry"))
        .unwrap_or_else(|| Ok(Assets::new()))
}

pub fn icon_bytes(config: &Config, reference: &str) -> Result<Vec<u8>> {
    let id = reference.strip_prefix(PREFIX).context("Invalid resource reference")?;
    ensure!(valid_id(id), "Unsafe resource reference");
    let entry = config.extras.get(REGISTRY).and_then(|value| value.get(id)).context("Missing embedded icon resource")?;
    let asset: Asset = serde_json::from_value(entry.clone()).context("Invalid embedded icon")?;
    decode_asset(id, &asset)
}

pub fn is_reference(value: &str) -> bool { value.starts_with(PREFIX) }

fn visit_actions(config: &mut Config, mut visit: impl FnMut(&mut Action) -> Result<()>) -> Result<()> {
    // Profile actions remain part of the backwards-compatible serialized schema.
    for profile in &mut config.profiles {
        for item in &mut profile.actions { visit_action(item, &mut visit)?; }
        if let Some(item) = &mut profile.center_action { visit_action(item, &mut visit)?; }
        for layer in &mut profile.layers {
            for item in &mut layer.actions { visit_action(item, &mut visit)?; }
            if let Some(item) = &mut layer.center_action { visit_action(item, &mut visit)?; }
        }
    }
    for mapping in &mut config.gesture_mappings { visit_action(&mut mapping.action, &mut visit)?; }
    visit_action(&mut config.cancel_action, &mut visit)
}

fn visit_action(action: &mut Action, visit: &mut impl FnMut(&mut Action) -> Result<()>) -> Result<()> {
    visit(action)?;
    for child in &mut action.sub_actions { visit_action(child, visit)?; }
    Ok(())
}

pub(crate) fn unpack(bytes: &[u8]) -> Result<Option<(Vec<u8>, usize)>> {
    let Ok(value) = serde_json::from_slice::<Value>(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes)) else { return Ok(None); };
    if value.get("StarPieBundle").is_none() { return Ok(None); }
    let mut bundle: Bundle = serde_json::from_value(value).context("Invalid configuration resource bundle")?;
    ensure!(bundle.star_pie_bundle == 1, "Unsupported resource bundle version");
    validate_assets(&bundle.resources)?;
    let count = bundle.resources.len();
    let object = bundle.config.as_object_mut().context("Bundled configuration must be an object")?;
    ensure!(!object.contains_key(REGISTRY), "Bundled configuration contains a conflicting resource registry");
    object.insert(REGISTRY.into(), serde_json::to_value(bundle.resources)?);
    Ok(Some((serde_json::to_vec(&bundle.config)?, count)))
}

fn validate_assets(assets: &Assets) -> Result<()> {
    ensure!(assets.len() <= MAX_RESOURCES, "Bundle contains too many resources");
    let mut total = 0;
    for (id, asset) in assets {
        total += decode_asset(id, asset)?.len();
        ensure!(total <= MAX_RESOURCE_BYTES, "Bundle resources exceed the size limit");
    }
    Ok(())
}

pub(crate) fn validate_config(config: &mut Config) -> Result<usize> {
    let assets = registry(config)?;
    validate_assets(&assets)?;
    let mut rebinding = 0;
    visit_actions(config, |action| {
        for reference in [&action.icon_key, &action.inherit_app_icon_path] {
            if let Some(id) = reference.strip_prefix(PREFIX) {
                ensure!(valid_id(id) && assets.contains_key(id), "Missing or unsafe embedded icon reference");
            }
        }
        if action_path_issue(action).is_some() { rebinding += 1; }
        Ok(())
    })?;
    Ok(rebinding)
}

fn png_bytes(image: image::RgbaImage) -> Result<Vec<u8>> {
    encode_rgba(image.width(), image.height(), image.as_raw())
}

fn encode_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    use image::ImageEncoder;
    ensure!(rgba.len() == width as usize * height as usize * 4, "Invalid application icon bitmap");
    let mut bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut bytes).write_image(rgba, width, height, image::ExtendedColorType::Rgba8)?;
    ensure!(bytes.len() <= MAX_ASSET_BYTES, "PNG icon exceeds the size limit");
    Ok(bytes)
}

fn add_asset(assets: &mut Assets, bytes: Vec<u8>, svg: bool) -> Result<String> {
    let (bytes, extension, media_type) = if svg {
        validate_svg(&bytes)?;
        (bytes, "svg", "image/svg+xml")
    } else {
        let image = decode_image(&bytes)?;
        let bytes = if image::guess_format(&bytes)? == image::ImageFormat::Png { bytes } else { png_bytes(image)? };
        (bytes, "png", "image/png")
    };
    let id = format!("assets/{}.{}", digest(&bytes), extension);
    assets.insert(id.clone(), Asset { media_type: media_type.into(), base64: STANDARD.encode(bytes) });
    ensure!(assets.len() <= MAX_RESOURCES, "Bundle contains too many resources");
    Ok(format!("{PREFIX}{id}"))
}

fn include_reference(existing: &Assets, assets: &mut Assets, reference: &str) -> Result<()> {
    let id = reference.strip_prefix(PREFIX).context("Invalid icon reference")?;
    let asset = existing.get(id).context("Missing embedded icon resource")?;
    decode_asset(id, asset)?;
    assets.insert(id.to_owned(), asset.clone());
    Ok(())
}

fn file_icon(path: &str) -> bool {
    Path::new(path).extension().and_then(|part| part.to_str()).is_some_and(|extension|
        ["svg", "png", "jpg", "jpeg", "gif", "ico", "webp"].iter().any(|supported| extension.eq_ignore_ascii_case(supported)))
}

pub(crate) fn pack(config: &Config, include_secrets: bool) -> Result<Vec<u8>> {
    let existing = registry(config)?;
    let mut portable = config.clone();
    portable.extras.remove(REGISTRY);
    let mut assets = Assets::new();
    visit_actions(&mut portable, |action| {
        if !action.custom_icon_svg.trim().is_empty() {
            ensure!(action.custom_icon_svg.len() <= MAX_ASSET_BYTES, "Inline SVG exceeds the size limit");
            for reference in [&action.icon_key, &action.inherit_app_icon_path] {
                if is_reference(reference) { include_reference(&existing, &mut assets, reference)?; }
            }
            return Ok(());
        }
        let source = if !action.inherit_app_icon_path.is_empty() {
            Some((action.inherit_app_icon_path.clone(), true))
        } else if is_reference(&action.icon_key) {
            include_reference(&existing, &mut assets, &action.icon_key)?;
            None
        } else { action.icon_key.strip_prefix("custom:").map(|path| (path.to_owned(), false)) };
        if let Some((path, inherited)) = source {
            let reference = if is_reference(&path) {
                include_reference(&existing, &mut assets, &path)?;
                path
            } else if file_icon(&path) {
                let bytes = read_bounded(Path::new(&path), MAX_ASSET_BYTES).context("Cannot bundle custom icon")?;
                add_asset(&mut assets, bytes, path.to_ascii_lowercase().ends_with(".svg"))?
            } else {
                ensure!(inherited, "Unsupported custom icon file");
                let bitmap = application_icon_read_only(&path)?;
                add_asset(&mut assets, encode_rgba(bitmap.width, bitmap.height, &bitmap.rgba)?, false)?
            };
            action.icon_key = reference;
            action.inherit_app_icon_path.clear();
        }
        Ok(())
    })?;
    validate_assets(&assets)?;
    let mut value = serde_json::to_value(portable)?;
    if !include_secrets { strip_secrets(&mut value)?; }
    let mut bytes = serde_json::to_vec_pretty(&Bundle { star_pie_bundle: 1, config: value, resources: assets })?;
    bytes.push(b'\n');
    ensure!(bytes.len() <= MAX_BUNDLE_BYTES, "Configuration bundle exceeds the size limit");
    Ok(bytes)
}

fn secret_key(key: &str) -> bool {
    let normalized: String = key.chars().filter(char::is_ascii_alphanumeric).flat_map(char::to_lowercase).collect();
    ["apikey", "secretkey", "secret", "token", "password", "passwd", "passphrase", "authorization", "credentials", "httpheaders", "requestheaders"]
        .iter().any(|suffix| normalized.ends_with(suffix))
        || normalized == "credential"
}

fn strip_secrets(value: &mut Value) -> Result<()> {
    match value {
        Value::Object(object) => {
            for (key, value) in object {
                if secret_key(key) {
                    *value = match value { Value::String(_) => Value::String(String::new()), Value::Object(_) => Value::Object(Default::default()), Value::Array(_) => Value::Array(Vec::new()), _ => Value::Null };
                } else { strip_secrets(value)?; }
            }
        }
        Value::Array(array) => { for value in array { strip_secrets(value)?; } }
        Value::String(text) => {
            if let Ok(mut url) = reqwest::Url::parse(text) {
                if matches!(url.scheme(), "http" | "https") {
                    // Keep literal search placeholders through URL/form re-encoding.
                    let placeholder = if text.contains("{query}") {
                        let mut marker = "starpie_query_placeholder".to_owned();
                        while text.contains(&marker) || url.query_pairs().any(|(key,value)| key.contains(&marker) || value.contains(&marker)) {
                            marker.push('_');
                        }
                        url = reqwest::Url::parse(&text.replace("{query}",&marker)).context("Cannot preserve URL template while removing credentials")?;
                        Some(marker)
                    } else { None };
                    let pairs: Vec<_> = url.query_pairs().filter(|(key, _)| !secret_key(key) && !["key", "auth", "signature", "sig"].iter().any(|name| key.eq_ignore_ascii_case(name))).map(|(key, value)| (key.into_owned(), value.into_owned())).collect();
                    let removed = pairs.len() != url.query_pairs().count();
                    let user_info = !url.username().is_empty() || url.password().is_some();
                    if user_info { let _ = url.set_username(""); let _ = url.set_password(None); }
                    if removed { url.set_query(None); if !pairs.is_empty() { url.query_pairs_mut().extend_pairs(pairs); } }
                    if removed || user_info {
                        let sanitized = url.to_string();
                        *text = match placeholder { Some(marker) => sanitized.replace(&marker,"{query}"), None => sanitized };
                    }
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn foreign_path(path: &str) -> bool {
    let windows = path.as_bytes().get(1) == Some(&b':') || path.starts_with("\\\\") || path.contains('\\');
    if cfg!(target_os = "windows") { path.starts_with('/') } else { windows }
}

fn needs_path_rebinding(path: &str) -> bool {
    !path.trim().is_empty() && (foreign_path(path) || (Path::new(path).is_absolute() && !Path::new(path).exists()))
}

pub fn action_path_issue(action: &Action) -> Option<String> {
    let launch = ["launch", "launchapp", "program", "app", "folder", "openfolder"].iter().any(|kind| action.kind.eq_ignore_ascii_case(kind));
    let browser = ["weburl", "url", "selectedtextsearch"].iter().any(|kind| action.kind.eq_ignore_ascii_case(kind));
    let path = if launch && needs_path_rebinding(&action.parameter) { Some(action.parameter.as_str()) }
        else if browser && action.browser_choice.eq_ignore_ascii_case("custom") && needs_path_rebinding(&action.browser_path) { Some(action.browser_path.as_str()) }
        else if action.kind.eq_ignore_ascii_case("command") && needs_path_rebinding(&action.command_terminal) { Some(action.command_terminal.as_str()) }
        else { None };
    path.map(|path| format!("Program path needs rebinding on this computer: {path}"))
}

pub struct IconBitmap { pub width: u32, pub height: u32, pub rgba: Vec<u8> }
static APPLICATION_ICONS: LazyLock<Mutex<HashMap<String, Arc<IconBitmap>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

fn cache_dir() -> PathBuf { crate::config::config_dir().join("cache").join("application-icons") }
fn cache_path(root: &Path, source: &str) -> PathBuf { root.join(format!("{}.png", digest(source.as_bytes()))) }

fn bitmap_from_png(path: &Path) -> Result<IconBitmap> {
    let bytes = read_bounded(path, MAX_ASSET_BYTES)?;
    ensure!(image::guess_format(&bytes)? == image::ImageFormat::Png, "Cached icon is not PNG");
    let image = decode_image(&bytes)?;
    Ok(IconBitmap { width: image.width(), height: image.height(), rgba: image.into_raw() })
}

fn native_bitmap(source: &str) -> Result<IconBitmap> {
    ensure!(Path::new(source).exists(), "Application icon source no longer exists and no cached icon is available");
    let (width, height, rgba) = crate::native::application_icon(source)?;
    ensure!(width > 0 && height > 0 && width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE && rgba.len() == width as usize * height as usize * 4, "Invalid native icon bitmap");
    Ok(IconBitmap { width, height, rgba })
}

fn cached_bitmap(root: &Path, source: &str) -> Result<IconBitmap> {
    for directory in [Some(root), root.parent()].into_iter().flatten() {
        let metadata = fs::symlink_metadata(directory)?;
        ensure!(metadata.is_dir() && !metadata.file_type().is_symlink(), "Icon cache directory must not be a symlink");
    }
    let path = cache_path(root, source);
    let metadata = fs::symlink_metadata(&path)?;
    ensure!(metadata.is_file() && !metadata.file_type().is_symlink(), "Cached icon must be a regular file");
    bitmap_from_png(&path)
}

fn safe_cache_directory(root: &Path) -> Result<()> {
    if let Some(parent) = root.parent() {
        fs::create_dir_all(parent)?;
        ensure!(!fs::symlink_metadata(parent)?.file_type().is_symlink(), "Icon cache parent must not be a symlink");
    }
    fs::create_dir_all(root)?;
    let metadata = fs::symlink_metadata(root)?;
    ensure!(metadata.is_dir() && !metadata.file_type().is_symlink(), "Icon cache must be a directory, not a symlink");
    Ok(())
}

fn persist_bitmap(root: &Path, source: &str, bitmap: &IconBitmap) -> Result<()> {
    safe_cache_directory(root)?;
    let bytes = encode_rgba(bitmap.width, bitmap.height, &bitmap.rgba)?;
    let destination = cache_path(root, source);
    if let Ok(metadata) = fs::symlink_metadata(&destination) {
        ensure!(metadata.is_file() && !metadata.file_type().is_symlink(), "Icon cache destination must be a regular file");
    }
    let mut entries = Vec::new();
    let mut total = 0;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue; };
        let Some(hash) = name.strip_suffix(".png") else { continue; };
        if hash.len() != 64 || !hash.bytes().all(|byte| byte.is_ascii_hexdigit()) { continue; }
        let metadata = fs::symlink_metadata(entry.path())?;
        if !metadata.is_file() || metadata.file_type().is_symlink() || entry.path() == destination { continue; }
        total += metadata.len();
        entries.push((metadata.modified().unwrap_or(std::time::UNIX_EPOCH), entry.path(), metadata.len()));
    }
    entries.sort_by_key(|entry| entry.0);
    let mut count = entries.len();
    for (_, path, length) in entries {
        if count < MAX_CACHE_FILES && total + bytes.len() as u64 <= MAX_CACHE_BYTES { break; }
        fs::remove_file(path)?;
        count -= 1;
        total -= length;
    }
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(&bytes)?;
    temporary.as_file().sync_all()?;
    temporary.persist(destination).map_err(|error| error.error).context("Cannot persist application icon")?;
    Ok(())
}

fn application_icon_read_only(source: &str) -> Result<Arc<IconBitmap>> {
    if let Some(icon) = APPLICATION_ICONS.lock().map_err(|_| anyhow::anyhow!("Icon cache is poisoned"))?.get(source) { return Ok(Arc::clone(icon)); }
    let bitmap = cached_bitmap(&cache_dir(), source).or_else(|_| native_bitmap(source))?;
    Ok(Arc::new(bitmap))
}

pub fn application_icon(source: &str) -> Result<Arc<IconBitmap>> {
    let mut icons = APPLICATION_ICONS.lock().map_err(|_| anyhow::anyhow!("Icon cache is poisoned"))?;
    if let Some(icon) = icons.get(source) { return Ok(Arc::clone(icon)); }
    let root = cache_dir();
    let bitmap = match cached_bitmap(&root, source) {
        Ok(bitmap) => bitmap,
        Err(_) => {
            let bitmap = native_bitmap(source)?;
            persist_bitmap(&root, source, &bitmap).context("Cannot cache application icon")?;
            bitmap
        }
    };
    let bitmap = Arc::new(bitmap);
    if icons.len() >= MAX_CACHE_FILES || icons.values().map(|icon| icon.rgba.len()).sum::<usize>() + bitmap.rgba.len() > MAX_CACHE_BYTES as usize { icons.clear(); }
    icons.insert(source.into(), Arc::clone(&bitmap));
    Ok(bitmap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small_png() -> Vec<u8> { png_bytes(image::RgbaImage::from_pixel(2, 2, image::Rgba([25, 70, 130, 255]))).unwrap() }

    #[test]
    fn relative_resource_paths_and_content_are_validated() {
        let bytes = small_png();
        let asset = Asset { media_type: "image/png".into(), base64: STANDARD.encode(&bytes) };
        for path in ["../escape.png", "/tmp/icon.png", "assets/../icon.png", "assets/C:\\icon.png", "assets/0000.png"] {
            assert!(decode_asset(path, &asset).is_err(), "{path}");
        }
        let id = format!("assets/{}.png", digest(&bytes));
        assert_eq!(decode_asset(&id, &asset).unwrap(), bytes);
        let mut corrupt = asset.clone(); corrupt.base64 = STANDARD.encode(b"not an image");
        assert!(decode_asset(&id, &corrupt).is_err());
    }

    #[test]
    fn svg_embedded_images_are_bounded_and_external_files_are_not_loaded() {
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image width="2" height="2" href="data:image/png;base64,{}"/></svg>"#, STANDARD.encode(small_png()));
        validate_svg(svg.as_bytes()).unwrap();
        let external = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image width="2" height="2" href="/tmp/private-icon.png"/></svg>"#;
        assert!(validate_svg(external.as_bytes()).is_err());
        let oversized = png_bytes(image::RgbaImage::new(MAX_IMAGE_SIDE + 1, 1)).unwrap();
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="2" height="2"><image width="2" height="2" href="data:image/png;base64,{}"/></svg>"#, STANDARD.encode(oversized));
        assert!(validate_svg(svg.as_bytes()).is_err());
    }

    #[test]
    fn disk_icon_survives_original_application_path_disappearing() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("cache").join("application-icons");
        let source = directory.path().join("Old Version.app");
        fs::create_dir(&source).unwrap();
        let image = decode_image(&small_png()).unwrap();
        let bitmap = IconBitmap { width: image.width(), height: image.height(), rgba: image.into_raw() };
        persist_bitmap(&root, source.to_str().unwrap(), &bitmap).unwrap();
        fs::remove_dir(&source).unwrap();
        let reopened = cached_bitmap(&root, source.to_str().unwrap()).unwrap();
        assert_eq!(reopened.rgba, bitmap.rgba);
        assert_eq!((reopened.width, reopened.height), (2, 2));
    }

    #[test]
    fn corrupt_and_oversized_disk_cache_is_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = cache_path(directory.path(), "missing-app");
        fs::write(&path, b"invalid PNG").unwrap();
        assert!(cached_bitmap(directory.path(), "missing-app").is_err());
        fs::write(&path, vec![0; MAX_ASSET_BYTES + 1]).unwrap();
        assert!(cached_bitmap(directory.path(), "missing-app").is_err());
        let image = image::RgbaImage::new(MAX_IMAGE_SIDE + 1, 1);
        assert!(decode_image(&png_bytes(image).unwrap()).is_err());
    }

    #[test]
    fn disk_cache_pruning_enforces_byte_and_file_limits_without_touching_other_files() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("cache").join("application-icons");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("keep.txt"), b"user-owned").unwrap();
        for index in 0..MAX_CACHE_FILES {
            let file = File::create(cache_path(&root, &format!("old-{index}"))).unwrap();
            file.set_len(if index < 8 { 5 * 1024 * 1024 } else { 1 }).unwrap();
        }
        let bitmap = IconBitmap { width: 1, height: 1, rgba: vec![10, 20, 30, 255] };
        persist_bitmap(&root, "new", &bitmap).unwrap();
        let entries: Vec<_> = fs::read_dir(&root).unwrap().map(|entry| entry.unwrap()).filter(|entry| entry.path().extension().is_some_and(|extension| extension == "png")).collect();
        assert!(entries.len() <= MAX_CACHE_FILES);
        assert!(entries.iter().map(|entry| entry.metadata().unwrap().len()).sum::<u64>() <= MAX_CACHE_BYTES);
        assert_eq!(fs::read(root.join("keep.txt")).unwrap(), b"user-owned");
        assert_eq!(cached_bitmap(&root, "new").unwrap().rgba, bitmap.rgba);
    }

    #[test]
    fn credentials_are_removed_recursively_without_losing_extensions() {
        let mut value = serde_json::json!({"OcrConfig":{"ApiKey":"secret","CustomHttpHeaders":"Authorization: private","FutureOption":7},"Future":{"AccessToken":"private","Enabled":true},"IconKey":"Command"});
        strip_secrets(&mut value).unwrap();
        assert_eq!(value["OcrConfig"]["ApiKey"], "");
        assert_eq!(value["OcrConfig"]["CustomHttpHeaders"], "");
        assert_eq!(value["Future"]["AccessToken"], "");
        assert_eq!(value["Future"]["Enabled"], true);
        assert_eq!(value["OcrConfig"]["FutureOption"], 7);
        assert_eq!(value["IconKey"], "Command");
        let mut url = Value::String("https://user:private@example.com/ocr?key=private&auth=private&model=vision".into());
        strip_secrets(&mut url).unwrap();
        assert_eq!(url, "https://example.com/ocr?model=vision");
    }

    #[test]
    fn credential_removal_preserves_literal_selected_text_url_templates() {
        for source in [
            "https://example.com/search?q={query}&token=private",
            "https://user:private@example.com/search/{query}?key=private&lang=en",
            "https://example.com/search?q={query}&keep=%7Bquery%7D&label=starpie%5Fquery%5Fplaceholder&token=private",
        ] {
            let mut value = Value::String(source.into());
            strip_secrets(&mut value).unwrap();
            let template = value.as_str().unwrap();
            assert!(template.contains("{query}"), "{template}");
            assert!(!template.contains("private"));
            assert!(crate::search::selected_text_url(template, "café & Rust").is_ok());
            if source.contains("keep=") {
                assert!(template.contains("keep=%7Bquery%7D"));
                let parsed = reqwest::Url::parse(template).unwrap();
                assert_eq!(parsed.query_pairs().find(|(key,_)| key == "label").unwrap().1,"starpie_query_placeholder");
            }
        }
    }

    #[test]
    fn foreign_launch_paths_are_preserved_and_require_rebinding() {
        let source = if cfg!(target_os = "windows") { "/Applications/Example.app" } else { "C:\\Program Files\\Example\\Example.exe" };
        let action = Action { kind: "LaunchApp".into(), parameter: source.into(), ..Action::default() };
        assert!(action_path_issue(&action).is_some());
        assert_eq!(action.parameter, source);
        assert!(action_path_issue(&Action { kind: "Launch".into(), parameter: "calculator".into(), ..Action::default() }).is_none());
        assert!(action_path_issue(&Action { kind:"Text".into(), browser_choice:"Custom".into(), browser_path:source.into(), ..Action::default() }).is_none());
        assert!(action_path_issue(&Action { kind:"SelectedTextSearch".into(), browser_choice:"Custom".into(), browser_path:source.into(), ..Action::default() }).is_some());
    }

    #[cfg(unix)]
    #[test]
    fn icon_cache_rejects_symlink_destinations() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("cache").join("application-icons");
        fs::create_dir_all(&root).unwrap();
        let outside = directory.path().join("outside.png");
        fs::write(&outside, b"unchanged").unwrap();
        std::os::unix::fs::symlink(&outside, cache_path(&root, "app")).unwrap();
        let bitmap = IconBitmap { width: 1, height: 1, rgba: vec![1, 2, 3, 255] };
        assert!(persist_bitmap(&root, "app", &bitmap).is_err());
        assert_eq!(fs::read(outside).unwrap(), b"unchanged");
    }
}
