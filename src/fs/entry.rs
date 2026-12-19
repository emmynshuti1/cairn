//! The `Entry` type and file-type classification.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const ATTR_READONLY: u32 = 0x1;
pub const ATTR_HIDDEN: u32 = 0x2;
pub const ATTR_SYSTEM: u32 = 0x4;
pub const ATTR_DIRECTORY: u32 = 0x10;
pub const ATTR_REPARSE: u32 = 0x400;
pub const ATTR_OFFLINE: u32 = 0x1000;
pub const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
pub const ATTR_PINNED: u32 = 0x8_0000;
pub const ATTR_UNPINNED: u32 = 0x10_0000;
pub const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;

/// Windows file attributes. Elsewhere the same bits are derived from what
/// the system does have (folders, links, read-only).
#[cfg(windows)]
pub fn attributes(md: &std::fs::Metadata) -> u32 {
    use std::os::windows::fs::MetadataExt;
    md.file_attributes()
}

#[cfg(not(windows))]
pub fn attributes(md: &std::fs::Metadata) -> u32 {
    let mut a = 0;
    if md.is_dir() {
        a |= ATTR_DIRECTORY;
    }
    if md.file_type().is_symlink() {
        a |= ATTR_REPARSE;
    }
    if md.permissions().readonly() {
        a |= ATTR_READONLY;
    }
    a
}

/// Cloud-sync state from file attributes (OneDrive, iCloud, Dropbox and
/// other Cloud Files providers): 0 none, 1 online-only, 2 always kept
/// on this device.
pub fn cloud_state(attrs: u32) -> i32 {
    if attrs & ATTR_PINNED != 0 {
        2
    } else if attrs & (ATTR_RECALL_ON_DATA_ACCESS | ATTR_RECALL_ON_OPEN | ATTR_OFFLINE | ATTR_UNPINNED) != 0 {
        1
    } else {
        0
    }
}

/// File categories. The numeric values are part of the UI contract
/// (Theme.category-color / Icons.for-category in ui/).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Category {
    Folder = 0,
    #[default]
    Generic = 1,
    Image = 2,
    Video = 3,
    Audio = 4,
    Code = 5,
    Text = 6,
    Document = 7,
    Spreadsheet = 8,
    Presentation = 9,
    Pdf = 10,
    Archive = 11,
    Executable = 12,
    Font = 13,
    DiskImage = 14,
    Shortcut = 15,
}

impl Category {
    pub fn as_i32(self) -> i32 {
        self as u8 as i32
    }

    pub fn label(self) -> &'static str {
        match self {
            Category::Folder => "Folders",
            Category::Generic => "Other",
            Category::Image => "Images",
            Category::Video => "Video",
            Category::Audio => "Audio",
            Category::Code => "Code",
            Category::Text => "Text",
            Category::Document => "Documents",
            Category::Spreadsheet => "Spreadsheets",
            Category::Presentation => "Presentations",
            Category::Pdf => "PDF",
            Category::Archive => "Archives",
            Category::Executable => "Programs",
            Category::Font => "Fonts",
            Category::DiskImage => "Disk images",
            Category::Shortcut => "Shortcuts",
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub accessed: Option<SystemTime>,
    pub attrs: u32,
    pub category: Category,
    /// Folder size once calculated on request.
    pub dir_size: Option<u64>,
    /// Content-match snippet for search results.
    pub snippet: String,
    /// Folder to show instead of the real parent (Recycle Bin: the original
    /// location; archives: the folder inside the archive).
    pub display_folder: Option<String>,
    /// Colour tags, one bit each (see [`super::columns`]).
    pub tags: u8,
    /// Git state, an index into [`super::columns::GIT`].
    pub git: u8,
    /// Details read from the file itself (size in pixels, length, title…).
    pub details: Vec<(super::columns::Col, String)>,
}

impl Entry {
    pub fn from_metadata(path: PathBuf, name: String, md: &std::fs::Metadata) -> Entry {
        let mut attrs = attributes(md);
        // Unix hides files by name.
        if cfg!(not(windows)) && name.starts_with('.') {
            attrs |= ATTR_HIDDEN;
        }
        let is_dir = md.is_dir() || (attrs & ATTR_DIRECTORY != 0);
        let category = if is_dir { Category::Folder } else { classify(&name) };
        Entry {
            size: if is_dir { 0 } else { md.len() },
            modified: md.modified().ok(),
            created: md.created().ok(),
            accessed: md.accessed().ok(),
            attrs,
            is_dir,
            category,
            name,
            path,
            ..Default::default()
        }
    }

    /// Reads metadata for a single path (follows nothing special; symlinks
    /// report their own attributes).
    pub fn from_path(path: &Path) -> std::io::Result<Entry> {
        let md = std::fs::symlink_metadata(path)?;
        let name = display_name(path);
        Ok(Entry::from_metadata(path.to_path_buf(), name, &md))
    }

