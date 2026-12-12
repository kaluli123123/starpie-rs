use std::path::{Path, PathBuf};

pub fn directory_for_target(path: &Path, home: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !home.is_absolute() || home.parent().is_none() {
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    let directory = if metadata.is_dir() {
        path
    } else if metadata.is_file() {
        path.parent()?
    } else {
        return None;
    };
    let directory = directory.canonicalize().ok()?;
    directory.starts_with(home).then_some(directory)
}

pub fn containing_app(extension: &Path) -> Option<PathBuf> {
    if extension.extension()? != "appex" {
        return None;
    }
    let plugins = extension.parent()?;
    let contents = plugins.parent()?;
    let application = contents.parent()?;
    (plugins.file_name()? == "PlugIns"
        && contents.file_name()? == "Contents"
        && application.extension()? == "app")
    .then(|| application.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_one_directory_without_leaving_home() {
        let temporary = tempfile::tempdir().unwrap();
        let home = temporary.path().canonicalize().unwrap();
        let folder = home.join("name with 'quotes' & symbols + #% 中文");
        std::fs::create_dir(&folder).unwrap();
        let file = folder.join("file.txt");
        std::fs::write(&file, "existing").unwrap();
        assert_eq!(directory_for_target(&folder, &home), Some(folder.clone()));
        assert_eq!(directory_for_target(&file, &home), Some(folder));
        assert_eq!(directory_for_target(&home.join("missing"), &home), None);
        assert_eq!(directory_for_target(Path::new("relative"), &home), None);
        assert_eq!(directory_for_target(&home, Path::new("/")), None);
        assert_eq!(directory_for_target(home.parent().unwrap(), &home), None);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_directory_symlinks_outside_home() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let home = root.join("home");
        let outside = root.join("outside");
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let link = home.join("link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        assert_eq!(directory_for_target(&link, &home), None);
    }

    #[test]
    fn discovers_only_the_direct_containing_app() {
        let app = PathBuf::from("/Applications/StarPie.app");
        assert_eq!(
            containing_app(&app.join("Contents/PlugIns/StarPieFinder.appex")),
            Some(app.clone())
        );
        assert_eq!(containing_app(&app.join("wrong/StarPieFinder.appex")), None);
        assert_eq!(containing_app(&app.join("Contents/PlugIns/not-an-extension")), None);
    }
}
