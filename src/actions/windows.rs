use anyhow::{bail, ensure, Context, Result};
use std::{ffi::c_void, mem::size_of, path::PathBuf, process::Command, ptr};

type Handle = *mut c_void;
#[repr(C)] #[derive(Clone, Copy, Default)] struct Rect { left: i32, top: i32, right: i32, bottom: i32 }
#[repr(C)] struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }
#[repr(C)] struct TokenElevation { elevated: u32 }
#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> Handle;
    fn GetWindowRect(window: Handle, rect: *mut Rect) -> i32;
    fn GetWindowThreadProcessId(window: Handle, pid: *mut u32) -> u32;
    fn IsWindow(window: Handle) -> i32;
    fn IsIconic(window: Handle) -> i32;
    fn IsZoomed(window: Handle) -> i32;
    fn ShowWindow(window: Handle, command: i32) -> i32;
    fn SetForegroundWindow(window: Handle) -> i32;
    fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
    fn GetWindowLongPtrW(window: Handle, index: i32) -> isize;
    fn SetWindowLongPtrW(window: Handle, index: i32, value: isize) -> isize;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, width: i32, height: i32, flags: u32) -> i32;
    fn SetLayeredWindowAttributes(window: Handle, color: u32, alpha: u8, flags: u32) -> i32;
    fn MonitorFromWindow(window: Handle, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> i32;
    fn EnumDisplayMonitors(dc: Handle, clip: *const Rect, callback: unsafe extern "system" fn(Handle, Handle, *mut Rect, isize) -> i32, state: isize) -> i32;
    fn LockWorkStation() -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" { fn GetCurrentProcess() -> Handle; fn CloseHandle(handle: Handle) -> i32; fn SetLastError(error: u32); fn GetLastError() -> u32; }
#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(process: Handle, access: u32, token: *mut Handle) -> i32;
    fn GetTokenInformation(token: Handle, class: u32, output: *mut c_void, length: u32, needed: *mut u32) -> i32;
}
#[link(name = "shell32")]
unsafe extern "system" { fn ShellExecuteW(window: Handle, verb: *const u16, file: *const u16, parameters: *const u16, directory: *const u16, show: i32) -> Handle; }
fn wide(text: &str) -> Vec<u16> { text.encode_utf16().chain(Some(0)).collect() }
fn checked(success: i32, operation: &str) -> Result<()> { ensure!(success != 0, "{operation}: {}", std::io::Error::last_os_error()); Ok(()) }

pub fn check_launch_privilege(standard: bool) -> Result<()> {
    if !standard { return Ok(()); }
    let mut token = ptr::null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), 0x0008, &mut token) }, "Cannot inspect the application token")?;
    let mut elevation = TokenElevation { elevated: 0 }; let mut needed = 0;
    let success = unsafe { GetTokenInformation(token, 20, (&mut elevation as *mut TokenElevation).cast(), size_of::<TokenElevation>() as u32, &mut needed) };
    let result = checked(success, "Cannot inspect application elevation");
    unsafe { CloseHandle(token); }
    result?;
    ensure!(elevation.elevated == 0, "Launching as the standard desktop user from an elevated StarPie process is not supported; restart StarPie without administrator rights");
    Ok(())
}

pub fn shell_launch(path: &str, arguments: &str) -> Result<()> {
    ensure!(!path.contains('\0') && !arguments.contains('\0'), "Application path/arguments contain a NUL character");
    let file = wide(path); let parameters = wide(arguments); let verb = wide("open");
    let result = unsafe { ShellExecuteW(ptr::null_mut(), verb.as_ptr(), file.as_ptr(), parameters.as_ptr(), ptr::null(), 1) } as isize;
    ensure!(result > 32, "Windows could not open the application/shortcut (ShellExecute error {result})");
    Ok(())
}

pub fn browser(browser: &str, target: &str) -> Result<()> {
    let suffixes: &[&str] = match browser {
        "chrome" => &["Google/Chrome/Application/chrome.exe"],
        "edge" => &["Microsoft/Edge/Application/msedge.exe"],
        "firefox" => &["Mozilla Firefox/firefox.exe"],
        "safari" => bail!("Safari is not available on supported Windows versions; choose another browser"),
        _ => bail!("Unknown browser: {browser}"),
    };
    for root in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(root) = std::env::var_os(root) {
            for suffix in suffixes {
                let path = PathBuf::from(&root).join(suffix);
                if path.is_file() { Command::new(path).arg(target).spawn().context("Cannot launch the selected browser")?; return Ok(()); }
            }
        }
    }
    bail!("Selected browser is not installed in a standard location; choose Custom and select its executable")
}

