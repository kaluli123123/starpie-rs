use anyhow::{anyhow, bail, ensure, Context, Result};
use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use std::{path::Path, process::Command};
mod text;

#[cfg(target_os = "macos")]
pub(crate) mod macos;
#[cfg(target_os = "windows")]
pub(crate) mod windows;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

pub fn execute(action: &crate::model::Action, _config: &crate::model::Config) -> Result<String> {
    let parameter = action.parameter.trim();
    let kind = action.kind.trim().to_ascii_lowercase();
    if let Some(issue) = crate::resources::action_path_issue(action) { bail!("{issue}"); }
    if action.run_as_standard_user && matches!(kind.as_str(), "launch" | "launchapp" | "program" | "app" | "command" | "weburl" | "url" | "selectedtextsearch" | "folder" | "openfolder") {
        platform::check_launch_privilege(true)?;
    }
    match kind.as_str() {
        "ocr" | "screenocr" => return Ok("REQUEST:OCR".into()),
        "search" => return Ok("REQUEST:SEARCH".into()),
        "selectedtextsearch" => {
            validate_action(action)?;
            let selected = text::selected_text()?;
            let url = crate::search::selected_text_url(&action.parameter, &selected)?;
            open_browser(action, url.as_str())?;
        }
        "pastetext" => { validate_action(action)?; text::paste(&action.parameter)?; }
        "hotkey" => hotkey(parameter)?,
        "text" | "string" => {
            validate_action(action)?;
            input()?.text(&action.parameter).context("Text input failed; check Accessibility/input permissions")?;
        }
        "launch" | "launchapp" | "program" | "app" => {
            required(parameter)?;
            launch_app(parameter, &action.arguments)?;
        }
        "weburl" | "url" => {
            required(parameter)?;
            let target = if parameter.contains("://") { parameter.to_owned() } else { format!("https://{parameter}") };
            let url = reqwest::Url::parse(&target).context("Invalid web URL")?;
            ensure!(matches!(url.scheme(), "https" | "http"), "WebUrl accepts only http/https URLs");
            open_browser(action, url.as_str())?;
        }
        "folder" | "openfolder" => {
            required(parameter)?;
            ensure!(Path::new(parameter).is_dir(), "Folder does not exist");
            open::that_detached(parameter).context("Cannot open folder")?;
        }
        "command" => { validate_action(action)?; required(parameter)?; run_command(parameter, &action.command_terminal)?; }
        "system" => {
            required(parameter)?;
            let preset = parameter.to_ascii_lowercase();
            match preset.as_str() {
                "quicksearch" | "quickfinder" | "nativesearch" | "文件秒搜" | "快速秒搜" | "原生秒搜" => return Ok("REQUEST:SEARCH".into()),
                "ocr" | "builtin_ocr" | "starpie.builtin.screenocr" => return Ok("REQUEST:OCR".into()),
                "opensettings" | "openstarpie" | "starpie" | "starpie控制台" | "控制台" => return Ok("REQUEST:SETTINGS".into()),
                _ => platform::system(&preset)?,
            }
        }
        "window" | "windowmanager" => { required(parameter)?; platform::window(parameter, &action.arguments)?; }
        "toggletopmost" => platform::window("topmost", "")?,
        "movemonitor" => platform::window("nextmonitor", "")?,
        "windowopacity" => { required(parameter)?; platform::window("opacity", parameter)?; }
        "switchwindow" => { required(parameter)?; platform::window("switch", parameter)?; }
        "tile" => { required(parameter)?; platform::window("tile", parameter)?; }
        kind => bail!("Unsupported action type: {kind}"),
    }
    Ok(format!("Executed {}", action.name))
}

fn required(value: &str) -> Result<()> { ensure!(!value.is_empty(), "Action requires a parameter"); Ok(()) }

