use std::{error::Error, fs, path::PathBuf, process::Command};

fn main() -> Result<(), Box<dyn Error>> {
    if !cfg!(any(target_os = "macos", target_os = "windows")) {
        return Err("The sample native plugin supports macOS and Windows only".into());
    }
    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target = source.join("target");
    let status = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .arg("build").arg("--release").arg("--lib")
        .arg("--manifest-path").arg(source.join("Cargo.toml"))
        .arg("--target-dir").arg(&target).status()?;
    if !status.success() { return Err("Building the sample native library failed".into()); }
    let package = target.join("starpie-sample-package");
    if fs::symlink_metadata(&package).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err("Refusing to write a sample package through a symlink".into());
    }
    fs::create_dir_all(&package)?;
    let manifest = starpie_sample::manifest();
    let library = manifest["library"].as_str().ok_or("Missing library in bundled manifest")?;
    for file in ["plugin.json", library] {
        if fs::symlink_metadata(package.join(file)).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err("Refusing to overwrite a symlink in the sample package".into());
        }
    }
    fs::copy(target.join("release").join(library), package.join(library))?;
    fs::write(package.join("plugin.json"), serde_json::to_vec_pretty(&manifest)?)?;
    println!("Install this package directory in StarPie: {}", package.display());
    println!("Review its package SHA-256 and native-code permissions before enabling action hello.");
    Ok(())
}
