use super::{Context, Handler, HookPolicy, InputEvent, InputKind, KeyPress, Point, INJECTION_MARKER, virtual_key_name};
use anyhow::{Context as _, Result, anyhow, bail, ensure};
use std::cell::Cell;
use std::ffi::c_void;
use std::ptr;
use std::sync::{Arc, RwLock, atomic::{AtomicBool, Ordering}, mpsc::{self, Sender}};
use std::thread::{self, JoinHandle};

type Handle = *mut c_void;
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct WinPoint { x: i32, y: i32 }
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)]
struct Message { hwnd: Handle, message: u32, wparam: usize, lparam: isize, time: u32, point: WinPoint, private: u32 }
#[repr(C)]
struct MouseHook { point: WinPoint, data: u32, flags: u32, time: u32, extra: usize }
#[repr(C)]
struct KeyboardHook { vk: u32, scan: u32, flags: u32, time: u32, extra: usize }
#[repr(C)]
struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }
#[repr(C)]
#[derive(Clone, Copy)]
struct MouseInput { dx: i32, dy: i32, data: u32, flags: u32, time: u32, extra: usize }
#[repr(C)]
#[derive(Clone, Copy)]
struct KeyboardInput { vk: u16, scan: u16, flags: u32, time: u32, extra: usize }
#[repr(C)]
#[derive(Clone, Copy)]
union InputData { mouse: MouseInput, keyboard: KeyboardInput }
#[repr(C)]
#[derive(Clone, Copy)]
struct Input { kind: u32, data: InputData }

