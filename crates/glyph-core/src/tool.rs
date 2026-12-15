use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ToolId {
    Markdown,
    Screenshot,
    Ocr,
    Dev,
    Pdf,
    File,
    Image,
    Ftp,
}

impl ToolId {
    pub const ALL: [Self; 8] = [
        Self::Markdown,
        Self::Screenshot,
        Self::Ocr,
        Self::Dev,
        Self::Pdf,
        Self::File,
        Self::Image,
        Self::Ftp,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::Screenshot => "screenshot",
            Self::Ocr => "ocr",
            Self::Dev => "dev",
            Self::Pdf => "pdf",
            Self::File => "file",
            Self::Image => "image",
            Self::Ftp => "ftp",
        }
    }

    pub fn icon_path(self) -> &'static str {
        match self {
            Self::Markdown => {
                "M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z M13 3v6h6 M8 13h6M8 16h4"
            }
            Self::Screenshot => {
                "M3 8V5a2 2 0 0 1 2-2h3 M16 3h3a2 2 0 0 1 2 2v3 M21 16v3a2 2 0 0 1-2 2h-3 M8 21H5a2 2 0 0 1-2-2v-3 M12 9a3 3 0 1 0 0 6 3 3 0 0 0 0-6z"
            }
            Self::Ocr => {
                "M4 8V5a1 1 0 0 1 1-1h3 M16 4h3a1 1 0 0 1 1 1v3 M20 16v3a1 1 0 0 1-1 1h-3 M8 20H5a1 1 0 0 1-1-1v-3 M8 10h8M8 14h5"
            }
            Self::Dev => "M8 9l-4 3 4 3 M16 9l4 3-4 3 M13 7l-2 10",
            Self::Pdf => {
                "M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z M13 3v6h6 M8 16h6"
            }
            Self::File => {
                "M6 3h8l5 5v12a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1z M13 3v6h6 M9 17h4 M9 13h6"
            }
            Self::Image => {
                "M4 5h16a1 1 0 0 1 1 1v12a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1z M3 16l5-5 4 4 3-3 6 6 M8 9a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3z"
            }
            Self::Ftp => "M4 5h16v5H4z M4 14h16v5H4z M7 7.5h.01 M7 16.5h.01",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Markdown => "M↓",
            Self::Screenshot => "▣",
            Self::Ocr => "OCR",
            Self::Dev => "</>",
            Self::Pdf => "PDF",
            Self::File => "TXT",
            Self::Image => "IMG",
            Self::Ftp => "FTP",
        }
    }
}
