use super::*;
use std::{collections::{HashMap, HashSet}, io::{Cursor, Read}, sync::{Arc, Barrier}};

fn root(directory: &tempfile::TempDir) -> PathBuf {
    // macOS's temporary directory can contain the system /var -> /private/var symlink.
    directory.path().canonicalize().unwrap()
}

#[test]
fn folders_preserve_existing_entries_and_keep_their_names() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    fs::create_dir(directory.join("New Folder")).unwrap();
    fs::write(directory.join("New Folder/keep"), b"nested content").unwrap();
    fs::write(directory.join("New Folder (2)"), b"existing file").unwrap();
    let created = create_folder(&directory, "New Folder").unwrap();
    assert_eq!(created, directory.join("New Folder (3)"));
    assert!(created.is_dir());
    assert_eq!(fs::read_dir(&created).unwrap().count(), 0);
    assert_eq!(fs::read(directory.join("New Folder/keep")).unwrap(), b"nested content");
    assert_eq!(fs::read(directory.join("New Folder (2)")).unwrap(), b"existing file");
    assert_eq!(create_folder(&directory, "notes.txt").unwrap(), directory.join("notes.txt"));
}

#[test]
fn folder_creation_rejects_invalid_names_and_non_directory_parents() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    for name in ["", "..", "../escape", "bad/name", "bad\\name", "NUL", "name.", " name"] {
        assert!(create_folder(&directory, name).is_err(), "{name:?}");
    }
    assert!(create_folder(&directory, &"a".repeat(256)).is_err());
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    fs::write(directory.join("document"), b"keep").unwrap();
    assert!(create_folder(&directory.join("document"), "child").is_err());
    assert!(create_folder(&directory.join("missing"), "child").is_err());
    assert_eq!(fs::read(directory.join("document")).unwrap(), b"keep");
}

#[test]
fn concurrent_folder_creators_get_distinct_empty_directories() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    let barrier = Barrier::new(8);
    let paths = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8).map(|_| {
            let directory = &directory;
            let barrier = &barrier;
            scope.spawn(move || {
                barrier.wait();
                create_folder(directory, "shared").unwrap()
            })
        }).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).collect::<HashSet<_>>()
    });
    assert_eq!(paths.len(), 8);
    for path in paths {
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(path).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn folders_refuse_symlink_entries_and_parent_aliases() {
    use std::os::unix::fs::symlink;
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    fs::create_dir(directory.join("real")).unwrap();
    fs::write(directory.join("real/keep"), b"keep").unwrap();
    symlink(directory.join("real"), directory.join("alias")).unwrap();
    symlink(directory.join("absent"), directory.join("dangling")).unwrap();
    assert!(create_folder(&directory, "alias").is_err());
    assert!(create_folder(&directory, "dangling").is_err());
    assert!(create_folder(&directory.join("alias"), "child").is_err());
    assert_eq!(fs::read_dir(directory.join("real")).unwrap().count(), 1);
    assert_eq!(fs::read(directory.join("real/keep")).unwrap(), b"keep");
    assert!(!directory.join("alias (2)").exists());
    assert!(!directory.join("dangling (2)").exists());
}

#[test]
fn all_nineteen_formats_create_one_correctly_named_file() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    let mut extensions = HashSet::new();
    assert_eq!(Format::ALL.len(), 19);
    for format in Format::ALL {
        assert!(extensions.insert(format.extension()));
        let path = create_file(&directory, "未命名", format).unwrap();
        assert_eq!(path.file_name().unwrap(), format!("未命名.{}", format.extension()).as_str());
        assert!(path.is_file());
    }
    assert_eq!(fs::read_dir(directory).unwrap().count(), 19);
}

