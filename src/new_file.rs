//! Safe file creation without configuration, hooks, or plugin initialization.

mod formats;
pub use formats::{CreationKind, Format};
#[cfg(target_os = "macos")]
pub use formats::system_labels;

mod templates;

use anyhow::{Context, Result, bail, ensure};
use std::{fs::{self, File}, io, path::{Path, PathBuf}};
#[cfg(target_os = "macos")]
use std::path::Component;
#[cfg(not(target_os = "macos"))]
use std::fs::OpenOptions;

fn validate_name(name: &str) -> Result<()> {
    ensure!(!name.is_empty() && name == name.trim(), "Enter a name without leading or trailing whitespace");
    ensure!(name != "." && name != "..", "A name cannot be '.' or '..'");
    ensure!(!name.chars().any(|ch| ch.is_control() || matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')),
        "A name cannot contain path separators, control characters, or reserved characters");
    ensure!(!name.ends_with('.'), "A name cannot end with a dot");
    let reserved = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    ensure!(!matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(reserved.len() == 4 && (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && matches!(reserved.as_bytes()[3], b'1'..=b'9')),
        "This name is reserved by the operating system");
    Ok(())
}

fn filename_stem(name: &str, format: Format) -> Result<&str> {
    validate_name(name)?;
    let mut stem = name;
    if let Some((base, extension)) = name.rsplit_once('.')
        && Format::ALL.iter().any(|format| extension.eq_ignore_ascii_case(format.extension())) {
        stem = base;
    }
    while let Some((base, extension)) = stem.rsplit_once('.') {
        if !extension.eq_ignore_ascii_case(format.extension()) { break; }
        stem = base;
    }
    ensure!(!stem.is_empty() && stem != "." && stem != ".." && !stem.ends_with(['.', ' ']), "Enter a nonempty file name before the extension");
    Ok(stem)
}

fn candidate_name(stem: &str, format: Format, number: u32) -> Result<String> {
    let name = if number == 1 { format!("{stem}.{}", format.extension()) }
        else { format!("{stem} ({number}).{}", format.extension()) };
    ensure!(name.len() <= 255 && name.encode_utf16().count() <= 255,
        "File name is too long; shorten it to leave room for the extension and conflict number");
    Ok(name)
}

fn checked_directory(directory: &Path) -> Result<PathBuf> {
    let directory = if directory.is_absolute() { directory.to_owned() }
        else { std::env::current_dir().context("Cannot determine the current directory")?.join(directory) };
    let mut current = PathBuf::new();
    for component in directory.components() {
        current.push(component);
        let metadata = fs::symlink_metadata(&current)
            .with_context(|| format!("Cannot access destination directory {}", current.display()))?;
        ensure!(!metadata.file_type().is_symlink(), "Symlink destination directories are not supported: {}", current.display());
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            ensure!(metadata.file_attributes() & 0x400 == 0, "Reparse-point destination directories are not supported: {}", current.display());
        }
        ensure!(metadata.is_dir(), "Destination is not a directory (document aliases are not supported): {}", current.display());
    }
    Ok(directory)
}

struct Destination {
    path: PathBuf,
    #[cfg(target_os = "macos")]
    handle: File,
}

impl Destination {
    fn open(path: &Path) -> Result<Self> {
        let path = checked_directory(path)?;
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, os::fd::{AsRawFd, FromRawFd}, os::unix::ffi::OsStrExt};
            let mut handle = File::open("/").context("Cannot open the filesystem root")?;
            // Pin each directory with openat so a concurrent symlink replacement cannot redirect writes.
            for component in path.components() {
                if matches!(component, Component::RootDir | Component::CurDir) { continue; }
                let name = CString::new(component.as_os_str().as_bytes()).context("Invalid destination path")?;
                let fd = unsafe { libc::openat(handle.as_raw_fd(), name.as_ptr(), libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC) };
                if fd < 0 { return Err(io::Error::last_os_error()).with_context(|| format!("Cannot safely open destination {}", path.display())); }
                handle = unsafe { File::from_raw_fd(fd) };
            }
            Ok(Self { path, handle })
        }
        #[cfg(not(target_os = "macos"))]
        { Ok(Self { path }) }
    }

    fn create(&self, name: &str) -> io::Result<File> {
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, os::fd::{AsRawFd, FromRawFd}};
            let name = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid file name"))?;
            let fd = unsafe { libc::openat(self.handle.as_raw_fd(), name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC, 0o666) };
            if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(unsafe { File::from_raw_fd(fd) }) }
        }
        #[cfg(not(target_os = "macos"))]
        { OpenOptions::new().write(true).create_new(true).open(self.path.join(name)) }
    }

    fn create_folder(&self, name: &str) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, os::fd::AsRawFd};
            let name = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid folder name"))?;
            let result = unsafe { libc::mkdirat(self.handle.as_raw_fd(), name.as_ptr(), 0o777) };
            if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        }
        #[cfg(not(target_os = "macos"))]
        { fs::create_dir(self.path.join(name)) }
    }

    fn is_link(&self, name: &str) -> io::Result<bool> {
        #[cfg(target_os = "macos")]
        {
            use std::{ffi::CString, mem::MaybeUninit, os::fd::AsRawFd};
            let name = CString::new(name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Invalid file name"))?;
            let mut stat = MaybeUninit::<libc::stat>::uninit();
            let result = unsafe { libc::fstatat(self.handle.as_raw_fd(), name.as_ptr(), stat.as_mut_ptr(), libc::AT_SYMLINK_NOFOLLOW) };
            if result != 0 { return Err(io::Error::last_os_error()); }
            Ok(unsafe { stat.assume_init() }.st_mode & libc::S_IFMT == libc::S_IFLNK)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let metadata = fs::symlink_metadata(self.path.join(name))?;
            #[cfg(target_os = "windows")]
            { use std::os::windows::fs::MetadataExt; return Ok(metadata.file_attributes() & 0x400 != 0); }
            #[cfg(not(target_os = "windows"))]
            { Ok(metadata.file_type().is_symlink()) }
        }
    }
}

