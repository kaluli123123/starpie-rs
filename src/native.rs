use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock, mpsc::Sender};

use anyhow::Result;

#[cfg(target_os = "macos")]
#[path = "native/macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "native/windows.rs"]
mod platform;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("StarPie native input supports macOS and Windows only");

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputKind {
    Move,
    Down(String),
    Up(String),
    KeyDown(String),
    KeyUp(String),
    Wheel(i32),
    Reset,
}

#[derive(Clone, Debug)]
pub struct InputEvent {
    pub kind: InputKind,
    pub position: Point,
    pub modifiers: [bool; 4],
    pub physical_key: u32,
    pub injected: bool,
    pub captured: bool,
    pub activation: Option<Activation>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub name: String,
    pub physical_key: u32,
    pub modifiers: [bool; 4],
}

#[derive(Clone, Debug, Default)]
pub struct Context {
    pub process: String,
    pub title: String,
    pub fullscreen: bool,
}

#[derive(Clone, Debug)]
pub struct Activation {
    pub config: Arc<crate::model::Config>,
    pub profile: usize,
    pub trigger: crate::model::Trigger,
    pub gesture: bool,
    pub started: std::time::Instant,
}

#[derive(Clone, Debug)]
pub struct HookPolicy {
    pub trigger: crate::model::Trigger,
    pub config: Arc<crate::model::Config>,
    pub gesture_enabled: bool,
    pub gesture_button: String,
    pub paused: bool,
    pub disable_on_ctrl: bool,
    pub disable_on_shift: bool,
    pub disable_on_alt: bool,
    pub disable_on_full_screen: bool,
    pub isolation_mode: String,
    pub blacklist: Vec<String>,
    pub whitelist: Vec<String>,
    pub wheel_active: bool,
    pub layer_switch_key: String,
}

pub struct Hooks { _platform: platform::Hooks }

impl Hooks {
    pub fn start(policy: Arc<RwLock<HookPolicy>>, sender: Sender<InputEvent>) -> Result<Self> {
        platform::Hooks::start(policy, sender).map(|hooks| Self { _platform: hooks })
    }
}

pub fn context() -> Result<Context> { platform::context() }
pub fn permission_status() -> String { platform::permission_status() }
pub fn request_permissions() -> Result<()> { platform::request_permissions() }
pub fn set_autostart(enabled: bool) -> Result<()> { platform::set_autostart(enabled) }
pub fn autostart_enabled() -> Result<bool> { platform::autostart_enabled() }
pub fn replay_click(button: &str, point: Point) -> Result<()> {
    anyhow::ensure!(point.x.is_finite() && point.y.is_finite(), "Invalid click coordinates");
    anyhow::ensure!(matches!(button, "LeftButton" | "RightButton" | "MiddleButton" | "XButton1" | "XButton2"), "Unknown mouse button: {button}");
    platform::replay_click(button, point)
}

pub fn replay_key(key: &KeyPress) -> Result<()> { platform::replay_key(key) }

pub(crate) fn recording_system_modifier() -> bool {
    #[cfg(target_os = "windows")]
    { platform::recording_system_modifier() }
    #[cfg(not(target_os = "windows"))]
    { false }
}

pub(crate) fn replay_key_with(
    key: &KeyPress, current: [bool; 4], modifier_codes: [u32; 4], release_key: bool,
    mut emit: impl FnMut(u32, bool) -> Result<()>,
) -> Result<()> {
    let mut added = [false; 4];
    let result = (|| {
        for index in 0..4 {
            if key.modifiers[index] && !current[index] && key.name != ["Ctrl", "Shift", "Alt", "Meta"][index] {
                emit(modifier_codes[index], true)?;
                added[index] = true;
            }
        }
        emit(key.physical_key, true)?;
        if release_key {
            if let Err(error) = emit(key.physical_key, false) {
                let _ = emit(key.physical_key, false);
                return Err(error);
            }
        }
        Ok(())
    })();
    let mut cleanup_error = None;
    for index in (0..4).rev() {
        if added[index] && let Err(error) = emit(modifier_codes[index], false) {
            let _ = emit(modifier_codes[index], false);
            cleanup_error.get_or_insert(error);
        }
    }
    result?;
    if let Some(error) = cleanup_error { return Err(error); }
    Ok(())
}

pub fn application_icon(path: &str) -> Result<(u32, u32, Vec<u8>)> {
    anyhow::ensure!(!path.is_empty(), "Application icon path is empty");
    std::fs::metadata(path).map_err(|error| anyhow::anyhow!("Cannot read application icon source {path}: {error}"))?;
    platform::application_icon(path)
}

