use std::error::Error;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::Duration;

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub type SystemResult<T> = Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemEvent {
    Show,
    Quit,
    Screenshot,
    /// 二次启动被单实例拦下后，转发给主实例：唤起窗口；Some(path) 时再按关联打开该文件。
    OpenFile(Option<PathBuf>),
}

pub struct SystemServices {
    _tray: Option<TrayIcon>,
    _hotkeys: Option<GlobalHotKeyManager>,
}

impl SystemServices {
    /// 关闭按钮能否安全地「隐藏到托盘」
    pub fn tray_available(&self) -> bool {
        self._tray.is_some()
    }
    pub fn init() -> SystemResult<(Self, flume::Receiver<SystemEvent>)> {
        let (sender, receiver) = flume::unbounded();
        // 主实例才走到这里：把事件发送端登记给单实例监听线程，供二次启动回流。
        crate::single_instance::set_event_sender(sender.clone());
        let tray = match init_tray(sender.clone()) {
            Ok(tray) => tray,
            Err(error) => {
                eprintln!("tray unavailable: {error}");
                None
            }
        };
        spawn_tray_listener(sender.clone());

        let hotkeys = match GlobalHotKeyManager::new() {
            Ok(hotkeys) => {
                let modifier = if cfg!(target_os = "macos") {
                    Modifiers::META
                } else {
                    Modifiers::CONTROL
                };
                let show = HotKey::new(Some(modifier | Modifiers::SHIFT), Code::KeyG);
                let screenshot = HotKey::new(Some(modifier | Modifiers::SHIFT), Code::KeyA);
                if let Err(error) = hotkeys.register(show) {
                    eprintln!("global show shortcut unavailable: {error}");
                }
                if let Err(error) = hotkeys.register(screenshot) {
                    eprintln!("global screenshot shortcut unavailable: {error}");
                }
                let hotkey_sender = sender;
                GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                    if event.state() != HotKeyState::Pressed {
                        return;
                    }
                    let action = if event.id() == show.id() {
                        Some(SystemEvent::Show)
                    } else if event.id() == screenshot.id() {
                        Some(SystemEvent::Screenshot)
                    } else {
                        None
                    };
                    if let Some(action) = action {
                        let _ = hotkey_sender.send(action);
                    }
                }));
                Some(hotkeys)
            }
            Err(error) => {
                eprintln!("global hotkeys unavailable: {error}");
                None
            }
        };

        Ok((
            Self {
                _tray: tray,
                _hotkeys: hotkeys,
            },
            receiver,
        ))
    }
}

fn init_tray(sender: flume::Sender<SystemEvent>) -> SystemResult<Option<TrayIcon>> {
    let icon_bytes = include_bytes!("../../../assets/icons/32x32.png");
    let image = image::load_from_memory(icon_bytes)?;
    let rgba = image.to_rgba8();
    let (width, height) = rgba.dimensions();
    let icon = Icon::from_rgba(rgba.into_raw(), width, height)?;
    let menu = Menu::new();
    let show = MenuItem::new("显示 Glyph", true, None);
    let quit = MenuItem::new("退出", true, None);
    menu.append(&show)?;
    menu.append(&quit)?;
    let show_id = show.id().clone();
    let quit_id = quit.id().clone();

    std::thread::spawn(move || {
        loop {
            match MenuEvent::receiver().recv_timeout(Duration::from_secs(1)) {
                Ok(event) => {
                    if event.id == show_id {
                        let _ = sender.send(SystemEvent::Show);
                    } else if event.id == quit_id {
                        let _ = sender.send(SystemEvent::Quit);
                    }
                }
                // recv_timeout 的超时不是通道关闭：旧写法 `while let Ok(..)` 会让本线程在
                // 启动 1 秒后退出，托盘「显示/退出」全部失效。只有通道断开才结束线程。
                Err(error) if error.is_disconnected() => break,
                Err(_) => {}
            }
        }
    });

    Ok(Some(
        TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_tooltip("Glyph")
            .with_icon(icon)
            .build()?,
    ))
}

