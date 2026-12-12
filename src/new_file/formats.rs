#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Format {
    #[default]
    Txt,
    Markdown, Rtf, Csv, Json, Xml, Yaml, Toml, Html, Css,
    JavaScript, TypeScript, Python, Rust, Shell, Docx, Xlsx, Pptx, Pdf,
}

impl Format {
    pub const ALL: [Self; 19] = [Self::Txt, Self::Markdown, Self::Rtf, Self::Csv, Self::Json,
        Self::Xml, Self::Yaml, Self::Toml, Self::Html, Self::Css, Self::JavaScript,
        Self::TypeScript, Self::Python, Self::Rust, Self::Shell, Self::Docx,
        Self::Xlsx, Self::Pptx, Self::Pdf];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Txt => "txt", Self::Markdown => "md", Self::Rtf => "rtf", Self::Csv => "csv",
            Self::Json => "json", Self::Xml => "xml", Self::Yaml => "yaml", Self::Toml => "toml",
            Self::Html => "html", Self::Css => "css", Self::JavaScript => "js", Self::TypeScript => "ts",
            Self::Python => "py", Self::Rust => "rs", Self::Shell => "sh", Self::Docx => "docx",
            Self::Xlsx => "xlsx", Self::Pptx => "pptx", Self::Pdf => "pdf",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Txt => "TXT", Self::Markdown => "Markdown", Self::Rtf => "RTF",
            Self::Csv => "CSV", Self::Json => "JSON", Self::Xml => "XML", Self::Yaml => "YAML",
            Self::Toml => "TOML", Self::Html => "HTML", Self::Css => "CSS",
            Self::JavaScript => "JavaScript", Self::TypeScript => "TypeScript", Self::Python => "Python",
            Self::Rust => "Rust", Self::Shell => "Shell", Self::Docx => "Word · DOCX",
            Self::Xlsx => "Excel · XLSX", Self::Pptx => "PowerPoint · PPTX", Self::Pdf => "PDF",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CreationKind {
    File(Format),
    Folder,
}

impl CreationKind {
    pub fn identifier(self) -> &'static str {
        match self { Self::File(format) => format.extension(), Self::Folder => "folder" }
    }

    pub fn from_identifier(value: &str) -> Option<Self> {
        if value == "folder" { return Some(Self::Folder); }
        Format::ALL.into_iter().find(|format| format.extension() == value).map(Self::File)
    }

    pub fn from_menu_tag(tag: isize) -> Option<Self> {
        match tag {
            0 => Some(Self::File(Format::Txt)),
            1 => Some(Self::Folder),
            _ => Format::ALL.get(usize::try_from(tag).ok()?.checked_sub(1)?).copied().map(Self::File),
        }
    }
}

pub struct FileLabels {
    pub new_file: &'static str,
    pub text_file: &'static str,
    pub untitled: &'static str,
    pub folder: &'static str,
}

#[cfg(target_os = "macos")]
pub fn system_labels() -> FileLabels {
    let language = objc2_foundation::NSLocale::preferredLanguages().firstObject()
        .map(|language| language.to_string()).unwrap_or_default();
    labels_for_language(&language)
}

fn labels_for_language(language: &str) -> FileLabels {
    let mut parts = language.split(['-', '_']);
    match parts.next().unwrap_or("") {
        "zh" => {
            let traditional = parts.any(|part| ["Hant", "TW", "HK", "MO"].iter()
                .any(|candidate| part.eq_ignore_ascii_case(candidate)));
            if traditional {
                FileLabels { new_file: "新增檔案", text_file: "TXT · 文字文件", untitled: "未命名", folder: "新增資料夾" }
            } else {
                FileLabels { new_file: "新建文件", text_file: "TXT · 文本文档", untitled: "未命名", folder: "新建文件夹" }
            }
        }
        "ja" => FileLabels { new_file: "新規ファイル", text_file: "TXT · テキスト", untitled: "名称未設定", folder: "新規フォルダ" },
        _ => FileLabels { new_file: "New File", text_file: "TXT · Text Document", untitled: "Untitled", folder: "New Folder" },
    }
}

#[cfg(test)]
mod locale_tests {
    use super::*;

    #[test]
    fn regional_and_script_preferences_select_supported_localization() {
        assert_eq!(labels_for_language("zh-Hans-CN").new_file, labels_for_language("zh-CN").new_file);
        for language in ["zh-Hant", "zh-TW", "zh-HK", "zh-MO"] {
            assert_eq!(labels_for_language(language).new_file, labels_for_language("zh-Hant-TW").new_file);
            assert_ne!(labels_for_language(language).new_file, labels_for_language("zh-Hans").new_file);
        }
        assert_eq!(labels_for_language("ja-JP").new_file, labels_for_language("ja").new_file);
        for language in ["en-US", "de-DE", ""] {
            assert_eq!(labels_for_language(language).new_file, labels_for_language("en").new_file);
        }
    }
}
