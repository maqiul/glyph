//! SFTP 客户端模块（ssh2 / libssh2）
//!
//! 与 FTP 分离的全局会话。支持连接/列目录/上传/下载/删除/重命名/建目录。

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use ssh2::{OpenFlags, OpenType, Session};

use crate::error::GlyphError;

pub struct SftpSession {
    pub session: Mutex<Option<Session>>,
}

impl SftpSession {
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }
}

impl Default for SftpSession {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Serialize)]
pub struct SftpEntry {
    pub name: String,
    pub size: u64,
    pub is_dir: bool,
    pub mtime: u64,
}

fn e<E: std::fmt::Debug>(x: E) -> GlyphError {
    GlyphError::Internal(format!("{x:?}"))
}

fn session_guard(
    sess: &SftpSession,
) -> Result<std::sync::MutexGuard<'_, Option<Session>>, GlyphError> {
    sess.session
        .lock()
        .map_err(|_| GlyphError::Internal("SFTP 会话锁中毒".into()))
}

pub fn connect(
    sess: &SftpSession,
    host: String,
    port: u16,
    user: String,
    pass: String,
) -> Result<(), GlyphError> {
    let tcp = TcpStream::connect((host.as_str(), port)).map_err(e)?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(30)));
    let mut session = Session::new().map_err(e)?;
    session.set_tcp_stream(tcp);
    session.handshake().map_err(e)?;
    session.userauth_password(&user, &pass).map_err(e)?;
    if !session.authenticated() {
        return Err(GlyphError::Internal("SFTP 认证失败".into()));
    }
    *session_guard(sess)? = Some(session);
    Ok(())
}

pub fn disconnect(sess: &SftpSession) {
    if let Ok(mut guard) = session_guard(sess) {
        let _ = guard.take();
    }
}

pub fn is_connected(sess: &SftpSession) -> bool {
    session_guard(sess)
        .map(|guard| guard.is_some())
        .unwrap_or(false)
}

pub fn list(sess: &SftpSession, path: String) -> Result<Vec<SftpEntry>, GlyphError> {
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    let entries = sftp.readdir(&path).map_err(e)?;
    let mut out = Vec::new();
    for (name, stat) in entries {
        let n = name.to_string_lossy().to_string();
        if n == "." || n == ".." {
            continue;
        }
        out.push(SftpEntry {
            name: n,
            size: stat.size.unwrap_or(0),
            is_dir: stat.is_dir(),
            mtime: stat.mtime.unwrap_or(0),
        });
    }
    Ok(out)
}

pub fn download(sess: &SftpSession, remote: String, local: String) -> Result<(), GlyphError> {
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    let mut rf = sftp.open(&remote).map_err(e)?;
    let mut data = Vec::new();
    rf.read_to_end(&mut data).map_err(e)?;
    std::fs::write(&local, data).map_err(GlyphError::from)?;
    Ok(())
}

pub fn upload(sess: &SftpSession, local: String, remote: String) -> Result<(), GlyphError> {
    let data = std::fs::read(&local).map_err(GlyphError::from)?;
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    let mut wf = sftp
        .open_mode(
            &remote,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::TRUNCATE,
            0o644,
            OpenType::File,
        )
        .map_err(e)?;
    wf.write_all(&data).map_err(e)?;
    Ok(())
}

pub fn delete(sess: &SftpSession, path: String) -> Result<(), GlyphError> {
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    let p = Path::new(&path);
    if sftp.unlink(p).is_err() {
        sftp.rmdir(p).map_err(e)?;
    }
    Ok(())
}

pub fn rename(sess: &SftpSession, from: String, to: String) -> Result<(), GlyphError> {
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    sftp.rename(Path::new(&from), Path::new(&to), None)
        .map_err(e)?;
    Ok(())
}

pub fn mkdir(sess: &SftpSession, path: String) -> Result<(), GlyphError> {
    let guard = session_guard(sess)?;
    let session = guard
        .as_ref()
        .ok_or_else(|| GlyphError::Internal("未连接 SFTP".into()))?;
    let sftp = session.sftp().map_err(e)?;
    sftp.mkdir(Path::new(&path), 0o755).map_err(e)?;
    Ok(())
}
