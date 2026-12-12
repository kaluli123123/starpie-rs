use super::{Context, Handler, HookPolicy, InputEvent, InputKind, KeyPress, Point, INJECTION_MARKER};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use std::ffi::{c_char, c_void};
use std::ptr;
use std::sync::{Arc, RwLock, atomic::{AtomicBool, Ordering}, mpsc::{self, Sender}};
use std::thread::{self, JoinHandle};

type Ref = *const c_void;
type Event = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint { x: f64, y: f64 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize { width: f64, height: f64 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect { origin: CGPoint, size: CGSize }

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventTapCreate(location: u32, placement: u32, options: u32, mask: u64,
        callback: extern "C" fn(Ref, u32, Event, *mut c_void) -> Event, user: *mut c_void) -> Ref;
    fn CGEventTapEnable(tap: Ref, enabled: bool);
    fn CGEventTapIsEnabled(tap: Ref) -> bool;
    fn CGEventGetLocation(event: Event) -> CGPoint;
    fn CGEventGetFlags(event: Event) -> u64;
    fn CGEventSetFlags(event: Event, flags: u64);
    fn CGEventSourceFlagsState(state: i32) -> u64;
    fn CGEventGetIntegerValueField(event: Event, field: u32) -> i64;
    fn CGEventSetIntegerValueField(event: Event, field: u32, value: i64);
    fn CGEventCreateMouseEvent(source: Ref, kind: u32, point: CGPoint, button: u32) -> Event;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Event;
    fn CGEventPost(location: u32, event: Event);
    fn CGPreflightListenEventAccess() -> bool;
    fn CGRequestListenEventAccess() -> bool;
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: Ref) -> bool;
    static kAXTrustedCheckOptionPrompt: Ref;
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
    static kCGWindowOwnerPID: Ref;
    static kCGWindowOwnerName: Ref;
    static kCGWindowName: Ref;
    static kCGWindowLayer: Ref;
    static kCGWindowBounds: Ref;
    fn CGRectMakeWithDictionaryRepresentation(dictionary: Ref, rect: *mut CGRect) -> bool;
    fn CGGetActiveDisplayList(maximum: u32, displays: *mut u32, count: *mut u32) -> i32;
    fn CGDisplayBounds(display: u32) -> CGRect;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFMachPortCreateRunLoopSource(allocator: Ref, port: Ref, order: isize) -> Ref;
    fn CFMachPortInvalidate(port: Ref);
    fn CFRunLoopGetCurrent() -> Ref;
    fn CFRunLoopAddSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRemoveSource(run_loop: Ref, source: Ref, mode: Ref);
    fn CFRunLoopRunInMode(mode: Ref, seconds: f64, return_after_source: bool) -> i32;
    static kCFRunLoopDefaultMode: Ref;
    static kCFBooleanTrue: Ref;
    fn CFArrayGetCount(array: Ref) -> isize;
    fn CFArrayGetValueAtIndex(array: Ref, index: isize) -> Ref;
    fn CFDictionaryGetValue(dictionary: Ref, key: Ref) -> Ref;
    fn CFDictionaryCreate(allocator: Ref, keys: *const Ref, values: *const Ref, count: isize, key_callbacks: Ref, value_callbacks: Ref) -> Ref;
    fn CFNumberGetValue(number: Ref, kind: isize, value: *mut c_void) -> bool;
    fn CFStringGetLength(string: Ref) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(string: Ref, buffer: *mut c_char, size: isize, encoding: u32) -> bool;
}
unsafe extern "C" { fn proc_pidpath(pid: i32, buffer: *mut c_void, size: u32) -> i32; }