pub fn validate_action(action: &crate::model::Action) -> Result<()> {
    match action.kind.trim().to_ascii_lowercase().as_str() {
        "text" | "string" | "pastetext" => {
            ensure!(!action.parameter.is_empty(), "Text must not be empty");
            ensure!(!action.parameter.contains('\0'), "Text cannot contain NUL");
        }
        "selectedtextsearch" => { crate::search::selected_text_url(&action.parameter, "selection")?; validate_browser(action)?; }
        "weburl" | "url" => { validate_browser(action)?; }
        "hotkey" => { parse_hotkey(action.parameter.trim())?; }
        #[cfg(target_os = "macos")]
        "command" => {
            let terminal = action.command_terminal.trim().to_ascii_lowercase();
            let shell = terminal.strip_suffix("_hidden").unwrap_or(&terminal);
            ensure!(matches!(shell, "" | "direct" | "zsh" | "bash" | "sh"), "Selected command shell is unavailable on macOS; choose Direct, zsh, bash or sh");
        }
        #[cfg(target_os = "macos")]
        "toggletopmost" | "windowopacity" => bail!("macOS does not provide a public API to change another application's window level or opacity"),
        #[cfg(target_os = "macos")]
        "window" | "windowmanager" if action.parameter.eq_ignore_ascii_case("topmost") || action.parameter.eq_ignore_ascii_case("opacity") =>
            bail!("macOS does not provide a public API to change another application's window level or opacity"),
        #[cfg(target_os = "macos")]
        "system" => macos::validate_system(&action.parameter.trim().to_ascii_lowercase())?,
        _ => {}
    }
    Ok(())
}

fn validate_browser(action: &crate::model::Action) -> Result<()> {
    match action.browser_choice.trim().to_ascii_lowercase().as_str() {
        "" | "default" | "chrome" | "edge" | "firefox" => Ok(()),
        "safari" => { ensure!(cfg!(target_os = "macos"), "Safari is unavailable on Windows"); Ok(()) }
        "custom" => { ensure!(!action.browser_path.trim().is_empty(), "Choose a browser executable"); Ok(()) }
        _ => bail!("Unknown browser choice"),
    }
}

fn open_browser(action: &crate::model::Action, target: &str) -> Result<()> {
    validate_browser(action)?;
    let browser = action.browser_choice.trim().to_ascii_lowercase();
    match browser.as_str() {
        "" | "default" => open::that_detached(target).map_err(|_| anyhow!("Cannot open default browser")),
        "custom" => launch_with_args(&action.browser_path, &[target.to_owned()]).map_err(|_| anyhow!("Cannot launch the selected browser")),
        _ => platform::browser(&browser, target),
    }
}

pub(crate) fn input() -> Result<Enigo> {
    let settings = Settings { release_keys_when_dropped: true, windows_dw_extra_info: Some(0x53544152), event_source_user_data: Some(0x53544152), ..Settings::default() };
    Enigo::new(&settings).map_err(|_| anyhow!("Cannot initialize native input; grant Accessibility permission on macOS and run at the target application's integrity level on Windows"))
}

#[derive(Debug, PartialEq)]
struct Step { modifiers: Vec<Key>, keys: Vec<Key> }

fn parse_hotkey(spec: &str) -> Result<Vec<Step>> {
    required(spec.trim())?;
    spec.split(',').map(|part| {
        let mut step = Step { modifiers: vec![], keys: vec![] };
        for token in part.split('+').map(str::trim) {
            ensure!(!token.is_empty(), "Empty hotkey token; use Plus for the + key");
            let mut token = token;
            while let Some(symbol) = token.chars().next().filter(|c| matches!(c, '⌃' | '⇧' | '⌥' | '⌘')) {
                ensure!(step.keys.is_empty(), "Modifiers must precede keys in each hotkey step");
                let key = match symbol { '⌃' => Key::Control, '⇧' => Key::Shift, '⌥' => Key::Alt, _ => Key::Meta };
                if !step.modifiers.contains(&key) { step.modifiers.push(key); }
                token = token[symbol.len_utf8()..].trim_start();
            }
            if token.is_empty() { continue; }
            let lower = token.to_ascii_lowercase();
            let modifier = match lower.as_str() {
                "ctrl" | "control" | "lctrl" | "rctrl" => Some(Key::Control),
                "shift" | "lshift" | "rshift" => Some(Key::Shift),
                "alt" | "option" | "menu" | "lalt" | "ralt" => Some(Key::Alt),
                "win" | "windows" | "meta" | "cmd" | "command" | "lwin" | "rwin" => Some(Key::Meta),
                _ => None,
            };
            if let Some(key) = modifier {
                ensure!(step.keys.is_empty(), "Modifiers must precede keys in each hotkey step");
                if !step.modifiers.contains(&key) { step.modifiers.push(key); }
            } else { step.keys.push(parse_key(&lower)?); }
        }
        Ok(step)
    }).collect()
}