#[link(name = "user32")]
unsafe extern "system" {
    fn SetWindowsHookExW(kind: i32, callback: extern "system" fn(i32, usize, isize) -> isize, module: Handle, thread: u32) -> Handle;
    fn UnhookWindowsHookEx(hook: Handle) -> i32;
    fn CallNextHookEx(hook: Handle, code: i32, wparam: usize, lparam: isize) -> isize;
    fn PeekMessageW(message: *mut Message, window: Handle, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(message: *const Message) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
    fn MsgWaitForMultipleObjects(count: u32, handles: *const Handle, all: i32, timeout: u32, wake_mask: u32) -> u32;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn GetCursorPos(point: *mut WinPoint) -> i32;
    fn SendInput(count: u32, input: *const Input, size: i32) -> u32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn GetForegroundWindow() -> Handle;
    fn GetDesktopWindow() -> Handle;
    fn GetShellWindow() -> Handle;
    fn GetWindowThreadProcessId(window: Handle, process: *mut u32) -> u32;
    fn GetWindowTextLengthW(window: Handle) -> i32;
    fn GetWindowTextW(window: Handle, text: *mut u16, capacity: i32) -> i32;
    fn GetWindowRect(window: Handle, rect: *mut Rect) -> i32;
    fn MonitorFromWindow(window: Handle, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn QueryFullProcessImageNameW(process: Handle, flags: u32, path: *mut u16, length: *mut u32) -> i32;
    fn CloseHandle(handle: Handle) -> i32;
}
#[link(name = "dwmapi")]
unsafe extern "system" { fn DwmGetWindowAttribute(window: Handle, attribute: u32, value: *mut c_void, size: u32) -> i32; }
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegCreateKeyExW(key: Handle, subkey: *const u16, reserved: u32, class: *const u16, options: u32, access: u32,
        attributes: *const c_void, result: *mut Handle, disposition: *mut u32) -> i32;
    fn RegOpenKeyExW(key: Handle, subkey: *const u16, options: u32, access: u32, result: *mut Handle) -> i32;
    fn RegSetValueExW(key: Handle, name: *const u16, reserved: u32, kind: u32, bytes: *const u8, count: u32) -> i32;
    fn RegDeleteValueW(key: Handle, name: *const u16) -> i32;
    fn RegCloseKey(key: Handle) -> i32;
}

thread_local! { static HANDLER: Cell<*mut Handler> = const { Cell::new(ptr::null_mut()) }; }

pub struct Hooks { stop: Arc<AtomicBool>, thread: Option<JoinHandle<()>> }

impl Hooks {
    pub fn start(policy: Arc<RwLock<HookPolicy>>, sender: Sender<InputEvent>) -> Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let thread = thread::Builder::new().name("starpie-input".into()).spawn(move || unsafe {
            let mut handler = Box::new(Handler::new(policy, sender));
            HANDLER.with(|slot| slot.set(&mut *handler));
            let module = GetModuleHandleW(ptr::null());
            let mouse = SetWindowsHookExW(14, mouse_callback, module, 0);
            if mouse.is_null() {
                HANDLER.with(|slot| slot.set(ptr::null_mut()));
                let _ = ready_tx.send(Err(anyhow!("Cannot install the Win32 mouse hook: {}", std::io::Error::last_os_error())));
                return;
            }
            let keyboard = SetWindowsHookExW(13, keyboard_callback, module, 0);
            if keyboard.is_null() {
                let error = std::io::Error::last_os_error();
                UnhookWindowsHookEx(mouse);
                HANDLER.with(|slot| slot.set(ptr::null_mut()));
                let _ = ready_tx.send(Err(anyhow!("Cannot install the Win32 keyboard hook: {error}")));
                return;
            }
            let mut message: Message = std::mem::zeroed();
            PeekMessageW(&mut message, ptr::null_mut(), 0, 0, 0);
            let _ = ready_tx.send(Ok(()));
            'pump: while !stopped.load(Ordering::Acquire) {
                while PeekMessageW(&mut message, ptr::null_mut(), 0, 0, 1) != 0 {
                    if message.message == 0x12 || stopped.load(Ordering::Acquire) { break 'pump; }
                    TranslateMessage(&message); DispatchMessageW(&message);
                }
                if MsgWaitForMultipleObjects(0, ptr::null(), 0, 50, 0x04ff) == u32::MAX {
                    eprintln!("Native input message wait failed: {}", std::io::Error::last_os_error());
                    break;
                }
            }
            if UnhookWindowsHookEx(mouse) == 0 { eprintln!("Cannot release mouse hook: {}", std::io::Error::last_os_error()); }
            if UnhookWindowsHookEx(keyboard) == 0 { eprintln!("Cannot release keyboard hook: {}", std::io::Error::last_os_error()); }
            HANDLER.with(|slot| slot.set(ptr::null_mut()));
            drop(handler);
        }).context("Cannot start the native input thread")?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { stop, thread: Some(thread) }),
            result => {
                stop.store(true, Ordering::Release); let _ = thread.join();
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

fn modifiers() -> [bool; 4] {
    unsafe { [GetAsyncKeyState(0x11) < 0, GetAsyncKeyState(0x10) < 0, GetAsyncKeyState(0x12) < 0,
        GetAsyncKeyState(0x5b) < 0 || GetAsyncKeyState(0x5c) < 0] }
}

// egui's Windows command modifier aliases Control, not the Windows logo key.
pub(super) fn recording_system_modifier() -> bool { modifiers()[3] }

fn dispatch(kind: InputKind, position: Point, modifiers: [bool; 4], physical_key: u32) -> bool {
    HANDLER.with(|slot| {
        let handler = slot.get();
        if handler.is_null() { return false; }
        unsafe { (*handler).event(InputEvent { kind, position, modifiers, physical_key, injected: false, captured: false, activation: None }, physical_key) }
    })
}

extern "system" fn mouse_callback(code: i32, wparam: usize, lparam: isize) -> isize {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if code < 0 { return false; }
        let event = &*(lparam as *const MouseHook);
        if event.flags & 3 != 0 || event.extra as u64 == INJECTION_MARKER { return false; }
        let kind = match wparam {
            0x200 => InputKind::Move,
            0x201 => InputKind::Down("LeftButton".into()), 0x202 => InputKind::Up("LeftButton".into()),
            0x204 => InputKind::Down("RightButton".into()), 0x205 => InputKind::Up("RightButton".into()),
            0x207 => InputKind::Down("MiddleButton".into()), 0x208 => InputKind::Up("MiddleButton".into()),
            0x20b | 0x20c => {
                let name = if event.data >> 16 == 2 { "XButton2" } else { "XButton1" }.into();
                if wparam == 0x20b { InputKind::Down(name) } else { InputKind::Up(name) }
            }
            0x20a => InputKind::Wheel((event.data >> 16) as i16 as i32),
            _ => return false,
        };
        dispatch(kind, Point { x: event.point.x as f64, y: event.point.y as f64 }, modifiers(), 0)
    }));
    match result {
        Ok(true) => 1,
        other => {
            if other.is_err() { eprintln!("Native mouse callback panicked; passing input through"); }
            unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
        }
    }
}