    pub fn is_hidden(&self) -> bool {
        self.attrs & ATTR_HIDDEN != 0
    }

    pub fn is_system(&self) -> bool {
        self.attrs & ATTR_SYSTEM != 0
    }

    pub fn is_readonly(&self) -> bool {
        self.attrs & ATTR_READONLY != 0
    }

    pub fn extension(&self) -> String {
        if self.is_dir {
            return String::new();
        }
        extension_of(&self.name)
    }

    pub fn effective_size(&self) -> Option<u64> {
        if self.is_dir { self.dir_size } else { Some(self.size) }
    }

    pub fn kind_label(&self) -> String {
        if self.is_dir {
            return "Folder".into();
        }
        kind_label(&self.name)
    }
}

/// The last path component, or the path itself for drive roots ("C:\").
pub fn display_name(path: &Path) -> String {
    match path.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None if cfg!(not(windows)) => path.to_string_lossy().into_owned(),
        None => path.to_string_lossy().trim_end_matches('\\').to_string() + "\\",
    }
}

/// Lower-case extension without the dot ("" if none). A leading dot alone
/// (".gitignore") is treated as a name, not an extension.
pub fn extension_of(name: &str) -> String {
    match name.rfind('.') {
        Some(0) | None => String::new(),
        Some(i) => name[i + 1..].to_ascii_lowercase(),
    }
}

pub fn classify(name: &str) -> Category {
    let ext = extension_of(name);
    let lower = name.to_ascii_lowercase();
    if matches!(lower.as_str(), "makefile" | "dockerfile" | "cmakelists.txt" | "cargo.lock" | ".gitignore" | ".gitattributes" | ".editorconfig" | ".env") {
        return Category::Code;
    }
    match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "ico" | "tif" | "tiff" | "svg" | "heic" | "heif" | "avif" | "raw" | "cr2" | "nef" | "arw" | "dng" | "psd" | "xcf" => Category::Image,
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm" | "m4v" | "flv" | "mpg" | "mpeg" | "3gp" | "m2ts" | "mts" => Category::Video,
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "opus" | "m4a" | "wma" | "aiff" | "mid" | "midi" => Category::Audio,
        "rs" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp" | "hh" | "cs" | "java" | "kt" | "kts" | "go" | "py" | "pyw" | "js" | "mjs" | "cjs" | "jsx" | "tsx" | "ts"
        | "rb" | "php" | "swift" | "m" | "mm" | "scala" | "lua" | "pl" | "r" | "dart" | "zig" | "nim" | "hs" | "ex" | "exs" | "erl" | "clj" | "fs" | "fsx" | "vb"
        | "sh" | "bash" | "zsh" | "ps1" | "psm1" | "bat" | "cmd" | "sql" | "html" | "htm" | "css" | "scss" | "sass" | "less" | "vue" | "svelte" | "slint"
        | "json" | "jsonc" | "yaml" | "yml" | "toml" | "xml" | "xaml" | "csproj" | "sln" | "vcxproj" | "gradle" | "ini" | "cfg" | "conf" | "props" | "targets"
        | "proto" | "graphql" | "tf" | "cmake" | "asm" | "s" | "wgsl" | "glsl" | "hlsl" | "ipynb" | "lock" => Category::Code,
        "txt" | "md" | "markdown" | "log" | "csv" | "tsv" | "rst" | "nfo" | "srt" | "vtt" | "tex" => Category::Text,
        "doc" | "docx" | "odt" | "rtf" | "pages" | "wpd" | "epub" => Category::Document,
        "xls" | "xlsx" | "xlsm" | "ods" | "numbers" => Category::Spreadsheet,
        "ppt" | "pptx" | "odp" | "key" => Category::Presentation,
        "pdf" | "xps" => Category::Pdf,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "cab" | "lz" | "lzma" | "jar" | "war" | "nupkg" | "whl" | "apk" => Category::Archive,
        "exe" | "msi" | "msix" | "appx" | "com" | "scr" | "dll" | "sys" | "appref-ms" => Category::Executable,
        "ttf" | "otf" | "woff" | "woff2" | "fon" => Category::Font,
        "iso" | "img" | "vhd" | "vhdx" | "vmdk" | "dmg" => Category::DiskImage,
        "lnk" | "url" => Category::Shortcut,
        _ => Category::Generic,
    }
}

