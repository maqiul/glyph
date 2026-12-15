use std::cell::RefCell;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gpui::{
    AnyWindowHandle, Bounds, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement,
    MouseButton, ParentElement, Pixels, PlatformDisplay, Point, Render, RenderImage, Styled,
    Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions, div, point,
    prelude::*, px, size,
};
use gpui_widgets::{
    Button, ImageView, TextArea, TextInput, Tooltip, button::ButtonColor, button::ButtonVariant,
    theme,
};

use crate::{common, style};
use glyph_core::i18n::tr;
use glyph_core::{Language, OcrEngine, OcrProvider, Settings, ToolId};
use glyph_services::annotate::{self, Shape, Tool};
use glyph_services::{error::GlyphError, ocr, ocr_cloud, screenshot};

/// 原版 `captures: CaptureResult[]` 的一项：像素常驻内存（缩略图、复制、重复保存都不用再读盘），
/// OCR 结果按卡片各存一份
struct Shot {
    index: usize,
    name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    png_base64: String,
    image: Arc<RenderImage>,
    /// `None` = 还没识别；`Some` = 文本 + 只读展示框（原版是 readonly textarea）
    ocr: Option<(String, Entity<TextArea>)>,
}

pub struct ScreenshotTool {
    settings: Entity<Settings>,
    main_window: AnyWindowHandle,
    focus_handle: FocusHandle,
    capturing: bool,
    ocr_busy: bool,
    error: Option<String>,
    toast: Option<String>,
    captures: RefCell<Vec<Shot>>,
    /// 原版只开一个 overlay 且重开前先关旧的；多显示器下我们要自己收掉兄弟浮层
    overlays: Vec<AnyWindowHandle>,
}

