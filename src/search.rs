use anyhow::{ensure, Context, Result};
use std::{collections::{HashSet, VecDeque}, fs, io::ErrorKind, path::{Path, PathBuf}};

pub const DEFAULT_SELECTED_TEXT_URL: &str = "https://www.google.com/search?q={query}";

/// Substitute one query component without allowing selected text to change URL structure.
pub fn selected_text_url(template: &str, text: &str) -> Result<reqwest::Url> {
    ensure!(!text.trim().is_empty(), "No selected text");
    let template = if template.trim().is_empty() { DEFAULT_SELECTED_TEXT_URL } else { template.trim() };
    ensure!(template.matches("{query}").count() == 1, "Search URL must contain exactly one {{query}}");
    let mut encoded = String::with_capacity(text.len());
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push('%');
            encoded.push(HEX[(byte >> 4) as usize] as char);
            encoded.push(HEX[(byte & 15) as usize] as char);
        }
    }
    let target = template.replace("{query}", &encoded);
    let url = reqwest::Url::parse(&target).map_err(|_| anyhow::anyhow!("Invalid search URL template"))?;
    ensure!(matches!(url.scheme(), "https" | "http") && url.host_str().is_some(), "Search URL must use http or https");
    // The query belongs in the path/query/fragment, never in the authority or credentials.
    let authority_start = template.find("://").context("Search URL must use http or https")? + 3;
    let authority_end = template[authority_start..].find(['/', '?', '#']).map(|index| authority_start + index).unwrap_or(template.len());
    ensure!(template.find("{query}").is_some_and(|index| index >= authority_end), "Search placeholder must follow the URL host");
    Ok(url)
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub category: String,
}

/// Index installed applications, the user's files, and mounted data volumes.
/// Protected directories and transiently removed files are not indexable; other I/O errors are returned.
pub fn scan() -> Result<Vec<Entry>> {
    let home = directories::BaseDirs::new().context("Cannot locate the home directory")?.home_dir().to_path_buf();
    let mut roots = vec![home.clone()];
    #[cfg(target_os = "macos")]
    roots.extend([PathBuf::from("/Applications"), PathBuf::from("/System/Applications"), PathBuf::from("/Volumes")]);
    #[cfg(target_os = "windows")]
    {
        for variable in ["ProgramData", "ProgramFiles", "ProgramFiles(x86)", "PUBLIC"] {
            if let Some(path) = std::env::var_os(variable) { roots.push(PathBuf::from(path)); }
        }
        #[link(name = "kernel32")]
        unsafe extern "system" { fn GetLogicalDrives() -> u32; fn GetDriveTypeW(root: *const u16) -> u32; }
        let drives = unsafe { GetLogicalDrives() };
        ensure!(drives != 0, "Cannot enumerate Windows drives: {}", std::io::Error::last_os_error());
        for drive in b'A'..=b'Z' {
            if drives & (1 << (drive - b'A')) != 0 {
                let root = format!("{}:\\", drive as char);
                let wide: Vec<u16> = root.encode_utf16().chain(Some(0)).collect();
                // Do not wake network shares or optical drives during a local search refresh.
                if matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3) { roots.push(root.into()); }
            }
        }
    }
    let mut pending: VecDeque<_> = roots.into_iter().collect();
    let mut visited = HashSet::new();
    let mut entries = Vec::new();
    while let Some(directory) = pending.pop_front() {
        let canonical = match fs::canonicalize(&directory) {
            Ok(path) => path,
            Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) => continue,
            Err(error) => return Err(error).with_context(|| format!("Cannot resolve {}", directory.display())),
        };
        if !visited.insert(canonical) { continue; }
        let children = match fs::read_dir(&directory) {
            Ok(children) => children,
            Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) => continue,
            Err(error) => return Err(error).with_context(|| format!("Cannot index {}", directory.display())),
        };
        for child in children {
            let child = match child {
                Ok(child) => child,
                Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) => continue,
                Err(error) => return Err(error).context("Cannot read search directory entry"),
            };
            let path = child.path();
            let name = child.file_name().to_string_lossy().into_owned();
            let file_type = match child.file_type() {
                Ok(kind) => kind,
                Err(error) if matches!(error.kind(), ErrorKind::PermissionDenied | ErrorKind::NotFound) => continue,
                Err(error) => return Err(error).with_context(|| format!("Cannot inspect {}", path.display())),
            };
            // Never traverse symlinks/reparse targets: mounted roots are already explicit and loops are unsafe.
            if file_type.is_symlink() { continue; }
            let is_dir = file_type.is_dir();
            let category = classify(&path, is_dir);
            if is_dir && ignored(&name, &path, &home) { continue; }
            if is_dir && category != "App" { pending.push_back(path.clone()); }
            entries.push(Entry { name, path, category: category.into() });
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.path.cmp(&b.path)));
    Ok(entries)
}

fn ignored(name: &str, path: &Path, home: &Path) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), ".git" | ".hg" | ".svn" | "node_modules" | "target" | ".gradle" | ".nuget" | ".cache" | "$recycle.bin" | "system volume information" | "winsxs" | "$winreagent" | "recovery" | "msocache")
        || path == home.join("Library")
        || path == home.join("AppData").join("Local").join("Temp")
        || path == Path::new("C:\\Windows")
}