#[test]
fn names_are_basenames_with_one_selected_extension() {
    for (input, format, expected) in [
        ("Untitled", Format::Txt, "Untitled.txt"),
        ("notes.TXT", Format::Txt, "notes.txt"),
        ("notes.txt.txt", Format::Txt, "notes.txt"),
        ("report.docx", Format::Pdf, "report.pdf"),
        ("data.json", Format::Yaml, "data.yaml"),
        (".env", Format::Txt, ".env.txt"),
        ("a.b", Format::Json, "a.b.json"),
        ("中文 文件", Format::Txt, "中文 文件.txt"),
    ] {
        assert_eq!(candidate_name(filename_stem(input, format).unwrap(), format, 1).unwrap(), expected);
    }
    for input in ["", " ", ".", "..", "../escape", "a/b", "a\\b", "/tmp/a", "C:escape", "a\0b",
        "a\nb", "name.", "name ", " name", ".txt", "..txt", "a?.txt", "NUL", "con.txt", "COM1", "LPT9.rs"] {
        assert!(filename_stem(input, Format::Txt).is_err(), "accepted {input:?}");
    }
    assert!(filename_stem("COM10", Format::Txt).is_ok());
    assert!(candidate_name(&"a".repeat(251), Format::Txt, 1).is_ok());
    assert!(candidate_name(&"a".repeat(252), Format::Txt, 1).is_err());
    assert!(candidate_name(&"a".repeat(251), Format::Txt, 2).is_err());
    assert!(candidate_name(&"字".repeat(83), Format::Txt, 1).is_ok());
    assert!(candidate_name(&"字".repeat(84), Format::Txt, 1).is_err());
}

#[test]
fn collisions_preserve_existing_contents_and_skip_directories() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    fs::write(directory.join("notes.txt"), b"original user content").unwrap();
    fs::create_dir(directory.join("notes (2).txt")).unwrap();
    let created = create_file(&directory, "notes.txt", Format::Txt).unwrap();
    assert_eq!(created, directory.join("notes (3).txt"));
    assert_eq!(fs::read(directory.join("notes.txt")).unwrap(), b"original user content");
    assert!(directory.join("notes (2).txt").is_dir());
}

#[test]
fn concurrent_creators_never_overwrite_each_other() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    let barrier = Arc::new(Barrier::new(8));
    let paths = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..8).map(|_| {
            let barrier = barrier.clone();
            let directory = &directory;
            scope.spawn(move || {
                barrier.wait();
                create_file(directory, "shared", Format::Json).unwrap()
            })
        }).collect();
        workers.into_iter().map(|worker| worker.join().unwrap()).collect::<HashSet<_>>()
    });
    assert_eq!(paths.len(), 8);
    for path in paths { assert_eq!(serde_json::from_slice::<serde_json::Value>(&fs::read(path).unwrap()).unwrap(), serde_json::json!({})); }
}

#[test]
fn invalid_names_and_document_destinations_do_not_write_files() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    for name in ["../outside", "bad/name", "bad\\name", "", "..", "NUL"] {
        assert!(create_file(&directory, name, Format::Txt).is_err());
    }
    assert_eq!(fs::read_dir(&directory).unwrap().count(), 0);
    let document = directory.join("document.alias");
    fs::write(&document, b"existing document").unwrap();
    assert!(create_file(&document, "new", Format::Txt).is_err());
    assert!(create_file(&directory.join("missing"), "new", Format::Txt).is_err());
    assert_eq!(fs::read(document).unwrap(), b"existing document");
    assert_eq!(fs::read_dir(directory).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn symlink_destinations_and_ancestors_are_rejected_without_following_links() {
    use std::os::unix::fs::symlink;
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    let target = directory.join("original.txt");
    fs::write(&target, b"keep").unwrap();
    symlink(&target, directory.join("linked.txt")).unwrap();
    assert!(create_file(&directory, "linked", Format::Txt).is_err());
    symlink(directory.join("absent"), directory.join("dangling.txt")).unwrap();
    assert!(create_file(&directory, "dangling", Format::Txt).is_err());
    let real = directory.join("real");
    fs::create_dir(&real).unwrap();
    fs::create_dir(real.join("nested")).unwrap();
    symlink(&real, directory.join("alias")).unwrap();
    assert!(create_file(&directory.join("alias"), "new", Format::Txt).is_err());
    assert!(create_file(&directory.join("alias/nested"), "new", Format::Txt).is_err());
    assert_eq!(fs::read(target).unwrap(), b"keep");
    assert_eq!(fs::read_dir(real.join("nested")).unwrap().count(), 0);
    assert!(!directory.join("linked (2).txt").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn pinned_directory_cannot_be_redirected_after_open() {
    use std::os::unix::fs::symlink;
    let temporary = tempfile::tempdir().unwrap();
    let directory = root(&temporary);
    let original = directory.join("original");
    let moved = directory.join("moved");
    let outside = directory.join("outside");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&outside).unwrap();
    let destination = Destination::open(&original).unwrap();
    fs::rename(&original, &moved).unwrap();
    symlink(&outside, &original).unwrap();
    destination.create("safe.txt").unwrap();
    assert!(moved.join("safe.txt").is_file());
    assert!(!outside.join("safe.txt").exists());
}

fn read_package(format: Format) -> HashMap<String, String> {
    let mut bytes = Cursor::new(Vec::new());
    templates::write(&mut bytes, format).unwrap();
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes.into_inner())).unwrap();
    let mut parts = HashMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        let name = entry.name().to_owned();
        let mut content = String::new();
        entry.read_to_string(&mut content).unwrap();
        roxmltree::Document::parse(&content).unwrap();
        assert!(parts.insert(name, content).is_none(), "duplicate package part");
    }
    parts
}

