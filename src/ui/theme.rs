use crate::model::Config;
use anyhow::{Context, Result, bail, ensure};
use egui::Color32;
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

fn composite(foreground: Color32, background: Color32) -> Color32 {
    let [r, g, b, a] = foreground.to_srgba_unmultiplied();
    let alpha = a as f32 / 255.0;
    let blend = |channel: u8, behind: u8| (channel as f32 * alpha + behind as f32 * (1.0 - alpha)).round() as u8;
    Color32::from_rgb(blend(r, background.r()), blend(g, background.g()), blend(b, background.b()))
}

pub(crate) fn contrast_ratio(foreground: Color32, background: Color32, backdrop: Color32) -> f32 {
    let background = composite(background, backdrop);
    let foreground = composite(foreground, background);
    let luminance = |color: Color32| {
        let linear = |channel: u8| {
            let value = channel as f32 / 255.0;
            if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) }
        };
        linear(color.r()) * 0.2126 + linear(color.g()) * 0.7152 + linear(color.b()) * 0.0722
    };
    let first = luminance(foreground);
    let second = luminance(background);
    (first.max(second) + 0.05) / (first.min(second) + 0.05)
}

pub(crate) fn readable_text(preferred: Color32, background: Color32, backdrop: Color32) -> Color32 {
    if contrast_ratio(preferred, background, backdrop) >= 4.5 { return preferred; }
    if contrast_ratio(Color32::BLACK, background, backdrop) >= contrast_ratio(Color32::WHITE, background, backdrop) {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

pub(super) fn parse_color(value: &str) -> Option<Color32> {
    let value = value.strip_prefix('#')?;
    let number = u32::from_str_radix(value, 16).ok()?;
    match value.len() {
        6 => Some(Color32::from_rgb((number >> 16) as u8, (number >> 8) as u8, number as u8)),
        8 => Some(Color32::from_rgba_unmultiplied((number >> 16) as u8, (number >> 8) as u8, number as u8, (number >> 24) as u8)),
        _ => None,
    }
}

pub(super) fn color_string(color: Color32) -> String {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    format!("#{a:02X}{r:02X}{g:02X}{b:02X}")
}

pub(super) fn import(path: &Path, config: &mut Config) -> Result<()> {
    ensure!(fs::metadata(path)?.len() <= 1024 * 1024, "Theme exceeds the 1 MiB size limit");
    let package: Value = serde_json::from_slice(&fs::read(path)?).context("Invalid theme JSON")?;
    apply(&package, config)
}

fn apply(package: &Value, config: &mut Config) -> Result<()> {
    ensure!(package.get("schemaVersion").and_then(Value::as_u64) == Some(1), "Unsupported theme schema version");
    let theme = package.get("theme").context("Missing theme object")?;
    ensure!(theme.is_object(), "Theme must be an object");
    let id = theme.get("id").and_then(Value::as_str).context("Theme ID must be text")?;
    ensure!(!id.trim().is_empty() && id.len() <= 128, "Invalid theme ID");
    let colors = theme.get("colors").and_then(Value::as_object).context("Missing theme colors")?;
    for (name, value) in colors {
        let text = value.as_str().with_context(|| format!("Color {name} must be text"))?;
        ensure!(parse_color(text).is_some(), "Invalid theme color: {name}");
    }
    let get = |name: &str| -> Result<String> {
        colors.get(name).and_then(Value::as_str).map(str::to_owned).with_context(|| format!("Missing theme color: {name}"))
    };
    let background = get("wheelBackground")?;
    let border = get("wheelBorder")?;
    let highlight = get("wheelHighlight")?;
    let text = get("wheelText")?;
    if let Some(radius) = theme.get("cornerRadius") {
        let radius = radius.as_f64().context("Corner radius must be numeric")?;
        ensure!((0.0..=100.0).contains(&radius), "Theme corner radius out of range");
    }
    if let Some(value) = theme.get("isDark") && !value.is_boolean() { bail!("isDark must be boolean"); }
    config.selected_art_style_id = id.to_owned();
    config.theme = "Custom".to_owned();
    config.custom_sector_bg = background;
    config.custom_sector_border = border;
    config.custom_highlight_bg = highlight.clone();
    config.custom_highlight_border = highlight;
    config.custom_text = text;
    if let Some(radius) = theme.get("cornerRadius").and_then(Value::as_f64) { config.sector_corner_radius = radius; }
    if let Some(dark) = theme.get("isDark").and_then(Value::as_bool) { config.app_theme = if dark { "Dark" } else { "Light" }.to_owned(); }
    config.extras.insert("ImportedThemePackage".to_owned(), package.clone());
    Ok(())
}

pub(super) fn export(path: &Path, config: &Config) -> Result<()> {
    for color in [&config.custom_sector_bg, &config.custom_sector_border, &config.custom_highlight_bg, &config.custom_text] {
        ensure!(parse_color(color).is_some(), "Cannot export a theme with invalid colors");
    }
    let mut package = config.extras.get("ImportedThemePackage").cloned().unwrap_or_else(|| json!({
        "schemaVersion": 1,
        "theme": {
            "id": "custom", "name": "Custom", "isDark": false,
            "colors": {}, "fontFamily": "", "cornerRadius": 4,
            "strokeWidth": 1, "shadowBlur": 8, "shadowDepth": 2,
            "shadowOpacity": 0.1, "wheelOpacity": 1, "decoration": "None", "decorationStrength": 0
        }
    }));
    let theme = package.get_mut("theme").and_then(Value::as_object_mut).context("Stored theme is invalid")?;
    theme.insert("id".into(), json!(config.selected_art_style_id));
    theme.insert("isDark".into(), json!(matches!(config.app_theme.as_str(), "Dark" | "TitaniumGray")));
    theme.insert("cornerRadius".into(), json!(config.sector_corner_radius));
    let colors = theme.entry("colors").or_insert_with(|| json!({})).as_object_mut().context("Stored theme colors are invalid")?;
    for (key, value) in [("background", &config.custom_sector_bg), ("surface", &config.custom_sector_bg),
        ("sidebar", &config.custom_sector_bg), ("text", &config.custom_text), ("muted", &config.custom_text),
        ("accent", &config.custom_highlight_bg), ("border", &config.custom_sector_border),
        ("wheelBackground", &config.custom_sector_bg), ("wheelBorder", &config.custom_sector_border),
        ("wheelHighlight", &config.custom_highlight_bg), ("wheelText", &config.custom_text)] {
        colors.insert(key.into(), json!(value));
    }
    colors.entry("wheelHighlightText").or_insert_with(|| json!("#FFFFFF"));
    let directory = path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(directory).context("Cannot create theme export")?;
    serde_json::to_writer_pretty(&mut file, &package)?;
    file.write_all(b"\n")?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error).context("Cannot replace theme export")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_colors_preserve_good_choices_and_fix_translucent_low_contrast() {
        assert!((contrast_ratio(Color32::BLACK, Color32::WHITE, Color32::WHITE) - 21.0).abs() < 0.01);
        let preferred = Color32::from_rgb(35, 50, 40);
        assert_eq!(readable_text(preferred, Color32::WHITE, Color32::WHITE), preferred);
        for backdrop in [Color32::BLACK, Color32::WHITE] {
            for channel in (0..=255).step_by(17) {
                for alpha in [0, 64, 128, 255] {
                    let background = Color32::from_rgba_unmultiplied(channel, 120, 180, alpha);
                    let foreground = readable_text(Color32::from_gray(140), background, backdrop);
                    assert!(contrast_ratio(foreground, background, backdrop) >= 4.5);
                }
            }
        }
        let transparent = Color32::TRANSPARENT;
        assert_eq!(readable_text(Color32::WHITE, transparent, Color32::WHITE), Color32::BLACK);
        assert_eq!(readable_text(Color32::BLACK, transparent, Color32::BLACK), Color32::WHITE);
    }
    #[test]
    fn invalid_theme_does_not_partially_mutate_config() {
        let mut config = Config::default();
        let before = config.clone();
        assert!(apply(&json!({"schemaVersion": 1, "theme": {"id": "bad", "colors": {
            "wheelBackground": "#FFFFFF", "wheelBorder": "#000000", "wheelHighlight": "not a color", "wheelText": "#000000"
        }}}), &mut config).is_err());
        assert_eq!(config, before);
    }

    #[test]
    fn color_round_trip_keeps_alpha() {
        let color = Color32::from_rgba_unmultiplied(120, 80, 20, 128);
        assert_eq!(parse_color(&color_string(color)), Some(color));
        assert_eq!(parse_color("#112233"), Some(Color32::from_rgb(17, 34, 51)));
        assert!(parse_color("112233").is_none());
    }
}
