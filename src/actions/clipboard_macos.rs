use anyhow::{ensure, Context, Result};
use objc2::{msg_send, rc::{autoreleasepool, Retained}, runtime::{AnyClass, AnyObject, Bool}};
use objc2_foundation::NSString;

type Item = Vec<(Retained<AnyObject>, Retained<AnyObject>)>;
pub(super) struct Transaction { snapshot: Vec<Item>, pub generation: u64 }

fn pasteboard() -> Result<Retained<AnyObject>> {
    let class = AnyClass::get(c"NSPasteboard").context("NSPasteboard is unavailable")?;
    Ok(unsafe { msg_send![class, generalPasteboard] })
}
fn generation(board: &AnyObject) -> u64 { let value: isize = unsafe { msg_send![board, changeCount] }; value as u64 }
fn read_text(board: &AnyObject) -> Option<String> {
    let kind = NSString::from_str("public.utf8-plain-text");
    let text: Option<Retained<NSString>> = unsafe { msg_send![board, stringForType: &*kind] };
    text.map(|text| text.to_string())
}

pub(super) fn begin(payload: &str) -> Result<Transaction> {
    autoreleasepool(|_| unsafe {
        let board = pasteboard()?;
        let before = generation(&board);
        let items: Option<Retained<AnyObject>> = msg_send![&*board, pasteboardItems];
        let mut snapshot = Vec::new();
        if let Some(items) = items {
            let count: usize = msg_send![&*items, count];
            for index in 0..count {
                let item: Retained<AnyObject> = msg_send![&*items, objectAtIndex: index];
                let types: Retained<AnyObject> = msg_send![&*item, types];
                let type_count: usize = msg_send![&*types, count];
                let mut saved = Vec::with_capacity(type_count);
                for index in 0..type_count {
                    let kind: Retained<AnyObject> = msg_send![&*types, objectAtIndex: index];
                    let data: Option<Retained<AnyObject>> = msg_send![&*item, dataForType: &*kind];
                    saved.push((kind, data.context("Cannot preserve a clipboard format; clipboard was not modified")?));
                }
                snapshot.push(saved);
            }
        }
        ensure!(before == generation(&board), "Clipboard changed while preserving it; try again");
        let _: isize = msg_send![&*board, clearContents];
        let text = NSString::from_str(payload);
        let kind = NSString::from_str("public.utf8-plain-text");
        let success: Bool = msg_send![&*board, setString: &*text, forType: &*kind];
        let transaction = Transaction { snapshot, generation: generation(&board) };
        if !success.as_bool() {
            transaction.restore_snapshot(&board, transaction.generation, None)?;
            anyhow::bail!("Cannot write clipboard text");
        }
        Ok(transaction)
    })
}

impl Transaction {
    unsafe fn restore_snapshot(&self, board: &AnyObject, expected_generation: u64, payload: Option<&str>) -> Result<()> {
        let array_class = AnyClass::get(c"NSMutableArray").context("NSMutableArray is unavailable")?;
        let item_class = AnyClass::get(c"NSPasteboardItem").context("NSPasteboardItem is unavailable")?;
        let array: Retained<AnyObject> = unsafe { msg_send![array_class, new] };
        for saved in &self.snapshot {
            let item: Retained<AnyObject> = unsafe { msg_send![item_class, new] };
            for (kind, data) in saved {
                let success: Bool = unsafe { msg_send![&*item, setData: &**data, forType: &**kind] };
                ensure!(success.as_bool(), "Cannot reconstruct a preserved clipboard format");
            }
            let _: () = unsafe { msg_send![&*array, addObject: &*item] };
        }
        // shortcut: NSPasteboard has no atomic compare-and-swap; recheck immediately before clearing.
        if generation(board) != expected_generation { return Ok(()); }
        if let Some(payload) = payload {
            let text = read_text(board);
            if !super::owns_payload(generation(board), text.as_deref(), expected_generation, payload) { return Ok(()); }
        }
        let _: isize = unsafe { msg_send![board, clearContents] };
        if !self.snapshot.is_empty() {
            let success: Bool = unsafe { msg_send![board, writeObjects: &*array] };
            ensure!(success.as_bool(), "Cannot restore the clipboard");
        }
        Ok(())
    }
    pub fn restore(&self, expected_generation: u64, payload: &str) -> Result<()> {
        autoreleasepool(|_| unsafe {
            let board = pasteboard()?;
            let current = generation(&board);
            let text = read_text(&board);
            if super::owns_payload(current, text.as_deref(), expected_generation, payload) && generation(&board) == current {
                self.restore_snapshot(&board, expected_generation, Some(payload))?;
            }
            Ok(())
        })
    }
}