fn unpremultiply_rgba(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) {
        let alpha = pixel[3] as u32;
        if alpha == 0 { pixel[..3].fill(0); }
        else if alpha < 255 {
            for component in &mut pixel[..3] { *component = ((*component as u32 * 255 + alpha / 2) / alpha).min(255) as u8; }
        }
    }
}

const INJECTION_MARKER: u64 = 0x5354_4152;

struct Handler {
    policy: Arc<RwLock<HookPolicy>>,
    sender: Sender<InputEvent>,
    mouse: HashMap<String, Point>,
    keys: HashMap<u32, KeyPress>,
    pressed_keys: HashSet<u32>,
}

impl Handler {
    fn new(policy: Arc<RwLock<HookPolicy>>, sender: Sender<InputEvent>) -> Self {
        Self { policy, sender, mouse: HashMap::new(), keys: HashMap::new(), pressed_keys: HashSet::new() }
    }

    // A press owns its release even if settings or the foreground application change.
    fn event(&mut self, event: InputEvent, physical_key: u32) -> bool {
        self.event_with_context(event, physical_key, context)
    }

    fn event_with_context(&mut self, mut event: InputEvent, physical_key: u32, foreground: impl FnOnce() -> Result<Context>) -> bool {
        if event.injected { return false; }
        event.physical_key = physical_key;
        let (name, keyboard, down) = match &event.kind {
            InputKind::Down(name) => (name, false, true),
            InputKind::Up(name) => (name, false, false),
            InputKind::KeyDown(name) => (name, true, true),
            InputKind::KeyUp(name) => (name, true, false),
            InputKind::Wheel(_) => {
                let captured = self.policy.try_read().ok().is_some_and(|policy|
                    !policy.paused && policy.wheel_active && policy.layer_switch_key.eq_ignore_ascii_case("Wheel"));
                event.captured = captured;
                return self.sender.send(event).is_ok() && captured;
            }
            _ => { let _ = self.sender.send(event); return false; }
        };
        let held = if keyboard { self.keys.contains_key(&physical_key) } else { self.mouse.contains_key(name) };
        if keyboard {
            if down && !self.pressed_keys.insert(physical_key) { return held; }
            if !down { self.pressed_keys.remove(&physical_key); }
        }
        if down && held { return true; }
        if !down {
            let owned_key = if keyboard { self.keys.remove(&physical_key) } else { self.mouse.remove(name); None };
            event.captured = held;
            if let Err(error) = self.sender.send(event) {
                if held {
                    let event = error.0;
                    let result = match (&event.kind, &owned_key) {
                        (InputKind::KeyUp(_), Some(key)) => replay_key(key),
                        (InputKind::Up(name), _) => replay_click(name, event.position),
                        _ => Ok(()),
                    };
                    if let Err(error) = result { eprintln!("Cannot restore captured input: {error:#}"); }
                }
            }
            return held;
        }
        let mut activation = None;
        let permitted = self.policy.try_read().ok().is_some_and(|policy| {
            if !policy.paused && policy.wheel_active && keyboard
                && (name == "Escape" || name.eq_ignore_ascii_case(&policy.layer_switch_key)) { return true; }
            if !policy.matches(&event.kind, event.modifiers) { return false; }
            let Ok(context) = foreground() else { return false; };
            let Some((profile, trigger, gesture)) = policy.select(&event.kind, event.modifiers, &context.process) else { return false; };
            if !policy.permits_trigger(&context, event.modifiers, trigger) { return false; }
            activation = Some(Activation { config: Arc::clone(&policy.config), profile, trigger: trigger.clone(), gesture, started: std::time::Instant::now() });
            true
        });
        event.activation = activation;
        event.captured = permitted;
        if permitted {
            if keyboard { self.keys.insert(physical_key, KeyPress { name: name.clone(), physical_key, modifiers: event.modifiers }); }
            else { self.mouse.insert(name.clone(), event.position); }
        }
        if let Err(error) = self.sender.send(event) {
            if keyboard { self.keys.remove(&physical_key); }
            else if let InputKind::Down(name) = &error.0.kind { self.mouse.remove(name); }
            return false;
        }
        permitted
    }

    fn restore_pending(&mut self) {
        self.restore_pending_with(platform::restore_mouse, platform::restore_key);
    }

