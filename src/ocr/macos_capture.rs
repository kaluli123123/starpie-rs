use super::Region;
use anyhow::{anyhow, ensure, Context, Result};
use block2::RcBlock;
use image::RgbaImage;
use objc2::{msg_send, rc::{autoreleasepool, Allocated, Retained}, runtime::{AnyClass, AnyObject}};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImage};
use objc2_foundation::NSArray;
use std::{ffi::c_void, sync::mpsc, time::Duration};

#[link(name = "ScreenCaptureKit", kind = "framework")]
unsafe extern "C" {}

/// SCScreenshotManager replaces CGWindowListCreateImage on macOS 14 and later.
pub fn capture(display_id: u32, region: Region) -> Result<RgbaImage> {
    let manager = AnyClass::get(c"SCScreenshotManager").context("Native screen capture requires macOS 14 or later")?;
    let content_class = AnyClass::get(c"SCShareableContent").context("ScreenCaptureKit is unavailable")?;
    let (sender, receiver) = mpsc::sync_channel(1);
    let completion = RcBlock::new(move |content: *mut AnyObject, error: *mut AnyObject| {
        let result = autoreleasepool(|_| unsafe {
            ensure!(error.is_null() && !content.is_null(), "ScreenCaptureKit cannot enumerate content; grant Screen Recording permission and restart StarPie");
            let displays: Retained<NSArray<AnyObject>> = msg_send![content, displays];
            let display = displays.iter().find(|display| { let id: u32 = msg_send![&**display, displayID]; id == display_id }).context("Selected display was disconnected")?;
            let filter_class = AnyClass::get(c"SCContentFilter").context("SCContentFilter is unavailable")?;
            let allocated: Allocated<AnyObject> = msg_send![filter_class, alloc];
            let excluded = NSArray::<AnyObject>::new();
            let filter: Option<Retained<AnyObject>> = msg_send![allocated, initWithDisplay: &*display, excludingWindows: &*excluded];
            let filter = filter.context("Cannot initialize the native display capture filter")?;
            let config_class = AnyClass::get(c"SCStreamConfiguration").context("SCStreamConfiguration is unavailable")?;
            let configuration: Retained<AnyObject> = msg_send![config_class, new];
            let _: () = msg_send![&*configuration, setWidth: region.width as usize];
            let _: () = msg_send![&*configuration, setHeight: region.height as usize];
            let _: () = msg_send![&*configuration, setShowsCursor: false];
            let _: () = msg_send![&*configuration, setSourceRect: CGRect { origin: CGPoint { x: region.x as f64, y: region.y as f64 }, size: CGSize { width: region.width as f64, height: region.height as f64 } }];
            let result_sender = sender.clone();
            let image_completion = RcBlock::new(move |image: *const c_void, error: *mut AnyObject| {
                let result = if !error.is_null() || image.is_null() { Err(anyhow!("ScreenCaptureKit capture failed; verify Screen Recording permission and that the display is unlocked")) }
                    else { rgba(image) };
                let _ = result_sender.send(result);
            });
            let _: () = msg_send![manager, captureImageWithFilter: &*filter, configuration: &*configuration, completionHandler: &*image_completion];
            Ok(())
        });
        if let Err(error) = result { let _ = sender.send(Err(error)); }
    });
    unsafe { let _: () = msg_send![content_class, getShareableContentExcludingDesktopWindows: true, onScreenWindowsOnly: true, completionHandler: &*completion]; }
    receiver.recv_timeout(Duration::from_secs(30)).context("Native screen capture timed out; close any pending screen-sharing permission dialog and retry")?
}

fn rgba(image: *const c_void) -> Result<RgbaImage> {
    let image = unsafe { &*image.cast::<CGImage>() };
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    ensure!(width > 0 && height > 0 && width.saturating_mul(height) <= 64_000_000, "Native capture returned invalid image dimensions");
    let mut pixels = vec![0; width * height * 4];
    let space = CGColorSpace::new_device_rgb().context("Cannot initialize the screen image color space")?;
    // Big-endian RGBA with premultiplied alpha gives image::RgbaImage a stable byte layout.
    let context = unsafe { CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width * 4, Some(&space), 0x4000 | 1) };
    drop(space);
    let context = context.context("Cannot allocate the screen image conversion context")?;
    CGContext::draw_image(Some(&context), CGRect { origin: CGPoint { x: 0., y: 0. }, size: CGSize { width: width as f64, height: height as f64 } }, Some(image));
    drop(context);
    // Screenshots are opaque, but unpremultiply any transparent pixels returned by the compositor.
    for pixel in pixels.chunks_exact_mut(4) {
        if pixel[3] > 0 && pixel[3] < 255 {
            for channel in 0..3 { pixel[channel] = (u32::from(pixel[channel]) * 255 / u32::from(pixel[3])).min(255) as u8; }
        }
    }
    RgbaImage::from_raw(width as u32, height as u32, pixels).context("Cannot create the captured screen image")
}
