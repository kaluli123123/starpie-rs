use anyhow::Result;

pub fn open_settings() -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if objc2_foundation::NSProcessInfo::processInfo().operatingSystemVersion().majorVersion >= 15 {
            open::that("x-apple.systempreferences:com.apple.LoginItems-Settings.extension")?;
            return Ok(());
        }
        use anyhow::Context;
        use objc2::{msg_send, runtime::AnyClass};
        #[link(name = "FinderSync", kind = "framework")]
        unsafe extern "C" {}
        let controller = AnyClass::get(c"FIFinderSyncController").context("Finder Sync is unavailable")?;
        unsafe { let _: () = msg_send![controller, showExtensionManagementInterface]; }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    anyhow::bail!("Finder extensions are available only on macOS")
}


pub fn request_from_url(value: &str) -> Result<(std::path::PathBuf, crate::new_file::CreationKind)> {
    use anyhow::ensure;
    let url = reqwest::Url::parse(value)?;
    ensure!(url.scheme() == "starpie-new-file" && url.host_str() == Some("create")
        && url.username().is_empty() && url.password().is_none() && url.port().is_none()
        && matches!(url.path(), "" | "/") && url.fragment().is_none(),
        "Invalid StarPie new-file URL");
    let mut directory = None;
    let mut format = None;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "directory" if directory.is_none() => directory = Some(value),
            "format" if format.is_none() => format = Some(value),
            _ => anyhow::bail!("Unexpected or duplicate Finder request field: {key}"),
        }
    }
    let path = directory.as_deref().ok_or_else(|| anyhow::anyhow!("Missing Finder request field: directory"))?;
    let directory = std::path::PathBuf::from(path);
    ensure!(directory.is_absolute(), "New-file directory must be absolute");
    ensure!(!path.contains('\0'), "Invalid directory path");
    let extension = format.as_deref().ok_or_else(|| anyhow::anyhow!("Missing Finder request field: format"))?;
    let format = crate::new_file::CreationKind::from_identifier(extension)
        .ok_or_else(|| anyhow::anyhow!("Unknown creation kind: {extension}"))?;
    Ok((directory, format))
}