    fn restore_pending_with(
        &mut self,
        mut restore_mouse: impl FnMut(&str, Point) -> Result<()>,
        mut restore_key: impl FnMut(&KeyPress) -> Result<()>,
    ) {
        // A release can race shutdown: restore the physical hold, or a complete click if already released.
        for (name, point) in self.mouse.drain() {
            if let Err(error) = restore_mouse(&name, point) {
                eprintln!("Cannot restore held mouse button: {error:#}");
            }
        }
        for (_, key) in self.keys.drain() {
            if let Err(error) = restore_key(&key) {
                eprintln!("Cannot restore held key: {error:#}");
            }
        }
        // The queue preserves ordering with releases; the GUI must retire its old capture ownership too.
        let _ = self.sender.send(InputEvent { kind: InputKind::Reset, position: Point::default(),
            modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None });
    }
}

impl Drop for Handler {
    fn drop(&mut self) { self.restore_pending(); }
}

impl HookPolicy {
    fn matches(&self, kind: &InputKind, modifiers: [bool; 4]) -> bool {
        !self.paused && ((self.gesture_enabled && matches!(kind, InputKind::Down(button) if button.eq_ignore_ascii_case(&self.gesture_button)))
            || trigger_matches(&self.trigger, kind, modifiers)
            || self.config.profiles.iter().any(|profile| trigger_matches(profile.trigger.as_ref().unwrap_or(&self.trigger), kind, modifiers)))
    }

    fn select(&self, kind: &InputKind, modifiers: [bool; 4], process: &str) -> Option<(usize, &crate::model::Trigger, bool)> {
        if self.paused { return None; }
        let mut selected = None;
        let mut rank = None;
        let mut ambiguous = false;
        for (index, profile) in self.config.profiles.iter().enumerate() {
            let global = profile.process_name.eq_ignore_ascii_case("Global");
            if !global && !profile.matches_process(process) { continue; }
            let trigger = profile.trigger.as_ref().unwrap_or(&self.trigger);
            if !trigger_matches(trigger, kind, modifiers) { continue; }
            let specificity = [trigger.require_ctrl, trigger.require_shift, trigger.require_alt, trigger.require_win].into_iter().filter(|value| *value).count();
            let candidate_rank = (!global, specificity);
            if rank.is_none_or(|rank| candidate_rank > rank) {
                selected = Some((index, trigger, false)); rank = Some(candidate_rank); ambiguous = false;
            } else if rank == Some(candidate_rank) { ambiguous = true; }
        }
        if selected.is_none() && trigger_matches(&self.trigger, kind, modifiers) {
            selected = self.config.profiles.iter().position(|profile| profile.process_name.eq_ignore_ascii_case("Global"))
                .map(|profile| (profile, &self.trigger, false));
        }
        let gesture = self.gesture_enabled && matches!(kind, InputKind::Down(button) if button.eq_ignore_ascii_case(&self.gesture_button));
        if gesture && selected.is_some() { return None; }
        if gesture { return Some((self.config.profile_index(process), &self.trigger, true)); }
        if ambiguous { None } else { selected }
    }

    #[cfg(test)]
    fn permits(&self, context: &Context, modifiers: [bool; 4]) -> bool {
        self.permits_trigger(context, modifiers, &self.trigger)
    }

    fn permits_trigger(&self, context: &Context, modifiers: [bool; 4], trigger: &crate::model::Trigger) -> bool {
        if self.paused || (self.disable_on_ctrl && modifiers[0] && !trigger.require_ctrl)
            || (self.disable_on_shift && modifiers[1] && !trigger.require_shift)
            || (self.disable_on_alt && modifiers[2] && !trigger.require_alt) { return false; }
        let listed = |list: &[String]| list.iter().any(|item| crate::model::process_matches(item, &context.process));
        let whitelisted = listed(&self.whitelist);
        if self.isolation_mode.eq_ignore_ascii_case("Whitelist") {
            if !whitelisted { return false; }
        } else if listed(&self.blacklist) { return false; }
        !(self.disable_on_full_screen && context.fullscreen && !whitelisted)
    }
}

pub(crate) fn trigger_conflicts(config: &crate::model::Config) -> Vec<(usize, usize)> {
    let mut conflicts = Vec::new();
    for (left, a) in config.profiles.iter().enumerate() {
        for (right, b) in config.profiles.iter().enumerate().skip(left + 1) {
            let global_a = a.process_name.eq_ignore_ascii_case("Global");
            let global_b = b.process_name.eq_ignore_ascii_case("Global");
            if global_a != global_b { continue; }
            let bindings = if a.bound_processes.trim().is_empty() { &a.process_name } else { &a.bound_processes };
            if !global_a && !bindings.split([',', ';', '\n', '，', '；']).any(|process| b.matches_process(process)) { continue; }
            let a = a.trigger.as_ref().unwrap_or(&config.trigger);
            let b = b.trigger.as_ref().unwrap_or(&config.trigger);
            let modifiers = [a.require_ctrl, a.require_shift, a.require_alt, a.require_win];
            let other_modifiers = [b.require_ctrl, b.require_shift, b.require_alt, b.require_win];
            if modifiers.iter().filter(|value| **value).count() != other_modifiers.iter().filter(|value| **value).count() { continue; }
            let modifiers = std::array::from_fn(|index| modifiers[index] || other_modifiers[index]);
            let kind = if a.trigger_type.is_empty() || a.trigger_type.eq_ignore_ascii_case("Mouse") {
                InputKind::Down(a.mouse_button.clone())
            } else {
                InputKind::KeyDown(if a.vk_code != 0 { virtual_key_name(a.vk_code) } else { normalize_key(&a.key) })
            };
            if trigger_matches(b, &kind, modifiers) { conflicts.push((left, right)); }
        }
    }
    conflicts
}