extern "system" fn keyboard_callback(code: i32, wparam: usize, lparam: isize) -> isize {
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
        if code < 0 { return false; }
        let event = &*(lparam as *const KeyboardHook);
        if event.flags & 0x12 != 0 || event.extra as u64 == INJECTION_MARKER { return false; }
        let down = match wparam { 0x100 | 0x104 => true, 0x101 | 0x105 => false, _ => return false };
        let key = virtual_key_name(event.vk);
        let mut mods = modifiers();
        // Low-level hooks run before GetAsyncKeyState reflects this transition.
        let modifier = match event.vk { 16 | 160 | 161 => Some(1), 17 | 162 | 163 => Some(0),
            18 | 164 | 165 => Some(2), 91 | 92 => Some(3), _ => None };
        if let Some(index) = modifier {
            let other = match event.vk { 160 => 161, 161 => 160, 162 => 163, 163 => 162,
                164 => 165, 165 => 164, 91 => 92, 92 => 91, _ => 0 };
            mods[index] = down || (other != 0 && GetAsyncKeyState(other) < 0);
        }
        let mut point = WinPoint::default();
        GetCursorPos(&mut point);
        dispatch(if down { InputKind::KeyDown(key) } else { InputKind::KeyUp(key) },
            Point { x: point.x as f64, y: point.y as f64 }, mods, event.vk)
    }));
    match result {
        Ok(true) => 1,
        other => {
            if other.is_err() { eprintln!("Native keyboard callback panicked; passing input through"); }
            unsafe { CallNextHookEx(ptr::null_mut(), code, wparam, lparam) }
        }
    }
}

fn mouse_input(button: &str, point: Point, down: bool) -> Result<Input> {
    let (press, release, data) = match button {
        "LeftButton" => (2, 4, 0), "RightButton" => (8, 16, 0), "MiddleButton" => (32, 64, 0),
        "XButton1" => (128, 256, 1), "XButton2" => (128, 256, 2), _ => bail!("Unknown mouse button: {button}"),
    };
    let (left, top, width, height) = unsafe { (GetSystemMetrics(76), GetSystemMetrics(77), GetSystemMetrics(78), GetSystemMetrics(79)) };
    ensure!(width > 1 && height > 1, "Cannot determine virtual desktop dimensions");
    let dx = (((point.x - left as f64) * 65535.0 / (width - 1) as f64).round()).clamp(0.0, 65535.0) as i32;
    let dy = (((point.y - top as f64) * 65535.0 / (height - 1) as f64).round()).clamp(0.0, 65535.0) as i32;
    Ok(Input { kind: 0, data: InputData { mouse: MouseInput { dx, dy, data,
        flags: (if down { press } else { release }) | 0x0001 | 0x8000 | 0x4000, time: 0, extra: INJECTION_MARKER as usize } } })
}
fn key_input_code(vk: u32, down: bool) -> Input {
    let extended = matches!(vk, 33..=40 | 45 | 46 | 91 | 92 | 111 | 144 | 163 | 165);
    Input { kind: 1, data: InputData { keyboard: KeyboardInput { vk: vk as u16, scan: 0,
        flags: (if down { 0 } else { 2 }) | u32::from(extended), time: 0, extra: INJECTION_MARKER as usize } } }
}
fn send(inputs: &[Input]) -> Result<()> {
    let count = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), std::mem::size_of::<Input>() as i32) };
    if count as usize != inputs.len() {
        let error = std::io::Error::last_os_error();
        // Attempt to release a partially submitted pair, and report failure rather than hide a held key.
        let release_failed = count > 0 && inputs.len() == 2
            && unsafe { SendInput(1, inputs[1..].as_ptr(), std::mem::size_of::<Input>() as i32) } != 1;
        if release_failed {
            bail!("Windows rejected both the input pair and its release retry; a synthetic key/button may remain held: {error}");
        }
        bail!("Input injection was rejected ({count}/{} events): {error}; elevated applications may require matching integrity level", inputs.len());
    }
    Ok(())
}
pub fn replay_click(button: &str, point: Point) -> Result<()> {
    send(&[mouse_input(button, point, true)?, mouse_input(button, point, false)?])
}
pub(super) fn restore_mouse(name: &str, point: Point) -> Result<()> {
    let vk = match name { "LeftButton" => 1, "RightButton" => 2, "MiddleButton" => 4, "XButton1" => 5, "XButton2" => 6,
        _ => bail!("Unknown mouse button: {name}") };
    if unsafe { GetAsyncKeyState(vk) } >= 0 { return replay_click(name, point); }
    send(&[mouse_input(name, point, true)?])
}
pub(super) fn replay_key(key: &KeyPress) -> Result<()> { send_key(key, true) }

