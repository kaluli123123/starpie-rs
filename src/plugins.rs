//! Native plugin ABI v1 (not compatible with StarPie's upstream .NET plugins).
//!
//! A package is a directory containing `plugin.json` and its native libraries.
//! The manifest declares `abi_version`, `id`, `name`, `version`, `author`,
//! `description`, `capabilities`, `actions`, and either `library` or `libraries`.
//! See `examples/sample-plugin` for an executable package builder and implementation.
//!
//! Required `extern "C"` exports (all names are versioned):
//! - `starpie_plugin_abi_version_v1() -> u32`, returning 1.
//! - `starpie_plugin_describe_v1() -> Buffer`, returning the exact manifest as UTF-8 JSON.
//! - `starpie_plugin_execute_v1(input: *const u8, length: usize) -> Buffer`.
//! - `starpie_plugin_free_v1(pointer: *mut u8, length: usize)`.
//!
//! `Buffer` is `#[repr(C)] { pointer: *mut u8, length: usize }`. Each returned buffer
//! belongs to the plugin and must remain readable until its matching free call;
//! the plugin must free it with its own allocator. The host never frees plugin memory.
//! The execute input lives only for the call. Buffers are limited to 1 MiB and must
//! not unwind across the ABI. The request JSON contains `action`, `params`,
//! `data_dir`, and `granted_capabilities`. The response is
//! `{"ok":true,"output":"..."}` or `{"ok":false,"error":"..."}`.
//!
//! Inspection and installation NEVER load a library. Only a fresh, bounded worker
//! process loads plugins, after consent to the full package hash and capabilities.
//! Capability declarations are consent/audit metadata, NOT an OS security sandbox:
//! native code has the current user's permissions. Only install trusted code.
//! Uninstall preserves the separate `data/<id>` directory and never edits source packages.

mod binary;
mod package;
mod worker;

use std::{collections::BTreeMap, fs::{self, File, OpenOptions}, io::{Read, Write}, path::{Path, PathBuf}};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub const ABI_VERSION: u32 = 1;

#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub capabilities: Vec<String>,
    /// SHA-256 of the complete package, including the manifest and support files.
    pub sha256: String,
    pub enabled: bool,
    pub actions: Vec<String>,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    id: String,
    installed_hash: String,
    enabled: bool,
    approved_hash: Option<String>,
    approved_capabilities: Vec<String>,
    quarantine: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registry {
    version: u32,
    plugins: Vec<Registration>,
}

pub struct Manager {
    root: PathBuf,
    entries: BTreeMap<String, Registration>,
    information: BTreeMap<String, PluginInfo>,
    _lock: File,
}

fn ensure_directory(path: &Path) -> Result<()> {
    if !path.try_exists()? {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        }
        #[cfg(not(unix))]
        fs::create_dir_all(path)?;
    }
    ensure!(package::reject_link(path)?.is_dir(), "Plugin storage path is not a directory");
    Ok(())
}

impl Manager {
    pub fn new(root: PathBuf) -> Result<Self> {
        ensure_directory(&root)?;
        let root = fs::canonicalize(root)?;
        for directory in ["packages", "data"] { ensure_directory(&root.join(directory))?; }
        let lock_path = root.join("registry.lock");
        if lock_path.try_exists()? { ensure!(package::reject_link(&lock_path)?.is_file(), "Invalid plugin registry lock"); }
        let lock = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(lock_path)?;
        lock.try_lock().context("Another StarPie instance owns the plugin registry")?;
        let registry_path = root.join("registry.json");
        let mut entries = BTreeMap::new();
        if registry_path.try_exists()? {
            ensure!(package::reject_link(&registry_path)?.is_file(), "Invalid plugin registry path");
            ensure!(fs::metadata(&registry_path)?.len() <= 4 * 1024 * 1024, "Plugin registry is too large");
            let registry: Registry = serde_json::from_slice(&fs::read(&registry_path)?).context("Corrupt plugin registry; refusing to overwrite it")?;
            ensure!(registry.version == 1, "Unsupported plugin registry version");
            for entry in registry.plugins {
                ensure!(package::valid_id(&entry.id), "Invalid registered plugin id");
                ensure!(entry.installed_hash.len() == 64 && entry.installed_hash.bytes().all(|byte| byte.is_ascii_hexdigit()), "Invalid registered plugin hash");
                ensure!(!entries.contains_key(&entry.id), "Duplicate id in plugin registry");
                entries.insert(entry.id.clone(), entry);
            }
        }
        let mut manager = Self { root, entries, information: BTreeMap::new(), _lock: lock };
        manager.refresh()?;
        Ok(manager)
    }

