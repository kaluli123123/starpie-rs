use anyhow::{bail, ensure, Context, Result};
use core_foundation::{base::TCFType, string::CFString};
use objc2::{msg_send, rc::{autoreleasepool, Allocated, Retained}, runtime::{AnyClass, AnyObject, Bool}};
use std::{ffi::c_void, process::Command, ptr};

type Ref = *const c_void;
#[repr(C)] #[derive(Clone, Copy, Default)] struct Point { x: f64, y: f64 }
#[repr(C)] #[derive(Clone, Copy, Default)] struct Size { width: f64, height: f64 }
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementCopyAttributeValue(element: Ref, attribute: Ref, value: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(element: Ref, attribute: Ref, value: Ref) -> i32;
    fn AXUIElementPerformAction(element: Ref, action: Ref) -> i32;
    fn AXUIElementSetMessagingTimeout(element: Ref, timeout: f32) -> i32;
    fn AXValueCreate(kind: i32, value: *const c_void) -> Ref;
    fn AXValueGetValue(value: Ref, kind: i32, output: *mut c_void) -> bool;
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(value: Ref);
    fn CFGetTypeID(value: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFArrayGetCount(value: Ref) -> isize;
    fn CFArrayGetValueAtIndex(value: Ref, index: isize) -> Ref;
    static kCFBooleanTrue: Ref;
    static kCFBooleanFalse: Ref;
}

struct Owned(Ref);
impl Owned { fn new(value: Ref) -> Result<Self> { ensure!(!value.is_null(), "Native Accessibility returned a null object"); Ok(Self(value)) } }
impl Drop for Owned { fn drop(&mut self) { unsafe { CFRelease(self.0); } } }
fn copy(element: Ref, attribute: &str) -> Result<Owned> {
    let attribute = CFString::new(attribute);
    let mut value = ptr::null();
    let status = unsafe { AXUIElementCopyAttributeValue(element, attribute.as_concrete_TypeRef().cast(), &mut value) };
    ensure!(status == 0, "Cannot read Accessibility attribute (AX error {status}); grant Accessibility permission and verify the target supports window control");
    Owned::new(value)
}
fn set(element: Ref, attribute: &str, value: Ref) -> Result<()> {
    let attribute = CFString::new(attribute);
    let status = unsafe { AXUIElementSetAttributeValue(element, attribute.as_concrete_TypeRef().cast(), value) };
    ensure!(status == 0, "Cannot set Accessibility attribute (AX error {status}); the target application may not support this operation");
    Ok(())
}
fn perform(element: Ref, action: &str) -> Result<()> {
    let action = CFString::new(action);
    let status = unsafe { AXUIElementPerformAction(element, action.as_concrete_TypeRef().cast()) };
    ensure!(status == 0, "Window action failed (AX error {status})"); Ok(())
}
fn permission() -> Result<()> { ensure!(unsafe { AXIsProcessTrusted() }, "Grant StarPie Accessibility permission in System Settings > Privacy & Security > Accessibility"); Ok(()) }
fn front_pid() -> Result<i32> {
    autoreleasepool(|_| unsafe {
        let class = AnyClass::get(c"NSWorkspace").context("NSWorkspace is unavailable")?;
        let workspace: Retained<AnyObject> = msg_send![class, sharedWorkspace];
        let app: Option<Retained<AnyObject>> = msg_send![&*workspace, frontmostApplication];
        let app = app.context("No foreground application")?;
        Ok(msg_send![&*app, processIdentifier])
    })
}
fn focused() -> Result<Owned> {
    permission()?;
    let app = Owned::new(unsafe { AXUIElementCreateApplication(front_pid()?) })?;
    copy(app.0, "AXFocusedWindow")
}
fn geometry(window: Ref) -> Result<(Point, Size)> {
    let point = copy(window, "AXPosition")?;
    let size = copy(window, "AXSize")?;
    let mut p = Point::default(); let mut s = Size::default();
    ensure!(unsafe { AXValueGetValue(point.0, 1, (&mut p as *mut Point).cast()) } && unsafe { AXValueGetValue(size.0, 2, (&mut s as *mut Size).cast()) }, "Cannot decode the target window geometry");
    Ok((p, s))
}
fn frame(window: Ref, point: Point, size: Size) -> Result<()> {
    let p = Owned::new(unsafe { AXValueCreate(1, (&point as *const Point).cast()) })?;
    let s = Owned::new(unsafe { AXValueCreate(2, (&size as *const Size).cast()) })?;
    set(window, "AXPosition", p.0)?;
    set(window, "AXSize", s.0)?;
    // Applications can constrain a resize at the old position; place the final frame again.
    set(window, "AXPosition", p.0)
}

/// None means the focused control does not expose selected text; an empty string means no selection.
pub fn selected_text() -> Result<Option<String>> {
    permission()?;
    let app = Owned::new(unsafe { AXUIElementCreateApplication(front_pid()?) })?;
    if unsafe { AXUIElementSetMessagingTimeout(app.0, 0.5) } != 0 { return Ok(None); }
    let element = match copy(app.0, "AXFocusedUIElement") { Ok(value) => value, Err(_) => return Ok(None) };
    let selected = match copy(element.0, "AXSelectedText") { Ok(value) => value, Err(_) => return Ok(None) };
    if unsafe { CFGetTypeID(selected.0) } != unsafe { CFStringGetTypeID() } { return Ok(None); }
    let text = unsafe { CFString::wrap_under_get_rule(selected.0.cast()) };
    Ok(Some(text.to_string()))
}

pub fn check_launch_privilege(standard: bool) -> Result<()> {
    ensure!(!standard || unsafe { libc::geteuid() } != 0, "Cannot launch as the desktop user from a root process; run StarPie without sudo");
    Ok(())
}

pub fn browser(browser: &str, target: &str) -> Result<()> {
    let name = match browser { "chrome" => "Google Chrome", "edge" => "Microsoft Edge", "firefox" => "Firefox", "safari" => "Safari", _ => bail!("Unknown browser: {browser}") };
    let result = Command::new("/usr/bin/open").args(["-a", name, target]).output().context("Cannot start the selected browser")?;
    ensure!(result.status.success(), "Selected browser rejected the search or URL");
    Ok(())
}
fn run(program: &str, args: &[&str]) -> Result<()> {
    let result = Command::new(program).args(args).output().with_context(|| format!("Cannot start {program}"))?;
    ensure!(result.status.success(), "Native command {program} failed ({}): {}", result.status, String::from_utf8_lossy(&result.stderr).trim());
    Ok(())
}


pub fn terminal_command(shell: &str, command: &str) -> Result<()> {
    let invocation = format!("{} -lc {}", shell_words::quote(shell), shell_words::quote(command));
    let escaped = invocation.replace('\\', "\\\\").replace('"', "\\\"").replace('\r', "\\r").replace('\n', "\\n");
    let source = format!("tell application \"Terminal\"\nactivate\ndo script \"{escaped}\"\nend tell");
    autoreleasepool(|_| unsafe {
        let class = AnyClass::get(c"NSAppleScript").context("Native Terminal automation is unavailable")?;
        let allocated: Allocated<AnyObject> = msg_send![class, alloc];
        let source = objc2_foundation::NSString::from_str(&source);
        let script: Option<Retained<AnyObject>> = msg_send![allocated, initWithSource: &*source];
        let script = script.context("Cannot initialize Terminal command automation")?;
        let mut error: *mut AnyObject = ptr::null_mut();
        let result: Option<Retained<AnyObject>> = msg_send![&*script, executeAndReturnError: &mut error];
        ensure!(result.is_some() && error.is_null(), "Terminal rejected command automation; allow StarPie to control Terminal in System Settings > Privacy & Security > Automation, or select a hidden shell");
        Ok(())
    })
}
pub(super) fn system_shortcut(preset: &str) -> Option<&'static str> {
    match preset {
        "alttab" | "switchwindow" => Some("Cmd+Tab"),
        "closewindow" => Some("Cmd+W"), "minimize" => Some("Cmd+M"),
        "fullscreen" => Some("Ctrl+Cmd+F"), "taskview" => Some("Ctrl+Up"),
        "prevdesktop" => Some("Ctrl+Left"), "nextdesktop" => Some("Ctrl+Right"),
        "showdesktop" => Some("Meta+F3"),
        "screenshot" | "screensnipping" | "snipping_tool" | "windows.snippingtool" => Some("Cmd+Shift+4"),
        "lockworkstation" | "lock_screen" | "windows.lock" | "lock" | "锁定屏幕" | "锁屏" => Some("Ctrl+Cmd+Q"),
        "rundialog" | "windowssearch" => Some("Cmd+Space"),
        "new_folder" | "windows.newfolder" => Some("Cmd+Shift+N"),
        "file_properties" | "windows.properties" => Some("Cmd+I"),
        "newtab" => Some("Cmd+T"), "closetab" => Some("Cmd+W"), "reopentab" => Some("Cmd+Shift+T"),
        "refresh" => Some("Cmd+R"), "hardrefresh" => Some("Cmd+Shift+R"),
        "zoomin" => Some("Cmd+Plus"), "zoomout" => Some("Cmd+Minus"), "zoomreset" => Some("Cmd+0"),
        "volumeup" => Some("VolumeUp"), "volumedown" => Some("VolumeDown"), "volumemute" => Some("VolumeMute"),
        "playpause" => Some("PlayPause"), "nexttrack" => Some("NextTrack"), "prevtrack" => Some("PrevTrack"),
        _ => None,
    }
}