pub struct Hooks {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

struct TapState { handler: Handler, tap: Ref }

impl Hooks {
    pub fn start(policy: Arc<RwLock<HookPolicy>>, sender: Sender<InputEvent>) -> Result<Self> {
        ensure!(unsafe { AXIsProcessTrusted() && CGPreflightListenEventAccess() && CGPreflightPostEventAccess() },
            "Accessibility and Input Monitoring permissions are required; grant access in System Settings, then restart StarPie");
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new().name("starpie-input".into()).spawn(move || unsafe {
            let mut state = Box::new(TapState { handler: Handler::new(policy, sender), tap: ptr::null() });
            let mask = [1u32, 2, 3, 4, 5, 6, 7, 10, 11, 12, 22, 25, 26, 27].iter().fold(0, |mask, kind| mask | (1u64 << kind));
            let tap = CGEventTapCreate(0, 0, 0, mask, callback, (&mut *state as *mut TapState).cast());
            if tap.is_null() {
                let _ = ready_tx.send(Err(anyhow!("CoreGraphics rejected the input event tap; check Accessibility and Input Monitoring permissions")));
                return;
            }
            state.tap = tap;
            let source = CFMachPortCreateRunLoopSource(ptr::null(), tap, 0);
            if source.is_null() {
                CFMachPortInvalidate(tap); CFRelease(tap);
                let _ = ready_tx.send(Err(anyhow!("Cannot create the native input run-loop source")));
                return;
            }
            let run_loop = CFRunLoopGetCurrent();
            CFRunLoopAddSource(run_loop, source, kCFRunLoopDefaultMode);
            CGEventTapEnable(tap, true);
            if !CGEventTapIsEnabled(tap) {
                CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
                CFMachPortInvalidate(tap); CFRelease(source); CFRelease(tap);
                let _ = ready_tx.send(Err(anyhow!("The input tap is disabled; grant Accessibility permission")));
                return;
            }
            let _ = ready_tx.send(Ok(()));
            while !stopped.load(Ordering::Acquire) {
                CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, true);
            }
            CGEventTapEnable(tap, false);
            CFRunLoopRemoveSource(run_loop, source, kCFRunLoopDefaultMode);
            CFMachPortInvalidate(tap); CFRelease(source); CFRelease(tap);
            drop(state);
        }).context("Cannot start the native input thread")?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { stop, thread: Some(thread) }),
            result => {
                stop.store(true, Ordering::Release);
                let _ = thread.join();
                match result { Ok(Err(error)) => Err(error), _ => bail!("Native input thread stopped before initialization") }
            }
        }
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            if thread.join().is_err() { eprintln!("Native input thread panicked during shutdown"); }
        }
    }
}

extern "C" fn callback(_: Ref, kind: u32, event: Event, user: *mut c_void) -> Event {
    // Never unwind across an operating-system callback, and fail open on internal errors.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        let state = &mut *user.cast::<TapState>();
        if kind == u32::MAX || kind == u32::MAX - 1 {
            state.handler.restore_pending();
            CGEventTapEnable(state.tap, true);
            eprintln!("CoreGraphics disabled the input tap; it has been re-enabled");
            return false;
        }
        if event.is_null() || CGEventGetIntegerValueField(event, 42) as u64 == INJECTION_MARKER
            || CGEventGetIntegerValueField(event, 41) == libc::getpid() as i64 { return false; }
        let flags = CGEventGetFlags(event);
        let modifiers = [flags & (1 << 18) != 0, flags & (1 << 17) != 0, flags & (1 << 19) != 0, flags & (1 << 20) != 0];
        let position = CGEventGetLocation(event);
        let input = match kind {
            1 => InputKind::Down("LeftButton".into()), 2 => InputKind::Up("LeftButton".into()),
            3 => InputKind::Down("RightButton".into()), 4 => InputKind::Up("RightButton".into()),
            5 | 6 | 7 | 27 => InputKind::Move,
            25 | 26 => {
                let name = match CGEventGetIntegerValueField(event, 3) {
                    2 => "MiddleButton", 3 => "XButton1", 4 => "XButton2", _ => return false,
                }.into();
                if kind == 25 { InputKind::Down(name) } else { InputKind::Up(name) }
            }
            10 | 11 => {
                let key = key_name(CGEventGetIntegerValueField(event, 9) as u16);
                if kind == 10 { InputKind::KeyDown(key) } else { InputKind::KeyUp(key) }
            }
            12 => {
                let code = CGEventGetIntegerValueField(event, 9) as u16;
                let key = key_name(code);
                // Device-specific bits distinguish releasing one of two held modifier keys.
                let mask = match code { 59 => 1, 62 => 1 << 13, 56 => 1 << 1, 60 => 1 << 2,
                    58 => 1 << 5, 61 => 1 << 6, 55 => 1 << 3, 54 => 1 << 4, _ => return false };
                if flags & mask != 0 { InputKind::KeyDown(key) } else { InputKind::KeyUp(key) }
            }
            22 => InputKind::Wheel(CGEventGetIntegerValueField(event, 11).clamp(i32::MIN as i64, i32::MAX as i64) as i32),
            _ => return false,
        };
        let physical_key = if matches!(kind, 10..=12) { CGEventGetIntegerValueField(event, 9) as u32 } else { 0 };
        state.handler.event(InputEvent { kind: input, position: Point { x: position.x, y: position.y },
            modifiers, physical_key, injected: false, captured: false, activation: None }, physical_key)
    }));
    match result {
        Ok(true) => ptr::null_mut(),
        Ok(false) => event,
        Err(_) => { eprintln!("Native event callback panicked; passing input through"); event }
    }
}