    /// Reinspect registered packages without loading code or reacquiring the lock.
    /// New, unregistered directories are never installed implicitly.
    pub fn refresh(&mut self) -> Result<Vec<PluginInfo>> {
        self.information.clear();
        let mut changed = false;
        for (id, entry) in &mut self.entries {
            let inspected = package::inspect(&self.root.join("packages").join(id));
            match inspected {
                Ok(package) if package.info.id == *id => {
                    let mut info = package.info;
                    if info.sha256 != entry.installed_hash || (entry.enabled && (entry.approved_hash.as_deref() != Some(info.sha256.as_str()) || entry.approved_capabilities != info.capabilities)) {
                        entry.enabled = false;
                        entry.quarantine = Some("Installed package or approved capabilities changed; reinstall before enabling".into());
                        changed = true;
                    }
                    info.enabled = entry.enabled && entry.quarantine.is_none();
                    self.information.insert(id.clone(), info);
                }
                result => {
                    entry.enabled = false;
                    entry.quarantine = Some(match result { Err(error) => format!("Package inspection failed: {error:#}"), _ => "Package id does not match its registration".into() });
                    changed = true;
                    self.information.insert(id.clone(), PluginInfo {
                        id: id.clone(), name: id.clone(), version: String::new(), author: String::new(),
                        description: entry.quarantine.clone().unwrap_or_default(), capabilities: entry.approved_capabilities.clone(),
                        sha256: entry.installed_hash.clone(), enabled: false, actions: Vec::new(), path: self.root.join("packages").join(id),
                    });
                }
            }
        }
        if changed { self.persist()?; }
        Ok(self.list())
    }

    pub fn list(&self) -> Vec<PluginInfo> { self.information.values().cloned().collect() }

    pub fn inspect(&self, path: &Path) -> Result<PluginInfo> { Ok(package::inspect(path)?.info) }

    pub fn quarantine_reason(&self, id: &str) -> Option<&str> {
        self.entries.get(id).and_then(|entry| entry.quarantine.as_deref())
    }

    pub fn install(&mut self, path: &Path) -> Result<PluginInfo> {
        self.install_package(package::inspect(path)?)
    }

    /// Bind installation to the exact package shown in the consent dialog.
    pub fn install_reviewed(&mut self, path: &Path, expected_sha: &str) -> Result<PluginInfo> {
        let source = package::inspect(path)?;
        ensure!(source.info.sha256 == expected_sha, "Plugin package changed since review; inspect it and confirm its hash again");
        self.install_package(source)
    }

