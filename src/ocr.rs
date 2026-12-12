use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::Engine;
use image::{imageops, ImageFormat, RgbaImage};
use serde_json::{json, Value};
use std::{io::{Cursor, Read}, time::Duration};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
mod macos_capture;
#[cfg(target_os = "windows")]
mod windows;

/// Desktop coordinates are logical screen coordinates on macOS and native desktop pixels on Windows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region { pub x: i32, pub y: i32, pub width: u32, pub height: u32 }

pub fn desktop_regions() -> Result<Vec<Region>> {
    let monitors = xcap::Monitor::all().context("Cannot enumerate displays")?;
    ensure!(!monitors.is_empty(), "No displays are available");
    monitors.into_iter().map(|monitor| Ok(Region { x: monitor.x()?, y: monitor.y()?, width: monitor.width()?, height: monitor.height()? })).collect()
}

/// Capture every intersecting display, returning one image at the requested coordinate resolution.
pub fn capture(region: Region) -> Result<RgbaImage> {
    validate_region(region)?;
    #[cfg(target_os = "macos")]
    macos::check_capture_permission()?;
    let mut output = RgbaImage::new(region.width, region.height);
    let mut captured = false;
    for monitor in xcap::Monitor::all().context("Cannot enumerate displays for capture")? {
        let screen = Region { x: monitor.x()?, y: monitor.y()?, width: monitor.width()?, height: monitor.height()? };
        let Some((overlap, local)) = capture_bounds(region, screen) else { continue; };
        #[cfg(target_os = "windows")]
        let image = monitor.capture_region(local.x as u32, local.y as u32, local.width, local.height)
            .context("Screen capture failed; leave the secure/locked desktop and verify capture permissions")?;
        #[cfg(target_os = "macos")]
        let image = macos_capture::capture(monitor.id()?, local)?;
        composite_capture(&mut output, region, overlap, &image)?;
        captured = true;
    }
    ensure!(captured, "Capture region does not intersect an active display");
    // Transparent pixels intentionally represent gaps between nonrectangular display arrangements.
    Ok(output)
}

fn validate_region(region: Region) -> Result<()> {
    ensure!(region.width > 0 && region.height > 0, "Select a nonempty OCR region");
    ensure!(u64::from(region.width) * u64::from(region.height) <= 64_000_000, "OCR region exceeds 64 million pixels");
    ensure!(i64::from(region.x) + i64::from(region.width) <= i64::from(i32::MAX) && i64::from(region.y) + i64::from(region.height) <= i64::from(i32::MAX), "Capture coordinates overflow the native desktop range");
    Ok(())
}

fn intersection(a: Region, b: Region) -> Option<Region> {
    let x = i64::from(a.x).max(i64::from(b.x));
    let y = i64::from(a.y).max(i64::from(b.y));
    let right = (i64::from(a.x) + i64::from(a.width)).min(i64::from(b.x) + i64::from(b.width));
    let bottom = (i64::from(a.y) + i64::from(a.height)).min(i64::from(b.y) + i64::from(b.height));
    (right > x && bottom > y).then(|| Region { x: x as i32, y: y as i32, width: (right - x) as u32, height: (bottom - y) as u32 })
}

fn capture_bounds(request: Region, screen: Region) -> Option<(Region, Region)> {
    let overlap = intersection(request, screen)?;
    let local = Region {
        x: (i64::from(overlap.x) - i64::from(screen.x)) as i32,
        y: (i64::from(overlap.y) - i64::from(screen.y)) as i32,
        ..overlap
    };
    Some((overlap, local))
}

fn composite_capture(output: &mut RgbaImage, request: Region, overlap: Region, image: &RgbaImage) -> Result<()> {
    ensure!(image.width() > 0 && image.height() > 0, "Native capture returned an empty image");
    let x = i64::from(overlap.x) - i64::from(request.x);
    let y = i64::from(overlap.y) - i64::from(request.y);
    if image.dimensions() == (overlap.width, overlap.height) {
        imageops::replace(output, image, x, y);
    } else {
        // Normalize each display separately: desktop origins must never be scaled by Retina/DPI.
        let image = imageops::resize(image, overlap.width, overlap.height, imageops::FilterType::Lanczos3);
        imageops::replace(output, &image, x, y);
    }
    Ok(())
}