fn classify(path: &Path, is_dir: bool) -> &'static str {
    let extension = path.extension().and_then(|v| v.to_str()).unwrap_or("").to_ascii_lowercase();
    if is_dir { return if extension == "app" { "App" } else { "Folder" }; }
    match extension.as_str() {
        "exe" | "lnk" | "bat" | "cmd" | "ps1" | "appref-ms" => "App",
        "sldprt" | "sldasm" | "slddrw" | "step" | "stp" | "iges" | "igs" | "dwg" | "dxf" | "prt" | "asm" | "catpart" | "x_t" | "x_b" => "CAD",
        "md" | "txt" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "pdf" | "py" | "rs" | "cs" | "cpp" | "c" | "h" | "json" | "xml" | "csv" | "rtf" | "odt" | "pages" | "numbers" | "key" => "Doc",
        "mp4" | "mkv" | "avi" | "mov" | "flv" | "wmv" | "rmvb" | "webm" | "ts" | "m4v" | "3gp" | "f4v" => "Video",
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" | "bmp" | "tiff" => "Image",
        "cpl" | "msc" => "System",
        _ => "Other",
    }
}

pub fn query(entries: &[Entry], query: &str, category: Option<&str>) -> Vec<Entry> {
    let query = query.trim().to_lowercase();
    let terms: Vec<_> = query.split_whitespace().collect();
    let category = category.filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("all"));
    let mut matches: Vec<_> = entries.iter().filter_map(|entry| {
        if category.is_some_and(|v| !entry.category.eq_ignore_ascii_case(v)) { return None; }
        let name = entry.name.to_lowercase();
        if terms.iter().any(|term| !name.contains(term)) {
            let path = entry.path.to_string_lossy().to_lowercase();
            if !terms.iter().all(|term| name.contains(term) || path.contains(term)) { return None; }
        }
        let score = if name == query { 0 } else if name.starts_with(&query) { 1 } else if name.contains(&query) { 2 } else { 3 };
        Some((score, name, entry))
    }).collect();
    matches.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.path.cmp(&b.2.path)));
    matches.into_iter().map(|(_, _, entry)| entry.clone()).collect()
}

pub fn windows() -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for window in xcap::Window::all().context("Cannot enumerate native application windows")? {
        let title = window.title().context("Cannot read window title")?;
        let app = window.app_name().context("Cannot read window application")?;
        if title.trim().is_empty() { continue; }
        let pid = window.pid().context("Cannot read window process ID")?;
        let id = window.id().context("Cannot read window ID")?;
        entries.push(Entry { name: format!("{title} — {app}"), path: PathBuf::from(format!("starpie-window:{pid}:{id}")), category: "Window".into() });
    }
    Ok(entries)
}

pub fn launch(entry: &Entry) -> Result<()> {
    if entry.category.eq_ignore_ascii_case("Window") {
        let encoded = entry.path.to_str().context("Invalid window entry encoding")?;
        let parts: Vec<_> = encoded.split(':').collect();
        ensure!(parts.len() == 3 && parts[0] == "starpie-window", "Invalid window entry");
        let pid = parts[1].parse::<u32>().context("Invalid window process ID")?;
        let id = parts[2].parse::<u32>().context("Invalid window ID")?;
        ensure!(xcap::Window::all()?.iter().any(|window| window.id().ok() == Some(id) && window.pid().ok() == Some(pid)), "Selected window has closed; refresh the window list");
        #[cfg(target_os = "macos")]
        return crate::actions::macos::activate_window(pid, id);
        #[cfg(target_os = "windows")]
        return crate::actions::windows::activate_window(pid, id);
    }
    ensure!(entry.path.exists(), "Search result no longer exists: {}", entry.path.display());
    open::that_detached(&entry.path).context("Cannot open selected search result")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selected_search_encodes_one_component_without_shell_interpretation() {
        let url = selected_text_url("https://example.com/find?q={query}&lang=en", " 中 文\n&x=1#'\"$(x) ").unwrap();
        assert_eq!(url.query_pairs().find(|(key, _)| key == "q").unwrap().1, " 中 文\n&x=1#'\"$(x) ");
        assert_eq!(url.query_pairs().count(), 2);
        assert!(url.fragment().is_none());
        assert!(url.as_str().contains("%E4%B8%AD"));
    }
    #[test]
    fn selected_search_rejects_no_selection_and_unsafe_templates() {
        for text in ["", " \n\t"] { assert!(selected_text_url("", text).is_err()); }
        for template in ["https://example.com", "javascript:{query}", "file:///{query}", "https://{query}.com/", "https://example.com/{query}?q={query}"] {
            assert!(selected_text_url(template, "value").is_err(), "{template}");
        }
        assert!(selected_text_url("", "value").unwrap().as_str().starts_with("https://www.google.com/"));
    }
    fn entry(name: &str, category: &str) -> Entry { Entry { name: name.into(), path: PathBuf::from(name), category: category.into() } }
    #[test]
    fn ranks_names_and_filters_categories_without_losing_unicode() {
        let entries = vec![entry("Report draft.txt", "Doc"), entry("Report", "Folder"), entry("REPORT.txt", "Doc"), entry("中文笔记.md", "Doc")];
        assert_eq!(query(&entries, "report", None)[0].name, "Report");
        assert_eq!(query(&entries, "REPORT", Some("doc")).len(), 2);
        assert_eq!(query(&entries, "中文", Some("All"))[0].name, "中文笔记.md");
        assert!(query(&entries, "report missing", None).is_empty());
    }
    #[test]
    fn application_bundles_are_not_plain_folders() {
        assert_eq!(classify(Path::new("Example.app"), true), "App");
        assert_eq!(classify(Path::new("drawing.STEP"), false), "CAD");
        assert_eq!(classify(Path::new("notes.rs"), false), "Doc");
    }
}