    fn install_package(&mut self, source: package::Package) -> Result<PluginInfo> {
        let id = source.info.id.clone();
        ensure!(!self.entries.contains_key(&id), "Plugin id is already installed: {id}");
        let packages = self.root.join("packages");
        let destination = packages.join(&id);
        ensure!(!destination.try_exists()?, "Unregistered package already occupies this id; refusing to overwrite user files");
        let stage = tempfile::Builder::new().prefix(".install-").tempdir_in(&packages)?;
        let mut copied_bytes = 0u64;
        for file in &source.files {
            let original = source.info.path.join(file);
            let metadata = package::reject_link(&original)?;
            ensure!(metadata.is_file(), "Plugin changed during installation");
            let target = stage.path().join(file);
            if let Some(parent) = target.parent() { fs::create_dir_all(parent)?; }
            let mut input = File::open(&original)?.take(package::MAX_FILE + 1);
            let mut output = OpenOptions::new().create_new(true).write(true).open(&target)?;
            let copied = std::io::copy(&mut input, &mut output)?;
            copied_bytes += copied;
            ensure!(copied == metadata.len() && copied <= package::MAX_FILE && copied_bytes <= package::MAX_PACKAGE, "Plugin changed or exceeded size limits during installation");
            output.set_permissions(metadata.permissions())?;
            output.sync_all()?;
        }
        let copied = package::inspect(stage.path())?;
        ensure!(copied.info.sha256 == source.info.sha256 && copied.manifest == source.manifest, "Plugin package changed during installation");
        fs::rename(stage.path(), &destination).context("Committing installed plugin package")?;
        let mut info = copied.info;
        info.path = destination.clone();
        self.entries.insert(id.clone(), Registration {
            id: id.clone(), installed_hash: info.sha256.clone(), enabled: false,
            approved_hash: None, approved_capabilities: Vec::new(), quarantine: None,
        });
        self.information.insert(id.clone(), info.clone());
        if let Err(error) = self.persist() {
            self.entries.remove(&id);
            self.information.remove(&id);
            if let Err(cleanup) = fs::remove_dir_all(&destination) {
                return Err(error.context(format!("Also could not remove uncommitted package: {cleanup}")));
            }
            return Err(error);
        }
        Ok(info)
    }

    /// Calling with `true` is the UI's explicit consent boundary. The UI must show
    /// the inspected hash, declared capabilities, and unrestricted-native-code warning.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<()> {
        let previous = self.entries.get(id).context("Plugin is not installed")?.clone();
        if enabled {
            ensure!(previous.quarantine.is_none(), "Plugin is quarantined: {}. Uninstall and reinstall to review it again", previous.quarantine.as_deref().unwrap_or(""));
            let package = package::inspect(&self.root.join("packages").join(id))?;
            ensure!(package.info.id == id && package.info.sha256 == previous.installed_hash, "Package changed since installation; reinstall and review its hash and capabilities");
            let entry = self.entries.get_mut(id).context("Plugin is not installed")?;
            entry.enabled = true;
            entry.approved_hash = Some(package.info.sha256.clone());
            entry.approved_capabilities = package.info.capabilities.clone();
            let mut info = package.info;
            info.enabled = true;
            self.information.insert(id.to_owned(), info);
        } else {
            self.entries.get_mut(id).context("Plugin is not installed")?.enabled = false;
            if let Some(info) = self.information.get_mut(id) { info.enabled = false; }
        }
        if let Err(error) = self.persist() {
            if let Some(info) = self.information.get_mut(id) { info.enabled = previous.enabled && previous.quarantine.is_none(); }
            self.entries.insert(id.to_owned(), previous);
            return Err(error);
        }
        Ok(())
    }

    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        let entry = self.entries.get(id).context("Plugin is not installed")?.clone();
        let destination = self.root.join("packages").join(id);
        let trash = tempfile::Builder::new().prefix(".remove-").tempdir_in(self.root.join("packages"))?;
        let moved = if destination.try_exists()? {
            ensure!(package::reject_link(&destination)?.is_dir(), "Refusing to remove a symlink or non-directory package");
            fs::rename(&destination, trash.path().join("package"))?;
            true
        } else { false };
        self.entries.remove(id);
        if let Err(error) = self.persist() {
            self.entries.insert(id.to_owned(), entry);
            if moved {
                if let Err(rollback) = fs::rename(trash.path().join("package"), destination) {
                    let retained = trash.keep();
                    return Err(error.context(format!("Rollback failed ({rollback}); package preserved at {}", retained.display())));
                }
            }
            return Err(error);
        }
        self.information.remove(id);
        trash.close().context("Plugin registration removed, but deleting its package failed; user data is preserved")?;
        Ok(())
    }

    pub fn execute(&mut self, id: &str, action: &str, params: &BTreeMap<String, String>) -> Result<String> {
        let entry = self.entries.get(id).context("Plugin is not installed")?.clone();
        ensure!(entry.enabled && entry.quarantine.is_none(), "Plugin is disabled or quarantined");
        let package = match package::inspect(&self.root.join("packages").join(id)) {
            Ok(package) => package,
            Err(error) => return self.fail(id, format!("Package verification failed: {error:#}")),
        };
        if package.info.id != id || package.info.sha256 != entry.installed_hash || entry.approved_hash.as_deref() != Some(package.info.sha256.as_str()) || entry.approved_capabilities != package.info.capabilities {
            return self.fail(id, "Package hash or capabilities no longer match consent".into());
        }
        ensure!(package.info.actions.iter().any(|candidate| candidate == action), "Plugin does not declare action: {action}");
        ensure!(params.len() <= 128 && params.iter().all(|(key, value)| key.len() <= 1024 && value.len() <= 64 * 1024), "Plugin parameters exceed limits");
        let data_dir = self.root.join("data").join(id);
        ensure_directory(&data_dir)?;
        let result = worker::execute(&package, action, params, data_dir);
        match result {
            Ok(response) if response.ok => Ok(response.output),
            Ok(response) => bail!("Plugin action failed: {}", response.error),
            Err(error) => self.fail(id, format!("Plugin worker was quarantined: {error:#}")),
        }
    }

    fn fail<T>(&mut self, id: &str, reason: String) -> Result<T> {
        if let Some(entry) = self.entries.get_mut(id) { entry.enabled = false; entry.quarantine = Some(reason.clone()); }
        if let Some(info) = self.information.get_mut(id) { info.enabled = false; }
        self.persist().with_context(|| format!("{reason}; quarantine could not be persisted"))?;
        bail!("{reason}")
    }

    fn persist(&self) -> Result<()> {
        let path = self.root.join("registry.json");
        if path.try_exists()? { ensure!(package::reject_link(&path)?.is_file(), "Invalid plugin registry path"); }
        let mut temporary = tempfile::NamedTempFile::new_in(&self.root)?;
        if path.try_exists()? { temporary.as_file().set_permissions(fs::metadata(&path)?.permissions())?; }
        serde_json::to_writer_pretty(&mut temporary, &Registry { version: 1, plugins: self.entries.values().cloned().collect() })?;
        temporary.write_all(b"\n")?;
        temporary.as_file().sync_all()?;
        temporary.persist(path).map_err(|error| error.error).context("Saving plugin registry atomically")?;
        #[cfg(unix)]
        File::open(&self.root)?.sync_all()?;
        Ok(())
    }
}