pub fn recognize(region: Region, settings: &crate::model::OcrSettings) -> Result<String> {
    let image = capture(region)?;
    match settings.engine.trim().to_ascii_lowercase().as_str() {
        "" | "local" | "native" | "offline" | "vision" | "windows" => {
            #[cfg(target_os = "macos")]
            return macos::recognize(&image, &settings.language);
            #[cfg(target_os = "windows")]
            return windows::recognize(&image, &settings.language);
        }
        "ai" | "openai" | "openai-compatible" => remote(&image, settings, true),
        "custom" | "http" => remote(&image, settings, false),
        engine => bail!("Unknown OCR backend: {engine}; select Local, Ai or Custom"),
    }
}

fn remote(image: &RgbaImage, settings: &crate::model::OcrSettings, ai: bool) -> Result<String> {
    ensure!(!settings.api_url.trim().is_empty(), "Configure an OCR HTTP endpoint first");
    let mut url = reqwest::Url::parse(settings.api_url.trim()).map_err(|_| anyhow!("OCR endpoint is not a valid URL"))?;
    ensure!(matches!(url.scheme(), "http" | "https") && url.host_str().is_some(), "OCR endpoint must be an HTTP(S) URL");
    ensure!(url.username().is_empty() && url.password().is_none(), "Put OCR credentials in the API key field, not the endpoint URL");
    if ai {
        ensure!(!settings.model.trim().is_empty(), "Configure a vision-capable AI model first");
        let path = url.path().trim_end_matches('/');
        if !path.ends_with("/chat/completions") { url.set_path(&format!("{path}/chat/completions")); }
    }
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).context("Cannot encode OCR image")?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(png.into_inner());
    let payload = if ai {
        let prompt = match settings.prompt.trim() {
            "" | "text" => "Extract all text from this image accurately. Preserve line breaks. Return only the extracted text, without explanation.",
            "latex" => "Extract all text and mathematical formulas. Format formulas as standard LaTeX using $ or $$. Preserve line structure. Return only the extracted content.",
            "markdown" => "Extract all text and tables. Preserve structure using Markdown headings and tables. Return only the extracted content.",
            "translate" => "Extract all text and translate it into fluent Simplified Chinese. Return only the translation.",
            custom => custom,
        };
        json!({"model":settings.model.trim(),"messages":[{"role":"user","content":[{"type":"text","text":prompt},{"type":"image_url","image_url":{"url":format!("data:image/png;base64,{encoded}")}}]}]})
    } else { json!({"base64":encoded}) };
    // Redirects can leak screenshots or credentials to a different service; require the configured endpoint itself.
    let client = reqwest::blocking::Client::builder().connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(60)).redirect(reqwest::redirect::Policy::none()).build().context("Cannot initialize OCR HTTP client")?;
    let mut request = client.post(url).json(&payload);
    if !settings.api_key.trim().is_empty() { request = request.bearer_auth(settings.api_key.trim()); }
    let response = request.send().map_err(|_| anyhow!("OCR HTTP request failed; check the endpoint, certificate and network connection"))?;
    ensure!(response.status().is_success(), "OCR backend returned HTTP {}; check its credentials and service status", response.status().as_u16());
    let mut bytes = Vec::new();
    response.take(16 * 1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|_| anyhow!("Cannot read OCR HTTP response"))?;
    ensure!(bytes.len() <= 16 * 1024 * 1024, "OCR response exceeds 16 MiB");
    let text = String::from_utf8(bytes).context("OCR service response is not UTF-8")?;
    if ai {
        let value: Value = serde_json::from_str(&text).map_err(|_| anyhow!("AI OCR service returned invalid JSON"))?;
        parse_ai(&value)
    } else {
        match serde_json::from_str::<Value>(&text) {
            Ok(value) => parse_custom(&value),
            Err(_) => { ensure!(!text.trim_start().starts_with('<'), "OCR endpoint returned HTML, not OCR text"); Ok(text.trim().to_owned()) }
        }
    }
}

