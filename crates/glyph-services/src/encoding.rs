//! 文件编码检测与转换（chardetng + encoding_rs，纯 Rust）
//!
//! - `detect`：嗅探 BOM / chardetng 统计检测，返回编码名
//! - `convert`：按来源编码（可自动检测）解码，再以目标编码重新写盘

use std::fs;
use std::path::Path;

use crate::error::GlyphError;

fn read_bytes(path: &Path) -> Result<Vec<u8>, GlyphError> {
    fs::read(path).map_err(GlyphError::from)
}

/// 检测字节流编码（优先 BOM，其次 chardetng 统计）
fn detect_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(b"\xef\xbb\xbf") {
        return "UTF-8 (BOM)".to_string();
    }
    if bytes.starts_with(b"\xff\xfe") {
        return "UTF-16LE".to_string();
    }
    if bytes.starts_with(b"\xfe\xff") {
        return "UTF-16BE".to_string();
    }
    let mut det = chardetng::EncodingDetector::new();
    let _ = det.feed(bytes, true);
    det.guess(None, true).name().to_string()
}

/// 检测文件编码，返回编码名（如 UTF-8 / GB18030 / Big5 / ISO-8859-1）
pub fn detect(path: &Path) -> Result<String, GlyphError> {
    Ok(detect_bytes(&read_bytes(path)?))
}

/// 界面上的编码候选：`(展示名, encoding_rs 标签)`，标签为空的候选表示自动检测
pub const ENCODINGS: &[(&str, &str)] = &[
    ("UTF-8", "UTF-8"),
    ("UTF-8 with BOM", "UTF-8 BOM"),
    ("GBK", "GBK"),
    ("GB18030", "GB18030"),
    ("Big5", "BIG5"),
    ("Shift_JIS", "SHIFT_JIS"),
    ("EUC-KR", "EUC-KR"),
    ("Latin-1 (Windows-1252)", "windows-1252"),
    ("UTF-16 LE", "UTF-16LE"),
    ("UTF-16 BE", "UTF-16BE"),
];

/// 把界面标签拆成「encoding_rs 编码 + 是否需要补 BOM」。
/// 兼容检测结果里的 `UTF-8 (BOM)` 这种写法——`for_label` 认不出它，直接喂进去会报错。
fn resolve(label: &str) -> Option<(&'static encoding_rs::Encoding, bool)> {
    let lowered = label.trim().to_ascii_lowercase();
    let wants_bom = lowered.contains("bom");
    let base = lowered
        .replace("(bom)", "")
        .replace("with bom", "")
        .replace("bom", "")
        .trim()
        .to_ascii_uppercase();
    Some((
        encoding_rs::Encoding::for_label(base.as_bytes())?,
        wants_bom,
    ))
}