/// Invoke before GUI initialization, with the complete `std::env::args()` vector.
pub fn worker_main(args: &[String]) -> Result<()> { worker::main(args) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_registry_is_not_replaced() {
        let root = tempfile::tempdir().unwrap();
        let registry = root.path().join("registry.json");
        fs::write(&registry, b"not json").unwrap();
        assert!(Manager::new(root.path().to_owned()).is_err());
        assert_eq!(fs::read(registry).unwrap(), b"not json");
    }

    #[test]
    fn registry_has_an_exclusive_owner_and_user_data_survives() {
        let root = tempfile::tempdir().unwrap();
        let manager = Manager::new(root.path().to_owned()).unwrap();
        assert!(Manager::new(root.path().to_owned()).is_err());
        fs::write(root.path().join("data/user-file"), b"keep").unwrap();
        drop(manager);
        assert!(Manager::new(root.path().to_owned()).is_ok());
        assert_eq!(fs::read(root.path().join("data/user-file")).unwrap(), b"keep");
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    fn package_fixture(path: &Path) {
        // A header-only library cannot be loaded. Successful inspect/install of
        // this fixture proves those paths never execute library initializers.
        let library = if cfg!(target_os = "windows") { "test.dll" } else { "test.dylib" };
        #[cfg(target_os = "macos")]
        let bytes = {
            let mut bytes = vec![0u8; 32];
            bytes[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
            let cpu = if cfg!(target_arch = "aarch64") { 0x0100_000cu32 } else { 0x0100_0007 };
            bytes[4..8].copy_from_slice(&cpu.to_le_bytes());
            bytes[12..16].copy_from_slice(&6u32.to_le_bytes());
            bytes
        };
        #[cfg(target_os = "windows")]
        let bytes = {
            let mut bytes = vec![0u8; 512];
            bytes[..2].copy_from_slice(b"MZ");
            bytes[0x3c..0x40].copy_from_slice(&64u32.to_le_bytes());
            bytes[64..68].copy_from_slice(b"PE\0\0");
            let cpu = if cfg!(target_arch = "aarch64") { 0xaa64u16 } else { 0x8664 };
            bytes[68..70].copy_from_slice(&cpu.to_le_bytes());
            bytes[84..86].copy_from_slice(&240u16.to_le_bytes());
            bytes[86..88].copy_from_slice(&0x2000u16.to_le_bytes());
            bytes[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
            bytes
        };
        fs::write(path.join(library), bytes).unwrap();
        fs::write(path.join("plugin.json"), serde_json::to_vec(&serde_json::json!({
            "abi_version": 1, "id": "fixture", "name": "Fixture", "version": "1",
            "capabilities": [], "actions": ["hello"], "library": library
        })).unwrap()).unwrap();
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn install_is_disabled_and_duplicate_ids_are_rejected_without_loading() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package_fixture(source.path());
        let mut manager = Manager::new(root.path().to_owned()).unwrap();
        let preview = manager.inspect(source.path()).unwrap();
        let installed = manager.install(source.path()).unwrap();
        assert_eq!(preview.sha256, installed.sha256);
        assert!(!installed.enabled);
        assert!(manager.execute("fixture", "hello", &BTreeMap::new()).is_err());
        assert!(manager.install(source.path()).is_err());
        manager.set_enabled("fixture", true).unwrap();
        drop(manager);
        let manager = Manager::new(root.path().to_owned()).unwrap();
        assert!(manager.list()[0].enabled);
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn package_changes_revoke_consent_and_uninstall_preserves_data() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package_fixture(source.path());
        let mut manager = Manager::new(root.path().to_owned()).unwrap();
        let info = manager.install(source.path()).unwrap();
        manager.set_enabled("fixture", true).unwrap();
        fs::write(info.path.join("changed-data"), b"tampered").unwrap();
        assert!(manager.execute("fixture", "hello", &BTreeMap::new()).is_err());
        assert!(manager.quarantine_reason("fixture").is_some());
        drop(manager);
        let mut manager = Manager::new(root.path().to_owned()).unwrap();
        assert!(!manager.list()[0].enabled);
        assert!(manager.set_enabled("fixture", true).is_err());
        fs::create_dir_all(root.path().join("data/fixture")).unwrap();
        fs::write(root.path().join("data/fixture/keep"), b"user data").unwrap();
        manager.uninstall("fixture").unwrap();
        assert!(manager.list().is_empty());
        assert_eq!(fs::read(root.path().join("data/fixture/keep")).unwrap(), b"user data");
        assert!(source.path().join("plugin.json").is_file());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn refresh_rechecks_integrity_and_missing_packages_without_relocking() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package_fixture(source.path());
        let mut manager = Manager::new(root.path().to_owned()).unwrap();
        let info = manager.install(source.path()).unwrap();
        manager.set_enabled("fixture", true).unwrap();
        assert!(manager.refresh().unwrap()[0].enabled);
        fs::write(info.path.join("changed"), b"changed").unwrap();
        assert!(!manager.refresh().unwrap()[0].enabled);
        assert!(manager.quarantine_reason("fixture").is_some());
        fs::remove_dir_all(&info.path).unwrap();
        assert!(manager.refresh().unwrap()[0].actions.is_empty());
        assert!(manager.set_enabled("fixture", false).is_ok());
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    #[test]
    fn installation_is_bound_to_the_reviewed_package_hash() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        package_fixture(source.path());
        let mut manager = Manager::new(root.path().to_owned()).unwrap();
        let reviewed = manager.inspect(source.path()).unwrap();
        fs::write(source.path().join("changed-during-dialog"), b"changed").unwrap();
        assert!(manager.install_reviewed(source.path(), &reviewed.sha256).is_err());
        assert!(manager.list().is_empty());
        assert!(!root.path().join("packages/fixture").exists());
        let reviewed = manager.inspect(source.path()).unwrap();
        let installed = manager.install_reviewed(source.path(), &reviewed.sha256).unwrap();
        assert_eq!(installed.sha256, reviewed.sha256);
        assert!(!installed.enabled);
    }
}