fn parse_key(key: &str) -> Result<Key> {
    Ok(match key {
        "enter" | "return" => Key::Return, "esc" | "escape" => Key::Escape,
        "tab" => Key::Tab, "space" => Key::Space, "backspace" => Key::Backspace,
        "delete" | "del" => Key::Delete, "left" => Key::LeftArrow,
        "right" => Key::RightArrow, "up" => Key::UpArrow, "down" => Key::DownArrow,
        "home" => Key::Home, "end" => Key::End, "pageup" | "pgup" => Key::PageUp,
        "pagedown" | "pgdn" => Key::PageDown, "capslock" => Key::CapsLock,
        "plus" | "add" => Key::Unicode('+'), "minus" | "subtract" => Key::Unicode('-'),
        "slash" | "divide" => Key::Unicode('/'), "multiply" | "star" => Key::Unicode('*'),
        "volumeup" => Key::VolumeUp, "volumedown" => Key::VolumeDown,
        "volumemute" => Key::VolumeMute, "playpause" => Key::MediaPlayPause,
        "nexttrack" => Key::MediaNextTrack, "prevtrack" => Key::MediaPrevTrack,
        #[cfg(target_os = "windows")]
        "stopmedia" => Key::MediaStop,
        #[cfg(target_os = "windows")]
        "insert" => Key::Insert,
        #[cfg(target_os = "windows")]
        "printscreen" | "prtsc" => Key::PrintScr,
        "f1" => Key::F1, "f2" => Key::F2, "f3" => Key::F3, "f4" => Key::F4,
        "f5" => Key::F5, "f6" => Key::F6, "f7" => Key::F7, "f8" => Key::F8,
        "f9" => Key::F9, "f10" => Key::F10, "f11" => Key::F11, "f12" => Key::F12,
        "f13" => Key::F13, "f14" => Key::F14, "f15" => Key::F15, "f16" => Key::F16,
        "f17" => Key::F17, "f18" => Key::F18, "f19" => Key::F19, "f20" => Key::F20,
        #[cfg(target_os = "windows")]
        "f21" => Key::F21,
        #[cfg(target_os = "windows")]
        "f22" => Key::F22,
        #[cfg(target_os = "windows")]
        "f23" => Key::F23,
        #[cfg(target_os = "windows")]
        "f24" => Key::F24,
        _ if key.chars().count() == 1 => Key::Unicode(key.chars().next().unwrap()),
        _ => bail!("Unknown hotkey key: {key}"),
    })
}

