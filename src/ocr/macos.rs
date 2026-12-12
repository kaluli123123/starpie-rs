use anyhow::{anyhow, ensure, Context, Result};
use image::{ImageFormat, RgbaImage};
use objc2::{rc::autoreleasepool, AnyThread};
use objc2_foundation::{NSArray, NSData, NSDictionary, NSString};
use objc2_vision::{VNImageRequestHandler, VNRecognizeTextRequest, VNRequest, VNRequestTextRecognitionLevel};
use std::io::Cursor;

#[link(name = "Vision", kind = "framework")]
unsafe extern "C" {}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" { fn CGPreflightScreenCaptureAccess() -> bool; }

pub fn check_capture_permission() -> Result<()> {
    ensure!(unsafe { CGPreflightScreenCaptureAccess() }, "Screen Recording permission is required. Enable StarPie in System Settings > Privacy & Security > Screen Recording, then restart StarPie");
    Ok(())
}

pub fn recognize(image: &RgbaImage, language: &str) -> Result<String> {
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).context("Cannot encode the image for Vision")?;
    autoreleasepool(|_| {
        let request = VNRecognizeTextRequest::new();
        request.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
        request.setUsesLanguageCorrection(true);
        let language = language.trim();
        if !language.is_empty() && !language.eq_ignore_ascii_case("auto") {
            let supported = unsafe { request.supportedRecognitionLanguagesAndReturnError() }
                .map_err(|error| anyhow!("Cannot query supported Vision OCR languages: {}", error.localizedDescription()))?;
            let normalized = match language { "en" => "en-US", "ja" => "ja-JP", "zh-CN" => "zh-Hans", "zh-TW" => "zh-Hant", other => other };
            ensure!(supported.iter().any(|tag| tag.to_string().eq_ignore_ascii_case(normalized)), "Vision OCR language {language} is unavailable; choose a supported language or Auto");
            let languages = NSArray::from_retained_slice(&[NSString::from_str(normalized)]);
            request.setRecognitionLanguages(&languages);
        } else { request.setAutomaticallyDetectsLanguage(true); }
        let data = NSData::with_bytes(png.get_ref());
        let handler = VNImageRequestHandler::initWithData_options(VNImageRequestHandler::alloc(), &data, &NSDictionary::new());
        let base: &VNRequest = &request;
        let requests = NSArray::from_slice(&[base]);
        handler.performRequests_error(&requests).map_err(|error| anyhow!("Apple Vision text recognition failed: {}", error.localizedDescription()))?;
        let observations = request.results().context("Apple Vision returned no recognition result")?;
        let mut lines = Vec::with_capacity(observations.len());
        for observation in observations.iter() {
            if let Some(candidate) = observation.topCandidates(1).firstObject() { lines.push(candidate.string().to_string()); }
        }
        Ok(lines.join("\n"))
    })
}
