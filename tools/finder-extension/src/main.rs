#![deny(unsafe_op_in_unsafe_fn)]

#[cfg(target_os = "macos")]
#[path = "../../../src/new_file/formats.rs"]
mod formats;

mod target;

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::{CStr, CString, c_char, c_int};
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::path::PathBuf;

    use block2::RcBlock;
    use objc2::rc::{Allocated, Retained};
    use objc2::{ClassType, DefinedClass, MainThreadOnly, define_class, extern_class, extern_methods, msg_send, sel};
    use objc2_app_kit::{NSMenu, NSMenuItem, NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
    use objc2_foundation::{
        NSArray, NSBundle, NSError, NSExtensionContext, NSObject,
        NSObjectProtocol, NSSet, NSString, NSURL, NSURLComponents, NSURLQueryItem,
        ns_string,
    };

    use crate::formats::{CreationKind, Format};
    use crate::target::{containing_app, directory_for_target};

    #[link(name = "FinderSync", kind = "framework")]
    unsafe extern "C" {}


    #[link(name = "Foundation", kind = "framework")]
    unsafe extern "C" {
        // Foundation exports this entry point; Apple does not publish a C header for it.
        fn NSExtensionMain(argc: c_int, argv: *const *const c_char) -> c_int;
    }

    extern_class!(
        #[unsafe(super(NSObject))]
        struct FIFinderSync;
    );

    extern_class!(
        #[unsafe(super(NSExtensionContext, NSObject))]
        struct FIFinderSyncController;
    );

    impl FIFinderSyncController {
        extern_methods!(
            #[unsafe(method(defaultController))]
            fn default_controller() -> Option<Retained<Self>>;

            #[unsafe(method(setDirectoryURLs:))]
            fn set_directory_urls(&self, urls: &NSSet<NSURL>);

            #[unsafe(method(targetedURL))]
            fn targeted_url(&self) -> Option<Retained<NSURL>>;

            #[unsafe(method(selectedItemURLs))]
            fn selected_urls(&self) -> Option<Retained<NSArray<NSURL>>>;
        );
    }

    struct ExtensionState {
        home: Option<PathBuf>,
    }

    define_class!(
        // Finder invokes callbacks on its XPC queue; immutable state is shared with main-queue work.
        #[unsafe(super = FIFinderSync)]
        #[name = "StarPieFinderSync"]
        #[ivars = ExtensionState]
        struct StarPieFinderSync;

        unsafe impl NSObjectProtocol for StarPieFinderSync {}

        impl StarPieFinderSync {
            #[unsafe(method_id(init))]
            fn init(this: Allocated<Self>) -> Retained<Self> {
                let home = account_home();
                let this = this.set_ivars(ExtensionState { home });
                let this: Retained<Self> = unsafe { msg_send![super(this), init] };
                if let Some(controller) = FIFinderSyncController::default_controller() {
                    let urls = match this.ivars().home.as_deref().and_then(|home| home.to_str()) {
                        Some(home) => NSSet::<NSURL>::setWithObject(&*NSURL::fileURLWithPath_isDirectory(
                            &NSString::from_str(home), true,
                        )),
                        None => NSSet::new(),
                    };
                    // Register home only: no filesystem enumeration, badges, or disk-wide scope.
                    controller.set_directory_urls(&urls);
                }
                this
            }

            #[unsafe(method_id(menuForMenuKind:))]
            fn menu_for_kind(&self, kind: usize) -> Option<Retained<NSMenu>> {
                self.menu_impl(kind)
            }

            #[unsafe(method(createNewFile:))]
            fn create_new_file(&self, sender: &NSMenuItem) {
                let Some(format) = CreationKind::from_menu_tag(sender.tag()) else {
                    eprintln!("StarPie Finder: invalid creation menu tag");
                    return;
                };
                self.open_target(true, format);
            }

            #[unsafe(method(createNewFileInFolder:))]
            fn create_new_file_in_folder(&self, sender: &NSMenuItem) {
                let Some(format) = CreationKind::from_menu_tag(sender.tag()) else {
                    eprintln!("StarPie Finder: invalid creation menu tag");
                    return;
                };
                self.open_target(false, format);
            }
        }
    );

    impl StarPieFinderSync {
        fn open_target(&self, selected: bool, format: CreationKind) {
            let directory = FIFinderSyncController::default_controller()
                .and_then(|controller| self.target_directory(&controller, selected))
                .and_then(|url| url.path()).map(|path| path.to_string());
            let Some(directory) = directory else {
                eprintln!("StarPie Finder: target folder is no longer available");
                return;
            };
            dispatch2::run_on_main(move |_| {
                let directory = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(&directory), true);
                if let Err(error) = open_creation_request(&directory, format) {
                    eprintln!("StarPie Finder: {error}");
                }
            });
        }
        fn target_directory(&self, controller: &FIFinderSyncController, selected: bool) -> Option<Retained<NSURL>> {
            let url = if selected {
                let selection = controller.selected_urls()?;
                if selection.count() != 1 { return None; }
                selection.objectAtIndex(0)
            } else {
                controller.targeted_url()?
            };
            self.resolve_directory(&url)
        }

        fn menu_impl(&self, kind: usize) -> Option<Retained<NSMenu>> {
            if kind > 1 { return None; }
            let controller = FIFinderSyncController::default_controller()?;
            let multiple = kind == 0 && controller.selected_urls()
                .is_some_and(|selection| selection.count() > 1);
            // Finder target/selection are valid in this callback, before crossing queues.
            let available = !multiple && self.target_directory(&controller, kind == 0).is_some();
            let target = self as *const Self as usize;
            let labels = crate::formats::system_labels();
            let pointer = dispatch2::run_on_main(move |mtm| {
                let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), ns_string!("StarPie"));
                menu.setAutoenablesItems(false);
                let parent = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(
                    NSMenuItem::alloc(mtm), &NSString::from_str(labels.new_file), None, ns_string!("")) };
                parent.setEnabled(available);
                let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(labels.new_file));
                submenu.setAutoenablesItems(false);
                let choices = std::iter::once(CreationKind::File(Format::Txt))
                    .chain(std::iter::once(CreationKind::Folder))
                    .chain(Format::ALL[1..].iter().copied().map(CreationKind::File));
                for (index, creation) in choices.enumerate() {
                    let title = match creation {
                        CreationKind::File(Format::Txt) => labels.text_file,
                        CreationKind::File(format) => format.label(),
                        CreationKind::Folder => labels.folder,
                    };
                    let item = unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(
                        NSMenuItem::alloc(mtm), &NSString::from_str(title),
                        Some(if kind == 0 { sel!(createNewFile:) } else { sel!(createNewFileInFolder:) }),
                        ns_string!("")) };
                    item.setTag(index as isize);
                    item.setEnabled(available);
                    unsafe {
                        item.setTarget(Some(&*(target as *const Self)));
                    }
                    submenu.addItem(&item);
                    if creation == CreationKind::Folder {
                        submenu.addItem(&NSMenuItem::separatorItem(mtm));
                    }
                }
                parent.setSubmenu(Some(&submenu));
                menu.addItem(&parent);
                Retained::into_raw(menu) as usize
            });
            // Transfer native ownership back to Finder; no AppKit mutation happens on the XPC queue.
            unsafe { Retained::from_raw(pointer as *mut NSMenu) }
        }

        fn resolve_directory(&self, url: &NSURL) -> Option<Retained<NSURL>> {
            let path = filesystem_path(url)?;
            let directory = directory_for_target(&path, self.ivars().home.as_deref()?)?;
            Some(NSURL::fileURLWithPath_isDirectory(
                &NSString::from_str(directory.to_str()?), true,
            ))
        }
    }

    fn filesystem_path(url: &NSURL) -> Option<PathBuf> {
        if !url.isFileURL() {
            return None;
        }
        // NSURL owns a NUL-terminated filesystem representation for this call's lifetime.
        let bytes = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) }.to_bytes();
        let path = PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()));
        path.is_absolute().then_some(path)
    }


    fn creation_url(directory: &NSURL, format: CreationKind) -> Option<Retained<NSURL>> {
        let path = directory.path()?;
        let components = NSURLComponents::new();
        components.setScheme(Some(ns_string!("starpie-new-file")));
        components.setHost(Some(ns_string!("create")));
        let query = NSURLQueryItem::queryItemWithName_value(ns_string!("directory"), Some(&path));
        let format = NSURLQueryItem::queryItemWithName_value(
            ns_string!("format"), Some(&NSString::from_str(format.identifier())),
        );
        components.setQueryItems(Some(&NSArray::from_retained_slice(&[query, format])));
        // A literal '+' is legal in URI queries but form-style decoders interpret it as space.
        let encoded = components.percentEncodedQuery()?.to_string().replace('+', "%2B");
        components.setPercentEncodedQuery(Some(&NSString::from_str(&encoded)));
        components.URL()
    }

    fn open_creation_request(directory: &NSURL, format: CreationKind) -> Result<(), &'static str> {
        let extension = filesystem_path(&NSBundle::mainBundle().bundleURL())
            .ok_or("extension bundle has no local path")?;
        let application = containing_app(&extension).ok_or("containing StarPie.app is unavailable")?;
        let application = NSURL::fileURLWithPath_isDirectory(
            &NSString::from_str(application.to_str().ok_or("application path is not Unicode")?), true,
        );
        let url = creation_url(directory, format).ok_or("cannot encode the file creation request")?;
        let configuration = NSWorkspaceOpenConfiguration::configuration();
        configuration.setAllowsRunningApplicationSubstitution(false);
        configuration.setActivates(false);
        configuration.setHides(true);
        configuration.setAddsToRecentItems(false);
        // Sandboxed callers cannot supply launch arguments; the host validates and handles this URL.
        let completion = RcBlock::new(|_: *mut NSRunningApplication, error: *mut NSError| {
            if let Some(error) = unsafe { error.as_ref() } {
                eprintln!("StarPie Finder: opening the file creation request failed: {error}");
            }
        });
        NSWorkspace::sharedWorkspace().openURLs_withApplicationAtURL_configuration_completionHandler(
            &NSArray::from_retained_slice(&[url]), &application, &configuration, Some(&completion),
        );
        Ok(())
    }


    fn account_home() -> Option<PathBuf> {
        // Foundation home APIs are sandbox-remapped, including NSHomeDirectoryForUser.
        let mut buffer = vec![0u8; 16_384];
        loop {
            let mut account = std::mem::MaybeUninit::<libc::passwd>::uninit();
            let mut result = std::ptr::null_mut();
            let status = unsafe { libc::getpwuid_r(libc::getuid(), account.as_mut_ptr(),
                buffer.as_mut_ptr().cast(), buffer.len(), &mut result) };
            if status == libc::ERANGE { buffer.resize(buffer.len().checked_mul(2)?, 0); continue; }
            if status != 0 || result.is_null() { return None; }
            let directory = unsafe { account.assume_init() }.pw_dir;
            if directory.is_null() { return None; }
            let directory = unsafe { CStr::from_ptr(directory) }.to_bytes();
            let home = PathBuf::from(std::ffi::OsString::from_vec(directory.to_vec())).canonicalize().ok()?;
            return (home.is_absolute() && home.parent().is_some()).then_some(home);
        }
    }

    pub fn run() {
        // Register the Rust-defined principal class before Foundation resolves its plist name.
        let _ = StarPieFinderSync::class();
        let arguments: Vec<_> = std::env::args_os()
            .map(|argument| CString::new(argument.as_bytes()).expect("OS arguments contain no NUL"))
            .collect();
        let mut pointers: Vec<_> = arguments.iter().map(|argument| argument.as_ptr()).collect();
        pointers.push(std::ptr::null());
        let status = unsafe { NSExtensionMain(arguments.len() as c_int, pointers.as_ptr()) };
        std::process::exit(status);
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn query_round_trips_special_path_characters() {
            let path = NSString::from_str("/Users/example/a + b & #?% '中文'");
            let directory = NSURL::fileURLWithPath_isDirectory(&path, true);
            let url = creation_url(&directory, CreationKind::File(Format::Txt)).unwrap();
            let components = NSURLComponents::componentsWithURL_resolvingAgainstBaseURL(&url, false).unwrap();
            let items = components.queryItems().unwrap();
            assert_eq!(items.count(), 2);
            assert_eq!(items.objectAtIndex(0).name().to_string(), "directory");
            assert_eq!(items.objectAtIndex(0).value().unwrap().to_string(), path.to_string());
            assert_eq!(items.objectAtIndex(1).name().to_string(), "format");
            assert_eq!(items.objectAtIndex(1).value().unwrap().to_string(), "txt");
            assert!(!url.absoluteString().unwrap().to_string().contains('+'));
        }

        #[test]
        fn creation_tags_require_valid_indices() {
            assert_eq!(CreationKind::from_menu_tag(1), Some(CreationKind::Folder));
            for (index, format) in Format::ALL.iter().copied().enumerate() {
                let tag = if index == 0 { 0 } else { index + 1 };
                assert_eq!(CreationKind::from_menu_tag(tag as isize), Some(CreationKind::File(format)));
            }
            assert_eq!(CreationKind::from_menu_tag(-1), None);
            assert_eq!(CreationKind::from_menu_tag((Format::ALL.len() + 1) as isize), None);
            assert_eq!(CreationKind::from_menu_tag(isize::MAX), None);
        }

        #[test]
        fn virtual_urls_are_not_filesystem_targets() {
            let url = NSURL::URLWithString(ns_string!("x-apple-finder://recent")).unwrap();
            assert!(filesystem_path(&url).is_none());
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("StarPie Finder extension requires macOS");
    std::process::exit(1);
}