pub(super) fn validate_system(preset: &str) -> Result<()> {
    ensure!(!matches!(preset,
        "windows_terminal" | "windows.terminal" | "cmd_here" | "windows.cmdhere" | "powershell_here" | "windows.powershellhere"
        | "clipboardhistory" | "classic_context_menu" | "windows.classiccontextmenu"
        | "permanent_delete" | "windows.permanentdelete" | "stopmedia"
        | "windowswitcher" | "taskswitcher" | "alttabsticky"),
        "Selected system preset is not available on macOS");
    Ok(())
}

pub fn system(preset: &str) -> Result<()> {
    validate_system(preset)?;
    if let Some(shortcut) = system_shortcut(preset) { return super::hotkey(shortcut); }
    match preset {
        "maximize" | "snapleft" | "snapright" => window(preset, ""),
        "taskmanager" | "task_manager" | "windows.taskmanager" => run("/usr/bin/open", &["-a", "Activity Monitor"]),
        "explorer" => run("/usr/bin/open", &["-a", "Finder"]),
        "calculator" => run("/usr/bin/open", &["-a", "Calculator"]),
        "settings" => run("/usr/bin/open", &["-a", "System Settings"]),
        "terminal" => run("/usr/bin/open", &["-a", "Terminal"]),
        "sleep" | "suspend" | "睡眠" | "休眠" => run("/usr/bin/pmset", &["sleepnow"]),
        "restart" | "reboot" | "重启" => run("/sbin/shutdown", &["-r", "now"]),
        "shutdown" | "poweroff" | "关机" => run("/sbin/shutdown", &["-h", "now"]),
        _ => bail!("System action {preset} is not available on macOS"),
    }
}

