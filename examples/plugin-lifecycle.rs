//! Permission-free lifecycle smoke for a trusted sample package, using temporary storage.
use std::{collections::BTreeMap, fs, path::PathBuf};
use anyhow::{Context, Result, ensure};
use starpie_rs::plugins::{Manager, worker_main};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "--plugin-worker") {
        return worker_main(&args);
    }
    ensure!(args.len() == 2, "Usage: cargo run --example plugin-lifecycle -- PATH_TO_TRUSTED_SAMPLE_PACKAGE");
    let package = PathBuf::from(&args[1]).canonicalize().context("Locate the sample package")?;
    let storage = tempfile::Builder::new().prefix("starpie-plugin-smoke-").tempdir()?;
    let root = storage.path().join("plugins");
    let mut manager = Manager::new(root.clone())?;
    let inspected = manager.inspect(&package)?;
    ensure!(inspected.id == "starpie-sample" && inspected.capabilities.is_empty(), "Use only the bundled, capability-free sample package");
    println!("inspect: {} {} sha256={}", inspected.id, inspected.version, inspected.sha256);
    let info = manager.install_reviewed(&package, &inspected.sha256)?;
    ensure!(!info.enabled, "Installed plugins must start disabled");
    let params = BTreeMap::from([("name".into(), "Rust".into())]);
    ensure!(manager.execute(&info.id, "hello", &params).is_err(), "Disabled plugin unexpectedly executed");
    println!("install: disabled; execution rejected");
    manager.set_enabled(&info.id, true)?;
    let output = manager.execute(&info.id, "hello", &params)?;
    ensure!(output == "Hello, Rust! This action ran in a native Rust plugin worker.", "Unexpected sample output: {output}");
    println!("execute: {output}");
    let data = root.join("data").join(&info.id).join("smoke.txt");
    fs::write(&data, "retained plugin data")?;
    manager.set_enabled(&info.id, false)?;
    drop(manager);
    let mut manager = Manager::new(root)?;
    let entries = manager.list();
    ensure!(entries.len() == 1 && !entries[0].enabled, "Disabled registration did not persist");
    ensure!(manager.execute(&info.id, "hello", &params).is_err(), "Reopened disabled plugin unexpectedly executed");
    println!("disable/reopen: persisted; execution rejected");
    manager.uninstall(&info.id)?;
    ensure!(manager.list().is_empty(), "Uninstall left a registration");
    ensure!(fs::read_to_string(data)? == "retained plugin data", "Uninstall removed plugin data");
    ensure!(package.join("plugin.json").is_file(), "Source package was removed");
    println!("uninstall: registration removed; plugin data and source preserved");
    drop(manager);
    storage.close()?;
    println!("PASS: lifecycle completed in temporary storage; no GUI, hooks, permission requests or user registry changes");
    Ok(())
}