pub fn action_platform_warning(action: &crate::model::Action) -> Option<&'static str> {
    let launch = ["launch", "launchapp", "program", "app"].iter().any(|kind| action.kind.eq_ignore_ascii_case(kind));
    let browser = ["weburl", "url", "selectedtextsearch"].iter().any(|kind| action.kind.eq_ignore_ascii_case(kind));
    let path = if launch { Some(action.parameter.as_str()) }
        else if browser && action.browser_choice.eq_ignore_ascii_case("custom") { Some(action.browser_path.as_str()) }
        else { None };
    if path.and_then(|path| Path::new(path).extension()).and_then(|extension| extension.to_str()).is_some_and(|extension|
        if cfg!(target_os = "macos") { ["exe", "lnk", "bat", "cmd"].iter().any(|suffix| extension.eq_ignore_ascii_case(suffix)) }
        else { extension.eq_ignore_ascii_case("app") }) {
        return Some("This application path belongs to another platform; choose an application on this computer");
    }
    if !cfg!(target_os = "macos") || !action.kind.eq_ignore_ascii_case("Hotkey") { return None; }
    let windows_alias = action.parameter.split([',', '+']).any(|token|
        ["win", "windows", "lwin", "rwin"].iter().any(|alias| token.trim().eq_ignore_ascii_case(alias)));
    let windows_chord = action.parameter.split(',').any(|step| {
        let has = |aliases: &[&str]| step.split('+').any(|token| aliases.iter().any(|alias| token.trim().eq_ignore_ascii_case(alias)));
        (has(&["alt", "option", "menu", "lalt", "ralt"]) && has(&["f4"]))
            || (has(&["ctrl", "control", "lctrl", "rctrl"]) && has(&["alt", "option", "menu", "lalt", "ralt"]) && has(&["delete", "del"]))
    });
    (windows_alias || windows_chord).then_some("Windows shortcuts are not translated on macOS; Win means Command, Ctrl remains Control")
}