impl ScreenshotTool {
    pub fn new(
        settings: Entity<Settings>,
        main_window: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            settings,
            main_window,
            focus_handle: cx.focus_handle(),
            capturing: false,
            ocr_busy: false,
            error: None,
            toast: None,
            captures: RefCell::new(Vec::new()),
            overlays: Vec::new(),
        }
    }

    fn restore_main_window(&self, cx: &mut Context<Self>) {
        cx.activate(true);
        let handle = self.main_window;
        let _ = handle.update(cx, |_, window, _| {
            if let Some(hwnd) = crate::shell::native_window_handle(window) {
                glyph_platform::system::set_window_visible(hwnd, true);
            }
            window.activate_window();
        });
    }

    /// 收掉所有框选浮层（含刚完成的那一个）；延迟到本轮 effect 结束再关，避免在别的窗口回调里直接拆窗口
    fn close_overlays(&mut self, cx: &mut Context<Self>) {
        let handles = std::mem::take(&mut self.overlays);
        if handles.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            for handle in handles {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            }
        });
    }

    fn fail(&mut self, message: String, cx: &mut Context<Self>) {
        // 原版只有 `.shot-error` 这一处内联提示
        self.error = Some(message);
        cx.notify();
    }

    /// 原版 `.save-toast`：右下角实色主色气泡，2500ms 自动消失
    fn set_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.toast = Some(message.clone());
        cx.notify();
        cx.spawn(async move |entity, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(2500))
                .await;
            let _ = entity.update(cx, |this, cx| {
                if this.toast.as_deref() == Some(message.as_str()) {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn png_base64(&self, index: usize) -> Option<String> {
        self.captures
            .borrow()
            .iter()
            .find(|shot| shot.index == index)
            .map(|shot| shot.png_base64.clone())
    }

    /// 原版 `chooseDir()`：原生目录选择器，选中即写入 `screenshotDir` 并持久化
    fn pick_dir(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move { rfd::FileDialog::new().pick_folder() })
                .await;
            let Some(path) = picked else { return };
            let _ = entity.update(cx, |this, cx| {
                this.settings.update(cx, |settings, cx| {
                    settings.screenshot_dir = path.to_string_lossy().to_string();
                    cx.notify();
                });
            });
        })
        .detach();
    }

    /// 原版「捕获屏幕」：抓取全部显示器，替换列表后逐张自动存盘
    pub fn capture_screens(&mut self, cx: &mut Context<Self>) {
        if self.capturing {
            return;
        }
        self.capturing = true;
        self.error = None;
        cx.notify();
        let language = self.settings.read(cx).language;
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let list = screenshot::capture_all()?;
                    let mut decoded = Vec::with_capacity(list.len());
                    for capture in list {
                        let pixels = decode_png(&capture.png_base64)?;
                        decoded.push((capture, pixels));
                    }
                    Ok::<_, GlyphError>(decoded)
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.capturing = false;
                match result {
                    Ok(decoded) => {
                        this.captures.borrow_mut().clear();
                        for (capture, pixels) in decoded {
                            let index = this.captures.borrow().len();
                            this.captures.borrow_mut().push(Shot {
                                index,
                                name: capture.name,
                                x: capture.x,
                                y: capture.y,
                                width: capture.width,
                                height: capture.height,
                                png_base64: capture.png_base64,
                                image: common::render_image(pixels),
                                ocr: None,
                            });
                        }
                        cx.notify();
                        let total = this.captures.borrow().len();
                        for index in 0..total {
                            this.save_to_dir(index, cx);
                        }
                    }
                    Err(error) => this.fail(failed(language, &error.to_string()), cx),
                }
            });
        })
        .detach();
    }

    /// 原版 `regionCapture()`：藏主窗 → 预截屏 → 透明浮层框选 → 回列表 + 自动存盘
    pub fn region_capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.capturing {
            return;
        }
        self.capturing = true;
        self.error = None;
        cx.notify();
        // gpui 的 `App::hide` 在 Windows 上是空实现，不藏主窗就会把主窗截进图里
        match crate::shell::native_window_handle(window) {
            Some(hwnd) => {
                glyph_platform::system::set_window_visible(hwnd, false);
            }
            None => cx.hide(),
        }
        let language = self.settings.read(cx).language;
        let owner = cx.entity();
        cx.spawn(async move |entity, cx| {
            // 原版等 250ms 让主窗真正从屏幕上消失，避免截到自己的残影
            cx.background_executor()
                .timer(Duration::from_millis(250))
                .await;
            let result = cx
                .background_executor()
                .spawn(async move { screenshot::capture_all() })
                .await;
            let _ = entity.update(cx, |this, cx| match result {
                Ok(captures) => this.open_overlays(captures, owner, cx),
                Err(error) => {
                    this.capturing = false;
                    this.fail(failed(language, &error.to_string()), cx);
                    this.restore_main_window(cx);
                }
            });
        })
        .detach();
    }

    fn open_overlays(
        &mut self,
        captures: Vec<screenshot::CaptureResult>,
        owner: Entity<Self>,
        cx: &mut Context<Self>,
    ) {
        let displays = cx.displays();
        let language = self.settings.read(cx).language;
        let mut prepared = Vec::new();
        let mut failure = None;
        for capture in captures {
            let image = match decode_png(&capture.png_base64) {
                Ok(image) => image,
                Err(error) => {
                    failure = Some(failed(language, &error.to_string()));
                    continue;
                }
            };
            let render_image = common::render_image(image.clone());
            let display = Self::matching_display(&displays, &capture);
            let window_bounds = match &display {
                Some(display) => WindowBounds::Fullscreen(display.bounds()),
                None => WindowBounds::Windowed(Bounds::new(
                    point(px(capture.x as f32), px(capture.y as f32)),
                    size(px(capture.width as f32), px(capture.height as f32)),
                )),
            };
            let display_id = display.map(|display| display.id());
            let options = WindowOptions {
                window_bounds: Some(window_bounds),
                display_id,
                titlebar: None,
                kind: WindowKind::PopUp,
                window_background: WindowBackgroundAppearance::Transparent,
                is_movable: false,
                is_resizable: false,
                is_minimizable: false,
                focus: true,
                show: true,
                ..Default::default()
            };
            prepared.push((options, image, render_image));
        }
        if prepared.is_empty() {
            self.capturing = false;
            if let Some(error) = failure {
                self.error = Some(error);
            }
            self.restore_main_window(cx);
            return;
        }
        let settings = self.settings.clone();
        // 原版重开前先关掉旧 overlay；这里同理，残留的浮层会盖住整块屏幕
        self.close_overlays(cx);
        cx.spawn(async move |entity, cx| {
            let mut opened = 0;
            let mut failure = None;
            for (options, image, render_image) in prepared {
                let settings = settings.clone();
                let owner = owner.clone();
                let result = cx
                    .open_window(options, move |window, cx| {
                        let overlay = cx.new(|cx| {
                            CaptureOverlay::new(image, render_image, settings, owner, cx)
                        });
                        // 弹层窗口要显式把焦点交给根视图，否则 Esc 键事件不会派发进来
                        window.focus(&overlay.focus_handle(cx), cx);
                        overlay
                    })
                    .await;
                match result {
                    Ok(handle) => {
                        opened += 1;
                        let handle = AnyWindowHandle::from(handle);
                        let _ = entity.update(cx, |this, cx| {
                            this.overlays.push(handle);
                            cx.notify();
                        });
                    }
                    Err(error) => failure = Some(format!("创建截图窗口失败: {error}")),
                }
            }
            let _ = entity.update(cx, |this, cx| {
                if let Some(error) = failure {
                    this.error = Some(error);
                }
                if opened == 0 {
                    this.capturing = false;
                    this.restore_main_window(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 浮层标注完成：结果进列表（原版 `Region {w}×{h}` 卡片），随后自动存盘
    fn add_region(
        &mut self,
        width: u32,
        height: u32,
        pixels: image::RgbaImage,
        cx: &mut Context<Self>,
    ) {
        let language = self.settings.read(cx).language;
        let mut bytes = Vec::new();
        if let Err(error) = image::DynamicImage::ImageRgba8(pixels.clone())
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        {
            self.capturing = false;
            self.close_overlays(cx);
            self.fail(failed(language, &error.to_string()), cx);
            self.restore_main_window(cx);
            return;
        }
        let index = self.captures.borrow().len();
        self.captures.borrow_mut().push(Shot {
            index,
            name: format!("Region {width}×{height}"),
            x: 0,
            y: 0,
            width,
            height,
            png_base64: STANDARD.encode(&bytes),
            image: common::render_image(pixels),
            ocr: None,
        });
        self.capturing = false;
        self.close_overlays(cx);
        cx.notify();
        self.restore_main_window(cx);
        self.save_to_dir(index, cx);
    }

    fn cancel_region(&mut self, cx: &mut Context<Self>) {
        self.capturing = false;
        self.close_overlays(cx);
        self.restore_main_window(cx);
        cx.notify();
    }

    fn save_to_dir(&mut self, index: usize, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let directory = target_dir(self.settings.read(cx));
        let Some(base64) = self.png_base64(index) else {
            return;
        };
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = decode_bytes(&base64)?;
                    std::fs::create_dir_all(&directory).map_err(GlyphError::from)?;
                    let path = unique_path(&directory, &ts_name());
                    std::fs::write(&path, &bytes).map_err(GlyphError::from)?;
                    Ok::<_, GlyphError>(path)
                })
                .await;
            let _ = entity.update(cx, |this, cx| match result {
                Ok(path) => {
                    this.set_toast(saved_to(language, &path.display().to_string()), cx);
                }
                Err(error) => this.fail(save_failed(language, &error.to_string()), cx),
            });
        })
        .detach();
    }

    fn save_as(&mut self, index: usize, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let Some(base64) = self.png_base64(index) else {
            return;
        };
        cx.spawn(async move |entity, cx| {
            let picked = cx
                .background_executor()
                .spawn(async move {
                    rfd::FileDialog::new()
                        .set_file_name(ts_name())
                        .add_filter("PNG", &["png"])
                        .save_file()
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                let Some(path) = picked else { return };
                let result = decode_bytes(&base64).and_then(|bytes| {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).map_err(GlyphError::from)?;
                    }
                    std::fs::write(&path, bytes).map_err(GlyphError::from)
                });
                match result {
                    Ok(()) => this.set_toast(saved_to(language, &path.display().to_string()), cx),
                    Err(error) => this.fail(save_failed(language, &error.to_string()), cx),
                }
            });
        })
        .detach();
    }

    fn copy_shot(&mut self, index: usize, cx: &mut Context<Self>) {
        let language = self.settings.read(cx).language;
        let Some(base64) = self.png_base64(index) else {
            return;
        };
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let bytes = decode_bytes(&base64)?;
                    glyph_platform::system::copy_image_png(&bytes)
                        .map_err(|error| GlyphError::Internal(error.to_string()))
                })
                .await;
            let _ = entity.update(cx, |this, cx| match result {
                Ok(()) => this.set_toast(tr(language, "screenshot.copiedImg"), cx),
                Err(error) => this.fail(copy_failed(language, &error.to_string()), cx),
            });
        })
        .detach();
    }

    fn recognize(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.ocr_busy {
            return;
        }
        let settings = self.settings.read(cx).clone();
        let Some(base64) = self.png_base64(index) else {
            return;
        };
        self.ocr_busy = true;
        // 原版每次识别前清空 `ocrError`，成功后横幅不会残留
        self.error = None;
        cx.notify();
        cx.spawn(async move |entity, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    match settings.ocr_engine {
                        OcrEngine::Local => ocr::recognize_base64(&base64),
                        OcrEngine::Cloud => ocr_cloud::recognize_cloud_base64(
                            &base64,
                            provider_name(settings.ocr_provider),
                            &settings.ocr_api_key,
                            &settings.ocr_secret_key,
                        ),
                    }
                })
                .await;
            let _ = entity.update(cx, |this, cx| {
                this.ocr_busy = false;
                match result {
                    Ok(text) => {
                        // 原版空结果时在 textarea 里显示 `（未识别到文字）`，插入的仍是原文
                        let shown = if text.is_empty() {
                            tr(settings.language, "screenshot.noText")
                        } else {
                            text.clone()
                        };
                        let view = cx.new(|cx| {
                            TextArea::new(cx)
                                .readonly(true)
                                .initial_text(shown)
                                .height(px(88.))
                                .text_size(13.)
                                .padding(10., 8.)
                                .highlighter(common::solid_output_text())
                        });
                        if let Some(shot) = this
                            .captures
                            .borrow_mut()
                            .iter_mut()
                            .find(|shot| shot.index == index)
                        {
                            shot.ocr = Some((text, view));
                        }
                    }
                    Err(error) => {
                        this.fail(ocr_failed(settings.language, &error.to_string()), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn insert_md(&self, index: usize, cx: &mut Context<Self>) {
        let Some(text) = self
            .captures
            .borrow()
            .iter()
            .find(|shot| shot.index == index)
            .and_then(|shot| shot.ocr.as_ref())
            .map(|(text, _)| text.clone())
        else {
            return;
        };
        if text.trim().is_empty() {
            return;
        }
        self.settings.update(cx, |settings, cx| {
            settings.pending_insert = text;
            settings.active_tool = ToolId::Markdown;
            cx.notify();
        });
    }

    fn matching_display(
        displays: &[Rc<dyn PlatformDisplay>],
        capture: &screenshot::CaptureResult,
    ) -> Option<Rc<dyn PlatformDisplay>> {
        let target = (capture.x as f32, capture.y as f32);
        displays
            .iter()
            .min_by(|left, right| {
                let left_origin = left.bounds().origin;
                let right_origin = right.bounds().origin;
                let left_distance = (f32::from(left_origin.x) - target.0).powi(2)
                    + (f32::from(left_origin.y) - target.1).powi(2);
                let right_distance = (f32::from(right_origin.x) - target.0).powi(2)
                    + (f32::from(right_origin.y) - target.1).powi(2);
                left_distance.total_cmp(&right_distance)
            })
            .cloned()
    }
}

impl Focusable for ScreenshotTool {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ScreenshotTool {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let dir = self.settings.read(cx).screenshot_dir.clone();
        let capturing = self.capturing;
        let ocr_busy = self.ocr_busy;
        let count = self.captures.borrow().len();

        let mut body = div()
            .id("shot-scroll")
            .size_full()
            .flex()
            .flex_col()
            .gap(px(20.))
            .px(px(28.))
            .py(px(24.))
            .overflow_y_scroll()
            .track_focus(&self.focus_handle(cx))
            .child(
                div()
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap(px(20.))
                    .child(common::tool_header(
                        tr(language, "screenshot.title"),
                        tr(language, "screenshot.hint"),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .gap(px(8.))
                            .child(
                                Button::new(tr(language, "screenshot.region"))
                                    .secondary()
                                    .disabled(capturing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.region_capture(window, cx)
                                    })),
                            )
                            .child(
                                Button::new(tr(
                                    language,
                                    if capturing {
                                        "screenshot.capturing"
                                    } else {
                                        "screenshot.capture"
                                    },
                                ))
                                .primary()
                                .loading(capturing)
                                .disabled(capturing)
                                .on_click(cx.listener(|this, _, _, cx| this.capture_screens(cx))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(14.))
                    .py(px(10.))
                    .border_1()
                    .border_color(theme::border())
                    .rounded(px(8.))
                    .bg(style::surface())
                    .child(common::field_label(tr(language, "screenshot.dirLabel")))
                    .child(dir_button(language, &dir, cx))
                    .when(!dir.trim().is_empty(), |row| {
                        row.child(Button::new("✕").secondary().small().on_click(cx.listener(
                            |this, _, _, cx| {
                                this.settings.update(cx, |settings, cx| {
                                    settings.screenshot_dir = String::new();
                                    cx.notify();
                                });
                            },
                        )))
                    }),
            );

        if let Some(error) = &self.error {
            let error = error.clone();
            body = body.child(
                div()
                    .px(px(14.))
                    .py(px(10.))
                    .text_size(px(13.))
                    .text_color(theme::danger())
                    .bg(style::surface())
                    .border_1()
                    .border_color(theme::danger())
                    .rounded(px(6.))
                    .child(format!("⚠ {error}")),
            );
        }

        if count > 0 {
            let mut grid = div().flex().flex_wrap().gap(px(16.));
            for view in self.shot_views() {
                grid = grid.child(render_shot(view, language, ocr_busy, cx));
            }
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mb(px(12.))
                            .text_size(px(12.))
                            .text_color(theme::text_secondary())
                            .child(format!(
                                "{} · {}",
                                tr(language, "screenshot.resultTitle"),
                                tr(language, "screenshot.screens")
                                    .replace("{n}", &count.to_string())
                            )),
                    )
                    .child(grid),
            );
        }

        let toast = self.toast.clone();
        div()
            .id("shot-tool")
            .size_full()
            .relative()
            .bg(theme::bg())
            .text_color(theme::text())
            .child(body)
            .when_some(toast, |root, toast| {
                root.child(
                    div()
                        .absolute()
                        .bottom_6()
                        .right_6()
                        .max_w(px(760.))
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .px(px(16.))
                        .py(px(10.))
                        .rounded(px(6.))
                        .bg(theme::primary())
                        .text_color(style::accent_fg())
                        .text_size(px(13.))
                        .child(toast),
                )
            })
    }
}

/// 卡片渲染需要的快照：先把数据从 `RefCell` 里拷出来，避免渲染期间长期持有借用
struct ShotView {
    index: usize,
    name: String,
    dim: String,
    pos: String,
    image: Arc<RenderImage>,
    ocr: Option<(Entity<TextArea>, bool)>,
}

impl ScreenshotTool {
    fn shot_views(&self) -> Vec<ShotView> {
        self.captures
            .borrow()
            .iter()
            .map(|shot| ShotView {
                index: shot.index,
                name: shot.name.clone(),
                dim: format!("{}×{}", shot.width, shot.height),
                pos: format!("@ {}, {}", shot.x, shot.y),
                image: shot.image.clone(),
                ocr: shot
                    .ocr
                    .as_ref()
                    .map(|(text, view)| (view.clone(), !text.trim().is_empty())),
            })
            .collect()
    }
}

fn render_shot(
    view: ShotView,
    language: Language,
    ocr_busy: bool,
    cx: &mut Context<ScreenshotTool>,
) -> impl IntoElement {
    let index = view.index;
    let card = div()
        .flex_basis(px(320.))
        .flex_grow(1.)
        .flex_shrink_0()
        .flex()
        .flex_col()
        .rounded(px(10.))
        .overflow_hidden()
        .border_1()
        .border_color(theme::border())
        .bg(style::surface())
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.))
                .py(px(10.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .whitespace_nowrap()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text())
                        .child(view.name),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(theme::text_secondary())
                        .child(view.dim),
                ),
        )
        .child(
            div()
                .relative()
                .w_full()
                .aspect_ratio(1.6)
                .overflow_hidden()
                .bg(style::surface())
                .border_t_1()
                .border_b_1()
                .border_color(theme::border())
                .child(
                    ImageView::from_render(view.image)
                        .fit_contain()
                        .absolute()
                        .inset_0()
                        .size_full(),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(12.))
                .py(px(8.))
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(theme::text_secondary())
                        .child(view.pos),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(
                            Button::new(tr(language, "screenshot.copyImg"))
                                .secondary()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_shot(index, cx);
                                })),
                        )
                        .child(
                            Button::new(tr(language, "screenshot.saveToDir"))
                                .secondary()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_to_dir(index, cx);
                                })),
                        )
                        .child(
                            Button::new(tr(language, "screenshot.saveAs"))
                                .secondary()
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.save_as(index, cx);
                                })),
                        )
                        .child(
                            Button::new(tr(
                                language,
                                if ocr_busy {
                                    "screenshot.ocrBusy"
                                } else {
                                    "screenshot.ocrBtn"
                                },
                            ))
                            .color(ButtonColor::Primary)
                            .variant(ButtonVariant::Outlined)
                            .small()
                            .disabled(ocr_busy)
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.recognize(index, cx);
                                },
                            )),
                        ),
                ),
        );
    let mut card = card;
    if let Some((area, has_text)) = view.ocr {
        card = card.child(
            div()
                .border_t_1()
                .border_color(theme::border())
                .px(px(12.))
                .py(px(8.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .mb(px(6.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme::text_secondary())
                                .child(tr(language, "screenshot.ocrResult")),
                        )
                        .child(
                            Button::new(tr(language, "screenshot.insertMd"))
                                .secondary()
                                .small()
                                .disabled(!has_text)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.insert_md(index, cx);
                                })),
                        ),
                )
                .child(div().flex().child(area)),
        );
    }
    card
}

