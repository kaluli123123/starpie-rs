//! Build a ready-to-install package with:
//! `cargo run --manifest-path examples/sample-plugin/Cargo.toml --bin package`.
//! Install the printed package directory in StarPie, review its hash and native
//! code warning, enable it, and bind action `hello` with optional parameter `name`.
//! The packager adapts plugin.json to the current macOS/Windows library filename.

use std::{collections::BTreeMap, path::PathBuf};
use serde::Deserialize;
use serde_json::{Value, json};

#[repr(C)]
pub struct Buffer {
    pub pointer: *mut u8,
    pub length: usize,
}

fn buffer(value: Value) -> Buffer {
    let bytes = serde_json::to_vec(&value).expect("JSON values are serializable").into_boxed_slice();
    let length = bytes.len();
    Buffer { pointer: Box::into_raw(bytes) as *mut u8, length }
}

pub fn manifest() -> Value {
    let mut manifest: Value = serde_json::from_str(include_str!("../plugin.json")).expect("Bundled manifest is valid JSON");
    manifest["library"] = json!(if cfg!(target_os = "windows") { "starpie_sample.dll" } else { "libstarpie_sample.dylib" });
    manifest
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    action: String,
    params: BTreeMap<String, String>,
    data_dir: PathBuf,
    granted_capabilities: Vec<String>,
}

#[unsafe(no_mangle)]
pub extern "C" fn starpie_plugin_abi_version_v1() -> u32 { 1 }

#[unsafe(no_mangle)]
pub extern "C" fn starpie_plugin_describe_v1() -> Buffer { buffer(manifest()) }

/// # Safety
/// `input` must point to `length` readable bytes for the duration of this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn starpie_plugin_execute_v1(input: *const u8, length: usize) -> Buffer {
    if input.is_null() || length > 1024 * 1024 {
        return buffer(json!({"ok": false, "error": "Invalid input buffer"}));
    }
    let bytes = unsafe { std::slice::from_raw_parts(input, length) };
    match serde_json::from_slice::<Request>(bytes) {
        Ok(request) => buffer(run(request)),
        Err(_) => buffer(json!({"ok": false, "error": "Invalid action request JSON"})),
    }
}

fn run(request: Request) -> Value {
    if request.action != "hello" {
        return json!({"ok": false, "error": "Unknown action"});
    }
    if !request.granted_capabilities.is_empty() || !request.data_dir.is_absolute() {
        return json!({"ok": false, "error": "Unexpected host execution context"});
    }
    let name = request.params.get("name").map(String::as_str).unwrap_or("StarPie");
    json!({"ok": true, "output": format!("Hello, {name}! This action ran in a native Rust plugin worker.")})
}

/// # Safety
/// The pointer and length must be an unfreed buffer returned by this plugin.
/// Reconstruct the exact boxed slice: never free memory with the host allocator.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn starpie_plugin_free_v1(pointer: *mut u8, length: usize) {
    if !pointer.is_null() {
        unsafe { drop(Box::from_raw(std::ptr::slice_from_raw_parts_mut(pointer, length))) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greeting_and_error_use_the_real_abi() {
        let input = serde_json::to_vec(&json!({"action":"hello","params":{"name":"Rust"},"data_dir":std::env::temp_dir(),"granted_capabilities":[]})).unwrap();
        let returned = unsafe { starpie_plugin_execute_v1(input.as_ptr(), input.len()) };
        let result: Value = serde_json::from_slice(unsafe { std::slice::from_raw_parts(returned.pointer, returned.length) }).unwrap();
        assert_eq!(result["ok"], true);
        assert!(result["output"].as_str().unwrap().contains("Hello, Rust!"));
        unsafe { starpie_plugin_free_v1(returned.pointer, returned.length) };
        let returned = unsafe { starpie_plugin_execute_v1(std::ptr::null(), 0) };
        let result: Value = serde_json::from_slice(unsafe { std::slice::from_raw_parts(returned.pointer, returned.length) }).unwrap();
        assert_eq!(result["ok"], false);
        unsafe { starpie_plugin_free_v1(returned.pointer, returned.length) };
    }
}