#[cfg(target_os = "macos")]
fn validate_sender(event: &objc2::runtime::AnyObject) -> Result<()> {
    use anyhow::{Context, ensure};
    use objc2::{msg_send, rc::Retained, runtime::AnyObject};
    use objc2_foundation::NSBundle;
    use std::{ffi::{CStr, OsStr, c_void}, os::unix::ffi::OsStrExt, path::Path};

    #[repr(C)]
    struct AuditToken { values: [u32; 8] }
    unsafe extern "C" {
        fn proc_pidpath_audittoken(token: *mut AuditToken, buffer: *mut c_void, size: u32) -> i32;
    }

    // Only the system's read-only sender attribute is trusted, never URL-supplied identity.
    let descriptor: Option<Retained<AnyObject>> = unsafe {
        msg_send![event, attributeDescriptorForKeyword: u32::from_be_bytes(*b"tokn")]
    };
    let descriptor = descriptor.context("Finder request has no sender audit token")?;
    let data: Retained<AnyObject> = unsafe { msg_send![&*descriptor, data] };
    let length: usize = unsafe { msg_send![&*data, length] };
    ensure!(length == std::mem::size_of::<AuditToken>(), "Invalid Finder request sender audit token");
    let mut token = AuditToken { values: [0; 8] };
    unsafe {
        let _: () = msg_send![&*data, getBytes: token.values.as_mut_ptr().cast::<c_void>(), length: length];
    }
    let mut executable = [0u8; 4096];
    let length = unsafe {
        proc_pidpath_audittoken(&mut token, executable.as_mut_ptr().cast(), executable.len() as u32)
    };
    ensure!(length > 0, "Cannot authenticate Finder request sender: {}", std::io::Error::last_os_error());
    let executable = CStr::from_bytes_until_nul(&executable).context("Invalid Finder sender executable path")?;
    let executable = Path::new(OsStr::from_bytes(executable.to_bytes())).canonicalize()
        .context("Cannot resolve Finder sender executable")?;
    let expected = std::path::PathBuf::from(NSBundle::mainBundle().bundlePath().to_string())
        .join("Contents/PlugIns/StarPieFinder.appex/Contents/MacOS/starpie-finder-extension")
        .canonicalize().context("Cannot locate this application's Finder extension")?;
    ensure!(executable == expected,
        "Finder request sender is not this application's Finder extension: {}", executable.display());
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn install_url_handler() -> Result<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use anyhow::Context;
    use objc2::{msg_send, sel, runtime::{AnyClass, AnyObject, ClassBuilder, Sel}, rc::Retained};
    use objc2_foundation::NSString;

    extern "C" fn receive(_this: *mut AnyObject, _cmd: Sel, event: *mut AnyObject, _reply: *mut AnyObject) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let event = unsafe { event.as_ref() }.context("Missing Apple Event")?;
            validate_sender(event)?;
            let descriptor: Option<Retained<AnyObject>> = unsafe { msg_send![event, paramDescriptorForKeyword: 0x2d2d2d2du32] };
            let descriptor = descriptor.context("Missing Finder request")?;
            let text: Option<Retained<NSString>> = unsafe { msg_send![&*descriptor, stringValue] };
            let (directory, kind) = request_from_url(&text.context("Missing Finder request URL")?.to_string())?;
            let labels = crate::new_file::system_labels();
            match kind {
                crate::new_file::CreationKind::File(format) => {
                    crate::new_file::create_file(&directory, labels.untitled, format)?;
                }
                crate::new_file::CreationKind::Folder => {
                    crate::new_file::create_folder(&directory, labels.folder)?;
                }
            }
            Ok(())
        }));
        let error = match result {
            Ok(Ok(())) => return,
            Ok(Err(error)) => format!("{error:#}"),
            Err(_) => "Cannot handle Finder request".into(),
        };
        eprintln!("StarPie Finder: {error}");
        rfd::MessageDialog::new().set_title(format!("StarPie · {}", crate::new_file::system_labels().new_file))
            .set_level(rfd::MessageLevel::Error).set_description(error).show();
    }

    let superclass = AnyClass::get(c"NSObject").context("NSObject is unavailable")?;
    let mut builder = ClassBuilder::new(c"StarPieNewFileURLHandler", superclass)
        .context("Finder URL handler is already registered")?;
    unsafe {
        builder.add_method(sel!(receiveURL:withReplyEvent:),
            receive as extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject));
    }
    let handler: Retained<AnyObject> = unsafe { msg_send![builder.register(), new] };
    let manager = AnyClass::get(c"NSAppleEventManager").context("Apple Event Manager is unavailable")?;
    let manager: Retained<AnyObject> = unsafe { msg_send![manager, sharedAppleEventManager] };
    unsafe {
        let _: () = msg_send![&*manager, setEventHandler: &*handler,
            andSelector: sel!(receiveURL:withReplyEvent:),
            forEventClass: 0x4755524cu32, andEventID: 0x4755524cu32];
    }
    Ok(handler)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_events_without_system_sender_identity() {
        use objc2::{msg_send, rc::Retained, runtime::{AnyClass, AnyObject}};
        let descriptor: Retained<AnyObject> = unsafe {
            msg_send![AnyClass::get(c"NSAppleEventDescriptor").unwrap(), nullDescriptor]
        };
        assert!(validate_sender(&descriptor).unwrap_err().to_string().contains("sender audit token"));
    }

    #[test]
    fn finder_url_preserves_spaces_unicode_and_query_characters() {
        let path = "/Users/test/文件 & notes?#";
        let mut url = reqwest::Url::parse("starpie-new-file://create").unwrap();
        url.query_pairs_mut().append_pair("directory", path).append_pair("format", "txt");
        let (directory, format) = request_from_url(url.as_str()).unwrap();
        assert_eq!(directory, std::path::PathBuf::from(path));
        assert_eq!(format, crate::new_file::CreationKind::File(crate::new_file::Format::Txt));
    }

    #[test]
    fn accepts_every_exact_format_identifier_in_either_field_order() {
        let kinds = crate::new_file::Format::ALL.into_iter().map(crate::new_file::CreationKind::File)
            .chain(std::iter::once(crate::new_file::CreationKind::Folder));
        for kind in kinds {
            for query in [
                format!("directory=/tmp&format={}", kind.identifier()),
                format!("format={}&directory=/tmp", kind.identifier()),
            ] {
                assert_eq!(request_from_url(&format!("starpie-new-file://create?{query}")).unwrap(),
                    (std::path::PathBuf::from("/tmp"), kind));
            }
        }
    }

    #[test]
    fn rejects_untrusted_url_shapes_and_relative_directories() {
        for url in [
            "https://create?directory=/tmp&format=txt",
            "starpie-new-file://other?directory=/tmp&format=txt",
            "starpie-new-file://user@create?directory=/tmp&format=txt",
            "starpie-new-file://user:pass@create?directory=/tmp&format=txt",
            "starpie-new-file://create:123?directory=/tmp&format=txt",
            "starpie-new-file://create/path?directory=/tmp&format=txt",
            "starpie-new-file://create?directory=/tmp&format=txt#fragment",
            "starpie-new-file://create?directory=relative&format=txt",
            "starpie-new-file://create?directory=&format=txt",
            "starpie-new-file://create?directory=/tmp%00bad&format=txt",
            "starpie-new-file://create?directory=/tmp",
            "starpie-new-file://create?format=txt",
            "starpie-new-file://create?directory=/tmp&directory=/etc",
            "starpie-new-file://create?format=txt&format=md",
            "starpie-new-file://create?directory=/tmp&format=txt&directory=/etc",
            "starpie-new-file://create?directory=/tmp&format=txt&format=md",
            "starpie-new-file://create?directory=/tmp&execute=evil",
            "starpie-new-file://create?directory=/tmp&format=txt&execute=evil",
            "starpie-new-file://create?directory=/tmp&format=",
            "starpie-new-file://create?directory=/tmp&format=TXT",
            "starpie-new-file://create?directory=/tmp&format=.txt",
            "starpie-new-file://create?directory=/tmp&format=markdown",
            "starpie-new-file://create?directory=/tmp&format=exe",
            "starpie-new-file://create?directory=/tmp&format=txt%00bad",
            "starpie-new-file://create?directory=/tmp&x=0&y=0",
        ] { assert!(request_from_url(url).is_err(), "{url}"); }
    }
}