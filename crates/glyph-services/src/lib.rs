pub mod annotate;
pub mod encoding;
pub mod error;
pub mod ftp;
pub mod http;
pub mod markdown;
pub mod ocr_cloud;
pub mod pdf;
pub mod screenshot;
pub mod sftp;
pub mod watch;
pub mod watermark;

#[cfg(not(target_os = "macos"))]
pub mod ocr;

#[cfg(target_os = "macos")]
#[path = "ocr_vision.rs"]
pub mod ocr;
