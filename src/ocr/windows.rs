use anyhow::{anyhow, ensure, Context, Result};
use image::RgbaImage;
use windows::{core::HSTRING, Globalization::Language, Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap}, Media::Ocr::OcrEngine, Storage::Streams::DataWriter, Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED}};

pub fn recognize(image: &RgbaImage, language: &str) -> Result<String> {
    // OCR activation must use an MTA even when the caller is an STA GUI thread.
    std::thread::scope(|scope| scope.spawn(|| recognize_mta(image, language)).join().map_err(|_| anyhow!("Windows OCR worker panicked"))?)
}

fn recognize_mta(image: &RgbaImage, language: &str) -> Result<String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.context("Cannot initialize Windows Runtime for offline OCR")?;
    struct Apartment;
    impl Drop for Apartment { fn drop(&mut self) { unsafe { RoUninitialize(); } } }
    let _apartment = Apartment;
    let language = language.trim();
    let engine = if language.is_empty() || language.eq_ignore_ascii_case("auto") {
        OcrEngine::TryCreateFromUserProfileLanguages().context("No OCR language is installed for your Windows profile; install an OCR language in Settings > Time & language > Language & region")?
    } else {
        let selected = Language::CreateLanguage(&HSTRING::from(language)).context("Invalid Windows OCR language tag")?;
        ensure!(OcrEngine::IsLanguageSupported(&selected)?, "Windows OCR language {language} is not installed; add its Optical character recognition optional feature in Windows Settings");
        OcrEngine::TryCreateFromLanguage(&selected).context("Cannot initialize the selected Windows OCR language")?
    };
    let max = OcrEngine::MaxImageDimension().context("Cannot read Windows OCR image limits")?;
    ensure!(image.width() <= max && image.height() <= max, "Windows offline OCR supports images up to {max} pixels per side; select a smaller region");
    let mut bgra = image.as_raw().clone();
    for pixel in bgra.chunks_exact_mut(4) { pixel.swap(0, 2); }
    let writer = DataWriter::new().context("Cannot initialize Windows OCR image buffer")?;
    writer.WriteBytes(&bgra)?;
    let buffer = writer.DetachBuffer()?;
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8, image.width() as i32, image.height() as i32, BitmapAlphaMode::Ignore).context("Cannot prepare the Windows OCR bitmap")?;
    let result = engine.RecognizeAsync(&bitmap)?.join().context("Windows offline text recognition failed")?;
    let lines = result.Lines()?;
    let mut output = Vec::new();
    for index in 0..lines.Size()? { output.push(lines.GetAt(index)?.Text()?.to_string_lossy()); }
    Ok(output.join("\n"))
}
