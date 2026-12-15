//! FTP 客户端模块（suppaftp，纯 Rust）
//!
//! 全局单会话（Mutex<Option<FtpStream>>）。支持连接/列目录/下载/上传。
//! 删除/重命名/建目录/站点书签作为后续增强。

use std::sync::Mutex;

use serde::Serialize;
use suppaftp::types::FileType;
use suppaftp::{FtpError, FtpStream, Mode};

use crate::error::GlyphError;

pub struct FtpSession {
    pub stream: Mutex<Option<FtpStream>>,
}

impl FtpSession {
    pub fn new() -> Self {
        Self {
            stream: Mutex::new(None),
        }
    }
}

impl Default for FtpSession {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Serialize)]
pub struct FtpEntry {
    pub name: String,
    pub size: u64,
    pub modified: String,
    pub is_dir: bool,
}

/// suppaftp 的 `Debug` 会把响应正文展开成字节数组；它的 `Display` 又会重复状态码
/// （正文本身就以 `550 …` 开头）。统一拼成 `[550] 原因`，直接进 `.ftp-msg` 那一行。
fn describe(error: &FtpError) -> String {
    match error {
        FtpError::UnexpectedResponse(resp) => {
            let code = resp.status.code();
            let body = resp.as_string().unwrap_or_default();
            let reason = body.strip_prefix(&code.to_string()).unwrap_or(&body).trim();
            if reason.is_empty() {
                format!("[{code}] 服务器未给出原因")
            } else {
                format!("[{code}] {reason}")
            }
        }
        other => other.to_string(),
    }
}

fn e(error: FtpError) -> GlyphError {
    GlyphError::Internal(describe(&error))
}

fn stream_guard(
    sess: &FtpSession,
) -> Result<std::sync::MutexGuard<'_, Option<FtpStream>>, GlyphError> {
    sess.stream
        .lock()
        .map_err(|_| GlyphError::Internal("FTP 会话锁中毒".into()))
}

pub fn connect(
    sess: &FtpSession,
    host: String,
    port: u16,
    user: String,
    pass: String,
    passive: bool,
) -> Result<(), GlyphError> {
    let mut stream = FtpStream::connect((host.as_str(), port)).map_err(e)?;
    stream.login(&user, &pass).map_err(e)?;
    // 被动(PASV)对防火墙/NAT 友好，是绝大多数场景的正确选择；主动(PORT)少数老服务器需要
    stream.set_mode(if passive { Mode::Passive } else { Mode::Active });
    let _ = stream.transfer_type(FileType::Binary);
    *stream_guard(sess)? = Some(stream);
    Ok(())
}

pub fn delete(sess: &FtpSession, path: String) -> Result<(), GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    // DELE 只能删文件，目录要 RMD；先按文件删，失败再当目录试一次，报目录那条原因
    match stream.rm(&path) {
        Ok(_) => Ok(()),
        Err(_) => stream.rmdir(&path).map_err(|rmd_error| {
            GlyphError::Internal(format!("删除失败: {}", describe(&rmd_error)))
        }),
    }
}

pub fn rename(sess: &FtpSession, from: String, to: String) -> Result<(), GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    stream.rename(&from, &to).map_err(e)?;
    Ok(())
}

pub fn mkdir(sess: &FtpSession, path: String) -> Result<(), GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    stream.mkdir(&path).map_err(e)?;
    Ok(())
}

pub fn disconnect(sess: &FtpSession) {
    if let Ok(mut guard) = sess.stream.lock()
        && let Some(mut stream) = guard.take()
    {
        let _ = stream.quit();
    }
}

pub fn is_connected(sess: &FtpSession) -> bool {
    sess.stream
        .lock()
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

pub fn list(sess: &FtpSession, path: String) -> Result<Vec<FtpEntry>, GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    stream.cwd(&path).map_err(e)?;
    let lines = stream.list(None).map_err(e)?;
    Ok(lines.iter().filter_map(|l| parse_list_line(l)).collect())
}

pub fn download(sess: &FtpSession, remote: String, local: String) -> Result<(), GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    let buf = stream.retr_as_buffer(&remote).map_err(e)?;
    let bytes = buf.into_inner();
    std::fs::write(&local, bytes).map_err(GlyphError::from)?;
    Ok(())
}