pub fn activate_window(pid: u32, id: u32) -> Result<()> {
    permission()?;
    let candidate = xcap::Window::all()?.into_iter().find(|w| w.id().ok() == Some(id) && w.pid().ok() == Some(pid)).context("Selected window has closed")?;
    let title = candidate.title()?;
    let x = candidate.x()? as f64; let y = candidate.y()? as f64;
    let app = Owned::new(unsafe { AXUIElementCreateApplication(pid as i32) })?;
    let windows = copy(app.0, "AXWindows")?;
    let mut matching = None;
    let mut fallback = None;
    let mut title_matches = 0;
    for index in 0..unsafe { CFArrayGetCount(windows.0) } {
        let window = unsafe { CFArrayGetValueAtIndex(windows.0, index) };
        let Ok(value) = copy(window, "AXTitle") else { continue; };
        if unsafe { CFGetTypeID(value.0) } != unsafe { CFStringGetTypeID() } { continue; }
        let candidate_title = unsafe { CFString::wrap_under_get_rule(value.0.cast()) }.to_string();
        if candidate_title != title { continue; }
        title_matches += 1;
        fallback = Some(window);
        if let Ok((position, size)) = geometry(window) {
            if (position.x - x).abs() < 2. && (position.y - y).abs() < 2.
                && (size.width - candidate.width()? as f64).abs() < 2. && (size.height - candidate.height()? as f64).abs() < 2. {
                ensure!(matching.is_none(), "Several windows have identical titles and bounds; cannot uniquely identify the selected window");
                matching = Some(window);
            }
        }
    }
    let window = matching.or_else(|| if title_matches == 1 { fallback } else { None }).context("The selected window cannot be uniquely identified through Accessibility; refresh the window list")?;
    if candidate.is_minimized()? { set(window, "AXMinimized", unsafe { kCFBooleanFalse })?; }
    autoreleasepool(|_| unsafe {
        let class = AnyClass::get(c"NSRunningApplication").context("NSRunningApplication is unavailable")?;
        let app: Option<Retained<AnyObject>> = msg_send![class, runningApplicationWithProcessIdentifier: pid as i32];
        let app = app.context("The selected application exited")?;
        let activated: Bool = msg_send![&*app, activateWithOptions: 2usize];
        ensure!(activated.as_bool(), "macOS denied application activation");
        perform(window, "AXRaise")
    })
}