/// 原版 `.dir-btn`：只显示末级目录名，完整路径走 tooltip（对应 HTML `title`）
fn dir_button(language: Language, dir: &str, cx: &mut Context<ScreenshotTool>) -> impl IntoElement {
    let entity = cx.entity();
    let button = Button::new(dir_label(language, dir))
        .secondary()
        .small()
        .on_click(move |_, _, cx| {
            entity.update(cx, |this, cx| this.pick_dir(cx));
        });
    let dir = dir.trim();
    if dir.is_empty() {
        button.into_any_element()
    } else {
        Tooltip::new(dir.to_string(), button).into_any_element()
    }
}

fn decode_png(base64: &str) -> Result<image::RgbaImage, GlyphError> {
    let bytes = decode_bytes(base64)?;
    image::load_from_memory(&bytes)
        .map(|image| image.to_rgba8())
        .map_err(|error| GlyphError::Internal(format!("截图解码失败: {error}")))
}

fn decode_bytes(base64: &str) -> Result<Vec<u8>, GlyphError> {
    STANDARD
        .decode(base64)
        .map_err(|error| GlyphError::Internal(format!("截图解码失败: {error}")))
}

/// 原版 `targetDir()`：未设置时落系统下载目录
fn target_dir(settings: &Settings) -> PathBuf {
    let dir = settings.screenshot_dir.trim();
    if !dir.is_empty() {
        return PathBuf::from(dir);
    }
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
}