fn send_key(key: &KeyPress, release_key: bool) -> Result<()> {
    ensure!((1..=255).contains(&key.physical_key), "Invalid physical key code");
    super::replay_key_with(key, modifiers(), [162, 160, 164, 91], release_key,
        |code, down| send(&[key_input_code(code, down)]))
}

pub(super) fn restore_key(key: &KeyPress) -> Result<()> {
    send_key(key, unsafe { GetAsyncKeyState(key.physical_key as i32) } >= 0)
}

pub fn context() -> Result<Context> {
    unsafe {
        let window = GetForegroundWindow();
        ensure!(!window.is_null(), "No foreground window is available");
        let mut pid = 0;
        GetWindowThreadProcessId(window, &mut pid);
        let process = OpenProcess(0x1000, 0, pid);
        ensure!(!process.is_null(), "Cannot inspect foreground process: {}", std::io::Error::last_os_error());
        let mut path = vec![0u16; 32768];
        let mut length = path.len() as u32;
        let queried = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length);
        let error = std::io::Error::last_os_error();
        CloseHandle(process);
        ensure!(queried != 0, "Cannot identify foreground process: {error}");
        let path = String::from_utf16_lossy(&path[..length as usize]);
        let name = path.rsplit('\\').next().unwrap_or(&path).to_owned();
        let mut title = vec![0u16; (GetWindowTextLengthW(window).max(0) as usize + 1).min(32768)];
        let length = GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let title = String::from_utf16_lossy(&title[..length]);
        let mut bounds = Rect::default();
        let has_bounds = DwmGetWindowAttribute(window, 9, (&mut bounds as *mut Rect).cast(), std::mem::size_of::<Rect>() as u32) >= 0
            || GetWindowRect(window, &mut bounds) != 0;
        let monitor = MonitorFromWindow(window, 2);
        let mut info = MonitorInfo { size: std::mem::size_of::<MonitorInfo>() as u32, monitor: Rect::default(), work: Rect::default(), flags: 0 };
        let fullscreen = has_bounds && window != GetDesktopWindow() && window != GetShellWindow()
            && GetMonitorInfoW(monitor, &mut info) != 0
            && bounds.left <= info.monitor.left + 1 && bounds.top <= info.monitor.top + 1
            && bounds.right >= info.monitor.right - 1 && bounds.bottom >= info.monitor.bottom - 1;
        Ok(Context { process: name, title, fullscreen })
    }
}