fn resolve_target(source: &str, target: &str) -> String {
    let mut segments: Vec<_> = if target.starts_with('/') { Vec::new() }
        else { source.rsplit_once('/').map(|(parent, _)| parent.split('/').collect()).unwrap_or_default() };
    for segment in target.split('/') {
        match segment {
            "" | "." => {},
            ".." => { assert!(segments.pop().is_some(), "relationship escapes package"); }
            segment => segments.push(segment),
        }
    }
    segments.join("/")
}

#[test]
fn office_packages_parse_and_all_relationships_and_content_types_resolve() {
    const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    for (format, main, root_name) in [(Format::Docx, "word/document.xml", "document"),
        (Format::Xlsx, "xl/workbook.xml", "workbook"), (Format::Pptx, "ppt/presentation.xml", "presentation")] {
        let parts = read_package(format);
        assert_eq!(roxmltree::Document::parse(&parts[main]).unwrap().root_element().tag_name().name(), root_name);
        let types = roxmltree::Document::parse(&parts["[Content_Types].xml"]).unwrap();
        let mut typed_parts = HashSet::new();
        for node in types.root_element().children().filter(|node| node.has_tag_name("Override")) {
            let part = node.attribute("PartName").unwrap().trim_start_matches('/');
            assert!(parts.contains_key(part), "missing typed part {part}");
            assert!(node.attribute("ContentType").unwrap().starts_with("application/vnd.openxmlformats-officedocument."));
            typed_parts.insert(part.to_owned());
        }
        assert!(typed_parts.contains(main));
        for (name, content) in &parts {
            if !name.ends_with(".rels") { continue; }
            let source = if name == "_rels/.rels" { String::new() }
                else { name.replace("/_rels/", "/").strip_suffix(".rels").unwrap().to_owned() };
            let relationships = roxmltree::Document::parse(content).unwrap();
            let mut ids = HashSet::new();
            for node in relationships.root_element().children().filter(|node| node.is_element()) {
                assert!(ids.insert(node.attribute("Id").unwrap()));
                assert_ne!(node.attribute("TargetMode"), Some("External"));
                let target = resolve_target(&source, node.attribute("Target").unwrap());
                assert!(parts.contains_key(&target), "missing relationship target {target}");
            }
            if !source.is_empty() {
                let document = roxmltree::Document::parse(&parts[&source]).unwrap();
                for node in document.descendants() {
                    if let Some(id) = node.attribute((REL_NS, "id")) { assert!(ids.contains(id), "unresolved id {id}"); }
                }
            }
        }
        let root_relationships = roxmltree::Document::parse(&parts["_rels/.rels"]).unwrap();
        assert!(root_relationships.descendants().any(|node| node.attribute("Target") == Some(main)));
    }
}