fn key_name(code: u16) -> String {
    key_label(code).map(str::to_owned).unwrap_or_else(|| format!("KEY{code}"))
}

fn key_label(code: u16) -> Option<&'static str> {
    Some(match code {
        0 => "A", 1 => "S", 2 => "D", 3 => "F", 4 => "H", 5 => "G", 6 => "Z", 7 => "X", 8 => "C", 9 => "V", 11 => "B",
        12 => "Q", 13 => "W", 14 => "E", 15 => "R", 16 => "Y", 17 => "T", 18 => "1", 19 => "2", 20 => "3", 21 => "4",
        22 => "6", 23 => "5", 24 => "=", 25 => "9", 26 => "7", 27 => "-", 28 => "8", 29 => "0", 30 => "]", 31 => "O",
        32 => "U", 33 => "[", 34 => "I", 35 => "P", 36 => "Enter", 37 => "L", 38 => "J", 39 => "'", 40 => "K", 41 => ";",
        42 => "\\", 43 => ",", 44 => "/", 45 => "N", 46 => "M", 47 => ".", 48 => "Tab", 49 => "Space", 50 => "`",
        51 => "Backspace", 53 => "Escape", 54 | 55 => "Meta", 56 | 60 => "Shift", 58 | 61 => "Alt", 59 | 62 => "Ctrl",
        65 => "Decimal", 67 => "Multiply", 69 => "Add", 71 => "Clear", 75 => "Divide", 76 => "Enter", 78 => "Subtract",
        81 => "=", 82 => "0", 83 => "1", 84 => "2", 85 => "3", 86 => "4", 87 => "5", 88 => "6", 89 => "7", 91 => "8", 92 => "9",
        64 => "F17", 79 => "F18", 80 => "F19", 90 => "F20", 96 => "F5", 97 => "F6", 98 => "F7", 99 => "F3", 100 => "F8",
        101 => "F9", 103 => "F11", 105 => "F13", 106 => "F16", 107 => "F14", 109 => "F10", 111 => "F12", 113 => "F15",
        114 => "Insert", 115 => "Home", 116 => "PageUp", 117 => "Delete", 118 => "F4", 119 => "End", 120 => "F2",
        121 => "PageDown", 122 => "F1", 123 => "Left", 124 => "Right", 125 => "Down", 126 => "Up",
        _ => return None,
    })
}

#[cfg(test)]
fn key_code(name: &str) -> Result<u16> {
    (0..=126).find(|code| key_label(*code) == Some(name))
        .or_else(|| name.strip_prefix("KEY").and_then(|code| code.parse::<u16>().ok()))
        .ok_or_else(|| anyhow!("Cannot replay unknown key: {name}"))
}

unsafe fn post(event: Event) -> Result<()> {
    ensure!(!event.is_null(), "CoreGraphics could not allocate an input event");
    unsafe { CGEventSetIntegerValueField(event, 42, INJECTION_MARKER as i64); CGEventPost(0, event); CFRelease(event); }
    Ok(())
}

unsafe fn post_pair(first: Event, second: Event) -> Result<()> {
    if first.is_null() || second.is_null() {
        unsafe {
            if !first.is_null() { CFRelease(first); }
            if !second.is_null() { CFRelease(second); }
        }
        bail!("CoreGraphics could not allocate the complete input pair");
    }
    unsafe { post(first)?; post(second) }
}

fn mouse_parameters(button: &str) -> Result<(u32, u32, u32)> {
    match button {
        "LeftButton" => Ok((0, 1, 2)), "RightButton" => Ok((1, 3, 4)), "MiddleButton" => Ok((2, 25, 26)),
        "XButton1" => Ok((3, 25, 26)), "XButton2" => Ok((4, 25, 26)), _ => bail!("Unknown mouse button: {button}"),
    }
}