pub fn permission_status() -> String {
    "Global hooks use the current Windows desktop. Input injection into elevated or protected applications is restricted by Windows integrity policy.".into()
}
pub fn request_permissions() -> Result<()> {
    // Windows has no input-monitoring consent API; installation failure is returned by start().
    Ok(())
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    fn wide(value: &str) -> Vec<u16> { value.encode_utf16().chain(Some(0)).collect() }
    let path = wide("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    let name = wide("StarPieRust");
    let current_user = 0x80000001u32 as i32 as isize as Handle;
    let mut key = ptr::null_mut();
    unsafe {
        let result = if enabled {
            RegCreateKeyExW(current_user, path.as_ptr(), 0, ptr::null(), 0, 2, ptr::null(), &mut key, ptr::null_mut())
        } else { RegOpenKeyExW(current_user, path.as_ptr(), 0, 2, &mut key) };
        if !enabled && result == 2 { return Ok(()); }
        ensure!(result == 0, "Cannot open the Windows startup registry key: {}", std::io::Error::from_raw_os_error(result));
        let result = if enabled {
            let executable = match std::env::current_exe() {
                Ok(path) => path,
                Err(error) => { RegCloseKey(key); return Err(error).context("Cannot locate the StarPie executable"); }
            };
            use std::os::windows::ffi::OsStrExt;
            let mut command = vec!['"' as u16];
            command.extend(executable.as_os_str().encode_wide());
            command.extend("\" --autostart".encode_utf16()); command.push(0);
            RegSetValueExW(key, name.as_ptr(), 0, 1, command.as_ptr().cast(), (command.len() * 2) as u32)
        } else { RegDeleteValueW(key, name.as_ptr()) };
        RegCloseKey(key);
        ensure!(result == 0 || (!enabled && result == 2), "Cannot update Windows autostart: {}", std::io::Error::from_raw_os_error(result));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_structure_matches_win32_abi() {
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<Input>(), 40);
        #[cfg(target_pointer_width = "32")]
        assert_eq!(std::mem::size_of::<Input>(), 28);
        assert!(key_input("A", true).is_ok());
        assert!(key_input("unknown", false).is_err());
    }
}

#[repr(C)]
struct ShellFileInfo { icon: Handle, index: i32, attributes: u32, display_name: [u16; 260], type_name: [u16; 80] }
#[repr(C)]
struct BitmapHeader {
    size: u32, width: i32, height: i32, planes: u16, bit_count: u16, compression: u32,
    image_size: u32, x_pixels_per_meter: i32, y_pixels_per_meter: i32, used_colors: u32, important_colors: u32,
}
#[repr(C)]
struct BitmapInfo { header: BitmapHeader, colors: [u32; 1] }
#[link(name = "shell32")]
unsafe extern "system" {
    fn SHGetFileInfoW(path: *const u16, attributes: u32, info: *mut ShellFileInfo, size: u32, flags: u32) -> usize;
}
#[link(name = "user32")]
unsafe extern "system" {
    fn DrawIconEx(dc: Handle, x: i32, y: i32, icon: Handle, width: i32, height: i32,
        animation_step: u32, brush: Handle, flags: u32) -> i32;
    fn DestroyIcon(icon: Handle) -> i32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateCompatibleDC(dc: Handle) -> Handle;
    fn CreateDIBSection(dc: Handle, info: *const BitmapInfo, usage: u32, bits: *mut *mut c_void, section: Handle, offset: u32) -> Handle;
    fn SelectObject(dc: Handle, object: Handle) -> Handle;
    fn DeleteObject(object: Handle) -> i32;
    fn DeleteDC(dc: Handle) -> i32;
    fn GdiFlush() -> i32;
}

pub fn application_icon(path: &str) -> Result<(u32, u32, Vec<u8>)> {
    let path: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let mut info: ShellFileInfo = std::mem::zeroed();
        ensure!(SHGetFileInfoW(path.as_ptr(), 0, &mut info, std::mem::size_of::<ShellFileInfo>() as u32, 0x100) != 0
            && !info.icon.is_null(), "Windows could not resolve this application icon");
        let result = (|| -> Result<(u32, u32, Vec<u8>)> {
            let width = GetSystemMetrics(11);
            let height = GetSystemMetrics(12);
            ensure!(width > 0 && height > 0 && width <= 4096 && height <= 4096, "Invalid Windows icon dimensions");
            let dc = CreateCompatibleDC(ptr::null_mut());
            ensure!(!dc.is_null(), "Cannot create the native icon device context");
            let header = BitmapInfo { header: BitmapHeader {
                size: std::mem::size_of::<BitmapHeader>() as u32, width, height: -height, planes: 1,
                bit_count: 32, compression: 0, image_size: 0, x_pixels_per_meter: 0, y_pixels_per_meter: 0,
                used_colors: 0, important_colors: 0,
            }, colors: [0] };
            let mut bits = ptr::null_mut();
            let bitmap = CreateDIBSection(dc, &header, 0, &mut bits, ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() { DeleteObject(bitmap); }
                DeleteDC(dc);
                bail!("Cannot create the native icon bitmap");
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap); DeleteDC(dc);
                bail!("Cannot select the native icon bitmap");
            }
            let result = (|| -> Result<(u32, u32, Vec<u8>)> {
                let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), width as usize * height as usize * 4);
                pixels.fill(0);
                ensure!(DrawIconEx(dc, 0, 0, info.icon, width, height, 0, ptr::null_mut(), 3) != 0, "Cannot draw the Windows application icon");
                ensure!(GdiFlush() != 0, "Cannot complete the Windows icon drawing");
                let mut output = pixels.to_vec();
                let has_alpha = output.chunks_exact(4).any(|pixel| pixel[3] != 0);
                if !has_alpha {
                    // Legacy masked icons have no alpha; black/white renders recover real transparency.
                    pixels.fill(255);
                    ensure!(DrawIconEx(dc, 0, 0, info.icon, width, height, 0, ptr::null_mut(), 3) != 0, "Cannot recover the Windows icon transparency mask");
                    ensure!(GdiFlush() != 0, "Cannot complete the Windows icon mask drawing");
                    for (pixel, white) in output.chunks_exact_mut(4).zip(pixels.chunks_exact(4)) {
                        let transparency = (0..3).map(|channel| white[channel].saturating_sub(pixel[channel])).max().unwrap_or(0);
                        pixel[3] = 255 - transparency;
                    }
                }
                for pixel in output.chunks_exact_mut(4) { pixel.swap(0, 2); }
                super::unpremultiply_rgba(&mut output);
                Ok((width as u32, height as u32, output))
            })();
            SelectObject(dc, previous); DeleteObject(bitmap); DeleteDC(dc);
            result
        })();
        DestroyIcon(info.icon);
        result
    }
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(key: Handle, subkey: *const u16, value: *const u16, flags: u32,
        kind: *mut u32, data: *mut c_void, size: *mut u32) -> i32;
}

