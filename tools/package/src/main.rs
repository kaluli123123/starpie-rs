use std::{error::Error, fs, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("cargo run --manifest-path tools/package/Cargo.toml -- [--debug]\nBuilds for this host: macOS 14+ .app with Finder extension, or Windows portable directory.\nOutput: dist/StarPie.app or dist/StarPie-windows. Refuses existing output.\nmacOS uses local ad-hoc signing, not distribution signing or notarization.\nNo installer, autostart or permission changes.");
        return Ok(());
    }
    if args.iter().any(|arg| arg != "--debug") || args.len() > 1 {
        return Err("Only --debug or --help is supported; cross-compilation is not performed".into());
    }
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return Err("Run this packager on macOS or Windows".into());
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize()?;
    let debug = !args.is_empty();
    let output = root.join("dist").join(if cfg!(target_os = "macos") { "StarPie.app" } else { "StarPie-windows" });
    if output.try_exists()? || fs::symlink_metadata(&output).is_ok() {
        return Err(format!("Output already exists; move it aside before packaging: {}", output.display()).into());
    }
    let target = root.join("target");
    let mut command = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    command.current_dir(&root).args(["build", "--locked", "--bin", "starpie-rs", "--manifest-path"])
        .arg(root.join("Cargo.toml")).arg("--target-dir").arg(&target);
    if !debug { command.arg("--release"); }
    if cfg!(target_os = "macos") { command.env("MACOSX_DEPLOYMENT_TARGET", "14.0"); }
    // Keep staging paths native even when a developer has a global Cargo target setting.
    command.env_remove("CARGO_BUILD_TARGET");
    if !command.status()?.success() { return Err("Application build failed; no bundle was staged".into()); }
    let executable = if cfg!(target_os = "windows") { "starpie-rs.exe" } else { "starpie-rs" };
    let built = target.join(if debug { "debug" } else { "release" }).join(executable);
    if cfg!(target_os = "macos") {
        let mut extension = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
        extension.current_dir(&root).args(["build", "--locked", "--manifest-path"])
            .arg(root.join("tools/finder-extension/Cargo.toml")).arg("--target-dir").arg(&target)
            .env("MACOSX_DEPLOYMENT_TARGET", "14.0").env_remove("CARGO_BUILD_TARGET");
        if !debug { extension.arg("--release"); }
        if !extension.status()?.success() { return Err("Finder extension build failed; no bundle was staged".into()); }
    }
    fs::create_dir_all(root.join("dist"))?;
    fs::create_dir(&output)?;
    let result = (|| -> Result<(), Box<dyn Error>> {
        if cfg!(target_os = "macos") {
            let contents = output.join("Contents");
            fs::create_dir_all(contents.join("MacOS"))?;
            fs::copy(&built, contents.join("MacOS").join(executable))?;
            fs::write(contents.join("Info.plist"), include_str!("../Info.plist"))?;
            fs::create_dir_all(contents.join("Resources"))?;
            fs::copy(root.join("LICENSE"), contents.join("Resources/LICENSE"))?;
            let extension = contents.join("PlugIns/StarPieFinder.appex/Contents");
            fs::create_dir_all(extension.join("MacOS"))?;
            fs::copy(target.join(if debug { "debug" } else { "release" }).join("starpie-finder-extension"),
                extension.join("MacOS/starpie-finder-extension"))?;
            fs::copy(root.join("tools/finder-extension/Info.plist"), extension.join("Info.plist"))?;
            let extension_bundle = extension.parent().ok_or("Invalid extension staging path")?;
            if !Command::new("/usr/bin/codesign").args(["--force", "--sign", "-", "--entitlements"])
                .arg(root.join("tools/finder-extension/entitlements.plist")).arg(extension_bundle).status()?.success() {
                return Err("Finder extension local signing failed".into());
            }
            if !Command::new("/usr/bin/codesign").args(["--force", "--sign", "-"]).arg(&output).status()?.success() {
                return Err("Application local signing failed".into());
            }
            if !Command::new("/usr/bin/codesign").args(["--verify", "--deep", "--strict"]).arg(&output).status()?.success() {
                return Err("Packaged application signature verification failed".into());
            }
        } else {
            fs::copy(&built, output.join(executable))?;
            fs::copy(root.join("LICENSE"), output.join("LICENSE"))?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        // This directory was created by this invocation; never remove pre-existing output.
        fs::remove_dir_all(&output)?;
        return Err(error);
    }
    println!("Packaged {} ({}, {})", output.display(), std::env::consts::ARCH, if debug { "debug" } else { "release" });
    println!("Local artifact only; macOS uses ad-hoc signing. Finder activation, Windows runtime and distribution signing require separate validation.");
    Ok(())
}