/// 原版 `tsName()`：`glyph-YYYYMMDD-HHmmss.png`
fn ts_name() -> String {
    let now = chrono::Local::now();
    format!("glyph-{}.png", now.format("%Y%m%d-%H%M%S"))
}

/// 原版同名即覆盖，多显示器同一秒会丢图，这里只在真撞名时追加序号
fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.trim_end_matches(".png");
    for nth in 1..1000usize {
        let candidate = dir.join(format!("{stem}-{nth}.png"));
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

/// 原版 `dirLabel`：末级目录名，未设置时显示 `默认（下载）`
fn dir_label(language: Language, dir: &str) -> String {
    let dir = dir.trim();
    if dir.is_empty() {
        return tr(language, "screenshot.dirDefault");
    }
    let last = dir.rsplit(['/', '\\']).next().unwrap_or(dir);
    if last.is_empty() {
        dir.to_string()
    } else {
        last.to_string()
    }
}

fn provider_name(provider: OcrProvider) -> &'static str {
    match provider {
        OcrProvider::Baidu => "baidu",
        OcrProvider::Ali => "ali",
        OcrProvider::Tencent => "tencent",
    }
}

fn failed(language: Language, msg: &str) -> String {
    tr(language, "screenshot.failed").replace("{msg}", msg)
}

fn save_failed(language: Language, msg: &str) -> String {
    tr(language, "screenshot.saveFailed").replace("{msg}", msg)
}

fn copy_failed(language: Language, msg: &str) -> String {
    tr(language, "screenshot.copyFailed").replace("{msg}", msg)
}

fn ocr_failed(language: Language, msg: &str) -> String {
    tr(language, "screenshot.ocrFailed").replace("{msg}", msg)
}

fn saved_to(language: Language, path: &str) -> String {
    tr(language, "screenshot.savedTo").replace("{path}", path)
}