pub(crate) fn trigger_matches(trigger: &crate::model::Trigger, kind: &InputKind, modifiers: [bool; 4]) -> bool {
    let required = [trigger.require_ctrl, trigger.require_shift, trigger.require_alt, trigger.require_win];
    if required.iter().zip(modifiers).any(|(required, pressed)| *required && !pressed) { return false; }
    match kind {
        InputKind::Down(button) => (trigger.trigger_type.is_empty() || trigger.trigger_type.eq_ignore_ascii_case("Mouse"))
            && button.eq_ignore_ascii_case(&trigger.mouse_button),
        InputKind::KeyDown(key) => (trigger.trigger_type.eq_ignore_ascii_case("Keyboard") || trigger.trigger_type.eq_ignore_ascii_case("Key"))
            && key.eq_ignore_ascii_case(&if trigger.vk_code != 0 { virtual_key_name(trigger.vk_code) } else { normalize_key(&trigger.key) }),
        _ => false,
    }
}


fn normalize_key(key: &str) -> String {
    match key.trim().to_ascii_lowercase().as_str() {
        "control" | "ctrl" | "⌃" => "Ctrl".into(),
        "shift" | "⇧" => "Shift".into(),
        "option" | "alt" | "⌥" => "Alt".into(),
        "win" | "windows" | "command" | "cmd" | "meta" | "⌘" => "Meta".into(),
        "escape" | "esc" => "Escape".into(),
        "tab" => "Tab".into(),
        "arrowleft" => "Left".into(), "arrowright" => "Right".into(),
        "arrowup" => "Up".into(), "arrowdown" => "Down".into(),
        "space" => "Space".into(),
        "enter" | "return" => "Enter".into(),
        other => other.to_ascii_uppercase(),
    }
}