pub fn replay_click(button: &str, point: Point) -> Result<()> {
    ensure!(unsafe { CGPreflightPostEventAccess() }, "Accessibility permission is required to replay input");
    let (number, down, up) = mouse_parameters(button)?;
    let point = CGPoint { x: point.x, y: point.y };
    unsafe { post_pair(CGEventCreateMouseEvent(ptr::null(), down, point, number),
        CGEventCreateMouseEvent(ptr::null(), up, point, number)) }
}
pub(super) fn restore_mouse(name: &str, point: Point) -> Result<()> {
    ensure!(unsafe { CGPreflightPostEventAccess() }, "Accessibility permission is required to replay input");
    let (number, down, _) = mouse_parameters(name)?;
    if !unsafe { CGEventSourceButtonState(1, number) } { return replay_click(name, point); }
    unsafe { post(CGEventCreateMouseEvent(ptr::null(), down, CGPoint { x: point.x, y: point.y }, number)) }
}
pub(super) fn replay_key(key: &KeyPress) -> Result<()> { send_key(key, true) }

fn send_key(key: &KeyPress, release_key: bool) -> Result<()> {
    ensure!(unsafe { CGPreflightPostEventAccess() }, "Accessibility permission is required to replay input");
    ensure!(key.physical_key <= u16::MAX as u32, "Invalid physical key code");
    let base_flags = unsafe { CGEventSourceFlagsState(1) };
    let current = [18, 17, 19, 20].map(|bit| base_flags & (1 << bit) != 0);
    let mut flags = base_flags;
    super::replay_key_with(key, current, [59, 56, 58, 55], release_key, |code, down| unsafe {
        let mask = match code { 59 | 62 => 1 << 18, 56 | 60 => 1 << 17,
            58 | 61 => 1 << 19, 54 | 55 => 1 << 20, _ => 0 };
        if down { flags |= mask; } else { flags = (flags & !mask) | (base_flags & mask); }
        let event = CGEventCreateKeyboardEvent(ptr::null(), code as u16, down);
        ensure!(!event.is_null(), "CoreGraphics could not allocate a keyboard event");
        CGEventSetFlags(event, flags);
        post(event)
    })
}

pub(super) fn restore_key(key: &KeyPress) -> Result<()> {
    ensure!(key.physical_key <= u16::MAX as u32, "Invalid physical key code");
    send_key(key, !unsafe { CGEventSourceKeyState(1, key.physical_key as u16) })
}

unsafe fn number(dictionary: Ref, key: Ref) -> Option<i32> {
    let value = unsafe { CFDictionaryGetValue(dictionary, key) };
    if value.is_null() { return None; }
    let mut output = 0i32;
    unsafe { CFNumberGetValue(value, 3, (&mut output as *mut i32).cast()) }.then_some(output)
}
unsafe fn string(dictionary: Ref, key: Ref) -> String {
    unsafe { cf_text(CFDictionaryGetValue(dictionary, key)) }
}
unsafe fn cf_text(value: Ref) -> String {
    if value.is_null() { return String::new(); }
    let size = unsafe { CFStringGetMaximumSizeForEncoding(CFStringGetLength(value), 0x08000100) } + 1;
    if size <= 0 { return String::new(); }
    let mut buffer = vec![0u8; size as usize];
    if unsafe { CFStringGetCString(value, buffer.as_mut_ptr().cast(), size, 0x08000100) } {
        let length = buffer.iter().position(|byte| *byte == 0).unwrap_or(buffer.len());
        String::from_utf8_lossy(&buffer[..length]).into_owned()
    } else { String::new() }
}