/// 原版标注栏的 8 个工具：图标与 i18n key 一一对应
const TOOLS: [(Tool, &str, &str); 8] = [
    (Tool::Rect, "▭", "screenshot.annotateRect"),
    (Tool::Ellipse, "◯", "screenshot.annotateEllipse"),
    (Tool::Arrow, "↗", "screenshot.annotateArrow"),
    (Tool::Pen, "✎", "screenshot.annotatePen"),
    (Tool::Highlight, "🖍", "screenshot.annotateHighlight"),
    (Tool::Mosaic, "▦", "screenshot.annotateMosaic"),
    (Tool::Text, "T", "screenshot.annotateText"),
    (Tool::Number, "①", "screenshot.annotateNumber"),
];

/// 原版 `COLORS`
const COLORS: [[u8; 3]; 7] = [
    [255, 59, 48],
    [255, 204, 0],
    [52, 199, 89],
    [10, 132, 255],
    [255, 45, 146],
    [17, 17, 17],
    [255, 255, 255],
];

/// 原版 `WIDTHS`
const WIDTHS: [f32; 3] = [2.0, 4.0, 8.0];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Select,
    Edit,
}

/// 栅格化后的标注图层；预览和导出共用同一份像素，保证所见即所得
struct DrawLayer {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    render: Arc<RenderImage>,
}

impl DrawLayer {
    fn new(layer: annotate::Layer) -> Self {
        let width = layer.pixels.width();
        let height = layer.pixels.height();
        Self {
            x: layer.x,
            y: layer.y,
            width,
            height,
            render: common::render_image(layer.pixels),
        }
    }
}

struct CaptureOverlay {
    image: image::RgbaImage,
    render_image: Arc<RenderImage>,
    settings: Entity<Settings>,
    owner: Entity<ScreenshotTool>,
    start: Option<Point<Pixels>>,
    end: Option<Point<Pixels>>,
    dragging: bool,
    focus_handle: FocusHandle,
    phase: Phase,
    /// 选区裁出来的底图（图像像素），标注栅格化要拿它当画布
    base: Option<image::RgbaImage>,
    base_render: Option<Arc<RenderImage>>,
    /// 图像像素 / 逻辑像素
    scale: f32,
    origin: Point<Pixels>,
    extent: gpui::Size<Pixels>,
    shapes: Vec<Shape>,
    layers: Vec<Option<DrawLayer>>,
    temp: Option<Shape>,
    temp_layer: Option<DrawLayer>,
    tool: Tool,
    color: [u8; 3],
    width: f32,
    number_seq: u32,
    text_editing: bool,
    text_pos: (f32, f32),
    text_input: Option<Entity<TextInput>>,
    copied: bool,
}

impl CaptureOverlay {
    fn new(
        image: image::RgbaImage,
        render_image: Arc<RenderImage>,
        settings: Entity<Settings>,
        owner: Entity<ScreenshotTool>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            image,
            render_image,
            settings,
            owner,
            start: None,
            end: None,
            dragging: false,
            focus_handle: cx.focus_handle(),
            phase: Phase::Select,
            base: None,
            base_render: None,
            scale: 1.0,
            origin: point(px(0.), px(0.)),
            extent: size(px(0.), px(0.)),
            shapes: Vec::new(),
            layers: Vec::new(),
            temp: None,
            temp_layer: None,
            // 原版默认值：矩形 / #ff3b30 / 线宽 4
            tool: Tool::Rect,
            color: COLORS[0],
            width: 4.0,
            number_seq: 0,
            text_editing: false,
            text_pos: (0.0, 0.0),
            text_input: None,
            copied: false,
        }
    }

    fn selection(&self) -> Option<Bounds<Pixels>> {
        let start = self.start?;
        let end = self.end?;
        Some(Bounds::from_corners(start, end))
    }

    /// 原版 `relPoint()`：相对选区左上角，并夹在选区内
    fn rel_point(&self, position: Point<Pixels>) -> (f32, f32) {
        let width = f32::from(self.extent.width);
        let height = f32::from(self.extent.height);
        (
            (f32::from(position.x) - f32::from(self.origin.x)).clamp(0.0, width),
            (f32::from(position.y) - f32::from(self.origin.y)).clamp(0.0, height),
        )
    }

    /// 原版 `textSize()`：`max(16, width * 4)`
    fn text_size(&self) -> f32 {
        (self.width * 4.0).max(16.0)
    }

    fn push_shape(&mut self, shape: Shape) {
        let Some(base) = self.base.as_ref() else {
            return;
        };
        let layer = annotate::raster(&shape, base, self.scale).map(DrawLayer::new);
        self.shapes.push(shape);
        self.layers.push(layer);
    }

    fn refresh_temp(&mut self) {
        self.temp_layer = match (&self.temp, &self.base) {
            (Some(shape), Some(base)) => {
                annotate::raster(shape, base, self.scale).map(DrawLayer::new)
            }
            _ => None,
        };
    }

    /// 原版 `undo()`：只弹最后一条，序号不回收
    fn undo(&mut self, cx: &mut Context<Self>) {
        self.shapes.pop();
        self.layers.pop();
        cx.notify();
    }

    /// 原版 `clearAll()`：清空并把序号归零
    fn clear_all(&mut self, cx: &mut Context<Self>) {
        self.shapes.clear();
        self.layers.clear();
        self.number_seq = 0;
        cx.notify();
    }

    fn commit_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.text_editing {
            return;
        }
        self.text_editing = false;
        let text = self
            .text_input
            .take()
            .map(|input| input.read(cx).text().to_string())
            .unwrap_or_default();
        if !text.trim().is_empty() {
            let mut shape = Shape::new(Tool::Text, self.color, self.width);
            shape.x = self.text_pos.0;
            shape.y = self.text_pos.1;
            shape.text = text;
            shape.size = self.text_size();
            self.push_shape(shape);
        }
        // 输入框已经从树上摘掉，焦点得还给根视图，否则后面的 Esc / Enter 收不到
        cx.focus_self(window);
        cx.notify();
    }

    /// 原版 `enterEdit()`：把选区裁成底图，进入标注态
    fn enter_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection() else {
            return;
        };
        let viewport = window.viewport_size();
        let scale_x = self.image.width() as f32 / f32::from(viewport.width);
        let scale_y = self.image.height() as f32 / f32::from(viewport.height);
        let x = (f32::from(selection.origin.x) * scale_x).round().max(0.0) as u32;
        let y = (f32::from(selection.origin.y) * scale_y).round().max(0.0) as u32;
        let width = (f32::from(selection.size.width) * scale_x).round().max(1.0) as u32;
        let height = (f32::from(selection.size.height) * scale_y)
            .round()
            .max(1.0) as u32;
        let x = x.min(self.image.width().saturating_sub(1));
        let y = y.min(self.image.height().saturating_sub(1));
        let width = width.min(self.image.width() - x);
        let height = height.min(self.image.height() - y);
        let cropped = image::imageops::crop_imm(&self.image, x, y, width, height).to_image();
        self.scale = width as f32 / f32::from(selection.size.width).max(1.0);
        self.base_render = Some(common::render_image(cropped.clone()));
        self.base = Some(cropped);
        self.origin = selection.origin;
        self.extent = selection.size;
        self.phase = Phase::Edit;
        self.shapes.clear();
        self.layers.clear();
        self.temp = None;
        self.temp_layer = None;
        self.number_seq = 0;
        self.copied = false;
        cx.notify();
    }

    /// 原版 `backToSelect()`：丢弃标注回到框选
    fn back_to_select(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Select;
        self.start = None;
        self.end = None;
        self.dragging = false;
        self.shapes.clear();
        self.layers.clear();
        self.temp = None;
        self.temp_layer = None;
        self.number_seq = 0;
        self.text_editing = false;
        self.text_input = None;
        self.base = None;
        self.base_render = None;
        cx.notify();
    }

    /// 原版 `compositeDataUrl()`：底图 + 全部标注
    fn composited(&self) -> Option<image::RgbaImage> {
        let base = self.base.as_ref()?;
        Some(annotate::composite(base, &self.shapes, self.scale))
    }

    /// 原版 `confirm()`：合成结果交给主窗进列表并自动存盘
    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let Some(pixels) = self.composited() else {
            self.abort(window, cx);
            return;
        };
        let (width, height) = (pixels.width(), pixels.height());
        self.owner
            .update(cx, |tool, cx| tool.add_region(width, height, pixels, cx));
        window.remove_window();
    }

    /// 原版 `copyAndClose()`：复制合成图 → ✓ → 450ms → 关窗（不进列表）
    fn copy_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(window, cx);
        let Some(pixels) = self.composited() else {
            return;
        };
        let mut bytes = Vec::new();
        if image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .is_err()
        {
            return;
        }
        self.copied = true;
        cx.notify();
        let handle = window.window_handle();
        let owner = self.owner.clone();
        cx.spawn(async move |_entity, cx| {
            let _ = cx
                .background_executor()
                .spawn(async move { glyph_platform::system::copy_image_png(&bytes) })
                .await;
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            // 原版这里只关窗、不发事件，主窗会一直藏着；我们顺手把主窗唤回来
            owner.update(cx, |tool, cx| tool.cancel_region(cx));
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        })
        .detach();
    }

    fn abort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.owner.update(cx, |tool, cx| tool.cancel_region(cx));
        window.remove_window();
    }
}