pub fn window(operation: &str, arguments: &str) -> Result<()> {
    let operation = operation.to_ascii_lowercase();
    match operation.as_str() {
        "switch" => {
            let index: usize = arguments.trim().parse().context("Window index must be a positive integer")?;
            ensure!(index > 0, "Window indexes start at 1");
            let windows = xcap::Window::all()?;
            let window = windows.get(index - 1).context("Selected window index is not available")?;
            return activate_window(window.pid()?, window.id()?);
        }
        "close" | "closewindow" => return super::hotkey("Cmd+W"),
        "fullscreen" => return super::hotkey("Ctrl+Cmd+F"),
        "topmost" | "opacity" => bail!("macOS does not provide a public API to change another application's window level or opacity"),
        _ => {},
    }
    let window = focused()?;
    match operation.as_str() {
        "minimize" => set(window.0, "AXMinimized", unsafe { kCFBooleanTrue }),
        "restore" => set(window.0, "AXMinimized", unsafe { kCFBooleanFalse }),
        "maximize" | "snapleft" | "snapright" | "tile" | "nextmonitor" => {
            let (position, size) = geometry(window.0)?;
            let monitors = xcap::Monitor::all()?;
            ensure!(!monitors.is_empty(), "No active displays");
            let current = xcap::Monitor::from_point((position.x + size.width / 2.) as i32, (position.y + size.height / 2.) as i32)?;
            let index = monitors.iter().position(|monitor| monitor.id().ok() == current.id().ok()).context("Cannot locate the window's display")?;
            let monitor = if operation == "nextmonitor" { ensure!(monitors.len() > 1, "Only one display is connected"); &monitors[(index + 1) % monitors.len()] } else { &monitors[index] };
            let mut p = Point { x: monitor.x()? as f64, y: monitor.y()? as f64 };
            let mut s = Size { width: monitor.width()? as f64, height: monitor.height()? as f64 };
            if operation == "nextmonitor" {
                p.x += (position.x - current.x()? as f64).max(0.).min((s.width - size.width).max(0.));
                p.y += (position.y - current.y()? as f64).max(0.).min((s.height - size.height).max(0.));
                s.width = size.width.min(s.width); s.height = size.height.min(s.height);
            } else {
                let tile = if operation == "tile" { arguments.trim().to_ascii_lowercase() } else { operation.clone() };
                match tile.as_str() {
                    "maximize" | "full" | "center" => {},
                    "left" | "snapleft" => s.width /= 2.,
                    "right" | "snapright" => { s.width /= 2.; p.x += s.width; },
                    "top" => s.height /= 2., "bottom" => { s.height /= 2.; p.y += s.height; },
                    "topleft" | "topright" | "bottomleft" | "bottomright" => { s.width /= 2.; s.height /= 2.; if tile.ends_with("right") { p.x += s.width; } if tile.starts_with("bottom") { p.y += s.height; } },
                    _ => bail!("Unknown tile placement: {tile}"),
                }
            }
            frame(window.0, p, s)
        }
        _ => bail!("Unknown window action: {operation}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_system_presets_use_native_shortcuts_not_windows_chords() {
        for (preset, shortcut) in [
            ("showdesktop", "Meta+F3"), ("taskview", "Ctrl+Up"),
            ("switchwindow", "Cmd+Tab"), ("closewindow", "Cmd+W"),
            ("lock", "Ctrl+Cmd+Q"), ("screenshot", "Cmd+Shift+4"),
            ("screensnipping", "Cmd+Shift+4"), ("newtab", "Cmd+T"),
            ("new_folder", "Cmd+Shift+N"), ("file_properties", "Cmd+I"),
        ] {
            assert_eq!(system_shortcut(preset), Some(shortcut), "{preset}");
            assert!(super::super::parse_hotkey(shortcut).is_ok());
        }
        assert_eq!(system_shortcut("clipboardhistory"), None);
        assert!(system("clipboardhistory").unwrap_err().to_string().contains("not available on macOS"));
        for preset in ["windows_terminal", "windows.terminal", "cmd_here", "windows.cmdhere", "powershell_here", "windows.powershellhere"] {
            assert!(system(preset).unwrap_err().to_string().contains("not available on macOS"));
        }
    }
}