pub(crate) fn virtual_key_name(code: u32) -> String {
    match code {
        8 => "Backspace".into(), 9 => "Tab".into(), 13 => "Enter".into(),
        16 | 160 | 161 => "Shift".into(), 17 | 162 | 163 => "Ctrl".into(),
        18 | 164 | 165 => "Alt".into(), 27 => "Escape".into(), 32 => "Space".into(),
        33 => "PageUp".into(), 34 => "PageDown".into(), 35 => "End".into(), 36 => "Home".into(),
        37 => "Left".into(), 38 => "Up".into(), 39 => "Right".into(), 40 => "Down".into(),
        45 => "Insert".into(), 46 => "Delete".into(), 91 | 92 => "Meta".into(),
        48..=57 | 65..=90 => char::from_u32(code).unwrap().to_string(),
        112..=135 => format!("F{}", code - 111),
        96..=105 => char::from_u32(code - 96 + 48).unwrap().to_string(),
        20 => "CapsLock".into(), 106 => "Multiply".into(), 107 => "Add".into(), 109 => "Subtract".into(),
        110 => "Decimal".into(), 111 => "Divide".into(), 144 => "NumLock".into(), 145 => "ScrollLock".into(),
        186 => ";".into(), 187 => "=".into(), 188 => ",".into(), 189 => "-".into(), 190 => ".".into(),
        191 => "/".into(), 192 => "`".into(), 219 => "[".into(), 220 => "\\".into(), 221 => "]".into(), 222 => "'".into(),
        _ => format!("VK{code}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_icon_pixels_use_straight_alpha() {
        let mut pixels = [32, 16, 8, 128, 77, 66, 55, 0, 12, 34, 56, 255];
        unpremultiply_rgba(&mut pixels);
        assert_eq!(pixels, [64, 32, 16, 128, 0, 0, 0, 0, 12, 34, 56, 255]);
        assert!(application_icon("").is_err());
    }

    use super::*;
    struct TestHandler(Handler);
    impl TestHandler {
        fn event(&mut self, event: InputEvent, physical_key: u32) -> bool { self.0.event(event, physical_key) }
    }
    impl Drop for TestHandler {
        fn drop(&mut self) {
            // Unit-test failures must never inject real operating-system input.
            self.0.mouse.clear();
            self.0.keys.clear();
        }
    }
    fn policy() -> HookPolicy {
        let mut trigger = crate::model::Trigger::default();
        trigger.trigger_type = "Mouse".into(); trigger.mouse_button = "RightButton".into();
        HookPolicy { trigger, config: Arc::new(crate::model::Config::default()), gesture_enabled: false, gesture_button: "XButton1".into(), paused: false,
            disable_on_ctrl: false, disable_on_shift: false, disable_on_alt: false, disable_on_full_screen: true,
            isolation_mode: "Blacklist".into(), blacklist: vec!["blocked.exe".into()], whitelist: vec!["allowed".into()],
            wheel_active: false, layer_switch_key: "Tab".into() }
    }
    #[test]
    fn isolation_and_whitelist_fullscreen_exception() {
        let mut policy = policy();
        assert!(!policy.permits(&Context { process: "BLOCKED.EXE".into(), ..Context::default() }, [false; 4]));
        assert!(policy.permits(&Context { process: "allowed.exe".into(), fullscreen: true, ..Context::default() }, [false; 4]));
        policy.isolation_mode = "Whitelist".into();
        assert!(!policy.permits(&Context { process: "other".into(), ..Context::default() }, [false; 4]));
    }
    #[test]
    fn ordinary_buttons_and_required_modifiers_pass() {
        let mut policy = policy();
        assert!(!policy.matches(&InputKind::Down("LeftButton".into()), [false; 4]));
        policy.trigger.require_ctrl = true;
        assert!(!policy.matches(&InputKind::Down("RightButton".into()), [false; 4]));
        assert!(policy.matches(&InputKind::Down("RightButton".into()), [true, false, false, false]));
        policy.paused = true;
        assert!(!policy.matches(&InputKind::Down("RightButton".into()), [true; 4]));
    }
    #[test]
    fn key_names_are_platform_independent() {
        assert_eq!(virtual_key_name(91), "Meta");
        assert_eq!(virtual_key_name(65), "A");
        assert_eq!(normalize_key("Command"), "Meta");
        assert!(crate::model::process_matches("浏览器", "浏览器"));
    }
    #[test]
    fn capture_metadata_keeps_releases_paired_after_pause() {
        let mut configuration = policy();
        configuration.wheel_active = true;
        let policy = Arc::new(RwLock::new(configuration));
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::clone(&policy), sender));
        let event = |kind| InputEvent { kind, position: Point::default(), modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(handler.event(event(InputKind::KeyDown("Escape".into())), 53));
        assert!(receiver.recv().unwrap().captured);
        policy.write().unwrap().paused = true;
        assert!(handler.event(event(InputKind::KeyUp("Escape".into())), 53));
        assert!(receiver.recv().unwrap().captured);
        assert!(!handler.event(event(InputKind::Down("LeftButton".into())), 0));
        assert!(!receiver.recv().unwrap().captured);
    }

    #[test]
    fn a_preexisting_key_is_not_captured_on_autorepeat() {
        let policy = Arc::new(RwLock::new(policy()));
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::clone(&policy), sender));
        let event = |kind| InputEvent { kind, position: Point::default(), modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(!handler.event(event(InputKind::KeyDown("Tab".into())), 48));
        assert!(!receiver.recv().unwrap().captured);
        policy.write().unwrap().wheel_active = true;
        assert!(!handler.event(event(InputKind::KeyDown("Tab".into())), 48));
        assert!(!handler.event(event(InputKind::KeyUp("Tab".into())), 48));
        assert!(!receiver.recv().unwrap().captured);
    }

    #[test]
    fn required_modifier_is_not_blocked_by_its_isolation_option() {
        let mut policy = policy();
        policy.disable_on_ctrl = true;
        assert!(!policy.permits(&Context::default(), [true, false, false, false]));
        policy.trigger.require_ctrl = true;
        assert!(policy.permits(&Context::default(), [true, false, false, false]));
    }

    #[test]
    fn wheel_capture_is_limited_to_an_active_wheel() {
        let mut configuration = policy();
        configuration.wheel_active = true;
        configuration.layer_switch_key = "Wheel".into();
        let policy = Arc::new(RwLock::new(configuration));
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::clone(&policy), sender));
        let event = || InputEvent { kind: InputKind::Wheel(120), position: Point::default(),
            modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(handler.event(event(), 0));
        assert!(receiver.recv().unwrap().captured);
        policy.write().unwrap().paused = true;
        assert!(!handler.event(event(), 0));
        assert!(!receiver.recv().unwrap().captured);
    }

    #[test]
    fn restoring_capture_notifies_gui_before_uncaptured_releases() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::new(RwLock::new(policy())), sender));
        let point = Point { x: 12.0, y: 34.0 };
        handler.0.mouse.insert("RightButton".into(), point);
        handler.0.keys.insert(53, KeyPress { name: "Escape".into(), physical_key: 53, modifiers: [false; 4] });
        handler.0.pressed_keys.insert(53);
        let mut restored_mouse = Vec::new();
        let mut restored_keys = Vec::new();
        handler.0.restore_pending_with(
            |name, position| {
                assert!(receiver.try_recv().is_err());
                restored_mouse.push((name.to_owned(), position));
                Ok(())
            },
            |key| {
                assert!(receiver.try_recv().is_err());
                restored_keys.push(key.physical_key);
                Ok(())
            },
        );
        assert_eq!(restored_mouse, [("RightButton".into(), point)]);
        assert_eq!(restored_keys, [53]);
        assert_eq!(receiver.recv().unwrap().kind, InputKind::Reset);
        assert!(handler.0.mouse.is_empty());
        assert!(handler.0.keys.is_empty());
        let event = |kind| InputEvent { kind, position: point, modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(!handler.event(event(InputKind::KeyDown("Escape".into())), 53));
        assert!(receiver.try_recv().is_err());
        for (kind, code) in [(InputKind::Up("RightButton".into()), 0), (InputKind::KeyUp("Escape".into()), 53)] {
            assert!(!handler.event(event(kind.clone()), code));
            let release = receiver.recv().unwrap();
            assert_eq!(release.kind, kind);
            assert!(!release.captured);
        }
        handler.0.restore_pending_with(|_, _| panic!("mouse restored twice"), |_| panic!("key restored twice"));
        assert_eq!(receiver.recv().unwrap().kind, InputKind::Reset);
    }
    #[test]
    fn scoped_shortcuts_select_named_wheels_and_global_fallback_without_ambiguity() {
        let mut policy = policy();
        let mut config = crate::model::Config::default();
        let key = |name: &str| crate::model::Trigger { trigger_type: "Keyboard".into(), key: name.into(),
            mode: Some(crate::model::TriggerMode::Immediate), ..crate::model::Trigger::default() };
        config.profiles.push(crate::model::Profile { process_name: "editor".into(), display_name: "Edit".into(), trigger: Some(key("F8")), ..Default::default() });
        config.profiles.push(crate::model::Profile { process_name: "editor".into(), display_name: "Tools".into(), trigger: Some(key("F9")), ..Default::default() });
        policy.config = Arc::new(config);
        assert_eq!(policy.select(&InputKind::KeyDown("F8".into()), [false; 4], "/Applications/editor.app").unwrap().0, 1);
        assert_eq!(policy.select(&InputKind::KeyDown("F9".into()), [false; 4], "EDITOR.exe").unwrap().0, 2);
        assert!(policy.select(&InputKind::KeyDown("F8".into()), [false; 4], "other").is_none());
        assert_eq!(policy.select(&InputKind::Down("RightButton".into()), [false; 4], "editor").unwrap().0, 0);
        let config = Arc::make_mut(&mut policy.config);
        config.profiles[2].trigger = config.profiles[1].trigger.clone();
        assert_eq!(trigger_conflicts(config), [(1, 2)]);
        assert!(policy.select(&InputKind::KeyDown("F8".into()), [false; 4], "editor").is_none());
        assert!(policy.select(&InputKind::Down("LeftButton".into()), [false; 4], "editor").is_none());
    }

    #[test]
    fn physical_press_snapshots_profile_and_release_survives_policy_and_focus_changes() {
        let mut policy_value = policy();
        let mut config = crate::model::Config::default();
        config.profiles.push(crate::model::Profile { process_name: "editor".into(), display_name: "Editor".into(), ..Default::default() });
        policy_value.config = Arc::new(config);
        let policy = Arc::new(RwLock::new(policy_value));
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::clone(&policy), sender));
        let event = |kind| InputEvent { kind, position: Point::default(), modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(handler.0.event_with_context(event(InputKind::Down("RightButton".into())), 0,
            || Ok(Context { process: "editor".into(), ..Default::default() })));
        let down = receiver.recv().unwrap();
        let capture = down.activation.unwrap();
        assert_eq!(capture.profile, 1);
        { let mut policy = policy.write().unwrap(); policy.paused = true; policy.config = Arc::new(crate::model::Config::default()); }
        assert_eq!(capture.config.profiles[capture.profile].display_name, "Editor");
        assert!(handler.0.event_with_context(event(InputKind::Up("RightButton".into())), 0, || panic!("release must not query foreground")));
        assert!(receiver.recv().unwrap().captured);
        assert!(!handler.0.event_with_context(event(InputKind::Up("RightButton".into())), 0, || panic!("unowned release must pass through")));
        assert!(!receiver.recv().unwrap().captured);
    }

    #[test]
    fn permission_context_failure_passes_through_and_recovery_does_not_leave_capture() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::new(RwLock::new(policy())), sender));
        let event = |kind| InputEvent { kind, position: Point::default(), modifiers: [false; 4], physical_key: 0, injected: false, captured: false, activation: None };
        assert!(!handler.0.event_with_context(event(InputKind::Down("LeftButton".into())), 0, || panic!("ordinary input must not query foreground")));
        assert!(!receiver.recv().unwrap().captured);
        assert!(!handler.0.event_with_context(event(InputKind::Down("RightButton".into())), 0,
            || Err(anyhow::anyhow!("permission unavailable"))));
        assert!(!receiver.recv().unwrap().captured);
        assert!(handler.0.mouse.is_empty());
        assert!(!handler.0.event_with_context(event(InputKind::Up("RightButton".into())), 0, || panic!("release must not query foreground")));
        assert!(!receiver.recv().unwrap().captured);
        assert!(handler.0.event_with_context(event(InputKind::Down("RightButton".into())), 0, || Ok(Context::default())));
        assert!(receiver.recv().unwrap().activation.is_some());
        let mut restored = Vec::new();
        handler.0.restore_pending_with(|name, _| { restored.push(name.to_owned()); Ok(()) }, |_| panic!("no held key"));
        assert_eq!(restored, ["RightButton"]);
        assert_eq!(receiver.recv().unwrap().kind, InputKind::Reset);
        assert!(!handler.0.event_with_context(event(InputKind::Up("RightButton".into())), 0, || panic!("reset release must pass through")));
        assert!(!receiver.recv().unwrap().captured);
    }

    #[test]
    fn explicit_modifier_requirements_override_default_and_respect_isolation() {
        let mut policy = policy();
        let mut config = crate::model::Config::default();
        let trigger = crate::model::Trigger { require_ctrl: true, ..Default::default() };
        config.profiles.push(crate::model::Profile { process_name: "editor".into(), trigger: Some(trigger), ..Default::default() });
        policy.config = Arc::new(config);
        policy.disable_on_ctrl = true;
        let context = Context { process: "editor".into(), ..Default::default() };
        let modifiers = [true, false, false, false];
        let (profile, trigger, _) = policy.select(&InputKind::Down("RightButton".into()), modifiers, &context.process).unwrap();
        assert_eq!(profile, 1);
        assert!(policy.permits_trigger(&context, modifiers, trigger));
        assert!(!policy.permits_trigger(&Context { process: "blocked".into(), ..Default::default() }, modifiers, trigger));
        assert_eq!(policy.select(&InputKind::Down("RightButton".into()), [false; 4], "editor").unwrap().0, 0);
        assert!(trigger_conflicts(&policy.config).is_empty());
        policy.gesture_enabled = true;
        policy.gesture_button = "RightButton".into();
        assert!(policy.select(&InputKind::Down("RightButton".into()), modifiers, "editor").is_none());
    }

    #[test]
    fn isolation_uses_the_same_application_matching_as_profile_selection() {
        let mut policy = policy();
        policy.blacklist = vec!["Editor.app".into()];
        let context = Context { process: "/Applications/EDITOR".into(), ..Default::default() };
        assert!(crate::model::process_matches("Editor.app", &context.process));
        assert!(!policy.permits(&context, [false; 4]));
    }

    #[test]
    fn named_global_wheels_keep_default_fallback_and_report_overlapping_modifiers() {
        let mut policy = policy();
        let mut config = crate::model::Config::default();
        let key = |name: &str| crate::model::Trigger { trigger_type: "Keyboard".into(), key: name.into(), ..Default::default() };
        config.profiles[0].trigger = Some(key("F8"));
        config.profiles.push(crate::model::Profile { display_name: "Tools".into(), trigger: Some(key("F9")), ..Default::default() });
        policy.config = Arc::new(config);
        assert_eq!(policy.select(&InputKind::KeyDown("F8".into()), [false; 4], "anything").unwrap().0, 0);
        assert_eq!(policy.select(&InputKind::KeyDown("F9".into()), [false; 4], "anything").unwrap().0, 1);
        assert_eq!(policy.select(&InputKind::Down("RightButton".into()), [false; 4], "anything").unwrap().0, 0);
        let config = Arc::make_mut(&mut policy.config);
        config.profiles[0].trigger.as_mut().unwrap().require_ctrl = true;
        config.profiles[1].trigger = Some(crate::model::Trigger { require_shift: true, ..key("F8") });
        assert_eq!(trigger_conflicts(config), [(0, 1)]);
        assert!(policy.select(&InputKind::KeyDown("F8".into()), [true, true, false, false], "anything").is_none());
    }

    #[test]
    fn replay_uses_the_original_modifier_side_and_cleans_up_only_added_modifiers() {
        let key = KeyPress { name: "Shift".into(), physical_key: 60, modifiers: [false, true, false, false] };
        let mut emitted = Vec::new();
        replay_key_with(&key, [false; 4], [59, 56, 58, 55], true,
            |code, down| { emitted.push((code, down)); Ok(()) }).unwrap();
        assert_eq!(emitted, [(60, true), (60, false)]);
        let key = KeyPress { name: "F8".into(), physical_key: 100, modifiers: [true, true, false, false] };
        emitted.clear();
        assert!(replay_key_with(&key, [false, true, false, false], [59, 56, 58, 55], true, |code, down| {
            emitted.push((code, down));
            if code == 100 { anyhow::bail!("injection rejected"); }
            Ok(())
        }).is_err());
        assert_eq!(emitted, [(59, true), (100, true), (59, false)]);
    }

    #[test]
    fn replay_keeps_each_physical_modifier_side_and_restores_the_complete_chord() {
        for (name, left, right, index) in [
            ("Ctrl", 59, 62, 0), ("Shift", 56, 60, 1),
            ("Alt", 58, 61, 2), ("Meta", 55, 54, 3),
        ] {
            for physical_key in [left, right] {
                let mut modifiers = [false; 4];
                modifiers[index] = true;
                let key = KeyPress { name: name.into(), physical_key, modifiers };
                let mut events = Vec::new();
                replay_key_with(&key, [false; 4], [59, 56, 58, 55], true,
                    |code, down| { events.push((code, down)); Ok(()) }).unwrap();
                assert_eq!(events, [(physical_key, true), (physical_key, false)]);
            }
        }
        let key = KeyPress { name: "F8".into(), physical_key: 100, modifiers: [true; 4] };
        let mut events = Vec::new();
        replay_key_with(&key, [false; 4], [59, 56, 58, 55], true,
            |code, down| { events.push((code, down)); Ok(()) }).unwrap();
        assert_eq!(events, [(59, true), (56, true), (58, true), (55, true),
            (100, true), (100, false), (55, false), (58, false), (56, false), (59, false)]);
    }

    #[test]
    fn trigger_modifier_aliases_do_not_merge_control_and_command() {
        for alias in ["Ctrl", "Control", "⌃"] { assert_eq!(normalize_key(alias), "Ctrl"); }
        for alias in ["Cmd", "Command", "Win", "Windows", "Meta", "⌘"] { assert_eq!(normalize_key(alias), "Meta"); }
        for alias in ["Alt", "Option", "⌥"] { assert_eq!(normalize_key(alias), "Alt"); }
        for alias in ["Shift", "⇧"] { assert_eq!(normalize_key(alias), "Shift"); }
        for code in [17, 162, 163] { assert_eq!(virtual_key_name(code), "Ctrl"); }
        for code in [91, 92] { assert_eq!(virtual_key_name(code), "Meta"); }
    }

    #[test]
    fn hook_reset_preserves_the_captured_chord_and_physical_key() {
        let mut policy = policy();
        policy.trigger.trigger_type = "Keyboard".into();
        policy.trigger.key = "F8".into();
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut handler = TestHandler(Handler::new(Arc::new(RwLock::new(policy)), sender));
        let event = InputEvent { kind: InputKind::KeyDown("F8".into()), position: Point::default(),
            modifiers: [true, false, false, false], physical_key: 100, injected: false, captured: false, activation: None };
        assert!(handler.0.event_with_context(event, 100, || Ok(Context::default())));
        assert_eq!(receiver.recv().unwrap().physical_key, 100);
        let mut restored = Vec::new();
        handler.0.restore_pending_with(|_, _| panic!("no mouse input"), |key| { restored.push(key.clone()); Ok(()) });
        assert_eq!(restored, [KeyPress { name: "F8".into(), physical_key: 100, modifiers: [true, false, false, false] }]);
        assert_eq!(receiver.recv().unwrap().kind, InputKind::Reset);
        assert!(handler.0.keys.is_empty());
    }

}