#[test]
fn office_documents_contain_a_real_blank_page_sheet_and_slide() {
    let docx = read_package(Format::Docx);
    let document = roxmltree::Document::parse(&docx["word/document.xml"]).unwrap();
    assert!(document.descendants().any(|node| node.tag_name().name() == "body"));
    assert!(document.descendants().any(|node| node.tag_name().name() == "p"));
    let xlsx = read_package(Format::Xlsx);
    let workbook = roxmltree::Document::parse(&xlsx["xl/workbook.xml"]).unwrap();
    assert_eq!(workbook.descendants().filter(|node| node.tag_name().name() == "sheet").count(), 1);
    let worksheet = roxmltree::Document::parse(&xlsx["xl/worksheets/sheet1.xml"]).unwrap();
    assert!(worksheet.descendants().any(|node| node.tag_name().name() == "sheetData"));
    let pptx = read_package(Format::Pptx);
    let presentation = roxmltree::Document::parse(&pptx["ppt/presentation.xml"]).unwrap();
    assert_eq!(presentation.descendants().filter(|node| node.tag_name().name() == "sldId").count(), 1);
    for (path, tag) in [("ppt/slides/slide1.xml", "sld"), ("ppt/slideMasters/slideMaster1.xml", "sldMaster"),
        ("ppt/slideLayouts/slideLayout1.xml", "sldLayout"), ("ppt/theme/theme1.xml", "theme")] {
        assert_eq!(roxmltree::Document::parse(&pptx[path]).unwrap().root_element().tag_name().name(), tag);
    }
}

#[test]
fn pdf_cross_reference_offsets_and_blank_page_are_consistent() {
    let mut bytes = Cursor::new(Vec::new());
    templates::write(&mut bytes, Format::Pdf).unwrap();
    let bytes = bytes.into_inner();
    assert!(bytes.starts_with(b"%PDF-1.4\n"));
    assert!(bytes.ends_with(b"%%EOF\n"));
    let text = String::from_utf8_lossy(&bytes);
    let startxref = text.rsplit_once("startxref\n").unwrap().1.lines().next().unwrap().parse::<usize>().unwrap();
    let xref = std::str::from_utf8(&bytes[startxref..]).unwrap();
    let mut lines = xref.lines();
    assert_eq!(lines.next(), Some("xref"));
    assert_eq!(lines.next(), Some("0 5"));
    assert_eq!(lines.next(), Some("0000000000 65535 f "));
    for id in 1..=4 {
        let entry = lines.next().unwrap();
        let offset = entry[..10].parse::<usize>().unwrap();
        assert!(bytes[offset..].starts_with(format!("{id} 0 obj\n").as_bytes()));
        assert_eq!(&entry[11..], "00000 n ");
    }
    assert!(text.contains("/Type /Catalog /Pages 2 0 R"));
    assert!(text.contains("/Type /Pages /Kids [3 0 R] /Count 1"));
    assert!(text.contains("/Type /Page /Parent 2 0 R /MediaBox [0 0 612 792]"));
    assert!(text.contains("/Length 0 >>\nstream\nendstream"));
    assert!(xref.contains("trailer\n<< /Size 5 /Root 1 0 R >>"));
}

#[test]
fn structured_text_templates_parse_and_rtf_has_balanced_groups() {
    let mut json = Cursor::new(Vec::new());
    templates::write(&mut json, Format::Json).unwrap();
    assert_eq!(serde_json::from_slice::<serde_json::Value>(json.get_ref()).unwrap(), serde_json::json!({}));
    let mut xml = Cursor::new(Vec::new());
    templates::write(&mut xml, Format::Xml).unwrap();
    assert_eq!(roxmltree::Document::parse(std::str::from_utf8(xml.get_ref()).unwrap()).unwrap()
        .root_element().tag_name().name(), "document");
    let mut rtf = Cursor::new(Vec::new());
    templates::write(&mut rtf, Format::Rtf).unwrap();
    assert!(rtf.get_ref().starts_with(b"{\\rtf1\\ansi"));
    let mut depth = 0;
    for &byte in rtf.get_ref() {
        if byte == b'{' { depth += 1; }
        if byte == b'}' { depth -= 1; }
        assert!(depth >= 0);
    }
    assert_eq!(depth, 0);
}