pub fn context() -> Result<Context> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
        let application = workspace.frontmostApplication().context("No foreground application is available")?;
        let pid = application.processIdentifier();
        let mut path = [0u8; 4096];
        let path_length = proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32);
        let process = if path_length > 0 {
            let end = path.iter().position(|byte| *byte == 0).unwrap_or(path.len());
            std::path::Path::new(std::str::from_utf8(&path[..end]).context("Foreground process path is not UTF-8")?)
                .file_name().unwrap_or_default().to_string_lossy().into_owned()
        } else { String::new() };
        let windows = CGWindowListCopyWindowInfo(1 | 16, 0);
        ensure!(!windows.is_null(), "Cannot inspect foreground windows");
        let mut result = Context { process, title: String::new(), fullscreen: false };
        for index in 0..CFArrayGetCount(windows) {
            let window = CFArrayGetValueAtIndex(windows, index);
            if number(window, kCGWindowOwnerPID) != Some(pid) || number(window, kCGWindowLayer) != Some(0) { continue; }
            if result.process.is_empty() { result.process = string(window, kCGWindowOwnerName); }
            result.title = string(window, kCGWindowName);
            let bounds = CFDictionaryGetValue(window, kCGWindowBounds);
            let mut rect = CGRect::default();
            if !bounds.is_null() && CGRectMakeWithDictionaryRepresentation(bounds, &mut rect) {
                let mut count = 0;
                if CGGetActiveDisplayList(0, ptr::null_mut(), &mut count) == 0 && count > 0 {
                    let mut displays = vec![0; count as usize];
                    if CGGetActiveDisplayList(count, displays.as_mut_ptr(), &mut count) == 0 {
                        result.fullscreen = displays[..count as usize].iter().any(|display| {
                            let screen = CGDisplayBounds(*display);
                            (rect.origin.x - screen.origin.x).abs() <= 1.0 && (rect.origin.y - screen.origin.y).abs() <= 1.0
                                && (rect.size.width - screen.size.width).abs() <= 1.0 && (rect.size.height - screen.size.height).abs() <= 1.0
                        });
                    }
                }
            }
            break;
        }
        CFRelease(windows);
        ensure!(!result.process.is_empty(), "Cannot identify the foreground application");
        Ok(result)
    })
}

pub fn permission_status() -> String {
    unsafe {
        format!("Accessibility: {}; Input Monitoring: {}; Input Injection: {}",
            if AXIsProcessTrusted() { "granted" } else { "required" },
            if CGPreflightListenEventAccess() { "granted" } else { "required" },
            if CGPreflightPostEventAccess() { "granted" } else { "required" })
    }
}

pub fn request_permissions() -> Result<()> {
    unsafe {
        let key = kAXTrustedCheckOptionPrompt;
        let value = kCFBooleanTrue;
        let options = CFDictionaryCreate(ptr::null(), &key, &value, 1, ptr::null(), ptr::null());
        ensure!(!options.is_null(), "Cannot create the Accessibility permission request");
        let accessibility = AXIsProcessTrustedWithOptions(options);
        CFRelease(options);
        let listen = CGRequestListenEventAccess();
        let post = CGRequestPostEventAccess();
        ensure!(accessibility && listen && post,
            "Permission is not granted yet. Enable StarPie in System Settings > Privacy & Security > Accessibility and Input Monitoring, then restart StarPie");
    }
    Ok(())
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    let home = std::env::var_os("HOME").context("HOME is unavailable")?;
    let directory = std::path::PathBuf::from(home).join("Library/LaunchAgents");
    let path = directory.join("com.starpie.rust.plist");
    if !enabled {
        match std::fs::remove_file(&path) {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).context("Cannot remove the StarPie launch agent"),
        }
    }
    std::fs::create_dir_all(&directory).context("Cannot create the launch-agent directory")?;
    let executable = std::env::current_exe().context("Cannot locate the StarPie executable")?;
    let executable = executable.to_str().context("Executable path is not UTF-8")?;
    let escaped = executable.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;");
    let plist = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>com.starpie.rust</string><key>ProgramArguments</key><array><string>{escaped}</string><string>--autostart</string></array><key>RunAtLoad</key><true/><key>ProcessType</key><string>Interactive</string></dict></plist>\n");
    use std::io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(&directory).context("Cannot create launch-agent file")?;
    temporary.write_all(plist.as_bytes())?;
    temporary.as_file().sync_all()?;
    temporary.persist(&path).map_err(|error| error.error).context("Cannot install the StarPie launch agent")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mac_key_mapping_uses_shared_names() {
        assert_eq!(key_name(55), "Meta");
        assert_eq!(key_name(59), "Ctrl");
        assert_eq!(key_code("A").unwrap(), 0);
        assert!(key_code("unknown").is_err());
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: Ref) -> usize;
    fn CGImageGetHeight(image: Ref) -> usize;
    fn CGColorSpaceCreateDeviceRGB() -> Ref;
    fn CGBitmapContextCreate(data: *mut c_void, width: usize, height: usize, bits: usize,
        stride: usize, color_space: Ref, bitmap_info: u32) -> Ref;
    fn CGContextDrawImage(context: Ref, rect: CGRect, image: Ref);
}

