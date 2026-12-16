//! 单实例保护：保证同一时刻只有一个 Glyph 进程在跑。
//!
//! 机制（均为 std / 裸 FFI，无额外依赖）：
//! - Windows：`CreateMutexW` 做进程级选举（`ERROR_ALREADY_EXISTS` 即已有主实例）；
//!   再用命名管道把二次启动的文件路径 + 唤起信号转发给主实例。
//! - macOS / Linux：绑定一个固定路径的 Unix 域套接字；`bind` 成功即主实例并常驻监听，
//!   失败则探测能否连上（连上=有活实例，转发后退出；连不上=过期套接字，清理后重试）。
//!
//! 非主实例调用 [`acquire`] 返回 `false`，调用方应直接退出。主实例把 [`set_event_sender`]
//! 登记的通道用于把转发进来的请求变成 [`SystemEvent::OpenFile`]，交给 UI 聚焦/打开。

use std::sync::OnceLock;

use crate::system::SystemEvent;

/// 主实例的 UI 事件发送端，供后台监听线程转发二次启动请求。
#[cfg(any(windows, unix))]
static EVENT_SENDER: OnceLock<flume::Sender<SystemEvent>> = OnceLock::new();

/// 主实例在 `SystemServices` 初始化后登记事件发送端。
pub fn set_event_sender(sender: flume::Sender<SystemEvent>) {
    #[cfg(any(windows, unix))]
    {
        let _ = EVENT_SENDER.set(sender);
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = sender;
    }
}

/// 是否为唯一（主）实例。返回 `false` 表示已有实例在跑，本进程应立即退出。
/// 首次调用会建立 IPC 锁；非主实例会把 `path`（若有）转发给主实例并请求唤起。
pub fn acquire(path: Option<&std::path::Path>) -> bool {
    imp::acquire(path)
}

/// 把二次启动请求转成 `OpenFile` 事件交给主实例 UI。发送端尚未就绪时静默丢弃
/// （OS 级锁已保证不会重复起进程，转发只是体验增强）。
#[cfg(any(windows, unix))]
fn forward(path: Option<std::path::PathBuf>) {
    if let Some(sender) = EVENT_SENDER.get() {
        let _ = sender.send(SystemEvent::OpenFile(path));
    }
}

// ---------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------
#[cfg(windows)]
mod imp {
    use core::ffi::c_void;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use super::forward;

    const PIPE_NAME: &str = r"\\.\pipe\dev.glyph.reader.single-instance";
    const MUTEX_NAME: &str = "dev.glyph.reader.single-instance";

    const INVALID_HANDLE_VALUE: *mut c_void = -1isize as *mut c_void;

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const ERROR_PIPE_CONNECTED: u32 = 535;