/// TextPattern exposes only the current selection, never the whole control value.
pub fn selected_text() -> Result<Option<String>> {
    use ::windows::Win32::{Foundation::RPC_E_CHANGED_MODE, System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED}, UI::Accessibility::{CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern, UIA_TextPatternId}};
    struct Com(bool);
    impl Drop for Com { fn drop(&mut self) { if self.0 { unsafe { CoUninitialize(); } } } }
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if initialized.is_err() && initialized != RPC_E_CHANGED_MODE { return Ok(None); }
    let _com = Com(initialized.is_ok());
    let result = (|| -> ::windows::core::Result<String> {
        let automation: IUIAutomation2 = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)? };
        unsafe {
            automation.SetConnectionTimeout(500)?;
            automation.SetTransactionTimeout(500)?;
            let element = automation.GetFocusedElement()?;
            let pattern: IUIAutomationTextPattern = element.GetCurrentPatternAs(UIA_TextPatternId)?;
            let ranges = pattern.GetSelection()?;
            let mut text = String::new();
            for index in 0..ranges.Length()? {
                if !text.is_empty() { text.push('\n'); }
                text.push_str(&ranges.GetElement(index)?.GetText(-1)?.to_string());
            }
            Ok(text)
        }
    })();
    Ok(result.ok())
}

pub fn direct_command(command: &str) -> Result<()> {
    use std::os::windows::{ffi::OsStringExt, process::CommandExt};
    #[link(name = "shell32")]
    unsafe extern "system" { fn CommandLineToArgvW(command: *const u16, count: *mut i32) -> *mut *mut u16; }
    #[link(name = "kernel32")]
    unsafe extern "system" { fn LocalFree(memory: Handle) -> Handle; }
    ensure!(!command.contains('\0'), "Direct command contains a NUL character");
    let command = wide(command);
    let mut count = 0;
    let argv = unsafe { CommandLineToArgvW(command.as_ptr(), &mut count) };
    ensure!(!argv.is_null(), "Cannot parse the Windows command line: {}", std::io::Error::last_os_error());
    let mut args = Vec::with_capacity(count as usize);
    for index in 0..count as usize {
        let argument = unsafe { *argv.add(index) };
        let mut length = 0;
        while unsafe { *argument.add(length) } != 0 { length += 1; }
        args.push(std::ffi::OsString::from_wide(unsafe { std::slice::from_raw_parts(argument, length) }));
    }
    unsafe { LocalFree(argv.cast()); }
    let (executable, arguments) = args.split_first().context("Direct command requires an executable")?;
    Command::new(executable).args(arguments).creation_flags(0x08000000).spawn().context("Cannot start the direct command")?;
    Ok(())
}

pub(super) fn system_shortcut(preset: &str) -> Option<&'static str> {
    match preset {
        "windowswitcher" | "taskswitcher" | "alttabsticky" => Some("Ctrl+Alt+Tab"),
        "alttab" | "switchwindow" => Some("Alt+Tab"), "closewindow" => Some("Alt+F4"),
        "minimize" => Some("Win+Down"), "maximize" => Some("Win+Up"),
        "snapleft" => Some("Win+Left"), "snapright" => Some("Win+Right"),
        "taskview" => Some("Win+Tab"), "prevdesktop" => Some("Win+Ctrl+Left"), "nextdesktop" => Some("Win+Ctrl+Right"),
        "showdesktop" => Some("Win+D"), "fullscreen" => Some("F11"),
        "screenshot" | "screensnipping" | "snipping_tool" | "windows.snippingtool" => Some("Win+Shift+S"),
        "rundialog" => Some("Win+R"), "windowssearch" => Some("Win+S"), "clipboardhistory" => Some("Win+V"),
        "new_folder" | "windows.newfolder" => Some("Ctrl+Shift+N"),
        "file_properties" | "windows.properties" => Some("Alt+Enter"),
        "classic_context_menu" | "windows.classiccontextmenu" => Some("Shift+F10"),
        "permanent_delete" | "windows.permanentdelete" => Some("Shift+Delete"),
        "newtab" => Some("Ctrl+T"), "closetab" => Some("Ctrl+W"), "reopentab" => Some("Ctrl+Shift+T"),
        "refresh" => Some("F5"), "hardrefresh" => Some("Ctrl+F5"), "zoomin" => Some("Ctrl+Plus"), "zoomout" => Some("Ctrl+Minus"), "zoomreset" => Some("Ctrl+0"),
        "volumeup" => Some("VolumeUp"), "volumedown" => Some("VolumeDown"), "volumemute" => Some("VolumeMute"),
        "playpause" => Some("PlayPause"), "nexttrack" => Some("NextTrack"), "prevtrack" => Some("PrevTrack"),
        "stopmedia" => Some("StopMedia"),
        _ => None,
    }
}

