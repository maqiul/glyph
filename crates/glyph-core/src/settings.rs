use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::ToolId;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Zh,
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EditorMode {
    Edit,
    Preview,
    Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LineWidth {
    Compact,
    Standard,
    Wide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FontSize {
    #[serde(rename = "S")]
    Small,
    #[serde(rename = "M")]
    Medium,
    #[serde(rename = "L")]
    Large,
    #[serde(rename = "XL")]
    ExtraLarge,
}

impl FontSize {
    pub fn pixels(self) -> f32 {
        match self {
            Self::Small => 13.0,
            Self::Medium => 15.0,
            Self::Large => 17.0,
            Self::ExtraLarge => 19.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OcrEngine {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OcrProvider {
    Baidu,
    Ali,
    Tencent,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default = "default_tool")]
    pub active_tool: ToolId,
    #[serde(default = "default_language")]
    pub language: Language,
    #[serde(default = "default_theme")]
    pub theme: Theme,
    #[serde(default = "default_mode")]
    pub mode: EditorMode,
    #[serde(default = "default_font_size")]
    pub font_size: FontSize,
    #[serde(default = "default_line_width")]
    pub line_width: LineWidth,
    #[serde(default)]
    pub immersive: bool,
    #[serde(default = "default_true")]
    pub show_meta: bool,
    #[serde(default = "default_true")]
    pub sidebar_expanded: bool,
    #[serde(default = "default_editor_font_size")]
    pub editor_font_size: f32,
    #[serde(default)]
    pub recent_files: Vec<PathBuf>,
    #[serde(default)]
    pub current_path: Option<PathBuf>,
    #[serde(default)]
    pub dirty: bool,
    #[serde(default)]
    pub tabs: Vec<PathBuf>,
    #[serde(default)]
    pub screenshot_dir: String,
    #[serde(default = "default_ocr_engine")]
    pub ocr_engine: OcrEngine,
    #[serde(default = "default_ocr_provider")]
    pub ocr_provider: OcrProvider,
    #[serde(default)]
    pub ocr_api_key: String,
    #[serde(default)]
    pub ocr_secret_key: String,
    #[serde(skip)]
    pub pending_capture: bool,
    #[serde(skip)]
    pub pending_insert: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active_tool: default_tool(),
            language: default_language(),
            theme: default_theme(),
            mode: default_mode(),
            font_size: default_font_size(),
            line_width: default_line_width(),
            // 原版 store 默认 `immersive: false`，沉浸模式要用户按 F11 主动开启
            immersive: false,
            show_meta: true,
            sidebar_expanded: true,
            editor_font_size: default_editor_font_size(),
            recent_files: Vec::new(),
            current_path: None,
            dirty: false,
            tabs: Vec::new(),
            screenshot_dir: String::new(),
            ocr_engine: default_ocr_engine(),
            ocr_provider: default_ocr_provider(),
            ocr_api_key: String::new(),
            ocr_secret_key: String::new(),
            pending_capture: false,
            pending_insert: String::new(),
        }
    }
}

impl Settings {
    /// 手改或旧版写下的 `""` 反序列化成 `Some("")`，启动时会拿空串去读文件，
    /// 报「系统找不到指定的路径」，而原版 JS 里空串本来就是假值、直接跳过。
    fn drop_blank_paths(&mut self) {
        fn blank(path: &Path) -> bool {
            path.as_os_str().is_empty()
        }
        if self.current_path.as_deref().is_some_and(blank) {
            self.current_path = None;
        }
        for list in [&mut self.tabs, &mut self.recent_files] {
            list.retain(|path| !blank(path));
        }
    }

    pub fn load() -> Result<Self, SettingsError> {
        let path = settings_path()?;
        match std::fs::read(&path) {
            Ok(bytes) => {
                let store: SettingsStore =
                    serde_json::from_slice(&bytes).map_err(SettingsError::Json)?;
                let mut settings = store.settings;
                settings.drop_blank_paths();
                Ok(settings)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(SettingsError::Io(error)),
        }
    }

    pub fn save(&self) -> Result<(), SettingsError> {
        self.save_ordered(next_save_sequence())
    }

    pub fn save_ordered(&self, sequence: u64) -> Result<(), SettingsError> {
        let _guard = SAVE_LOCK
            .lock()
            .map_err(|_| SettingsError::Path("settings save lock poisoned".into()))?;
        if sequence < LAST_SAVED_SEQUENCE.load(Ordering::SeqCst) {
            return Ok(());
        }
        let path = settings_path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(SettingsError::Io)?;
        }
        let store = SettingsStore {
            settings: self.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&store).map_err(SettingsError::Json)?;
        std::fs::write(path, bytes).map_err(SettingsError::Io)?;
        LAST_SAVED_SEQUENCE.store(sequence, Ordering::SeqCst);
        Ok(())
    }

    pub fn add_recent(&mut self, path: &Path) {
        self.recent_files.retain(|item| item != path);
        self.recent_files.insert(0, path.to_path_buf());
        self.recent_files.truncate(10);
    }

    pub fn remove_recent(&mut self, path: &Path) {
        self.recent_files.retain(|item| item != path);
    }

    pub fn clear_recent(&mut self) {
        self.recent_files.clear();
    }

    pub fn open_tab(&mut self, path: &Path) {
        self.current_path = Some(path.to_path_buf());
        if !self.tabs.iter().any(|item| item == path) {
            self.tabs.push(path.to_path_buf());
        }
        self.add_recent(path);
    }

    pub fn close_tab(&mut self, path: &Path) {
        let index = self.tabs.iter().position(|item| item == path);
        let Some(index) = index else { return };
        self.tabs.remove(index);
        if self.current_path.as_deref() == Some(path) {
            self.current_path = self.tabs.get(index).or_else(|| self.tabs.last()).cloned();
        }
    }

    pub fn set_editor_font_size(&mut self, size: f32) {
        self.editor_font_size = size.clamp(10.0, 28.0);
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct SettingsStore {
    settings: Settings,
}

static SAVE_LOCK: Mutex<()> = Mutex::new(());
static SAVE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static LAST_SAVED_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings path unavailable: {0}")]
    Path(String),
    #[error("settings io: {0}")]
    Io(#[from] std::io::Error),
    #[error("settings json: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn next_save_sequence() -> u64 {
    SAVE_SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1
}

pub fn settings_path() -> Result<PathBuf, SettingsError> {
    let dir = dirs::config_dir()
        .ok_or_else(|| SettingsError::Path("config directory unavailable".into()))?;
    Ok(dir.join("dev.glyph.reader").join("glyph-settings.json"))
}

fn default_tool() -> ToolId {
    ToolId::Markdown
}
fn default_language() -> Language {
    Language::Zh
}
fn default_theme() -> Theme {
    Theme::Light
}
fn default_mode() -> EditorMode {
    EditorMode::Split
}
fn default_font_size() -> FontSize {
    FontSize::Medium
}
fn default_line_width() -> LineWidth {
    LineWidth::Standard
}
fn default_editor_font_size() -> f32 {
    14.0
}
fn default_ocr_engine() -> OcrEngine {
    OcrEngine::Local
}
fn default_ocr_provider() -> OcrProvider {
    OcrProvider::Baidu
}
fn default_true() -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_uses_tauri_field_names() {
        let settings = Settings {
            active_tool: ToolId::Pdf,
            font_size: FontSize::ExtraLarge,
            ..Default::default()
        };
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["activeTool"], "pdf");
        assert_eq!(value["fontSize"], "XL");
        let decoded: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.active_tool, ToolId::Pdf);
        assert_eq!(decoded.font_size, FontSize::ExtraLarge);
    }

    #[test]
    fn tabs_and_recent_files_are_bounded_and_unique() {
        let mut settings = Settings::default();
        for index in 0..15 {
            settings.open_tab(Path::new(&format!("note-{index}.md")));
        }
        settings.open_tab(Path::new("note-14.md"));
        assert_eq!(settings.recent_files.len(), 10);
        assert_eq!(settings.recent_files[0], PathBuf::from("note-14.md"));
        assert_eq!(settings.tabs.len(), 15);
    }

    #[test]
    fn blank_paths_from_a_hand_edited_file_are_dropped() {
        let json = serde_json::json!({
            "currentPath": "",
            "tabs": ["", "a.md", ""],
            "recentFiles": ["", "b.md"],
        });
        let mut settings: Settings = serde_json::from_value(json).unwrap();
        assert_eq!(settings.current_path, Some(PathBuf::new()));
        settings.drop_blank_paths();
        assert_eq!(settings.current_path, None);
        assert_eq!(settings.tabs, [PathBuf::from("a.md")]);
        assert_eq!(settings.recent_files, [PathBuf::from("b.md")]);

        // 真实路径一个都不能被顺手删掉
        let mut kept = Settings::default();
        kept.open_tab(Path::new("c:\\docs\\note.md"));
        kept.drop_blank_paths();
        assert_eq!(kept.tabs.len(), 1);
        assert_eq!(kept.current_path, Some(PathBuf::from("c:\\docs\\note.md")));
    }
}
