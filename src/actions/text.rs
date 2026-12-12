use anyhow::{ensure, Context, Result};
use std::time::Duration;

#[cfg(target_os = "macos")]
#[path = "clipboard_macos.rs"]
mod clipboard;
#[cfg(target_os = "windows")]
#[path = "clipboard_windows.rs"]
mod clipboard;

pub(super) fn owns_payload(generation: u64, text: Option<&str>, expected_generation: u64, payload: &str) -> bool {
    generation == expected_generation && text == Some(payload)
}

fn finish<T>(result: Result<T>, restore: Result<()>) -> Result<T> {
    match (result, restore) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error).context("Action completed but clipboard restoration failed"),
        (Err(error), Err(restore)) => Err(error).context(format!("Clipboard restoration also failed: {restore}")),
    }
}

pub(super) fn paste(payload: &str) -> Result<()> {
    ensure!(!payload.is_empty(), "Text must not be empty");
    let transaction = clipboard::begin(payload)?;
    let result = super::hotkey(if cfg!(target_os = "macos") { "Meta+V" } else { "Ctrl+V" });
    // shortcut: paste has no completion acknowledgement; increase this delay only for measured slow-target regressions.
    std::thread::sleep(Duration::from_millis(200));
    finish(result, transaction.restore(transaction.generation, payload))
}

fn require_native_selection(selection: Option<String>) -> Result<String> {
    let text = selection.context("Native text selection is unavailable. Check application permissions and select text in a supported control; clipboard copying is disabled for privacy")?;
    ensure!(!text.trim().is_empty(), "No selected text");
    Ok(text)
}

pub(super) fn selected_text() -> Result<String> {
    // Clipboard updates cannot prove that they originated from this action, so never copy to infer selection.
    require_native_selection(super::platform::selected_text()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restores_only_the_same_payload_and_generation() {
        assert!(owns_payload(10, Some("payload"), 10, "payload"));
        assert!(!owns_payload(11, Some("new copy"), 10, "payload"));
        assert!(!owns_payload(11, Some("payload"), 10, "payload"));
        assert!(!owns_payload(10, Some("new copy"), 10, "payload"));
        assert!(!owns_payload(10, None, 10, "payload"));
    }
    #[test]
    fn native_selection_requires_an_actual_nonempty_selection() {
        assert!(require_native_selection(None).unwrap_err().to_string().contains("clipboard copying is disabled"));
        for text in ["", " \n\t"] {
            assert_eq!(require_native_selection(Some(text.into())).unwrap_err().to_string(), "No selected text");
        }
        assert_eq!(require_native_selection(Some(" selected\n".into())).unwrap(), " selected\n");
    }
    #[test]
    fn restoration_errors_do_not_hide_injection_errors() {
        assert!(finish::<()>(Err(anyhow::anyhow!("injection failed")), Err(anyhow::anyhow!("restore failed"))).unwrap_err().to_string().contains("restore failed"));
    }
}