pub fn hotkey(spec: &str) -> Result<()> {
    let steps = parse_hotkey(spec)?;
    let mut enigo = input()?;
    for step in steps {
        inject_step(step, |key, direction| enigo.key(key, direction).map_err(Into::into))?;
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Ok(())
}

fn inject_step(step: Step, mut inject: impl FnMut(Key, Direction) -> Result<()>) -> Result<()> {
    let mut pressed = Vec::new();
    let result = (|| -> Result<()> {
        for key in step.modifiers {
            pressed.push(key);
            inject(key, Direction::Press)?;
        }
        for key in step.keys {
            pressed.push(key);
            inject(key, Direction::Press)?;
            inject(key, Direction::Release)?;
            pressed.pop();
        }
        Ok(())
    })();
    let mut cleanup_error = None;
    for key in pressed.into_iter().rev() {
        if let Err(error) = inject(key, Direction::Release) { cleanup_error = Some(error); }
    }
    if let Err(error) = result {
        if let Some(release) = cleanup_error { return Err(error).context(format!("Hotkey injection failed; key release also failed: {release}")); }
        return Err(error).context("Hotkey injection failed; pressed keys were released");
    }
    if let Some(error) = cleanup_error { return Err(error).context("Native input rejected key release"); }
    Ok(())
}

pub(crate) fn launch_app(path: &str, arguments: &str) -> Result<()> {
    #[cfg(target_os = "windows")]
    return windows::shell_launch(path, arguments);
    #[cfg(target_os = "macos")]
    {
        let args = shell_words::split(arguments).context("Invalid quoted application arguments")?;
        launch_with_args(path, &args)
    }
}

fn launch_with_args(path: &str, args: &[String]) -> Result<()> {
    required(path.trim())?;
    #[cfg(target_os = "macos")]
    if Path::new(path).extension().is_some_and(|v| v == "app") {
        let status = Command::new("/usr/bin/open").arg("-a").arg(path).arg("--args").args(args).status().context("Cannot launch application bundle")?;
        ensure!(status.success(), "macOS rejected application launch ({status})");
        return Ok(());
    }
    if args.is_empty() && Path::new(path).extension().is_some_and(|v| v == "lnk") {
        open::that_detached(path).context("Cannot launch shortcut")?;
    } else {
        Command::new(path).args(args).spawn().context("Cannot launch executable")?;
    }
    Ok(())
}

fn run_command(command: &str, terminal: &str) -> Result<()> {
    let terminal = terminal.trim().to_ascii_lowercase();
    let hidden = terminal.ends_with("_hidden");
    let shell = terminal.strip_suffix("_hidden").unwrap_or(&terminal);
    if shell == "direct" {
        #[cfg(target_os = "windows")]
        return windows::direct_command(command);
        #[cfg(target_os = "macos")]
        {
            let args = shell_words::split(command).context("Invalid quoted direct command")?;
            let (executable, args) = args.split_first().context("Direct command requires an executable")?;
            Command::new(executable).args(args).spawn().context("Cannot start direct command")?;
            return Ok(());
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        let mut process = match shell {
            "" | "cmd" => { let mut p = Command::new("cmd.exe"); p.args(["/D", if hidden { "/C" } else { "/K" }, command]); p }
            "powershell" | "pwsh" => { let mut p = Command::new(if shell == "pwsh" { "pwsh.exe" } else { "powershell.exe" }); p.arg("-NoProfile"); if !hidden { p.arg("-NoExit"); } p.args(["-Command", command]); p }
            "wsl" => { let mut p = Command::new("wsl.exe"); p.args(["--", "sh", "-lc", command]); p }
            _ => bail!("Unknown command shell: {shell}"),
        };
        process.creation_flags(if hidden { 0x08000000 } else { 0x00000010 }).spawn().context("Cannot start selected command shell")?;
    }
    #[cfg(target_os = "macos")]
    {
        let executable = match shell { "" | "zsh" => "/bin/zsh", "bash" => "/bin/bash", "sh" => "/bin/sh", _ => bail!("Shell {shell} is unavailable on macOS; choose zsh, bash or sh") };
        if hidden { Command::new(executable).args(["-lc", command]).spawn().context("Cannot start selected command shell")?; }
        else { macos::terminal_command(executable, command)?; }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_aliases_and_sequences() {
        let steps = parse_hotkey("Control+K, Cmd+Shift+F12").unwrap();
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].modifiers, vec![Key::Control]);
        assert_eq!(steps[1].modifiers, vec![Key::Meta, Key::Shift]);
        assert_eq!(steps[1].keys, vec![Key::F12]);
        assert_eq!(parse_hotkey("Alt+H+V+F").unwrap()[0].keys.len(), 3);
    }
    #[test]
    fn modifier_aliases_and_mac_symbols_keep_control_distinct_from_meta() {
        for alias in ["Ctrl", "Control", "⌃"] {
            assert_eq!(parse_hotkey(&format!("{alias}+C")).unwrap()[0].modifiers, [Key::Control]);
        }
        for alias in ["Cmd", "Command", "Meta", "Win", "Windows", "⌘"] {
            assert_eq!(parse_hotkey(&format!("{alias}+C")).unwrap()[0].modifiers, [Key::Meta]);
        }
        for alias in ["Alt", "Option", "⌥"] {
            assert_eq!(parse_hotkey(&format!("{alias}+C")).unwrap()[0].modifiers, [Key::Alt]);
        }
        assert_eq!(parse_hotkey("⌃⌘⌥⇧C").unwrap(), parse_hotkey("Ctrl+Cmd+Option+Shift+C").unwrap());
        assert_eq!(parse_hotkey("⌘+⇧+S, ⌃C").unwrap(), parse_hotkey("Cmd+Shift+S, Ctrl+C").unwrap());
        assert_eq!(parse_hotkey("Ctrl+⌃+Cmd+⌘+C").unwrap()[0].modifiers, [Key::Control, Key::Meta]);
        for invalid in ["C+⌘", "C⌘", "⌘++C", "Primary+C", "Mod+C"] {
            assert!(parse_hotkey(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn injection_preserves_modifier_meaning_and_releases_in_reverse_order() {
        let mut events = Vec::new();
        for step in parse_hotkey("⌃⌘⌥⇧S, Win+Tab").unwrap() {
            inject_step(step, |key, direction| { events.push((key, direction)); Ok(()) }).unwrap();
        }
        assert_eq!(events, [
            (Key::Control, Direction::Press), (Key::Meta, Direction::Press),
            (Key::Alt, Direction::Press), (Key::Shift, Direction::Press),
            (Key::Unicode('s'), Direction::Press), (Key::Unicode('s'), Direction::Release),
            (Key::Shift, Direction::Release), (Key::Alt, Direction::Release),
            (Key::Meta, Direction::Release), (Key::Control, Direction::Release),
            (Key::Meta, Direction::Press), (Key::Tab, Direction::Press),
            (Key::Tab, Direction::Release), (Key::Meta, Direction::Release),
        ]);
    }

    #[test]
    fn platform_warning_preserves_windows_aliases_and_intentional_control() {
        for spec in ["Win+D", "Windows+Tab", "Ctrl+Alt+Delete", "Alt+F4"] {
            let action = crate::model::Action { parameter: spec.into(), ..Default::default() };
            assert_eq!(action_platform_warning(&action).is_some(), cfg!(target_os = "macos"), "{spec}");
            assert_eq!(action.parameter, spec);
        }
        for spec in ["Ctrl+C", "Control+Shift+S", "Cmd+Tab", "Meta+F3", "Option+Tab", "⇧⌘S"] {
            let action = crate::model::Action { parameter: spec.into(), ..Default::default() };
            assert!(action_platform_warning(&action).is_none(), "{spec}");
            assert_eq!(action.parameter, spec);
        }
    }

    #[test]
    fn foreign_application_warnings_do_not_rewrite_paths_or_treat_text_as_a_program() {
        let path = if cfg!(target_os = "macos") { "notepad.EXE" } else { "Finder.app" };
        for kind in ["LaunchApp", "Program", "App"] {
            let action = crate::model::Action { kind: kind.into(), parameter: path.into(), ..Default::default() };
            assert!(action_platform_warning(&action).is_some());
            assert_eq!(action.parameter, path);
        }
        let action = crate::model::Action { kind: "WebUrl".into(), browser_choice: "Custom".into(),
            browser_path: path.into(), ..Default::default() };
        assert!(action_platform_warning(&action).is_some());
        assert_eq!(action.browser_path, path);
        let action = crate::model::Action { kind: "Text".into(), parameter: path.into(), ..Default::default() };
        assert!(action_platform_warning(&action).is_none());
    }

    #[test]
    fn default_editing_and_app_switch_actions_inject_platform_modifiers_offline() {
        let config = crate::model::Config::default();
        let actions = &config.profiles[0].layers[0].actions;
        let primary = if cfg!(target_os = "macos") { Key::Meta } else { Key::Control };
        for action in std::iter::once(&actions[0]).chain(actions[0].sub_actions.iter())
            .chain(std::iter::once(&actions[4].sub_actions[2]))
            .chain(std::iter::once(&actions[6].sub_actions[0])) {
            let steps = parse_hotkey(&action.parameter).unwrap();
            assert_eq!(steps.len(), 1);
            assert_eq!(steps[0].modifiers, [primary]);
            let mut events = Vec::new();
            inject_step(steps.into_iter().next().unwrap(), |key, direction| { events.push((key, direction)); Ok(()) }).unwrap();
            assert_eq!(events.first(), Some(&(primary, Direction::Press)));
            assert_eq!(events.last(), Some(&(primary, Direction::Release)));
        }
        let switch = platform::system_shortcut(&actions[4].sub_actions[3].parameter.to_ascii_lowercase()).unwrap();
        let steps = parse_hotkey(switch).unwrap();
        assert_eq!(steps[0].modifiers, [if cfg!(target_os = "macos") { Key::Meta } else { Key::Alt }]);
        assert_eq!(steps[0].keys, [Key::Tab]);
    }
    #[test]
    fn rejects_incomplete_keys_before_injection() {
        for invalid in ["", "Ctrl+", "Ctrl++A", "F99", "A+Ctrl", "Ctrl+A,"] { assert!(parse_hotkey(invalid).is_err(), "{invalid}"); }
        assert_eq!(parse_hotkey("Ctrl+Plus").unwrap()[0].keys, vec![Key::Unicode('+')]);
    }
    #[test]
    fn routes_search_and_ocr_without_injecting_input() {
        let config = crate::model::Config::default();
        for (kind, expected) in [("Search", "REQUEST:SEARCH"), ("Ocr", "REQUEST:OCR"), ("ScreenOCR", "REQUEST:OCR")] {
            let action = crate::model::Action { kind: kind.into(), ..Default::default() };
            assert_eq!(execute(&action, &config).unwrap(), expected);
        }
        let action = crate::model::Action { kind: "UnknownAction".into(), ..Default::default() };
        assert!(execute(&action, &config).is_err());
    }
    #[test]
    fn text_validation_preserves_whitespace_and_search_validation_is_offline() {
        for kind in ["Text", "PasteText"] {
            assert!(validate_action(&crate::model::Action { kind: kind.into(), parameter: " \n\t ".into(), ..Default::default() }).is_ok());
            assert!(validate_action(&crate::model::Action { kind: kind.into(), parameter: String::new(), ..Default::default() }).is_err());
        }
        let mut action = crate::model::Action { kind: "SelectedTextSearch".into(), parameter: "https://example.com/?q={query}".into(), ..Default::default() };
        assert!(validate_action(&action).is_ok());
        action.browser_choice = "Custom".into();
        assert!(validate_action(&action).is_err());
        action.browser_path = "/synthetic/browser".into();
        assert!(validate_action(&action).is_ok());
        action.parameter = "https://example.com/".into();
        assert!(validate_action(&action).is_err());
    }
    #[test]
    fn injection_failure_still_releases_all_modifiers() {
        let mut events = Vec::new();
        let result = inject_step(parse_hotkey("Ctrl+Shift+V").unwrap().remove(0), |key, direction| {
            events.push((key, direction));
            if key == Key::Unicode('v') && direction == Direction::Press { bail!("Synthetic input failure"); }
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(&events[events.len() - 3..], &[(Key::Unicode('v'), Direction::Release), (Key::Shift, Direction::Release), (Key::Control, Direction::Release)]);
    }
    #[test]
    fn release_failure_is_reported_without_skipping_other_modifiers() {
        let mut releases = Vec::new();
        let result = inject_step(parse_hotkey("Ctrl+Shift+V").unwrap().remove(0), |key, direction| {
            if direction == Direction::Release {
                releases.push(key);
                if key == Key::Shift { bail!("Synthetic release failure"); }
            }
            Ok(())
        });
        assert!(result.unwrap_err().to_string().contains("release"));
        assert_eq!(releases.last(), Some(&Key::Control));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn windows_shell_imports_fail_explicitly_without_running_another_shell() {
        for terminal in ["cmd", "cmd_hidden", "powershell", "powershell_hidden", "wsl"] {
            let action = crate::model::Action { kind: "Command".into(), parameter: "echo synthetic".into(),
                command_terminal: terminal.into(), ..Default::default() };
            assert!(validate_action(&action).unwrap_err().to_string().contains("unavailable on macOS"));
            assert!(run_command("echo synthetic", terminal).unwrap_err().to_string().contains("unavailable on macOS"));
            assert_eq!(action.command_terminal, terminal);
        }
        for terminal in ["direct", "zsh", "zsh_hidden", "bash", "sh"] {
            assert!(validate_action(&crate::model::Action { kind: "Command".into(),
                command_terminal: terminal.into(), ..Default::default() }).is_ok());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn unavailable_mac_window_and_system_features_fail_without_permissions_or_side_effects() {
        for (kind, parameter) in [("Window", "Topmost"), ("Window", "Opacity"),
            ("WindowManager", "topmost"), ("ToggleTopmost", ""), ("WindowOpacity", "50")] {
            let action = crate::model::Action { kind: kind.into(), parameter: parameter.into(), ..Default::default() };
            assert!(validate_action(&action).unwrap_err().to_string().contains("does not provide a public API"));
        }
        for operation in ["topmost", "opacity"] {
            assert!(macos::window(operation, "").unwrap_err().to_string().contains("does not provide a public API"));
        }
        for preset in ["Windows_Terminal", "Cmd_Here", "PowerShell_Here", "ClipboardHistory", "AltTabSticky"] {
            let action = crate::model::Action { kind: "System".into(), parameter: preset.into(), ..Default::default() };
            assert!(validate_action(&action).unwrap_err().to_string().contains("not available on macOS"));
            assert!(macos::system(&preset.to_ascii_lowercase()).unwrap_err().to_string().contains("not available on macOS"));
            assert_eq!(action.parameter, preset);
        }
    }
}