impl Focusable for CaptureOverlay {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        let _ = cx;
        self.focus_handle.clone()
    }
}

/// 标注栏上的方形图标按钮（原版 `.tb-btn`）
fn tb_button(id: &str, icon: &str, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::ElementId::Name(id.to_string().into()))
        .flex()
        .items_center()
        .justify_center()
        .w(px(28.))
        .h(px(28.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui::transparent_black())
        .bg(if active {
            theme::primary()
        } else {
            gpui::transparent_black()
        })
        .text_color(gpui::white())
        .text_size(px(15.))
        .hover(|style| style.bg(gpui::hsla(0., 0., 1., 0.12)))
        .child(icon.to_string())
}

fn tb_separator() -> gpui::Div {
    div()
        .w(px(1.))
        .h(px(20.))
        .mx(px(2.))
        .bg(gpui::hsla(0., 0., 1., 0.16))
}

impl Render for CaptureOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let language = self.settings.read(cx).language;
        let mut root = div()
            .id("capture-overlay")
            .size_full()
            .relative()
            .cursor(if self.phase == Phase::Edit {
                gpui::CursorStyle::Arrow
            } else {
                gpui::CursorStyle::Crosshair
            })
            .track_focus(&self.focus_handle(cx))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                let key = event.keystroke.key.as_str();
                if key == "escape" {
                    if this.phase == Phase::Edit {
                        this.back_to_select(cx);
                    } else {
                        this.abort(window, cx);
                    }
                    cx.stop_propagation();
                } else if key == "enter" && this.phase == Phase::Edit {
                    if this.text_editing {
                        this.commit_text(window, cx);
                    } else {
                        this.confirm(window, cx);
                    }
                    cx.stop_propagation();
                } else if key == "z"
                    && (event.keystroke.modifiers.control || event.keystroke.modifiers.platform)
                    && this.phase == Phase::Edit
                {
                    this.undo(cx);
                }
            }))
            .child(
                ImageView::from_render(self.render_image.clone())
                    .fit_fill()
                    .size_full(),
            );

        if self.phase == Phase::Select {
            root = self.render_select(root, language);
        } else {
            root = self.render_edit(root, language, window, cx);
        }

        root.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                if this.phase == Phase::Select {
                    this.start = Some(event.position);
                    this.end = Some(event.position);
                    this.dragging = true;
                    cx.notify();
                    return;
                }
                if this.text_editing {
                    this.commit_text(window, cx);
                    return;
                }
                let point = this.rel_point(event.position);
                match this.tool {
                    Tool::Text => {
                        this.text_pos = point;
                        let placeholder = tr(language, "screenshot.annotateTextPh");
                        let font_size = this.text_size();
                        let weak = cx.entity().downgrade();
                        let input = cx.new(|cx| {
                            TextInput::new(cx)
                                .placeholder(placeholder)
                                .font_size(font_size)
                                .bare(true)
                                .on_blur(move |_, window, cx| {
                                    let _ =
                                        weak.update(cx, |this, cx| this.commit_text(window, cx));
                                })
                        });
                        let handle = input.read(cx).focus_handle(cx);
                        // 根视图的 track_focus 会在本轮事件末尾把焦点抢回去，
                        // 所以要等事件派发完再聚焦
                        window.defer(cx, move |window, cx| window.focus(&handle, cx));
                        this.text_input = Some(input);
                        this.text_editing = true;
                    }
                    Tool::Number => {
                        this.number_seq += 1;
                        let mut shape = Shape::new(Tool::Number, this.color, this.width);
                        shape.x = point.0;
                        shape.y = point.1;
                        shape.n = this.number_seq;
                        this.push_shape(shape);
                    }
                    tool => {
                        let mut shape = Shape::new(tool, this.color, this.width);
                        shape.pts.push(point);
                        if !matches!(tool, Tool::Pen | Tool::Highlight) {
                            shape.pts.push(point);
                        }
                        this.temp = Some(shape);
                        this.refresh_temp();
                        this.dragging = true;
                    }
                }
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
            if !this.dragging {
                return;
            }
            if this.phase == Phase::Select {
                this.end = Some(event.position);
                cx.notify();
                return;
            }
            let point = this.rel_point(event.position);
            if let Some(shape) = this.temp.as_mut() {
                if matches!(shape.tool, Tool::Pen | Tool::Highlight) {
                    shape.pts.push(point);
                } else if let Some(last) = shape.pts.last_mut() {
                    *last = point;
                }
                this.refresh_temp();
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &gpui::MouseUpEvent, window, cx| {
                if this.phase == Phase::Select {
                    this.end = Some(event.position);
                    this.dragging = false;
                    let selection = this.selection();
                    let too_small = selection.is_none_or(|selection| {
                        selection.size.width < px(3.0) || selection.size.height < px(3.0)
                    });
                    if too_small {
                        this.abort(window, cx);
                    } else {
                        this.enter_edit(window, cx);
                    }
                    return;
                }
                if !this.dragging {
                    return;
                }
                this.dragging = false;
                if let Some(shape) = this.temp.take() {
                    // 原版：自由曲线无条件保留，其余要超过 2px 才算一条
                    let freeform = matches!(shape.tool, Tool::Pen | Tool::Highlight);
                    let keep = freeform || {
                        let first = shape.pts.first().copied().unwrap_or((0.0, 0.0));
                        let last = shape.pts.last().copied().unwrap_or(first);
                        (last.0 - first.0).abs() > 2.0 || (last.1 - first.1).abs() > 2.0
                    };
                    if keep {
                        this.push_shape(shape);
                    }
                }
                this.temp_layer = None;
                cx.notify();
            }),
        )
    }
}

