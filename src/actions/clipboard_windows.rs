use anyhow::{ensure, Context, Result};
use std::{ffi::c_void, ptr, time::Duration};
type Handle = *mut c_void;
#[link(name = "user32")]
unsafe extern "system" {
    fn OpenClipboard(owner: Handle) -> i32;
    fn CloseClipboard() -> i32;
    fn EmptyClipboard() -> i32;
    fn EnumClipboardFormats(format: u32) -> u32;
    fn GetClipboardData(format: u32) -> Handle;
    fn SetClipboardData(format: u32, memory: Handle) -> Handle;
    fn GetClipboardSequenceNumber() -> u32;
    fn CreateWindowExW(ex_style: u32, class: *const u16, name: *const u16, style: u32, x: i32, y: i32, width: i32, height: i32, parent: Handle, menu: Handle, instance: Handle, parameter: Handle) -> Handle;
    fn DestroyWindow(window: Handle) -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> Handle;
    fn GlobalFree(memory: Handle) -> Handle;
    fn GlobalLock(memory: Handle) -> Handle;
    fn GlobalUnlock(memory: Handle) -> i32;
    fn GlobalSize(memory: Handle) -> usize;
    fn SetLastError(error: u32);
    fn GetLastError() -> u32;
}
struct Lock;
impl Drop for Lock { fn drop(&mut self) { unsafe { CloseClipboard(); } } }
fn lock(owner: Handle) -> Result<Lock> {
    for _ in 0..20 {
        if unsafe { OpenClipboard(owner) } != 0 { return Ok(Lock); }
        std::thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("Clipboard is busy; try again")
}
struct Owner(Handle);
impl Drop for Owner { fn drop(&mut self) { unsafe { DestroyWindow(self.0); } } }
pub(super) struct Transaction { snapshot: Vec<(u32, Vec<u8>)>, owner: Owner, pub generation: u64 }
fn bytes(format: u32) -> Result<Vec<u8>> {
    let data = unsafe { GetClipboardData(format) };
    ensure!(!data.is_null(), "Cannot preserve clipboard data");
    let length = unsafe { GlobalSize(data) };
    ensure!(length != 0, "Clipboard contains a format that cannot safely be preserved; clipboard was not modified");
    let pointer = unsafe { GlobalLock(data) };
    ensure!(!pointer.is_null(), "Cannot read clipboard data");
    let result = unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), length) }.to_vec();
    unsafe { GlobalUnlock(data); }
    Ok(result)
}
fn set(format: u32, bytes: &[u8]) -> Result<()> {
    let memory = unsafe { GlobalAlloc(0x0002, bytes.len()) };
    ensure!(!memory.is_null(), "Cannot allocate clipboard data");
    let pointer = unsafe { GlobalLock(memory) };
    if pointer.is_null() { unsafe { GlobalFree(memory); } anyhow::bail!("Cannot write clipboard data"); }
    unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), pointer.cast(), bytes.len()); GlobalUnlock(memory); }
    if unsafe { SetClipboardData(format, memory) }.is_null() {
        unsafe { GlobalFree(memory); }
        anyhow::bail!("Windows rejected clipboard data");
    }
    Ok(())
}
fn text_locked() -> Result<Option<String>> {
    if unsafe { GetClipboardData(13) }.is_null() { return Ok(None); }
    let bytes = bytes(13)?;
    let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| u16::from_ne_bytes([pair[0], pair[1]])).take_while(|v| *v != 0).collect();
    Ok(Some(String::from_utf16(&units).context("Clipboard text is invalid UTF-16")?))
}
pub(super) fn begin(payload: &str) -> Result<Transaction> {
    ensure!(!payload.contains('\0'), "Clipboard text cannot contain NUL");
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let owner = Owner(unsafe { CreateWindowExW(0, class.as_ptr(), ptr::null(), 0, 0, 0, 0, 0, (-3isize) as Handle, ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) });
    ensure!(!owner.0.is_null(), "Cannot create clipboard owner window");
    let _lock = lock(owner.0)?;
    let mut snapshot = Vec::new();
    let mut format = 0;
    loop {
        unsafe { SetLastError(0); }
        format = unsafe { EnumClipboardFormats(format) };
        if format == 0 {
            ensure!(unsafe { GetLastError() } == 0, "Cannot enumerate clipboard formats");
            break;
        }
        ensure!(!matches!(format, 2 | 3 | 9 | 14 | 0x80 | 0x82 | 0x83 | 0x8E), "Clipboard contains a native handle format that cannot safely be preserved; clipboard was not modified");
        snapshot.push((format, bytes(format)?));
    }
    let units: Vec<u16> = payload.encode_utf16().chain(Some(0)).collect();
    let payload_bytes = unsafe { std::slice::from_raw_parts(units.as_ptr().cast::<u8>(), units.len() * 2) };
    ensure!(unsafe { EmptyClipboard() } != 0, "Cannot prepare clipboard text");
    let mut transaction = Transaction { snapshot, owner, generation: 0 };
    if let Err(error) = set(13, payload_bytes) {
        transaction.restore_locked()?;
        return Err(error);
    }
    transaction.generation = unsafe { GetClipboardSequenceNumber() } as u64;
    Ok(transaction)
}
impl Transaction {
    fn restore_locked(&self) -> Result<()> {
        ensure!(unsafe { EmptyClipboard() } != 0, "Cannot restore clipboard");
        for (format, bytes) in &self.snapshot { set(*format, bytes)?; }
        Ok(())
    }
    pub fn restore(&self, expected_generation: u64, payload: &str) -> Result<()> {
        let _lock = lock(self.owner.0)?;
        let text = text_locked()?;
        if super::owns_payload(unsafe { GetClipboardSequenceNumber() } as u64, text.as_deref(), expected_generation, payload) {
            self.restore_locked()?;
        }
        Ok(())
    }
}