/// 各编码的 BOM 字节，仅用于「目标要求 BOM」时补在文件头
fn bom_for(encoding: &'static encoding_rs::Encoding) -> Option<&'static [u8]> {
    match encoding.name() {
        "UTF-8" => Some(b"\xef\xbb\xbf"),
        "UTF-16LE" => Some(b"\xff\xfe"),
        "UTF-16BE" => Some(b"\xfe\xff"),
        _ => None,
    }
}

/// 原版 `makePreview`：解码只取文件头 64KB，预览截取前 5000 字符，标签无法识别时退回 UTF-8（lossy）
const PREVIEW_BYTES: usize = 64 * 1024;
const PREVIEW_CHARS: usize = 5000;

pub fn preview(path: &Path) -> Result<(String, String), GlyphError> {
    let bytes = read_bytes(path)?;
    let name = detect_bytes(&bytes);
    let encoding = resolve(&name)
        .map(|(encoding, _)| encoding)
        .unwrap_or(encoding_rs::UTF_8);
    let head = &bytes[..bytes.len().min(PREVIEW_BYTES)];
    let (text, _) = encoding.decode_with_bom_removal(head);
    Ok((text.chars().take(PREVIEW_CHARS).collect(), name))
}

/// 转换文件编码。
/// - `from`：源编码标签，留空 = 自动检测
/// - `to`：目标编码标签（UTF-8 / GBK / GB18030 / Big5 / Shift_JIS / EUC-KR / ISO-8859-1 / UTF-16LE ...）
/// - 写入 `out`，返回 `(源编码, 目标编码)`
pub fn convert(
    path: &Path,
    from: &str,
    to: &str,
    out: &Path,
) -> Result<(String, String), GlyphError> {
    let bytes = read_bytes(path)?;
    let from_trim = from.trim();

    let (src_name, src_enc): (String, &'static encoding_rs::Encoding) = if from_trim.is_empty() {
        let mut det = chardetng::EncodingDetector::new();
        let _ = det.feed(&bytes, true);
        let enc = det.guess(None, true);
        (enc.name().to_string(), enc)
    } else {
        let (enc, _) = resolve(from_trim)
            .ok_or_else(|| GlyphError::Internal(format!("未知源编码: {from_trim}")))?;
        (from_trim.to_string(), enc)
    };

    let (text, _) = src_enc.decode_with_bom_removal(&bytes);

    let (dst_enc, dst_bom) =
        resolve(to).ok_or_else(|| GlyphError::Internal(format!("未知目标编码: {to}")))?;
    let (mut encoded, dst_used, _) = dst_enc.encode(&text);
    if dst_bom && let Some(bom) = bom_for(dst_used) {
        encoded.to_mut().splice(0..0, bom.iter().copied());
    }

    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(GlyphError::from)?;
    }
    fs::write(out, &encoded).map_err(GlyphError::from)?;
    Ok((src_name, dst_used.name().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_bom_labels_to_plain_encoding() {
        for label in ["UTF-8 with BOM", "UTF-8 BOM", "utf-8 (bom)", "UTF-8"] {
            let (enc, _) = resolve(label).unwrap();
            assert_eq!(enc.name(), "UTF-8");
        }
        assert!(resolve("UTF-8 with BOM").unwrap().1);
        assert!(!resolve("UTF-8").unwrap().1);
        assert!(resolve(" Nope ").is_none());
    }

    #[test]
    fn converts_gbk_to_utf8_bom_round_trip() {
        let dir = std::env::temp_dir().join("glyph-enc-test");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.txt");
        let dst = dir.join("dst.txt");
        let gbk = encoding_rs::GBK.encode("中文测试").0;
        std::fs::write(&src, &gbk).unwrap();

        let (from, to) = convert(&src, "", "UTF-8 BOM", &dst).unwrap();
        assert_eq!(to, "UTF-8");
        assert!(!from.is_empty());
        let bytes = std::fs::read(&dst).unwrap();
        assert!(bytes.starts_with(b"\xef\xbb\xbf"), "missing BOM: {bytes:?}");
        assert_eq!(&bytes[3..], "中文测试".as_bytes());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_caps_at_5000_chars_and_decodes_lossily() {
        let dir = std::env::temp_dir().join("glyph-enc-preview-test");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("big.txt");
        let mut bytes = b"\xef\xbb\xbf".to_vec();
        bytes.extend("汉".repeat(6000).as_bytes());
        bytes.push(0xff);
        std::fs::write(&src, &bytes).unwrap();

        let (preview, name) = preview(&src).unwrap();
        assert_eq!(name, "UTF-8 (BOM)");
        assert_eq!(preview.chars().count(), 5000);
        assert!(preview.starts_with("汉汉"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preview_truncates_at_5000_chars() {
        let dir = std::env::temp_dir().join("glyph-enc-preview-head-test");
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("head.txt");
        let mut bytes = vec![b'a'; PREVIEW_BYTES];
        bytes.extend("尾巴".as_bytes());
        std::fs::write(&src, &bytes).unwrap();

        let (preview, _) = preview(&src).unwrap();
        assert_eq!(preview.chars().count(), PREVIEW_CHARS);
        assert!(preview.chars().all(|c| c == 'a'));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