impl CaptureOverlay {
    fn render_select(
        &self,
        mut root: gpui::Stateful<gpui::Div>,
        language: Language,
    ) -> gpui::Stateful<gpui::Div> {
        if let Some(selection) = self.selection() {
            // 原版靠 `box-shadow: 0 0 0 9999px rgba(0,0,0,.45)` 压暗选区之外，
            // gpui 没有外发光，改用选区四周四条暗带
            let bottom = selection.origin.y + selection.size.height;
            let right = selection.origin.x + selection.size.width;
            let shade = gpui::hsla(0., 0., 0., 0.45);
            let bands = [
                div().top_0().left_0().w_full().h(selection.origin.y),
                div().top(bottom).left_0().right_0().bottom_0(),
                div()
                    .top(selection.origin.y)
                    .left_0()
                    .w(selection.origin.x)
                    .h(selection.size.height),
                div()
                    .top(selection.origin.y)
                    .left(right)
                    .right_0()
                    .h(selection.size.height),
            ];
            for band in bands {
                root = root.child(band.absolute().bg(shade));
            }
            let label = format!(
                "{} × {}",
                f32::from(selection.size.width).round(),
                f32::from(selection.size.height).round()
            );
            root = root.child(
                div()
                    .absolute()
                    .left(selection.origin.x)
                    .top(selection.origin.y)
                    .w(selection.size.width)
                    .h(selection.size.height)
                    .border_2()
                    .border_color(theme::primary())
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(-22.0))
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(3.))
                            .whitespace_nowrap()
                            .bg(theme::primary())
                            .text_color(gpui::white())
                            .text_size(px(12.))
                            .child(label),
                    ),
            );
        } else if self.start.is_none() {
            root = root.child(
                div()
                    .absolute()
                    .top(px(20.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(16.))
                            .py(px(8.))
                            .rounded(px(8.))
                            .bg(gpui::hsla(0., 0., 0., 0.6))
                            .text_color(gpui::white())
                            .text_size(px(13.))
                            .child(tr(language, "screenshot.overlayHint"))
                            .child(
                                div()
                                    .mx(px(4.))
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(gpui::hsla(0., 0., 1., 0.2))
                                    .text_size(px(12.))
                                    .child("Esc"),
                            )
                            .child(tr(language, "screenshot.overlayCancel")),
                    ),
            );
        }
        root
    }

    fn render_edit(
        &self,
        mut root: gpui::Stateful<gpui::Div>,
        language: Language,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let Some(base) = self.base_render.clone() else {
            return root;
        };
        // 原版 `.sel.edit` 只改了 border-color，压暗的 box-shadow 还在
        let stage_bottom = self.origin.y + self.extent.height;
        let stage_right = self.origin.x + self.extent.width;
        let shade = gpui::hsla(0., 0., 0., 0.45);
        let bands = [
            div().top_0().left_0().w_full().h(self.origin.y),
            div().top(stage_bottom).left_0().right_0().bottom_0(),
            div()
                .top(self.origin.y)
                .left_0()
                .w(self.origin.x)
                .h(self.extent.height),
            div()
                .top(self.origin.y)
                .left(stage_right)
                .right_0()
                .h(self.extent.height),
        ];
        for band in bands {
            root = root.child(band.absolute().bg(shade));
        }
        let mut stage = div()
            .absolute()
            .left(self.origin.x)
            .top(self.origin.y)
            .w(self.extent.width)
            .h(self.extent.height)
            .border_1()
            .border_color(theme::primary())
            .overflow_hidden()
            .child(ImageView::from_render(base).fit_fill().size_full());
        for layer in self.layers.iter().flatten().chain(self.temp_layer.iter()) {
            stage = stage.child(
                ImageView::from_render(layer.render.clone())
                    .fit_fill()
                    .absolute()
                    .left(px(layer.x as f32 / self.scale))
                    .top(px(layer.y as f32 / self.scale))
                    .w(px(layer.width as f32 / self.scale))
                    .h(px(layer.height as f32 / self.scale)),
            );
        }
        root = root.child(stage);

        // 原版 `toolbarStyle`：优先放选区下方，放不下就翻到上方
        let viewport = window.viewport_size();
        let bottom = f32::from(self.origin.y) + f32::from(self.extent.height);
        let top = if bottom + 48.0 < f32::from(viewport.height) {
            px(bottom + 8.0)
        } else {
            px((f32::from(self.origin.y) - 48.0).max(8.0))
        };
        let left = px(f32::from(self.origin.x)
            .min(f32::from(viewport.width) - 680.0)
            .max(8.0));

        let mut toolbar = div()
            .id("capture-toolbar")
            .absolute()
            .top(top)
            .left(left)
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(10.))
            .bg(gpui::hsla(240. / 360., 0.03, 0.11, 0.96))
            .border_1()
            .border_color(gpui::hsla(0., 0., 1., 0.14))
            .cursor(gpui::CursorStyle::Arrow)
            // 原版 `@mousedown.stop @mouseup.stop`：工具栏上的按压不能被当成画布拖拽
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation());

        for (tool, icon, key) in TOOLS {
            let active = self.tool == tool;
            let tip = tr(language, key);
            toolbar = toolbar.child(Tooltip::new(
                tip,
                tb_button(&format!("tb-tool-{icon}"), icon, active).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.tool = tool;
                        cx.notify();
                    },
                )),
            ));
        }
        toolbar = toolbar.child(tb_separator());

        for (index, color) in COLORS.iter().enumerate() {
            let color = *color;
            let active = self.color == color;
            let rgb = ((color[0] as u32) << 16) | ((color[1] as u32) << 8) | color[2] as u32;
            toolbar = toolbar.child(
                div()
                    .id(gpui::ElementId::Name(format!("tb-color-{index}").into()))
                    .w(px(18.))
                    .h(px(18.))
                    .rounded_full()
                    .border_2()
                    .border_color(if active {
                        gpui::white()
                    } else {
                        gpui::hsla(0., 0., 1., 0.35)
                    })
                    .bg(gpui::rgb(rgb))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.color = color;
                        cx.notify();
                    })),
            );
        }
        toolbar = toolbar.child(tb_separator());

        for width in WIDTHS {
            let active = (self.width - width).abs() < f32::EPSILON;
            toolbar = toolbar.child(
                div()
                    .id(gpui::ElementId::Name(format!("tb-width-{width}").into()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(28.))
                    .h(px(28.))
                    .rounded(px(6.))
                    .bg(if active {
                        theme::primary()
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|style| style.bg(gpui::hsla(0., 0., 1., 0.12)))
                    .cursor(gpui::CursorStyle::PointingHand)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.width = width;
                        cx.notify();
                    }))
                    .child(
                        div()
                            .rounded_full()
                            .bg(gpui::white())
                            .w(px(width + 3.0))
                            .h(px(width + 3.0)),
                    ),
            );
        }
        toolbar = toolbar.child(tb_separator());

        toolbar = toolbar
            .child(Tooltip::new(
                tr(language, "screenshot.annotateUndo"),
                tb_button("tb-undo", "↶", false)
                    .on_click(cx.listener(|this, _, _, cx| this.undo(cx))),
            ))
            .child(Tooltip::new(
                tr(language, "screenshot.annotateClear"),
                tb_button("tb-clear", "⟲", false)
                    .on_click(cx.listener(|this, _, _, cx| this.clear_all(cx))),
            ))
            .child(tb_separator())
            .child(Tooltip::new(
                tr(language, "screenshot.annotateCopy"),
                tb_button("tb-copy", if self.copied { "✓" } else { "⧉" }, self.copied)
                    .on_click(cx.listener(|this, _, window, cx| this.copy_and_close(window, cx))),
            ))
            .child(tb_separator())
            .child(Tooltip::new(
                tr(language, "screenshot.annotateCancel"),
                tb_button("tb-cancel", "✕", false)
                    .text_color(gpui::rgb(0xff6b6b))
                    .on_click(cx.listener(|this, _, _, cx| this.back_to_select(cx))),
            ))
            .child(Tooltip::new(
                tr(language, "screenshot.annotateConfirm"),
                tb_button("tb-confirm", "✓", true)
                    .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
            ));
        root = root.child(toolbar);

        if let Some(input) = self.text_input.clone() {
            root = root.child(
                div()
                    .id("capture-text")
                    .absolute()
                    .left(self.origin.x + px(self.text_pos.0))
                    .top(self.origin.y + px(self.text_pos.1))
                    .min_w(px(120.))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(gpui::hsla(0., 0., 1., 0.9))
                    .border_1()
                    .border_color(theme::primary())
                    // 原版 `@mousedown.stop`：点输入框不能触发画布提交
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input),
            );
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("glyph-shot-test-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn ts_name_matches_the_vue_template() {
        let name = ts_name();
        // glyph-YYYYMMDD-HHmmss.png => 6 + 8 + 1 + 6 + 4
        assert_eq!(name.len(), 25, "{name}");
        assert!(
            name.starts_with("glyph-") && name.ends_with(".png"),
            "{name}"
        );
        let body = &name[6..name.len() - 4];
        assert_eq!(&body[8..9], "-");
        assert!(
            body.chars()
                .enumerate()
                .all(|(i, ch)| i == 8 || ch.is_ascii_digit()),
            "{body}"
        );
    }

    #[test]
    fn dir_label_falls_back_like_the_computed_property() {
        assert_eq!(dir_label(Language::Zh, ""), "默认（下载）");
        assert_eq!(dir_label(Language::Zh, "  "), "默认（下载）");
        assert_eq!(dir_label(Language::Zh, "D:\\a\\shots"), "shots");
        assert_eq!(dir_label(Language::Zh, "D:/a/shots/"), "D:/a/shots/");
        assert_eq!(dir_label(Language::En, "/tmp/pics"), "pics");
    }

    #[test]
    fn unique_path_only_suffixes_on_collision() {
        let dir = temp_dir("unique");
        let first = unique_path(&dir, "glyph-x.png");
        assert_eq!(first, dir.join("glyph-x.png"));
        std::fs::write(&first, b"a").unwrap();
        assert_eq!(unique_path(&dir, "glyph-x.png"), dir.join("glyph-x-1.png"));
        std::fs::write(dir.join("glyph-x-1.png"), b"b").unwrap();
        assert_eq!(unique_path(&dir, "glyph-x.png"), dir.join("glyph-x-2.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn target_dir_prefers_setting_then_downloads() {
        let dir = temp_dir("target");
        let with_dir = Settings {
            screenshot_dir: dir.to_string_lossy().to_string(),
            ..Default::default()
        };
        assert_eq!(target_dir(&with_dir), dir);
        let blank = Settings {
            screenshot_dir: "   ".into(),
            ..Default::default()
        };
        assert_eq!(
            target_dir(&blank),
            dirs::download_dir().or_else(dirs::home_dir).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failure_messages_keep_the_vue_prefixes() {
        assert_eq!(
            failed(Language::Zh, "boom"),
            "捕获失败：boom".to_string(),
            "capture error must be prefixed"
        );
        assert_eq!(saved_to(Language::En, "/x/y.png"), "Saved to /x/y.png");
        assert_eq!(ocr_failed(Language::Zh, "no key"), "识别失败：no key");
        assert_eq!(copy_failed(Language::Zh, "busy"), "复制失败：busy");
        assert_eq!(save_failed(Language::Zh, "ro"), "保存失败：ro");
    }
}