pub fn application_icon(path: &str) -> Result<(u32, u32, Vec<u8>)> {
    objc2::rc::autoreleasepool(|_| unsafe {
        let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
        let path = objc2_foundation::NSString::from_str(path);
        let icon = workspace.iconForFile(&path);
        let cg_image = icon.CGImageForProposedRect_context_hints(ptr::null_mut(), None, None)
            .context("macOS could not rasterize this application icon")?;
        let image = (&*cg_image as *const objc2_core_graphics::CGImage).cast::<c_void>();
        let width = CGImageGetWidth(image);
        let height = CGImageGetHeight(image);
        ensure!(width > 0 && height > 0 && width <= 4096 && height <= 4096, "Invalid native icon dimensions: {width}x{height}");
        let mut pixels = vec![0u8; width * height * 4];
        let space = CGColorSpaceCreateDeviceRGB();
        ensure!(!space.is_null(), "Cannot create the icon RGB color space");
        let bitmap = CGBitmapContextCreate(pixels.as_mut_ptr().cast(), width, height, 8, width * 4, space, 0x4001);
        CFRelease(space);
        ensure!(!bitmap.is_null(), "Cannot create the native icon bitmap");
        CGContextDrawImage(bitmap, CGRect { origin: CGPoint::default(),
            size: CGSize { width: width as f64, height: height as f64 } }, image);
        CFRelease(bitmap);
        super::unpremultiply_rgba(&mut pixels);
        Ok((width as u32, height as u32, pixels))
    })
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreateWithBytesNoCopy(allocator: Ref, bytes: *const u8, length: isize, deallocator: Ref) -> Ref;
    fn CFPropertyListCreateWithData(allocator: Ref, data: Ref, options: usize, format: *mut isize, error: *mut Ref) -> Ref;
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(value: Ref) -> bool;
    fn CFStringCreateWithCString(allocator: Ref, text: *const c_char, encoding: u32) -> Ref;
    static kCFAllocatorNull: Ref;
}

pub fn autostart_enabled() -> Result<bool> {
    let home = std::env::var_os("HOME").context("HOME is unavailable")?;
    let path = std::path::PathBuf::from(home).join("Library/LaunchAgents/com.starpie.rust.plist");
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error).context("Cannot read the StarPie launch agent"),
    };
    unsafe {
        let data = CFDataCreateWithBytesNoCopy(ptr::null(), bytes.as_ptr(), bytes.len() as isize, kCFAllocatorNull);
        ensure!(!data.is_null(), "Cannot inspect the StarPie launch agent");
        let plist = CFPropertyListCreateWithData(ptr::null(), data, 0, ptr::null_mut(), ptr::null_mut());
        CFRelease(data);
        ensure!(!plist.is_null(), "The StarPie launch agent is not a valid property list");
        let result = (|| -> Result<bool> {
            ensure!(CFGetTypeID(plist) == CFDictionaryGetTypeID(), "The launch agent must be a property-list dictionary");
            let property = |name: &'static std::ffi::CStr| -> Result<Ref> {
                let key = CFStringCreateWithCString(ptr::null(), name.as_ptr(), 0x08000100);
                ensure!(!key.is_null(), "Cannot inspect launch-agent properties");
                let value = CFDictionaryGetValue(plist, key);
                CFRelease(key);
                Ok(value)
            };
            let boolean = |value: Ref| -> Result<bool> {
                if value.is_null() { return Ok(false); }
                ensure!(CFGetTypeID(value) == CFBooleanGetTypeID(), "Invalid launch-agent boolean property");
                Ok(CFBooleanGetValue(value))
            };
            if boolean(property(c"Disabled")?)? || !boolean(property(c"RunAtLoad")?)? { return Ok(false); }
            let label = property(c"Label")?;
            ensure!(!label.is_null() && CFGetTypeID(label) == CFStringGetTypeID()
                && cf_text(label) == "com.starpie.rust", "The launch-agent label does not identify StarPie");
            let arguments = property(c"ProgramArguments")?;
            ensure!(!arguments.is_null() && CFGetTypeID(arguments) == CFArrayGetTypeID() && CFArrayGetCount(arguments) > 0,
                "The launch agent has no executable argument");
            let executable = CFArrayGetValueAtIndex(arguments, 0);
            ensure!(CFGetTypeID(executable) == CFStringGetTypeID(), "The launch-agent executable path must be a string");
            Ok(std::path::PathBuf::from(cf_text(executable)) == std::env::current_exe()?)
        })();
        CFRelease(plist);
        result
    }
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn CGEventSourceKeyState(state: i32, key: u16) -> bool;
    fn CGEventSourceButtonState(state: i32, button: u32) -> bool;
}