pub fn autostart_enabled() -> Result<bool> {
    let path: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Run".encode_utf16().chain(Some(0)).collect();
    let name: Vec<u16> = "StarPieRust".encode_utf16().chain(Some(0)).collect();
    let current_user = 0x80000001u32 as i32 as isize as Handle;
    let mut size = 0;
    unsafe {
        let result = RegGetValueW(current_user, path.as_ptr(), name.as_ptr(), 2, ptr::null_mut(), ptr::null_mut(), &mut size);
        if result == 2 { return Ok(false); }
        ensure!(result == 0, "Cannot inspect Windows autostart: {}", std::io::Error::from_raw_os_error(result));
        ensure!(size % 2 == 0 && size <= 65536, "Invalid Windows autostart command size");
        if size == 0 { return Ok(false); }
        let mut command = vec![0u16; size as usize / 2];
        let result = RegGetValueW(current_user, path.as_ptr(), name.as_ptr(), 2, ptr::null_mut(), command.as_mut_ptr().cast(), &mut size);
        ensure!(result == 0, "Cannot read Windows autostart: {}", std::io::Error::from_raw_os_error(result));
        command.truncate(size as usize / 2);
        while command.last() == Some(&0) { command.pop(); }
        use std::os::windows::ffi::OsStrExt;
        let executable = std::env::current_exe().context("Cannot locate the StarPie executable")?;
        let mut expected = vec!['"' as u16];
        expected.extend(executable.as_os_str().encode_wide());
        expected.extend("\" --autostart".encode_utf16());
        Ok(command == expected)
    }
}