fn spawn_tray_listener(sender: flume::Sender<SystemEvent>) {
    std::thread::spawn(move || {
        loop {
            match TrayIconEvent::receiver().recv_timeout(Duration::from_secs(1)) {
                Ok(event) => {
                    if let TrayIconEvent::Click {
                        button: tray_icon::MouseButton::Left,
                        ..
                    } = event
                    {
                        let _ = sender.send(SystemEvent::Show);
                    }
                }
                // 同菜单监听线程：超时继续，仅通道断开才退出。
                Err(error) if error.is_disconnected() => break,
                Err(_) => {}
            }
        }
    });
}

/// gpui 在 Windows 上没有隐藏窗口的公开 API（`App::hide` 是空实现），
/// 关闭按钮要收进托盘只能直接对 HWND 调用 ShowWindow。
#[cfg(target_os = "windows")]
pub fn set_window_visible(handle: isize, visible: bool) -> bool {
    use core::ffi::c_void;

    #[link(name = "user32")]
    unsafe extern "system" {
        fn ShowWindow(hwnd: *mut c_void, n_cmd_show: i32) -> i32;
    }

    const SW_HIDE: i32 = 0;
    const SW_SHOW: i32 = 5;
    if handle == 0 {
        return false;
    }
    unsafe {
        ShowWindow(
            handle as *mut c_void,
            if visible { SW_SHOW } else { SW_HIDE },
        );
    }
    true
}

#[cfg(not(target_os = "windows"))]
pub fn set_window_visible(_: isize, _: bool) -> bool {
    false
}

pub fn copy_text(text: &str) -> SystemResult<()> {
    let mut clipboard = arboard::Clipboard::new()?;
    clipboard.set_text(text.to_string())?;
    Ok(())
}

pub fn read_image_png() -> SystemResult<Vec<u8>> {
    let mut clipboard = arboard::Clipboard::new()?;
    let image = clipboard.get_image()?;
    let buffer = image::RgbaImage::from_raw(
        image.width as u32,
        image.height as u32,
        image.bytes.into_owned(),
    )
    .ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid clipboard image dimensions",
        )
    })?;
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgba8(buffer)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)?;
    Ok(bytes)
}

pub fn copy_image_png(bytes: &[u8]) -> SystemResult<()> {
    let image = image::load_from_memory(bytes)?.to_rgba8();
    let (width, height) = image.dimensions();
    let mut clipboard = arboard::Clipboard::new()?;
    clipboard.set_image(arboard::ImageData {
        width: width as usize,
        height: height as usize,
        bytes: std::borrow::Cow::Owned(image.into_raw()),
    })?;
    Ok(())
}

pub fn open_path(path: &Path) -> SystemResult<()> {
    open::that(path)?;
    Ok(())
}

pub fn open_url(url: &str) -> SystemResult<()> {
    open::that(url)?;
    Ok(())
}

fn update_builder() -> self_update::backends::github::UpdateBuilder {
    let mut builder = self_update::backends::github::Update::configure();
    builder
        .current_version(env!("CARGO_PKG_VERSION"))
        .repo_owner("maqiul")
        .repo_name("glyph")
        .target(self_update::get_target())
        .bin_name("glyph-gpui")
        .bin_path_in_archive("glyph-gpui");
    builder
}

fn archive_extension() -> &'static str {
    if cfg!(target_os = "linux") {
        "tar.gz"
    } else {
        "zip"
    }
}

pub fn check_for_update() -> SystemResult<Option<String>> {
    let update = update_builder().build()?;
    Ok(update
        .is_update_available()?
        .map(|release| release.version().trim_start_matches('v').to_string()))
}

pub fn install_update() -> SystemResult<()> {
    let release = update_builder()
        .build()?
        .is_update_available()?
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no update available"))?;
    let version = release.version().trim_start_matches('v');
    let checksum_asset = format!(
        "glyph-v{version}-{}.{}.sha256",
        self_update::get_target(),
        archive_extension()
    );
    let update = update_builder()
        .checksum_from_asset(checksum_asset)
        .verify_release_digest(true)
        .build()?;
    let status = update.update()?;
    if status.is_updated() {
        self_update::restart::restart()?;
    }
    Ok(())
}
