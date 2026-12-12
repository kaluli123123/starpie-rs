use std::{collections::{BTreeMap, BTreeSet}, fs, io::Read, path::{Component, Path, PathBuf}};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use super::PluginInfo;

pub(super) const MAX_FILE: u64 = 128 * 1024 * 1024;
pub(super) const MAX_PACKAGE: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 2048;

/// Package metadata and the descriptor returned by `starpie_plugin_describe_v1`.
/// `libraries` keys are `macos-aarch64`, `macos-x86_64`, `windows-aarch64`, or
/// `windows-x86_64`. A single-platform package may instead specify `library`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    pub abi_version: u32,
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub capabilities: Vec<String>,
    pub actions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub library: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub libraries: BTreeMap<String, String>,
}

pub(super) struct Package {
    pub manifest: Manifest,
    pub info: PluginInfo,
    pub library: PathBuf,
    pub files: Vec<PathBuf>,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 100 && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
}

pub(super) fn relative(path: &str) -> Result<PathBuf> {
    ensure!(!path.is_empty() && !path.contains(['\\', ':', '\0']) && path.len() <= 240, "Invalid package-relative path");
    let path = Path::new(path);
    ensure!(path.components().all(|part| matches!(part, Component::Normal(_))), "Plugin paths must not escape the package");
    // Forbid Windows aliases even when inspecting the package on macOS.
    for part in path.components() {
        let text = part.as_os_str().to_str().context("Package paths must be UTF-8")?;
        ensure!(!text.ends_with(['.', ' ']), "Ambiguous Windows package path");
        let stem = text.split('.').next().unwrap_or("").to_ascii_uppercase();
        ensure!(!matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            && !((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && matches!(stem.as_bytes()[3], b'1'..=b'9')), "Reserved Windows package path");
    }
    Ok(path.to_owned())
}

pub(super) fn reject_link(path: &Path) -> Result<fs::Metadata> {
    let metadata = fs::symlink_metadata(path).with_context(|| format!("Inspecting {}", path.display()))?;
    ensure!(!metadata.file_type().is_symlink(), "Symlinks are not allowed in plugin storage: {}", path.display());
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(metadata.file_attributes() & 0x400 == 0, "Windows reparse points are not allowed in plugin storage");
    }
    Ok(metadata)
}

fn collect(root: &Path, directory: &Path, files: &mut Vec<PathBuf>, size: &mut u64, count: &mut usize, depth: usize) -> Result<()> {
    ensure!(depth <= 16, "Plugin package nesting is too deep");
    let mut entries = fs::read_dir(directory)?.take(MAX_FILES + 1).collect::<std::io::Result<Vec<_>>>()?;
    ensure!(entries.len() <= MAX_FILES, "Plugin package directory has too many entries");
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        *count += 1;
        ensure!(*count <= MAX_FILES, "Plugin package has too many entries");
        let path = entry.path();
        let relative_path = path.strip_prefix(root)?;
        relative(relative_path.to_str().context("Package filenames must be UTF-8")?)?;
        let metadata = reject_link(&path)?;
        if metadata.is_dir() {
            collect(root, &path, files, size, count, depth + 1)?;
        } else {
            ensure!(metadata.is_file(), "Plugin packages may contain only directories and regular files");
            ensure!(metadata.len() <= MAX_FILE, "Plugin package file is too large");
            *size = size.checked_add(metadata.len()).context("Plugin size overflow")?;
            ensure!(*size <= MAX_PACKAGE, "Plugin package is too large");
            files.push(relative_path.to_owned());
        }
    }
    Ok(())
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "Plugin package file exceeds its size limit");
    Ok(bytes)
}