pub fn upload(sess: &FtpSession, local: String, remote: String) -> Result<(), GlyphError> {
    let mut guard = stream_guard(sess)?;
    let stream = guard
        .as_mut()
        .ok_or_else(|| GlyphError::Internal("未连接 FTP".into()))?;
    let mut f = std::fs::File::open(&local).map_err(GlyphError::from)?;
    stream.put_file(&remote, &mut f).map_err(e)?;
    Ok(())
}

/// 解析 Unix `ls -l` 行。字段不足或 . / .. 返回 None。
fn parse_list_line(line: &str) -> Option<FtpEntry> {
    let cols: Vec<&str> = line.split_whitespace().collect();
    if cols.len() < 9 {
        return None;
    }
    let is_dir = cols[0].starts_with('d');
    let size: u64 = cols[4].parse().unwrap_or(0);
    let modified = format!("{} {} {}", cols[5], cols[6], cols[7]);
    // 文件名可能含空格：跳过前 8 个字段后，剩余部分原样保留
    let name = skip_fields(line, 8)?.to_string();
    if name == "." || name == ".." {
        return None;
    }
    Some(FtpEntry {
        name,
        size,
        modified,
        is_dir,
    })
}

/// 从第 `n` 个空白分隔字段之后开始截取，保留文件名里的空格。
/// `splitn` 会把连续空格当成多个分隔符，`ls -l` 的对齐空格因此会吃掉字段配额。
fn skip_fields(line: &str, n: usize) -> Option<&str> {
    let mut rest = line.trim_start();
    for _ in 0..n {
        let cut = rest.find(char::is_whitespace)?;
        rest = rest[cut..].trim_start();
    }
    (!rest.is_empty()).then_some(rest)
}

#[cfg(test)]
mod tests {
    use super::{describe, e, parse_list_line};
    use suppaftp::types::Response;
    use suppaftp::{FtpError, Status};

    #[test]
    fn server_rejections_read_as_a_status_line() {
        let rejection = FtpError::UnexpectedResponse(Response {
            status: Status::FileUnavailable,
            body: b"550 Could not delete file.".to_vec(),
        });
        let text = e(rejection).to_string();
        assert_eq!(text, "internal: [550] Could not delete file.");

        // 正文不带状态码时也要原样保留，别把原因吞掉
        let bare = FtpError::UnexpectedResponse(Response {
            status: Status::FileUnavailable,
            body: b"permission denied".to_vec(),
        });
        assert_eq!(e(bare).to_string(), "internal: [550] permission denied");

        // `Debug` 会打成 `53, 55, 48, …`，用户读不懂
        assert!(
            !describe(&FtpError::UnexpectedResponse(Response {
                status: Status::FileUnavailable,
                body: b"550 nope".to_vec(),
            }))
            .contains("53, 55, 48")
        );
    }

    #[test]
    fn aligned_ls_columns_keep_the_whole_filename() {
        let line = "drwxr-xr-x    1 0            0        4096 Dec 14 10:00 docs";
        let entry = parse_list_line(line).expect("parsed");
        assert_eq!(entry.name, "docs");
        assert_eq!(entry.size, 4096);
        assert_eq!(entry.modified, "Dec 14 10:00");
        assert!(entry.is_dir);
    }

    #[test]
    fn filenames_with_spaces_survive_the_date_columns() {
        let line = "-rw-r--r--   1 root   root    3000000 Dec 14 10:00 release notes.txt";
        let entry = parse_list_line(line).expect("parsed");
        assert_eq!(entry.name, "release notes.txt");
        assert_eq!(entry.size, 3_000_000);
        assert!(!entry.is_dir);
    }

    #[test]
    fn dot_entries_and_short_lines_are_skipped() {
        assert!(parse_list_line("drwxr-xr-x    1 0   0   4096 Dec 14 10:00 .").is_none());
        assert!(parse_list_line("drwxr-xr-x    1 0   0   4096 Dec 14 10:00 ..").is_none());
        assert!(parse_list_line("total 12").is_none());
    }
}