pub fn system(preset: &str) -> Result<()> {
    if let Some(shortcut) = system_shortcut(preset) { return super::hotkey(shortcut); }
    match preset {
        "lockworkstation" | "lock_screen" | "windows.lock" | "lock" | "锁定屏幕" | "锁屏" => checked(unsafe { LockWorkStation() }, "Cannot lock the workstation"),
        "taskmanager" | "task_manager" | "windows.taskmanager" => shell_launch("taskmgr.exe", ""),
        "explorer" => shell_launch("explorer.exe", ""), "calculator" => shell_launch("calc.exe", ""),
        "settings" => shell_launch("ms-settings:", ""),
        "windows_terminal" | "windows.terminal" => shell_launch("wt.exe", ""),
        "cmd_here" | "windows.cmdhere" => shell_launch("cmd.exe", ""),
        "powershell_here" | "windows.powershellhere" => shell_launch("powershell.exe", "-NoProfile"),
        "sleep" | "suspend" | "睡眠" | "休眠" => {
            #[link(name = "powrprof")]
            unsafe extern "system" { fn SetSuspendState(hibernate: u8, force: u8, disable_wake: u8) -> u8; }
            checked(unsafe { SetSuspendState(0, 0, 0) } as i32, "Cannot suspend Windows")
        }
        "restart" | "reboot" | "重启" => shutdown("/r"),
        "shutdown" | "poweroff" | "关机" => shutdown("/s"),
        _ => bail!("Unknown or unavailable Windows system action: {preset}"),
    }
}
fn shutdown(mode: &str) -> Result<()> {
    let status = Command::new("shutdown.exe").args([mode, "/t", "0"]).status().context("Cannot start Windows shutdown")?;
    ensure!(status.success(), "Windows rejected the shutdown request ({status})"); Ok(())
}

pub fn activate_window(pid: u32, id: u32) -> Result<()> {
    let window = id as usize as Handle;
    ensure!(unsafe { IsWindow(window) } != 0, "The selected window has closed");
    let mut actual_pid = 0;
    unsafe { GetWindowThreadProcessId(window, &mut actual_pid); }
    ensure!(actual_pid == pid, "The selected window belongs to a different process; refresh the window list");
    if unsafe { IsIconic(window) } != 0 { unsafe { ShowWindow(window, 9); } }
    ensure!(unsafe { SetForegroundWindow(window) } != 0, "Windows denied foreground activation; activate StarPie with a user input gesture and try again");
    Ok(())
}
fn foreground() -> Result<Handle> { let window = unsafe { GetForegroundWindow() }; ensure!(!window.is_null(), "No foreground window"); Ok(window) }
fn monitor_info(monitor: Handle) -> Result<MonitorInfo> {
    let mut info = MonitorInfo { size: size_of::<MonitorInfo>() as u32, monitor: Rect::default(), work: Rect::default(), flags: 0 };
    checked(unsafe { GetMonitorInfoW(monitor, &mut info) }, "Cannot read display work area")?; Ok(info)
}
unsafe extern "system" fn collect_monitor(monitor: Handle, _: Handle, _: *mut Rect, state: isize) -> i32 { unsafe { &mut *(state as *mut Vec<Handle>) }.push(monitor); 1 }