pub(super) fn inspect(path: &Path) -> Result<Package> {
    let path = if path.is_file() {
        ensure!(path.file_name().is_some_and(|name| name == "plugin.json"), "Choose a plugin package directory or plugin.json; .NET DLL plugins are incompatible");
        reject_link(path)?;
        path.parent().context("Manifest has no package directory")?
    } else { path };
    ensure!(reject_link(path)?.is_dir(), "Plugin package must be a directory");
    let root = fs::canonicalize(path)?;
    let mut files = Vec::new();
    collect(&root, &root, &mut files, &mut 0, &mut 0, 0)?;
    files.sort();
    let mut folded = BTreeSet::new();
    for file in &files {
        ensure!(folded.insert(file.to_string_lossy().to_lowercase()), "Case-insensitive duplicate package path");
    }
    let manifest_path = root.join("plugin.json");
    ensure!(reject_link(&manifest_path)?.len() <= 64 * 1024, "Plugin manifest is too large");
    let manifest: Manifest = serde_json::from_slice(&read_bounded(&manifest_path, 64 * 1024)?).context("Invalid native plugin.json manifest; upstream .NET plugins must be ported to the Rust ABI")?;
    ensure!(manifest.abi_version == super::ABI_VERSION, "Unsupported plugin ABI version");
    ensure!(valid_id(&manifest.id), "Plugin id must be lowercase ASCII letters, digits, '-' or '_', starting with a letter or digit");
    for (name, value) in [("name", &manifest.name), ("version", &manifest.version), ("author", &manifest.author), ("description", &manifest.description)] {
        ensure!(value.len() <= 8192 && (name != "name" && name != "version" || !value.trim().is_empty()), "Invalid plugin {name}");
    }
    ensure!(!manifest.actions.is_empty() && manifest.actions.len() <= 128, "A plugin must declare 1 to 128 actions");
    let mut actions = BTreeSet::new();
    for action in &manifest.actions {
        ensure!(valid_id(action) && actions.insert(action), "Invalid or duplicate plugin action id");
    }
    let mut capabilities = BTreeSet::new();
    for capability in &manifest.capabilities {
        ensure!(matches!(capability.as_str(), "filesystem.read" | "filesystem.write" | "network" | "clipboard.read" | "clipboard.write" | "process.spawn" | "input.inject" | "screen.capture"), "Unknown native plugin capability: {capability}");
        ensure!(capabilities.insert(capability), "Duplicate plugin capability");
    }
    ensure!(manifest.library.is_some() != !manifest.libraries.is_empty(), "Specify exactly one of library or libraries");
    for (target, filename) in &manifest.libraries {
        ensure!(matches!(target.as_str(), "macos-aarch64" | "macos-x86_64" | "windows-aarch64" | "windows-x86_64"), "Unknown plugin platform: {target}");
        let library = relative(filename)?;
        ensure!(files.contains(&library), "Declared plugin library is missing: {filename}");
    }
    let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let library_name = if let Some(name) = &manifest.library { name } else {
        manifest.libraries.get(&target).with_context(|| format!("Plugin has no native binary for {target}"))?
    };
    let library_relative = relative(library_name)?;
    ensure!(files.contains(&library_relative), "Declared plugin library is missing");
    let library = root.join(&library_relative);
    let extension = library.extension().and_then(|value| value.to_str()).unwrap_or("");
    ensure!(extension == if cfg!(target_os = "windows") { "dll" } else { "dylib" }, "Wrong native plugin library extension; .NET DLL plugins are incompatible");
    super::binary::validate(&library)?;
    let mut digest = Sha256::new();
    digest.update(b"StarPie native plugin package v1\0");
    let mut buffer = [0u8; 64 * 1024];
    for file in &files {
        let name = file.to_str().context("Package filenames must be UTF-8")?.replace('\\', "/");
        digest.update((name.len() as u64).to_le_bytes());
        digest.update(name.as_bytes());
        let path = root.join(file);
        let metadata = reject_link(&path)?;
        digest.update(metadata.len().to_le_bytes());
        let mut reader = fs::File::open(&path)?.take(MAX_FILE + 1);
        let mut count = 0u64;
        loop {
            let read = reader.read(&mut buffer)?;
            if read == 0 { break; }
            digest.update(&buffer[..read]);
            count += read as u64;
        }
        ensure!(count == metadata.len() && count <= MAX_FILE, "Plugin package changed during inspection");
    }
    let info = PluginInfo {
        id: manifest.id.clone(), name: manifest.name.clone(), version: manifest.version.clone(),
        author: manifest.author.clone(), description: manifest.description.clone(),
        capabilities: manifest.capabilities.clone(), sha256: format!("{:x}", digest.finalize()),
        enabled: false, actions: manifest.actions.clone(), path: root,
    };
    Ok(Package { manifest, info, library, files })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_portable_and_cannot_escape() {
        for path in ["../evil.dll", "/evil.dll", "C:\\evil.dll", "a/../evil", "a\\b", "CON.dll", "a/NUL", "a/file."] {
            assert!(relative(path).is_err(), "{path}");
        }
        assert!(relative("bin/plugin.dylib").is_ok());
        assert!(!valid_id("../plugin"));
    }

    #[test]
    fn unknown_capabilities_and_abi_fields_are_not_silently_ignored() {
        assert!(serde_json::from_str::<Manifest>(r#"{"abi_version":1,"id":"test","name":"Test","version":"1","capabilities":[],"actions":["hello"],"library":"test.dylib","unknown":true}"#).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn package_symlinks_are_rejected() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("link");
        std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
        assert!(reject_link(&path).is_err());
    }
}