/// Short, readable type description ("PNG image", "Rust source file").
pub fn kind_label(name: &str) -> String {
    let ext = extension_of(name);
    let known = match ext.as_str() {
        "png" => "PNG image",
        "jpg" | "jpeg" => "JPEG image",
        "gif" => "GIF image",
        "bmp" => "Bitmap image",
        "webp" => "WebP image",
        "svg" => "SVG image",
        "ico" => "Icon",
        "heic" | "heif" => "HEIF image",
        "psd" => "Photoshop document",
        "mp4" => "MP4 video",
        "mkv" => "Matroska video",
        "mov" => "QuickTime video",
        "avi" => "AVI video",
        "webm" => "WebM video",
        "mp3" => "MP3 audio",
        "wav" => "WAV audio",
        "flac" => "FLAC audio",
        "m4a" => "MPEG-4 audio",
        "ogg" | "opus" => "Ogg audio",
        "rs" => "Rust source",
        "py" => "Python script",
        "js" | "mjs" | "cjs" => "JavaScript file",
        "ts" => "TypeScript file",
        "tsx" | "jsx" => "React component",
        "c" => "C source",
        "h" | "hpp" => "C/C++ header",
        "cpp" | "cc" | "cxx" => "C++ source",
        "cs" => "C# source",
        "java" => "Java source",
        "go" => "Go source",
        "kt" => "Kotlin source",
        "rb" => "Ruby script",
        "php" => "PHP script",
        "swift" => "Swift source",
        "ps1" => "PowerShell script",
        "bat" | "cmd" => "Batch file",
        "sh" => "Shell script",
        "html" | "htm" => "HTML document",
        "css" => "Stylesheet",
        "json" => "JSON file",
        "yaml" | "yml" => "YAML file",
        "toml" => "TOML file",
        "xml" => "XML file",
        "sql" => "SQL script",
        "slint" => "Slint UI file",
        "md" | "markdown" => "Markdown",
        "txt" => "Text document",
        "log" => "Log file",
        "csv" => "CSV data",
        "ini" | "cfg" | "conf" => "Configuration",
        "doc" | "docx" => "Word document",
        "odt" => "OpenDocument text",
        "rtf" => "Rich text",
        "xls" | "xlsx" | "xlsm" => "Excel workbook",
        "ppt" | "pptx" => "PowerPoint presentation",
        "pdf" => "PDF document",
        "zip" => "ZIP archive",
        "7z" => "7-Zip archive",
        "rar" => "RAR archive",
        "tar" => "Tar archive",
        "gz" | "tgz" => "Gzip archive",
        "exe" => "Application",
        "msi" => "Windows Installer",
        "dll" => "Application extension",
        "ttf" | "otf" => "Font",
        "iso" => "Disc image",
        "vhd" | "vhdx" => "Virtual disk",
        "lnk" => "Shortcut",
        "url" => "Internet shortcut",
        _ => "",
    };
    if !known.is_empty() {
        known.to_string()
    } else if ext.is_empty() {
        "File".into()
    } else {
        format!("{} file", ext.to_ascii_uppercase())
    }
}

/// Text-like files suitable for text preview and content search.
pub fn is_text_like(name: &str) -> bool {
    matches!(classify(name), Category::Code | Category::Text)
        || matches!(extension_of(name).as_str(), "svg" | "reg" | "inf" | "gitignore" | "env" | "license")
        || !name.contains('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_states() {
        assert_eq!(cloud_state(0x20), 0);
        assert_eq!(cloud_state(ATTR_REPARSE | ATTR_RECALL_ON_DATA_ACCESS), 1);
        assert_eq!(cloud_state(ATTR_UNPINNED | ATTR_REPARSE), 1);
        assert_eq!(cloud_state(ATTR_PINNED | ATTR_REPARSE), 2);
    }

    #[test]
    fn extensions() {
        assert_eq!(extension_of("photo.JPG"), "jpg");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(extension_of("archive.tar.gz"), "gz");
        assert_eq!(extension_of("README"), "");
    }

    #[test]
    fn categories() {
        assert_eq!(classify("a.png"), Category::Image);
        assert_eq!(classify("main.rs"), Category::Code);
        assert_eq!(classify("index.ts"), Category::Code);
        assert_eq!(classify("movie.mkv"), Category::Video);
        assert_eq!(classify("notes.md"), Category::Text);
        assert_eq!(classify("report.pdf"), Category::Pdf);
        assert_eq!(classify("setup.exe"), Category::Executable);
        assert_eq!(classify("Makefile"), Category::Code);
        assert_eq!(classify("unknown.qqq"), Category::Generic);
    }

    #[test]
    fn labels() {
        assert_eq!(kind_label("a.rs"), "Rust source");
        assert_eq!(kind_label("a.qqq"), "QQQ file");
        assert_eq!(kind_label("README"), "File");
    }

    #[test]
    fn text_like() {
        assert!(is_text_like("main.rs"));
        assert!(is_text_like("LICENSE"));
        assert!(!is_text_like("photo.png"));
    }
}