pub fn window(operation: &str, arguments: &str) -> Result<()> {
    let operation = operation.to_ascii_lowercase();
    if operation == "switch" {
        let index: usize = arguments.trim().parse().context("Window index must be a positive integer")?;
        ensure!(index > 0, "Window indexes start at 1");
        let windows = xcap::Window::all()?;
        let window = windows.get(index - 1).context("Selected window index is not available")?;
        return activate_window(window.pid()?, window.id()?);
    }
    let window = foreground()?;
    match operation.as_str() {
        "close" | "closewindow" => checked(unsafe { PostMessageW(window, 0x0010, 0, 0) }, "Cannot request window close"),
        "minimize" => { unsafe { ShowWindow(window, 6); } ensure!(unsafe { IsIconic(window) } != 0, "The window rejected minimization"); Ok(()) },
        "maximize" => { unsafe { ShowWindow(window, 3); } ensure!(unsafe { IsZoomed(window) } != 0, "The window rejected maximization"); Ok(()) },
        "restore" => { unsafe { ShowWindow(window, 9); } ensure!(unsafe { IsIconic(window) } == 0 && unsafe { IsZoomed(window) } == 0, "The window rejected restoration"); Ok(()) },
        "fullscreen" => super::hotkey("F11"),
        "topmost" => {
            let style = unsafe { GetWindowLongPtrW(window, -20) };
            checked(unsafe { SetWindowPos(window, if style & 0x00000008 != 0 { -2isize as Handle } else { -1isize as Handle }, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010) }, "Cannot change window topmost state")
        }
        "opacity" => {
            let value: f64 = arguments.trim().trim_end_matches('%').parse().context("Window opacity must be a percentage from 10 to 100")?;
            ensure!(value.is_finite() && (10.0..=100.0).contains(&value), "Window opacity must be from 10 to 100 percent");
            let style = unsafe { GetWindowLongPtrW(window, -20) };
            unsafe { SetLastError(0); }
            let old = unsafe { SetWindowLongPtrW(window, -20, style | 0x00080000) };
            ensure!(old != 0 || unsafe { GetLastError() } == 0, "Cannot enable layered window opacity: {}", std::io::Error::last_os_error());
            checked(unsafe { SetLayeredWindowAttributes(window, 0, (value * 255. / 100.).round() as u8, 2) }, "Cannot set window opacity")
        }
        "snapleft" | "snapright" | "tile" | "nextmonitor" => {
            let current = unsafe { MonitorFromWindow(window, 2) };
            ensure!(!current.is_null(), "Cannot locate the window's monitor");
            let work = monitor_info(current)?.work;
            let mut frame = work;
            if operation == "nextmonitor" {
                let mut monitors = Vec::<Handle>::new();
                checked(unsafe { EnumDisplayMonitors(ptr::null_mut(), ptr::null(), collect_monitor, (&mut monitors as *mut Vec<Handle>) as isize) }, "Cannot enumerate displays")?;
                ensure!(monitors.len() > 1, "Only one display is connected");
                let index = monitors.iter().position(|&monitor| monitor == current).context("Current display is not active")?;
                let target = monitor_info(monitors[(index + 1) % monitors.len()])?.work;
                let mut old = Rect::default(); checked(unsafe { GetWindowRect(window, &mut old) }, "Cannot read window geometry")?;
                let width = (old.right - old.left).min(target.right - target.left);
                let height = (old.bottom - old.top).min(target.bottom - target.top);
                frame.left = target.left + (old.left - work.left).max(0).min(target.right - target.left - width);
                frame.top = target.top + (old.top - work.top).max(0).min(target.bottom - target.top - height);
                frame.right = frame.left + width; frame.bottom = frame.top + height;
            } else {
                let tile = if operation == "tile" { arguments.trim().to_ascii_lowercase() } else { operation.clone() };
                let width = frame.right - frame.left; let height = frame.bottom - frame.top;
                match tile.as_str() {
                    "full" | "maximize" => {},
                    "left" | "snapleft" => frame.right = frame.left + width / 2,
                    "right" | "snapright" => frame.left += width / 2,
                    "top" => frame.bottom = frame.top + height / 2,
                    "bottom" => frame.top += height / 2,
                    "topleft" | "topright" | "bottomleft" | "bottomright" => {
                        if tile.ends_with("right") { frame.left += width / 2; } else { frame.right = frame.left + width / 2; }
                        if tile.starts_with("bottom") { frame.top += height / 2; } else { frame.bottom = frame.top + height / 2; }
                    },
                    _ => bail!("Unknown tile placement: {tile}"),
                }
            }
            if unsafe { IsZoomed(window) } != 0 { unsafe { ShowWindow(window, 9); } }
            checked(unsafe { SetWindowPos(window, ptr::null_mut(), frame.left, frame.top, frame.right - frame.left, frame.bottom - frame.top, 0x0004 | 0x0010) }, "Cannot move/resize the selected window")
        }
        _ => bail!("Unknown window action: {operation}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_system_presets_keep_windows_shortcuts() {
        for (preset, shortcut) in [
            ("showdesktop", "Win+D"), ("taskview", "Win+Tab"),
            ("switchwindow", "Alt+Tab"), ("closewindow", "Alt+F4"),
            ("screenshot", "Win+Shift+S"), ("screensnipping", "Win+Shift+S"),
            ("newtab", "Ctrl+T"), ("new_folder", "Ctrl+Shift+N"),
        ] {
            assert_eq!(system_shortcut(preset), Some(shortcut), "{preset}");
            assert!(super::super::parse_hotkey(shortcut).is_ok());
        }
    }
}