    const GENERIC_WRITE: u32 = 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const PIPE_ACCESS_INBOUND: u32 = 0x0000_0001;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateMutexW(
            attributes: *mut c_void,
            initial_owner: i32,
            name: *const u16,
        ) -> *mut c_void;
        fn GetLastError() -> u32;
        fn CreateNamedPipeW(
            name: *const u16,
            open_mode: u32,
            pipe_mode: u32,
            max_instances: u32,
            out_buffer: u32,
            in_buffer: u32,
            default_timeout: u32,
            security: *mut c_void,
        ) -> *mut c_void;
        fn ConnectNamedPipe(pipe: *mut c_void, overlapped: *mut c_void) -> i32;
        fn DisconnectNamedPipe(pipe: *mut c_void) -> i32;
        fn CreateFileW(
            name: *const u16,
            desired_access: u32,
            share_mode: u32,
            security: *mut c_void,
            creation_disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn ReadFile(
            file: *mut c_void,
            buffer: *mut u8,
            to_read: u32,
            read: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn WriteFile(
            file: *mut c_void,
            buffer: *const u8,
            to_write: u32,
            written: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn acquire(path: Option<&Path>) -> bool {
        // SAFETY: 仅调用无前置契约的 Win32 API；主实例故意泄漏互斥体句柄，进程存活期一直持有。
        let secondary = unsafe { already_running() };
        if secondary {
            signal_primary(path);
            return false;
        }
        std::thread::spawn(listen_loop);
        true
    }

    /// 返回 true 表示“本机已有主实例”。句柄故意泄漏，让互斥体在进程存活期一直被持有。
    unsafe fn already_running() -> bool {
        let name = to_wide(MUTEX_NAME);
        let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            // 创建失败（罕见）：保守当作主实例，避免误退整个应用。
            return false;
        }
        let last_error = unsafe { GetLastError() };
        last_error == ERROR_ALREADY_EXISTS
    }

    /// 次实例：连上主实例的管道，写入选中文件路径（无参数则写空=仅唤起）后退出。
    fn signal_primary(path: Option<&Path>) {
        let mut payload = Vec::new();
        if let Some(p) = path {
            for unit in p.as_os_str().encode_wide() {
                payload.extend_from_slice(&unit.to_ne_bytes());
            }
        }
        let name = to_wide(PIPE_NAME);
        // SAFETY: CreateFileW/WriteFile 均为标准 Win32 调用，句柄随即关闭。
        unsafe {
            let client = CreateFileW(
                name.as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            );
            if client == INVALID_HANDLE_VALUE {
                return;
            }
            if !payload.is_empty() {
                let mut written = 0u32;
                WriteFile(
                    client,
                    payload.as_ptr(),
                    payload.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                );
            }
            CloseHandle(client);
        }
    }

    /// 主实例：常驻 accept 每个二次启动，读出路径并转发给 UI。单个管道实例循环复用。
    fn listen_loop() {
        let name = to_wide(PIPE_NAME);
        // SAFETY: 见下方 Read/Connect/Disconnect 的 Win32 契约，均成对使用并在退出时关闭。
        unsafe {
            let server = CreateNamedPipeW(
                name.as_ptr(),
                PIPE_ACCESS_INBOUND,
                0, // PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT 全为 0（阻塞字节模式）
                1,
                4096,
                4096,
                0,
                std::ptr::null_mut(),
            );
            if server == INVALID_HANDLE_VALUE {
                return;
            }
            loop {
                let connected = ConnectNamedPipe(server, std::ptr::null_mut());
                if connected == 0 && GetLastError() != ERROR_PIPE_CONNECTED {
                    break;
                }
                let payload = read_all(server);
                forward(decode_path(&payload));
                if DisconnectNamedPipe(server) == 0 {
                    break;
                }
            }
            CloseHandle(server);
        }
    }

    /// 从管道读到底（客户端写完并关闭后 ReadFile 返回 0/ERROR_BROKEN_PIPE）。
    ///
    /// # Safety
    /// `handle` 必须是已连接、处于阻塞模式的命名管道句柄。
    unsafe fn read_all(handle: *mut c_void) -> Vec<u8> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let mut read = 0u32;
            let ok = unsafe {
                ReadFile(
                    handle,
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    &mut read,
                    std::ptr::null_mut(),
                )
            };
            if ok == 0 || read == 0 {
                break;
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        out
    }

    fn decode_path(bytes: &[u8]) -> Option<PathBuf> {
        if bytes.is_empty() {
            return None;
        }
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|chunk| u16::from_ne_bytes(*chunk))
            .collect();
        Some(PathBuf::from(OsString::from_wide(&units)))
    }
}

// ---------------------------------------------------------------------------
// macOS / Linux
// ---------------------------------------------------------------------------
#[cfg(unix)]
mod imp {
    use std::ffi::OsString;
    use std::io::Read;
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    use super::forward;

    pub fn acquire(path: Option<&Path>) -> bool {
        let sock = socket_path();
        match UnixListener::bind(&sock) {
            Ok(listener) => {
                std::thread::spawn(move || listen_loop(listener));
                true
            }
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                // 地址占用：可能已有活实例，也可能上次崩溃留下过期套接字文件。
                if signal_primary(&sock, path) {
                    false
                } else {
                    let _ = std::fs::remove_file(&sock);
                    match UnixListener::bind(&sock) {
                        Ok(listener) => {
                            std::thread::spawn(move || listen_loop(listener));
                            true
                        }
                        // 重建仍失败（罕见竞态）：保守当作主实例继续。
                        Err(_) => true,
                    }
                }
            }
            // 其它 bind 错误（路径不可写等）：不阻断启动，当作主实例。
            Err(_) => true,
        }
    }

    fn socket_path() -> PathBuf {
        std::env::temp_dir().join("glyph-gpui-single-instance.sock")
    }

    /// 次实例：连上套接字即证明主实例存活；写入选中文件路径（无参数则只唤起）后返回 true。
    fn signal_primary(sock: &Path, path: Option<&Path>) -> bool {
        let Ok(mut stream) = UnixStream::connect(sock) else {
            return false;
        };
        if let Some(p) = path {
            use std::io::Write;
            let _ = stream.write_all(p.as_os_str().as_bytes());
            let _ = stream.flush();
        }
        true
    }

    fn listen_loop(listener: UnixListener) {
        for stream in listener.incoming() {
            if let Ok(mut stream) = stream {
                let mut buf = Vec::new();
                let _ = stream.read_to_end(&mut buf);
                let path = (!buf.is_empty()).then(|| PathBuf::from(OsString::from_vec(buf)));
                forward(path);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 其它平台：无原生 IPC 原语，退化为“始终视为唯一实例”。
// ---------------------------------------------------------------------------
#[cfg(not(any(windows, unix)))]
mod imp {
    pub fn acquire(_path: Option<&std::path::Path>) -> bool {
        true
    }
}