fn parse_ai(value: &Value) -> Result<String> {
    ensure!(value.get("error").is_none(), "AI OCR backend reported an error; inspect the service configuration");
    let choice = value.pointer("/choices/0").context("AI OCR response has no choices")?;
    ensure!(choice["finish_reason"] != "length", "AI OCR response was truncated; increase the model's output allowance or select a smaller region");
    let content = choice.pointer("/message/content").context("AI OCR response is missing message content")?;
    if let Some(text) = content.as_str() { return Ok(text.trim().into()); }
    if let Some(parts) = content.as_array() {
        let text: Vec<_> = parts.iter().filter_map(|part| part["text"].as_str()).collect();
        ensure!(!text.is_empty(), "AI OCR response has no text content");
        return Ok(text.join("\n").trim().into());
    }
    bail!("AI OCR response did not contain recognized text")
}

fn parse_custom(value: &Value) -> Result<String> {
    if let Some(code) = value.get("code").and_then(Value::as_i64) {
        if code == 101 { return Ok(String::new()); }
        ensure!(matches!(code, 0 | 100 | 200), "Custom OCR backend reported error code {code}");
    }
    ensure!(value.get("error").is_none() && value.get("success") != Some(&Value::Bool(false)), "Custom OCR backend reported an error");
    if let Some(text) = value.as_str() { return Ok(text.trim().into()); }
    for field in ["text", "recognized_text", "result", "data"] {
        if let Some(text) = value.get(field).and_then(Value::as_str) { return Ok(text.trim().into()); }
    }
    if let Some(items) = value.get("data").and_then(Value::as_array).or_else(|| value.as_array()) {
        let mut lines = Vec::new();
        for item in items {
            let text = item.as_str().or_else(|| item.get("text").and_then(Value::as_str)).context("Custom OCR data contains an item without text")?;
            lines.push(text);
        }
        return Ok(lines.join("\n").trim().into());
    }
    if let Some(nested) = value.get("result").or_else(|| value.get("data")) { if nested.is_object() { return parse_custom(nested); } }
    bail!("Custom OCR response has no recognized text; expected text, data or result")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn intersects_negative_monitor_coordinates_and_rejects_invalid_regions() {
        let a = Region { x: -100, y: 0, width: 200, height: 100 };
        let b = Region { x: 0, y: 20, width: 500, height: 500 };
        assert_eq!(intersection(a, b), Some(Region { x: 0, y: 20, width: 100, height: 80 }));
        assert!(validate_region(Region { width: 0, ..a }).is_err());
        assert!(validate_region(Region { width: u32::MAX, ..a }).is_err());
    }

    #[test]
    fn mixed_scale_capture_samples_the_correct_side_of_a_negative_origin_seam() {
        let request = Region { x: -8, y: -4, width: 16, height: 8 };
        let left = Region { x: -100, y: -50, width: 100, height: 100 };
        let right = Region { x: 0, y: -50, width: 100, height: 100 };
        let (left_overlap, left_local) = capture_bounds(request, left).unwrap();
        let (right_overlap, right_local) = capture_bounds(request, right).unwrap();
        assert_eq!(left_local, Region { x: 92, y: 46, width: 8, height: 8 });
        assert_eq!(right_local, Region { x: 0, y: 46, width: 8, height: 8 });
        let mut output = RgbaImage::new(request.width, request.height);
        // Simulate a 2x Retina tile beside a 1x external display.
        let retina = RgbaImage::from_fn(16, 16, |_, y| {
            image::Rgba(if y < 8 { [220, 20, 20, 255] } else { [20, 220, 20, 255] })
        });
        let external = RgbaImage::from_fn(8, 8, |_, y| {
            image::Rgba(if y < 4 { [20, 20, 220, 255] } else { [220, 220, 20, 255] })
        });
        composite_capture(&mut output, request, left_overlap, &retina).unwrap();
        composite_capture(&mut output, request, right_overlap, &external).unwrap();
        assert_eq!(output.dimensions(), (16, 8));
        for (point, expected) in [
            ((2, 0), [220, 20, 20, 255]), ((2, 7), [20, 220, 20, 255]),
            ((13, 0), [20, 20, 220, 255]), ((13, 7), [220, 220, 20, 255]),
        ] {
            assert_eq!(output.get_pixel(point.0, point.1).0, expected);
        }
    }

    #[test]
    fn vertically_offset_displays_keep_gaps_transparent_and_edges_half_open() {
        let request = Region { x: -4, y: -4, width: 8, height: 8 };
        let above = Region { x: -4, y: -8, width: 4, height: 8 };
        let below = Region { x: 0, y: 0, width: 4, height: 8 };
        let mut output = RgbaImage::new(8, 8);
        for screen in [above, below] {
            let (overlap, local) = capture_bounds(request, screen).unwrap();
            assert!(local.x >= 0 && local.y >= 0);
            let image = RgbaImage::from_pixel(overlap.width, overlap.height, image::Rgba([9, 19, 29, 255]));
            composite_capture(&mut output, request, overlap, &image).unwrap();
        }
        assert_eq!(output.get_pixel(1, 1).0, [9, 19, 29, 255]);
        assert_eq!(output.get_pixel(6, 6).0, [9, 19, 29, 255]);
        assert_eq!(output.get_pixel(6, 1).0, [0; 4]);
        assert_eq!(output.get_pixel(1, 6).0, [0; 4]);
        assert!(capture_bounds(Region { x: 0, y: -4, width: 4, height: 4 }, above).is_none());
    }

    #[test]
    fn composite_rejects_empty_native_capture() {
        let region = Region { x: 0, y: 0, width: 2, height: 2 };
        assert!(composite_capture(&mut RgbaImage::new(2, 2), region, region, &RgbaImage::new(0, 0)).is_err());
    }

    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "Requires explicit local screen-capture consent and existing Screen Recording permission"]
    fn local_screen_capture_checks_each_display_without_network_or_saved_images() {
        assert_eq!(std::env::var("STARPIE_LOCAL_CAPTURE_TEST").as_deref(), Ok("1"),
            "Set STARPIE_LOCAL_CAPTURE_TEST=1 only after displaying non-sensitive test content");
        macos::check_capture_permission().unwrap();
        for screen in desktop_regions().unwrap() {
            let region = Region {
                x: screen.x + (screen.width / 2) as i32,
                y: screen.y + (screen.height / 2) as i32,
                width: 8.min(screen.width - screen.width / 2),
                height: 8.min(screen.height - screen.height / 2),
            };
            let image = capture(region).unwrap();
            assert_eq!(image.dimensions(), (region.width, region.height));
            assert!(image.pixels().any(|pixel| pixel.0[3] > 0));
        }
    }
    #[test]
    fn parses_real_backend_shapes_and_rejects_backend_errors() {
        assert_eq!(parse_custom(&json!({"code":100,"data":[{"text":"one"},{"text":"two"}]})).unwrap(), "one\ntwo");
        assert_eq!(parse_custom(&json!({"code":101,"data":"No text"})).unwrap(), "");
        assert!(parse_custom(&json!({"code":500,"data":"failure"})).is_err());
        assert!(parse_custom(&json!({"foo":"not OCR"})).is_err());
        assert_eq!(parse_ai(&json!({"choices":[{"message":{"content":" hello "}}]})).unwrap(), "hello");
        assert!(parse_ai(&json!({"error":{"message":"secret"}})).is_err());
        assert!(parse_ai(&json!({"choices":[{"finish_reason":"length","message":{"content":"cut"}}]})).is_err());
    }
}