/// Create one valid document without replacing any existing filesystem entry.
/// A recognized typed extension is replaced by the selected format's extension.
/// Conflicts become `Name (2).ext`, `Name (3).ext`, etc.; symlink conflicts are rejected.
pub fn create_file(directory: &Path, name: &str, format: Format) -> Result<PathBuf> {
    let stem = filename_stem(name, format)?;
    let destination = Destination::open(directory)?;
    for number in 1..=u32::MAX {
        let name = candidate_name(stem, format, number)?;
        let path = destination.path.join(&name);
        match destination.create(&name) {
            Ok(mut file) => {
                // Never remove by path after a failed write: another process could have replaced that entry.
                templates::write(&mut file, format).and_then(|()| file.sync_all().map_err(Into::into))
                    .with_context(|| format!("Could not finish writing {}. An incomplete file may remain; check free space and folder access", path.display()))?;
                return Ok(path);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                match destination.is_link(&name) {
                    Ok(true) => bail!("Refusing to create over a symlink or reparse-point destination: {}", path.display()),
                    Ok(false) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).with_context(|| format!("Cannot inspect existing destination {}", path.display())),
                }
            }
            Err(error) => return Err(error).with_context(|| format!("Cannot create {}. Check that the folder is writable and accessible", path.display())),
        }
    }
    bail!("No available file name; rename the document")
}

/// Create an empty folder exclusively; preserve existing entries and reject symlink conflicts.
pub fn create_folder(directory: &Path, name: &str) -> Result<PathBuf> {
    validate_name(name)?;
    let destination = Destination::open(directory)?;
    for number in 1..=u32::MAX {
        let candidate = if number == 1 { name.to_owned() } else { format!("{name} ({number})") };
        ensure!(candidate.len() <= 255 && candidate.encode_utf16().count() <= 255,
            "Folder name is too long; shorten it to leave room for the conflict number");
        let path = destination.path.join(&candidate);
        match destination.create_folder(&candidate) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                match destination.is_link(&candidate) {
                    Ok(true) => bail!("Refusing to create over a symlink or reparse-point destination: {}", path.display()),
                    Ok(false) => {}
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).with_context(|| format!("Cannot inspect existing destination {}", path.display())),
                }
            }
            Err(error) => return Err(error).with_context(|| format!("Cannot create {}. Check that the folder is writable and accessible", path.display())),
        }
    }
    bail!("No available folder name; rename the folder")
}

#[cfg(test)]
mod tests;
