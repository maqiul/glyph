pub mod i18n;
pub mod settings;
pub mod tool;

pub use settings::{
    EditorMode, FontSize, Language, LineWidth, OcrEngine, OcrProvider, Settings, Theme,
};
pub use tool::ToolId;
